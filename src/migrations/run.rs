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
use crate::schema_compare::apply::{
    Preflight, check, preflight, transactional_ddl, uses_text_protocol,
};
use crate::schema_objects::exec::split_for_engine;

/// Pesan penolakan `DELIMITER`.
pub const DELIMITER_ERROR: &str =
    "DELIMITER is not supported in migration files; split the routine into its own statement";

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
}

/// Hasil eksekusi.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunReport {
    /// Versi yang selesai, urut eksekusi.
    pub done: Vec<u64>,
    /// `(versi, indeks statement di file, error)` migrasi yang gagal.
    pub failed: Option<(u64, usize, String)>,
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
        if let Some((v, i, e)) = &self.failed {
            out = format!("{out}; migration {v:06} failed at statement {}: {e}", i + 1);
        } else if self.cancelled {
            out.push_str("; cancelled");
        }
        out
    }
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

/// Baris `DELIMITER <token>` gaya klien `mysql`. Opsi `DELIMITER ';'` milik
/// `COPY` PostgreSQL (token diawali kutip/kurung) tidak dihitung.
fn has_delimiter_command(sql: &str) -> bool {
    sql.lines().any(|line| {
        let t = line.trim();
        let Some(head) = t.get(..9) else {
            return false;
        };
        if !head.eq_ignore_ascii_case("DELIMITER") {
            return false;
        }
        let rest = &t[9..];
        if !rest.starts_with(char::is_whitespace) {
            return false;
        }
        let token = rest.trim();
        !token.is_empty()
            && !token.contains(char::is_whitespace)
            && !token.starts_with(['\'', '"', '('])
    })
}

/// Statement satu file migrasi.
fn file_statements(db: &DatabaseType, path: &Path) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if has_delimiter_command(&text) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        return Err(format!("{name}: {DELIMITER_ERROR}"));
    }
    Ok(split_for_engine(db, &text))
}

/// Satu langkah: statement file plus statement tabel riwayat.
struct Step {
    version: u64,
    body: Vec<String>,
    /// Engine transaksional: ikut transaksi yang sama setelah `body`.
    /// Engine lain: `before` sebelum body, `after` sesudahnya.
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

/// Susun langkah untuk `versions`, membaca file dari `dir`.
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
        let step = match direction {
            Direction::Up => {
                let body = file_statements(db, &f.up)?;
                if transactional {
                    Step {
                        version: *v,
                        body,
                        before: Vec::new(),
                        after: vec![history::insert_sql(db, &applied_row(f, false))],
                    }
                } else {
                    Step {
                        version: *v,
                        body,
                        before: vec![history::insert_sql(db, &applied_row(f, true))],
                        after: vec![history::mark_clean_sql(db, *v)],
                    }
                }
            }
            Direction::Down => {
                let down = f
                    .down
                    .as_ref()
                    .ok_or_else(|| format!("Migration {v:06} {} has no down file", f.name))?;
                let body = file_statements(db, down)?;
                if transactional {
                    Step {
                        version: *v,
                        body,
                        before: Vec::new(),
                        after: vec![history::delete_sql(db, *v)],
                    }
                } else {
                    Step {
                        version: *v,
                        body,
                        before: vec![history::mark_dirty_sql(db, *v)],
                        after: vec![history::delete_sql(db, *v)],
                    }
                }
            }
        };
        out.push(step);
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

/// Jalankan `plan`. Status dan `check` dinilai ulang dari file dan database
/// saat ini, jadi rencana yang basi atau bug UI tidak bisa melewati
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
            return Err(format!(
                "Migration {v:06} changed since the plan was made; refresh and try again"
            ));
        }
    }
    let steps = build_steps(&db, &list, &plan.versions, plan.direction, transactional)?;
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
        let result = if transactional {
            run_atomic(ep, step).await
        } else {
            run_one_by_one(ep, &db, step).await
        };
        match result {
            Ok(()) => out.done.push(step.version),
            Err((i, e)) => {
                out.failed = Some((step.version, i, e));
                break;
            }
        }
    }
    Ok(out)
}

/// Satu migrasi dalam satu transaksi: statement file lalu baris riwayat.
async fn run_atomic(ep: &Endpoint, step: &Step) -> Result<(), (usize, String)> {
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = counter.clone();
    let all: Vec<String> = step.body.iter().chain(step.after.iter()).cloned().collect();
    let iter = all.into_iter().inspect(move |_: &String| {
        c.fetch_add(1, Ordering::Relaxed);
    });
    ep.execute_atomic(iter).await.map(|_| ()).map_err(|e| {
        let idx = counter.load(Ordering::Relaxed).saturating_sub(1);
        (idx, e)
    })
}

/// Engine tanpa DDL transaksional: baris riwayat ditandai `dirty` dulu,
/// statement dijalankan satu per satu, lalu baris dirapikan. Error di tengah
/// meninggalkan baris `dirty` agar run berikutnya menolak.
async fn run_one_by_one(
    ep: &Endpoint,
    db: &DatabaseType,
    step: &Step,
) -> Result<(), (usize, String)> {
    ep.execute(&step.before).await.map_err(|e| {
        (
            0,
            format!("Could not update {}: {e}", history::HISTORY_TABLE),
        )
    })?;
    for (i, st) in step.body.iter().enumerate() {
        let result = if uses_text_protocol(db, st) {
            ep.execute_text(st).await
        } else {
            ep.execute(std::slice::from_ref(st)).await
        };
        result.map_err(|e| (i, e))?;
    }
    let last = step.body.len().saturating_sub(1);
    ep.execute(&step.after).await.map_err(|e| {
        (
            last,
            format!("Could not update {}: {e}", history::HISTORY_TABLE),
        )
    })
}

/// Terima isi file up yang diubah setelah diterapkan: checksum riwayat
/// diganti dengan checksum file sekarang. Tindakan eksplisit pengguna
/// (dialog konfirmasi di UI, perintah CLI), jadi dihitung sudah dikonfirmasi;
/// mode Read-only tetap menolak.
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
        let (v, i, e) = report.failed.clone().expect("failed");
        assert_eq!((v, i), (1, 1), "{e}");
        assert!(report.summary(Direction::Up).contains("statement 2"));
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
    async fn delimiter_is_rejected() {
        let dir = temp_dir("delimiter");
        put(
            &dir,
            "000001_proc.up.sql",
            "DELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT 1; END$$\nDELIMITER ;\n",
        );
        let ep = sqlite_endpoint("").await;
        let err = plan_up(&ep, &dir, None, SafetyMode::Standard)
            .await
            .expect_err("rejected");
        assert!(err.contains("DELIMITER is not supported"), "{err}");
        assert!(!has_delimiter_command(
            "COPY t FROM '/x' WITH (FORMAT csv,\nDELIMITER ';');"
        ));
        let _ = std::fs::remove_dir_all(&dir);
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
