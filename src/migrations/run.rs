//! Menjalankan migrasi: status per koneksi, rencana up/down, eksekusi dengan
//! tabel riwayat, terima checksum baru, dan tandai migrasi gagal selesai.
//! Headless; setiap statement (termasuk DDL/DML tabel riwayat) lewat
//! `schema_compare::apply::preflight`/`check`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use super::files::{self, MigrationFile};
use super::history::{self, AppliedRow};
use super::status::{self, MigrationState, StatusReport};
use crate::connection_safety::SafetyMode;
use crate::data_transfer::catalog::Endpoint;
use crate::models::enums::DatabaseType;
use crate::schema_compare::apply::{Preflight, check, preflight, transactional_ddl};
use crate::schema_objects::exec::split_for_engine;

/// Pesan penolakan `DELIMITER` (PostgreSQL dan SQL Server).
pub const DELIMITER_ERROR: &str = "DELIMITER only works in MySQL and SQLite migration files; \
     on PostgreSQL use dollar quoting ($$ … $$) and on SQL Server end each routine with GO";

/// Header komentar yang menjalankan file di luar transaksi (mis. `CREATE
/// INDEX CONCURRENTLY`), dengan flag `dirty` seperti MySQL.
pub const NO_TRANSACTION_HEADER: &str = "-- tabular:no-transaction";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Rencana yang sudah dinilai `preflight`; dikirim ke [`execute`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPlan {
    pub versions: Vec<u64>,
    pub direction: Direction,
    /// Jumlah statement di file migrasi (tanpa statement tabel riwayat).
    pub statements: usize,
    /// Penilaian semua statement, termasuk tabel riwayat.
    pub preflight: Preflight,
    /// `(versi, checksum file yang akan dijalankan)` saat rencana dibuat;
    /// `execute` menolak bila isi file berubah sesudahnya.
    pub files: Vec<(u64, String)>,
}

/// Migrasi yang gagal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunFailure {
    pub version: u64,
    /// Nama file yang dijalankan (up atau down).
    pub file: String,
    /// Indeks statement di file; `None` = statement tabel riwayat atau commit.
    pub statement: Option<usize>,
    pub error: String,
}

/// Hasil eksekusi.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunReport {
    /// Versi yang selesai, urut eksekusi.
    pub done: Vec<u64>,
    pub failed: Option<RunFailure>,
    /// Dihentikan pengguna di antara dua migrasi.
    pub cancelled: bool,
}

impl RunReport {
    /// Ringkasan satu kalimat untuk toast dan CLI.
    pub fn summary(&self, direction: Direction) -> String {
        let verb = match direction {
            Direction::Up => "Applied",
            Direction::Down => "Rolled back",
        };
        let mut out = format!("{verb} {} migrations", self.done.len());
        if let Some(f) = &self.failed {
            out = match f.statement {
                Some(i) => format!(
                    "{out}; migration {:06} failed at statement {} of {}: {}",
                    f.version,
                    i + 1,
                    f.file,
                    f.error
                ),
                None => format!(
                    "{out}; migration {:06} ({}): recording history failed: {}",
                    f.version, f.file, f.error
                ),
            };
        } else if self.cancelled {
            out.push_str("; cancelled");
        }
        out
    }
}

/// Database efektif: pilihan pengguna, atau database bawaan koneksi. Selalu
/// dikirim ke endpoint agar SQL Server tidak memakai database bawaan login.
pub fn effective_database(chosen: Option<&str>, connection_default: &str) -> Option<String> {
    chosen
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .or_else(|| Some(connection_default.trim()).filter(|d| !d.is_empty()))
        .map(str::to_string)
}

/// Status migrasi di `ep`. Hanya membaca: tabel riwayat yang belum ada
/// berarti semua file tertunda, dan tabel itu tidak dibuat di sini.
pub async fn load_status(ep: &Endpoint, dir: &Path) -> Result<StatusReport, String> {
    let list = files::list(dir).map_err(|e| e.to_string())?;
    let applied = read_history(ep).await?;
    Ok(status::merge(&list, applied.as_deref()))
}

/// Baris riwayat, atau `None` bila tabelnya belum ada.
async fn read_history(ep: &Endpoint) -> Result<Option<Vec<AppliedRow>>, String> {
    let db = ep.db_type();
    let exists = ep
        .query(&history::exists_sql(db, ep.database.as_deref()))
        .await?;
    if exists.rows.is_empty() {
        return Ok(None);
    }
    let set = ep.query(&history::select_sql(db)).await?;
    history::parse_rows(&set).map(Some)
}

/// Perintah klien `DELIMITER <token>` yang dikenali pemecah statement (di
/// awal statement dan awal baris). `DELIMITER E'\t'` di tengah `COPY`
/// PostgreSQL bukan perintah klien.
fn has_delimiter_command(sql: &str) -> bool {
    crate::connection::sql::split_sql_segments(sql, false)
        .iter()
        .any(|seg| {
            seg.body_end == seg.raw.start
                && sql[seg.raw.clone()]
                    .trim_start()
                    .get(..9)
                    .is_some_and(|h| h.eq_ignore_ascii_case("DELIMITER"))
        })
}

/// Teks statement tanpa komentar `--` dan `/* */` di depannya.
fn strip_leading_comments(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        if rest.starts_with("--") {
            rest = rest.find('\n').map_or("", |i| rest[i + 1..].trim_start());
        } else if rest.starts_with("/*") {
            rest = rest.find("*/").map_or("", |i| rest[i + 2..].trim_start());
        } else {
            return rest;
        }
    }
}

/// Kontrol transaksi di level teratas (`BEGIN`, `START TRANSACTION`,
/// `COMMIT`, `ROLLBACK`, `END`). `BEGIN … END` di dalam trigger atau
/// routine diawali `CREATE`, jadi tidak terhitung; blok `BEGIN` SQL Server
/// yang berisi statement juga tidak.
fn transaction_control(sql: &str) -> Option<&'static str> {
    let words: Vec<String> = strip_leading_comments(sql)
        .split(|c: char| c.is_whitespace() || c == ';')
        .filter(|w| !w.is_empty())
        .take(3)
        .map(|w| w.to_ascii_uppercase())
        .collect();
    let second = words.get(1).map(String::as_str);
    match words.first().map(String::as_str)? {
        "BEGIN" => match second {
            None
            | Some(
                "TRANSACTION" | "WORK" | "TRAN" | "DEFERRED" | "IMMEDIATE" | "EXCLUSIVE"
                | "DISTRIBUTED" | "ISOLATION",
            ) => Some("BEGIN"),
            _ => None,
        },
        "START" if second == Some("TRANSACTION") => Some("START TRANSACTION"),
        "COMMIT" => Some("COMMIT"),
        "ROLLBACK" if second != Some("TO") => Some("ROLLBACK"),
        "END" if words.len() <= 2 && matches!(second, None | Some("TRANSACTION" | "WORK")) => {
            Some("END")
        }
        _ => None,
    }
}

/// File diawali header [`NO_TRANSACTION_HEADER`] di antara komentar
/// pembukanya.
fn has_no_transaction_header(text: &str) -> bool {
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let Some(comment) = t.strip_prefix("--") else {
            return false;
        };
        if comment
            .trim()
            .eq_ignore_ascii_case("tabular:no-transaction")
        {
            return true;
        }
    }
    false
}

/// Kata kunci (huruf besar) di `sql`, untuk menghitung `BEGIN`/`CASE`/`END`.
fn keywords(sql: &str) -> Vec<String> {
    sql.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_uppercase())
        .collect()
}

/// `CREATE [TEMP|TEMPORARY] TRIGGER …`.
fn is_trigger_start(sql: &str) -> bool {
    let w = keywords(strip_leading_comments(sql));
    w.first().is_some_and(|x| x == "CREATE")
        && match w.get(1).map(String::as_str) {
            Some("TRIGGER") => true,
            Some("TEMP" | "TEMPORARY") => w.get(2).is_some_and(|x| x == "TRIGGER"),
            _ => false,
        }
}

/// Trigger lengkap: berakhir `END`, dan setiap `BEGIN`/`CASE` sudah ditutup.
fn trigger_complete(sql: &str) -> bool {
    let w = keywords(sql);
    let opens = w.iter().filter(|x| *x == "BEGIN" || *x == "CASE").count();
    let ends = w.iter().filter(|x| *x == "END").count();
    w.last().is_some_and(|x| x == "END") && ends >= opens
}

/// SQLite: `CREATE TRIGGER … BEGIN …; …; END` terpecah di `;` dalam body.
/// Gabungkan kembali potongan sampai potongan yang isinya hanya `END`.
fn merge_sqlite_triggers(statements: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(statements.len());
    let mut it = statements.into_iter();
    while let Some(st) = it.next() {
        if !is_trigger_start(&st) || trigger_complete(&st) {
            out.push(st);
            continue;
        }
        let mut joined = st;
        for next in it.by_ref() {
            joined.push_str(";\n");
            joined.push_str(&next);
            if trigger_complete(&joined) {
                break;
            }
        }
        out.push(joined);
    }
    out
}

/// Isi satu file migrasi yang siap dijalankan.
struct FileSql {
    name: String,
    statements: Vec<String>,
    checksum: String,
    no_transaction: bool,
}

/// Baca, normalkan, dan pecah satu file migrasi.
fn read_file(db: &DatabaseType, path: &Path) -> Result<FileSql, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = files::normalize_sql(&bytes);
    // Pemecah statement memahami DELIMITER; server PostgreSQL/SQL Server
    // tidak punya padanannya, jadi file seperti itu bukan untuk engine ini.
    if has_delimiter_command(&text) && !matches!(db, DatabaseType::MySQL | DatabaseType::SQLite) {
        return Err(format!("{name}: {DELIMITER_ERROR}"));
    }
    let mut statements = split_for_engine(db, &text);
    if matches!(db, DatabaseType::SQLite) {
        statements = merge_sqlite_triggers(statements);
    }
    for (i, st) in statements.iter().enumerate() {
        if let Some(kw) = transaction_control(st) {
            return Err(format!(
                "{name}: statement {} is {kw}. Each migration already runs in its own \
                 transaction; remove BEGIN/COMMIT/ROLLBACK, or start the file with \
                 `{NO_TRANSACTION_HEADER}` to run it outside a transaction",
                i + 1
            ));
        }
    }
    Ok(FileSql {
        name,
        statements,
        checksum: files::checksum(&bytes),
        no_transaction: has_no_transaction_header(&text),
    })
}

/// Satu langkah: statement file plus statement tabel riwayat.
struct Step {
    version: u64,
    file: String,
    checksum: String,
    /// Satu transaksi (file + riwayat); `false` = jalur flag `dirty`.
    atomic: bool,
    body: Vec<String>,
    /// `atomic`: `after` ikut transaksi yang sama setelah `body`.
    /// Selain itu: `before` sebelum body, `after` sesudahnya.
    before: Vec<String>,
    after: Vec<String>,
}

fn applied_row(f: &MigrationFile, dirty: bool) -> AppliedRow {
    AppliedRow {
        version: f.version,
        name: f.name.clone(),
        checksum: f.checksum.clone(),
        applied_at: String::new(),
        dirty,
    }
}

/// Susun langkah untuk `versions`, membaca file dari `dir`. `transactional`
/// = engine menjalankan DDL dalam transaksi; header no-transaction mematikannya
/// per file.
fn build_steps(
    db: &DatabaseType,
    list: &[MigrationFile],
    versions: &[u64],
    direction: Direction,
    transactional: bool,
) -> Result<Vec<Step>, String> {
    let mut out = Vec::new();
    for v in versions {
        let f = list
            .iter()
            .find(|f| f.version == *v)
            .ok_or_else(|| format!("Migration {v:06} has no file"))?;
        let path = match direction {
            Direction::Up => f.up.clone(),
            Direction::Down => f
                .down
                .clone()
                .ok_or_else(|| format!("Migration {v:06} {} has no down file", f.name))?,
        };
        let sql = read_file(db, &path)?;
        if direction == Direction::Up && sql.statements.is_empty() {
            return Err(format!(
                "{} has no SQL statements (only comments); write the migration or delete the file",
                sql.name
            ));
        }
        let atomic = transactional && !sql.no_transaction;
        let (before, after) = match (direction, atomic) {
            (Direction::Up, true) => (
                Vec::new(),
                vec![history::insert_sql(db, &applied_row(f, false))],
            ),
            (Direction::Up, false) => (
                vec![history::insert_sql(db, &applied_row(f, true))],
                vec![history::mark_clean_sql(db, *v)],
            ),
            (Direction::Down, true) => (Vec::new(), vec![history::delete_sql(db, *v)]),
            (Direction::Down, false) => (
                vec![history::mark_dirty_sql(db, *v)],
                vec![history::delete_sql(db, *v)],
            ),
        };
        out.push(Step {
            version: *v,
            file: sql.name,
            checksum: sql.checksum,
            atomic,
            body: sql.statements,
            before,
            after,
        });
    }
    Ok(out)
}

/// Semua statement yang akan dikirim, untuk `preflight`.
fn all_statements(db: &DatabaseType, create_table: bool, steps: &[Step]) -> Vec<String> {
    let mut all = Vec::new();
    if create_table {
        all.push(history::create_table_sql(db));
    }
    for s in steps {
        all.extend(s.before.iter().cloned());
        all.extend(s.body.iter().cloned());
        all.extend(s.after.iter().cloned());
    }
    all
}

fn plan_from(
    db: &DatabaseType,
    report: &StatusReport,
    list: &[MigrationFile],
    versions: Vec<u64>,
    direction: Direction,
    mode: SafetyMode,
) -> Result<RunPlan, String> {
    let steps = build_steps(db, list, &versions, direction, transactional_ddl(db))?;
    let create = direction == Direction::Up && !report.history_table && !versions.is_empty();
    let all = all_statements(db, create, &steps);
    Ok(RunPlan {
        statements: steps.iter().map(|s| s.body.len()).sum(),
        preflight: preflight(db, &all, mode),
        files: steps
            .iter()
            .map(|s| (s.version, s.checksum.clone()))
            .collect(),
        versions,
        direction,
    })
}

/// Rencana menerapkan migrasi tertunda sampai `target` (semua bila `None`).
pub async fn plan_up(
    ep: &Endpoint,
    dir: &Path,
    target: Option<u64>,
    mode: SafetyMode,
) -> Result<RunPlan, String> {
    let list = files::list(dir).map_err(|e| e.to_string())?;
    let report = status::merge(&list, read_history(ep).await?.as_deref());
    if let Some(reason) = &report.blocking {
        return Err(reason.clone());
    }
    let versions = status::pending_up_to(&report, target);
    plan_from(ep.db_type(), &report, &list, versions, Direction::Up, mode)
}

/// Rencana membatalkan `steps` migrasi terakhir yang diterapkan.
pub async fn plan_down(
    ep: &Endpoint,
    dir: &Path,
    steps: usize,
    mode: SafetyMode,
) -> Result<RunPlan, String> {
    let list = files::list(dir).map_err(|e| e.to_string())?;
    let report = status::merge(&list, read_history(ep).await?.as_deref());
    if let Some(reason) = &report.blocking {
        return Err(reason.clone());
    }
    let versions = status::rollback_candidates(&report, steps)?;
    plan_from(
        ep.db_type(),
        &report,
        &list,
        versions,
        Direction::Down,
        mode,
    )
}

/// Jalankan `plan`. Status, isi file dan `check` dinilai ulang dari file dan
/// database saat ini, jadi rencana yang basi atau bug UI tidak bisa melewati
/// pemeriksaan. Kegagalan migrasi dikembalikan sebagai `Ok(report)` dengan
/// `failed` terisi, bukan sukses.
pub async fn execute(
    ep: &Endpoint,
    dir: &Path,
    plan: &RunPlan,
    mode: SafetyMode,
    confirmed: bool,
    cancel: &AtomicBool,
) -> Result<RunReport, String> {
    let transactional = transactional_ddl(ep.db_type());
    execute_with(ep, dir, plan, mode, confirmed, cancel, transactional).await
}

fn changed_since_plan(version: u64) -> String {
    format!("Migration {version:06} changed since the plan was made; refresh and try again")
}

/// [`execute`] dengan pilihan mode transaksi (seam untuk tes engine tanpa
/// DDL transaksional di SQLite).
pub(crate) async fn execute_with(
    ep: &Endpoint,
    dir: &Path,
    plan: &RunPlan,
    mode: SafetyMode,
    confirmed: bool,
    cancel: &AtomicBool,
    transactional: bool,
) -> Result<RunReport, String> {
    let db = ep.db_type().clone();
    let list = files::list(dir).map_err(|e| e.to_string())?;
    let report = status::merge(&list, read_history(ep).await?.as_deref());
    if let Some(reason) = &report.blocking {
        return Err(reason.clone());
    }
    // Versi rencana harus masih dalam keadaan yang sama.
    for v in &plan.versions {
        let state = report
            .rows
            .iter()
            .find(|r| r.version == *v)
            .map(|r| &r.state);
        let ok = match plan.direction {
            Direction::Up => matches!(state, Some(MigrationState::Pending)),
            Direction::Down => matches!(state, Some(MigrationState::Applied { .. })),
        };
        if !ok {
            return Err(changed_since_plan(*v));
        }
    }
    let steps = build_steps(&db, &list, &plan.versions, plan.direction, transactional)?;
    // Isi file harus sama dengan saat rencana dikonfirmasi.
    for s in &steps {
        let planned = plan.files.iter().find(|(v, _)| *v == s.version);
        if planned.map(|(_, c)| c) != Some(&s.checksum) {
            return Err(changed_since_plan(s.version));
        }
    }
    let create = plan.direction == Direction::Up && !report.history_table && !steps.is_empty();
    check(&db, &all_statements(&db, create, &steps), mode, confirmed)?;

    let mut out = RunReport::default();
    if create {
        ep.execute(&[history::create_table_sql(&db)])
            .await
            .map_err(|e| format!("Could not create {}: {e}", history::HISTORY_TABLE))?;
    }
    for step in &steps {
        // Pembatalan hanya di antara migrasi, tidak pernah di tengahnya.
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        let result = if step.atomic {
            run_atomic(ep, step).await
        } else {
            run_one_by_one(ep, step).await
        };
        match result {
            Ok(()) => out.done.push(step.version),
            Err((statement, error)) => {
                out.failed = Some(RunFailure {
                    version: step.version,
                    file: step.file.clone(),
                    statement,
                    error,
                });
                break;
            }
        }
    }
    Ok(out)
}

/// Indeks statement file dari indeks gabungan `before + body + after`;
/// `None` = statement tabel riwayat (atau commit).
fn body_index(step: &Step, i: usize) -> Option<usize> {
    let before = step.before.len();
    (i >= before && i < before + step.body.len()).then(|| i - before)
}

/// Satu migrasi dalam satu transaksi: statement file lalu baris riwayat.
async fn run_atomic(ep: &Endpoint, step: &Step) -> Result<(), (Option<usize>, String)> {
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = counter.clone();
    let all: Vec<String> = step.body.iter().chain(step.after.iter()).cloned().collect();
    let iter = all.into_iter().inspect(move |_: &String| {
        c.fetch_add(1, Ordering::Relaxed);
    });
    ep.execute_atomic(iter).await.map(|_| ()).map_err(|e| {
        // Penghitung = statement yang sudah diambil; commit yang gagal
        // berada setelah statement terakhir.
        let idx = counter.load(Ordering::Relaxed).saturating_sub(1);
        (body_index(step, idx), e)
    })
}

/// Tanpa transaksi: baris riwayat ditandai `dirty` dulu, statement
/// dijalankan satu per satu di SATU koneksi, lalu baris dirapikan. Error di
/// tengah meninggalkan baris `dirty` agar run berikutnya menolak.
async fn run_one_by_one(ep: &Endpoint, step: &Step) -> Result<(), (Option<usize>, String)> {
    let all: Vec<String> = step
        .before
        .iter()
        .chain(step.body.iter())
        .chain(step.after.iter())
        .cloned()
        .collect();
    ep.execute_session(&all)
        .await
        .map_err(|(i, e)| (body_index(step, i), e))
}

/// Terima isi file up yang diubah setelah diterapkan: checksum riwayat
/// diganti dengan checksum file sekarang. Tindakan eksplisit pengguna di
/// balik dialog konfirmasi, jadi dihitung sudah dikonfirmasi; mode Read-only
/// tetap menolak.
pub async fn accept_checksum(
    ep: &Endpoint,
    dir: &Path,
    version: u64,
    mode: SafetyMode,
) -> Result<(), String> {
    let db = ep.db_type().clone();
    let list = files::list(dir).map_err(|e| e.to_string())?;
    let report = status::merge(&list, read_history(ep).await?.as_deref());
    let row = report.rows.iter().find(|r| r.version == version);
    if !matches!(
        row.map(|r| &r.state),
        Some(MigrationState::ChecksumMismatch { .. })
    ) {
        return Err(format!(
            "Migration {version:06} has no checksum change to accept"
        ));
    }
    let f = list
        .iter()
        .find(|f| f.version == version)
        .ok_or_else(|| format!("Migration {version:06} has no file"))?;
    let sql = vec![history::update_checksum_sql(&db, version, &f.checksum)];
    check(&db, &sql, mode, true)?;
    ep.execute(&sql).await
}

/// Selesaikan migrasi yang gagal di tengah (`dirty`) setelah pengguna
/// memperbaiki database: `applied = true` menyimpan baris sebagai sudah
/// diterapkan, `false` menghapusnya (migrasi kembali tertunda).
pub async fn mark_resolved(
    ep: &Endpoint,
    version: u64,
    applied: bool,
    mode: SafetyMode,
) -> Result<(), String> {
    let db = ep.db_type().clone();
    let rows = read_history(ep)
        .await?
        .ok_or_else(|| "No migration history table".to_string())?;
    if !rows.iter().any(|r| r.version == version && r.dirty) {
        return Err(format!("Migration {version:06} is not marked as failed"));
    }
    let sql = vec![if applied {
        history::mark_clean_sql(&db, version)
    } else {
        history::delete_sql(&db, version)
    }];
    check(&db, &sql, mode, true)?;
    ep.execute(&sql).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::files::tests::{put, temp_dir};
    use crate::schema_compare::fetch::tests::sqlite_endpoint;

    fn never() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn fixture(tag: &str) -> std::path::PathBuf {
        let dir = temp_dir(tag);
        put(
            &dir,
            "000001_create_t.up.sql",
            "CREATE TABLE t (id INTEGER);",
        );
        put(&dir, "000001_create_t.down.sql", "DROP TABLE t;");
        put(
            &dir,
            "000002_add_note.up.sql",
            "ALTER TABLE t ADD COLUMN note TEXT;\nCREATE INDEX t_note ON t (note);",
        );
        put(
            &dir,
            "000002_add_note.down.sql",
            "DROP INDEX t_note;\nALTER TABLE t DROP COLUMN note;",
        );
        dir
    }

    fn states(r: &StatusReport) -> Vec<(u64, bool)> {
        r.rows
            .iter()
            .map(|s| (s.version, matches!(s.state, MigrationState::Applied { .. })))
            .collect()
    }

    async fn up(ep: &Endpoint, dir: &Path, target: Option<u64>) -> RunReport {
        let plan = plan_up(ep, dir, target, SafetyMode::Standard)
            .await
            .expect("plan");
        execute(ep, dir, &plan, SafetyMode::Standard, true, &never())
            .await
            .expect("execute")
    }

    #[tokio::test]
    async fn apply_pending_then_status_applied() {
        let dir = fixture("apply");
        let ep = sqlite_endpoint("").await;
        let plan = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect("plan");
        assert_eq!(plan.versions, vec![1, 2]);
        assert_eq!(plan.statements, 3);
        // Tanpa konfirmasi: ditolak, tidak ada yang dijalankan.
        assert!(
            execute(&ep, &dir, &plan, SafetyMode::Standard, false, &never())
                .await
                .is_err()
        );
        assert!(!load_status(&ep, &dir).await.expect("status").history_table);
        let report = execute(&ep, &dir, &plan, SafetyMode::Standard, true, &never())
            .await
            .expect("execute");
        assert_eq!(report.done, vec![1, 2]);
        assert_eq!(report.failed, None);
        let status = load_status(&ep, &dir).await.expect("status");
        assert!(status.history_table);
        assert_eq!(states(&status), vec![(1, true), (2, true)]);
        assert_eq!(status.pending_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn apply_up_to_target_version() {
        let dir = fixture("target");
        let ep = sqlite_endpoint("").await;
        assert_eq!(up(&ep, &dir, Some(1)).await.done, vec![1]);
        let status = load_status(&ep, &dir).await.expect("status");
        assert_eq!(states(&status), vec![(1, true), (2, false)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rollback_last_runs_down_and_deletes_row() {
        let dir = fixture("down");
        let ep = sqlite_endpoint("").await;
        up(&ep, &dir, None).await;
        let plan = plan_down(&ep, &dir, 1, SafetyMode::Standard)
            .await
            .expect("plan down");
        assert_eq!(plan.versions, vec![2]);
        assert_eq!(plan.direction, Direction::Down);
        let report = execute(&ep, &dir, &plan, SafetyMode::Standard, true, &never())
            .await
            .expect("down");
        assert_eq!(report.done, vec![2]);
        let status = load_status(&ep, &dir).await.expect("status");
        assert_eq!(states(&status), vec![(1, true), (2, false)]);
        let cols = ep.query("PRAGMA table_info(t)").await.expect("cols");
        assert_eq!(cols.rows.len(), 1, "note column dropped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn apply_refuses_with_mismatch() {
        let dir = fixture("mismatch");
        let ep = sqlite_endpoint("").await;
        up(&ep, &dir, Some(1)).await;
        put(
            &dir,
            "000001_create_t.up.sql",
            "CREATE TABLE t (id INTEGER, x TEXT);",
        );
        let err = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect_err("mismatch blocks");
        assert!(err.contains("Changed after apply"), "{err}");
        accept_checksum(&ep, &dir, 1, SafetyMode::Standard)
            .await
            .expect("accept");
        let plan = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect("plan after accept");
        assert_eq!(plan.versions, vec![2]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mysql_style_failure_marks_dirty() {
        let dir = temp_dir("dirty");
        put(
            &dir,
            "000001_create_t.up.sql",
            "CREATE TABLE t (id INTEGER);\nINSERT INTO missing VALUES (1);",
        );
        put(&dir, "000001_create_t.down.sql", "DROP TABLE t;");
        let ep = sqlite_endpoint("").await;
        let plan = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect("plan");
        let report = execute_with(
            &ep,
            &dir,
            &plan,
            SafetyMode::Standard,
            true,
            &never(),
            false,
        )
        .await
        .expect("run");
        let f = report.failed.clone().expect("failed");
        assert_eq!((f.version, f.statement), (1, Some(1)), "{}", f.error);
        assert_eq!(f.file, "000001_create_t.up.sql");
        let summary = report.summary(Direction::Up);
        assert!(
            summary.contains("statement 2 of 000001_create_t.up.sql"),
            "{summary}"
        );
        // Statement pertama tersimpan (tanpa transaksi).
        assert!(ep.query("SELECT * FROM t").await.is_ok());
        let status = load_status(&ep, &dir).await.expect("status");
        assert_eq!(status.rows[0].state, MigrationState::Dirty);
        let err = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect_err("dirty blocks");
        assert!(err.contains("Failed (partially applied)"), "{err}");
        // Pengguna memperbaiki lalu menandai selesai sebagai belum diterapkan.
        mark_resolved(&ep, 1, false, SafetyMode::Standard)
            .await
            .expect("resolve");
        let status = load_status(&ep, &dir).await.expect("status");
        assert_eq!(status.rows[0].state, MigrationState::Pending);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn status_without_history_table_on_read_only() {
        let dir = fixture("readonly");
        let ep = sqlite_endpoint("").await;
        let status = load_status(&ep, &dir).await.expect("status");
        assert!(!status.history_table);
        assert_eq!(status.pending_count(), 2);
        assert_eq!(
            status.rows[0].note.as_deref(),
            Some("No migration history table")
        );
        let plan = plan_up(&ep, &dir, None, SafetyMode::ReadOnly)
            .await
            .expect("plan");
        assert!(plan.preflight.blocked.is_some());
        assert!(
            execute(&ep, &dir, &plan, SafetyMode::ReadOnly, true, &never())
                .await
                .is_err()
        );
        let tables = ep
            .query("SELECT name FROM sqlite_master WHERE type = 'table'")
            .await
            .expect("tables");
        assert!(tables.rows.is_empty(), "nothing created: {:?}", tables.rows);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delimiter_works_on_mysql_and_sqlite_only() {
        let dir = temp_dir("delimiter");
        put(
            &dir,
            "000001_trigger.up.sql",
            "CREATE TABLE t (id INTEGER, n INTEGER);\n\
             DELIMITER $$\n\
             CREATE TRIGGER tr AFTER INSERT ON t BEGIN\n\
               UPDATE t SET n = 1 WHERE id = NEW.id;\n\
               UPDATE t SET n = n + 1 WHERE id = NEW.id;\n\
             END$$\n\
             DELIMITER ;\n",
        );
        let ep = sqlite_endpoint("").await;
        assert_eq!(up(&ep, &dir, None).await.done, vec![1]);
        ep.execute(&["INSERT INTO t (id) VALUES (1)".to_string()])
            .await
            .expect("insert");
        let n = ep.query("SELECT n FROM t").await.expect("n");
        assert_eq!(n.rows[0][0], "2");
        // MySQL: pemecah statement memakai DELIMITER (routine utuh).
        let my = read_file(&DatabaseType::MySQL, &dir.join("000001_trigger.up.sql"))
            .expect("mysql split");
        assert_eq!(my.statements.len(), 2, "{:?}", my.statements);
        assert!(my.statements[1].trim_end().ends_with("END"));
        // PostgreSQL: ditolak dengan pesan yang menjelaskan.
        let err = read_file(
            &DatabaseType::PostgreSQL,
            &dir.join("000001_trigger.up.sql"),
        )
        .err()
        .expect("pg rejects");
        assert!(err.contains("000001_trigger.up.sql"), "{err}");
        assert!(
            err.contains("DELIMITER only works in MySQL and SQLite"),
            "{err}"
        );
        // Opsi COPY PostgreSQL bukan perintah klien.
        put(
            &dir,
            "000002_copy.up.sql",
            "COPY t FROM '/x.tsv' WITH (FORMAT text,\nDELIMITER E'\\t');\n",
        );
        assert!(read_file(&DatabaseType::PostgreSQL, &dir.join("000002_copy.up.sql")).is_ok());
        assert!(!has_delimiter_command(
            "COPY t FROM '/x' WITH (FORMAT csv,\nDELIMITER ';');"
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sqlite_trigger_without_delimiter_applies() {
        let dir = temp_dir("trigger");
        put(
            &dir,
            "000001_trigger.up.sql",
            "CREATE TABLE t (id INTEGER, n INTEGER);\n\
             CREATE TRIGGER tr AFTER INSERT ON t BEGIN\n\
               UPDATE t SET n = CASE WHEN n IS NULL THEN 1 ELSE n END WHERE id = NEW.id;\n\
               UPDATE t SET n = n + 1 WHERE id = NEW.id;\n\
             END;\n\
             CREATE INDEX t_id ON t (id);\n",
        );
        let ep = sqlite_endpoint("").await;
        let plan = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect("plan");
        assert_eq!(plan.statements, 3);
        assert_eq!(up(&ep, &dir, None).await.done, vec![1]);
        ep.execute(&["INSERT INTO t (id) VALUES (1)".to_string()])
            .await
            .expect("insert");
        let n = ep.query("SELECT n FROM t").await.expect("n");
        assert_eq!(n.rows[0][0], "2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transaction_control_is_detected_at_top_level() {
        for sql in [
            "BEGIN",
            "begin transaction",
            "BEGIN TRAN",
            "BEGIN IMMEDIATE",
            "START TRANSACTION",
            "COMMIT",
            "commit work",
            "ROLLBACK",
            "END",
            "END TRANSACTION",
            "-- note\nCOMMIT",
        ] {
            assert!(transaction_control(sql).is_some(), "{sql}");
        }
        for sql in [
            "CREATE TRIGGER tr AFTER INSERT ON t BEGIN UPDATE t SET n = 1; END",
            "BEGIN\n  UPDATE t SET n = 1\nEND",
            "BEGIN TRY\n  SELECT 1\nEND TRY",
            "ROLLBACK TO SAVEPOINT a",
            "UPDATE t SET note = 'COMMIT'",
            "DO $$ BEGIN PERFORM 1; END $$",
        ] {
            assert!(transaction_control(sql).is_none(), "{sql}");
        }
    }

    #[tokio::test]
    async fn explicit_transaction_in_file_is_refused() {
        let dir = temp_dir("begin");
        put(
            &dir,
            "000001_tx.up.sql",
            "BEGIN;\nCREATE TABLE t (id INTEGER);\nCOMMIT;\n",
        );
        let ep = sqlite_endpoint("").await;
        let err = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect_err("refused");
        assert!(err.contains("000001_tx.up.sql"), "{err}");
        assert!(err.contains("BEGIN"), "{err}");
        assert!(err.contains(NO_TRANSACTION_HEADER), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn no_transaction_header_uses_dirty_path() {
        let dir = temp_dir("notx");
        put(
            &dir,
            "000001_concurrent.up.sql",
            "-- Index built outside a transaction\n-- tabular:no-transaction\n\
             CREATE TABLE t (id INTEGER);\nINSERT INTO missing VALUES (1);\n",
        );
        let ep = sqlite_endpoint("").await;
        assert!(has_no_transaction_header(
            "--  TABULAR:no-transaction\nSELECT 1;"
        ));
        assert!(!has_no_transaction_header(
            "SELECT 1;\n-- tabular:no-transaction\n"
        ));
        // SQLite punya DDL transaksional; header memaksa jalur flag dirty.
        let report = up(&ep, &dir, None).await;
        let f = report.failed.expect("failed");
        assert_eq!(f.statement, Some(1));
        assert!(
            ep.query("SELECT * FROM t").await.is_ok(),
            "first statement kept"
        );
        let status = load_status(&ep, &dir).await.expect("status");
        assert_eq!(status.rows[0].state, MigrationState::Dirty);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SQLite berbasis file dengan beberapa koneksi siap pakai, agar
    /// statement yang dikirim lewat pool bisa jatuh ke koneksi berbeda.
    async fn sqlite_pool_endpoint(dir: &Path, connections: u32) -> Endpoint {
        use crate::models::enums::DatabasePool;
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(connections)
            .min_connections(connections)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(dir.join("db.sqlite"))
                    .create_if_missing(true),
            )
            .await
            .expect("pool");
        let mut held = Vec::new();
        for _ in 0..connections {
            held.push(pool.acquire().await.expect("acquire"));
        }
        drop(held);
        Endpoint::new(
            crate::models::structs::ConnectionConfig {
                connection_type: DatabaseType::SQLite,
                ..Default::default()
            },
            Some(DatabasePool::SQLite(std::sync::Arc::new(pool))),
            None,
        )
    }

    #[tokio::test]
    async fn non_transactional_step_runs_on_one_connection() {
        let dir = temp_dir("session");
        put(
            &dir,
            "000001_temp.up.sql",
            "CREATE TEMP TABLE tt (x INTEGER);\n\
             INSERT INTO tt VALUES (7);\n\
             INSERT INTO tt VALUES (8);\n\
             CREATE TABLE t AS SELECT sum(x) AS x FROM tt;\n",
        );
        let ep = sqlite_pool_endpoint(&dir, 3).await;
        let plan = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect("plan");
        let report = execute_with(
            &ep,
            &dir,
            &plan,
            SafetyMode::Standard,
            true,
            &never(),
            false,
        )
        .await
        .expect("run");
        assert_eq!(report.failed, None, "{}", report.summary(Direction::Up));
        let x = ep.query("SELECT x FROM t").await.expect("t");
        assert_eq!(x.rows[0][0], "15");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn bom_and_crlf_file_applies_and_keeps_checksum() {
        let dir = temp_dir("bom");
        put(
            &dir,
            "000001_two.up.sql",
            "\u{feff}CREATE TABLE t (id INTEGER);\r\nCREATE TABLE u (id INTEGER);\r\n",
        );
        let ep = sqlite_endpoint("").await;
        let report = up(&ep, &dir, None).await;
        assert_eq!(report.failed, None, "{}", report.summary(Direction::Up));
        assert!(ep.query("SELECT * FROM t").await.is_ok());
        assert!(ep.query("SELECT * FROM u").await.is_ok());
        // Editor lain menyimpan ulang dengan LF tanpa BOM: tetap Applied.
        put(
            &dir,
            "000001_two.up.sql",
            "CREATE TABLE t (id INTEGER);\nCREATE TABLE u (id INTEGER);\n",
        );
        let status = load_status(&ep, &dir).await.expect("status");
        assert!(matches!(
            status.rows[0].state,
            MigrationState::Applied { .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn plan_is_bound_to_file_content() {
        let dir = fixture("bound");
        let ep = sqlite_endpoint("").await;
        let plan = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect("plan");
        assert_eq!(plan.files.len(), 2);
        put(&dir, "000002_add_note.up.sql", "DROP TABLE t;");
        let err = execute(&ep, &dir, &plan, SafetyMode::Standard, true, &never())
            .await
            .expect_err("stale plan");
        assert!(err.contains("changed since the plan was made"), "{err}");
        assert!(!load_status(&ep, &dir).await.expect("status").history_table);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn history_failure_is_reported_as_history() {
        let dir = fixture("histfail");
        let ep = sqlite_endpoint("").await;
        ep.execute(&[
            history::create_table_sql(&DatabaseType::SQLite),
            format!(
                "CREATE TRIGGER no_rows BEFORE INSERT ON {} BEGIN SELECT RAISE(ABORT, 'nope'); END",
                history::HISTORY_TABLE
            ),
        ])
        .await
        .expect("setup");
        let report = up(&ep, &dir, Some(1)).await;
        let f = report.failed.clone().expect("failed");
        assert_eq!(f.statement, None);
        assert_eq!(f.file, "000001_create_t.up.sql");
        let summary = report.summary(Direction::Up);
        assert!(summary.contains("recording history failed"), "{summary}");
        // Satu transaksi: tabel migrasi ikut dibatalkan.
        assert!(ep.query("SELECT * FROM t").await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn comment_only_migration_is_refused() {
        let dir = temp_dir("empty");
        put(&dir, "000001_nothing.up.sql", "-- TODO\n/* later */\n");
        let ep = sqlite_endpoint("").await;
        let err = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect_err("refused");
        assert!(err.contains("000001_nothing.up.sql"), "{err}");
        assert!(err.contains("no SQL statements"), "{err}");
        assert!(!load_status(&ep, &dir).await.expect("status").history_table);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_database_falls_back_to_the_connection() {
        assert_eq!(
            effective_database(Some("shop"), "main").as_deref(),
            Some("shop")
        );
        assert_eq!(
            effective_database(Some("  "), "main").as_deref(),
            Some("main")
        );
        assert_eq!(effective_database(None, " main ").as_deref(), Some("main"));
        assert_eq!(effective_database(None, ""), None);
    }

    #[tokio::test]
    async fn cancel_stops_between_migrations() {
        let dir = fixture("cancel");
        let ep = sqlite_endpoint("").await;
        let plan = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect("plan");
        let stop = AtomicBool::new(true);
        let report = execute(&ep, &dir, &plan, SafetyMode::Standard, true, &stop)
            .await
            .expect("run");
        assert!(report.cancelled);
        assert!(report.done.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
