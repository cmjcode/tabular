//! Format file Harness History dan penggabungannya.
//!
//! Satu file `.sql` per kluster tabel, di
//! `<query dir>/<folder query project>/Harness History/<koneksi>/[<database>/]<tabel>.sql`.
//! Header memakai metadata `-- tabular:` yang sama dengan file query biasa
//! sehingga tab yang dibuka langsung terhubung ke koneksinya. Tiap case
//! diawali `-- ## Case N: <label>` dan membawa fingerprint untuk merge:
//!
//! ```sql
//! -- tabular: connection_id=4
//! -- tabular: connection_name=Shop
//! -- tabular: database=shop
//! -- harness: tables=orders, customers
//! -- harness: updated=2026-12-03 10:15
//! --
//! -- # orders, customers
//! -- Orders and the customers who placed them.
//!
//! -- ==========================================================================
//! -- ## Case 1: Unpaid Orders of a Customer
//! -- harness: fingerprint=0a1b2c3d4e5f6071
//! -- harness: source=history runs=14 last=2026-11-30
//! -- Purpose: Lists open orders of one customer, newest first.
//! -- Use case: Support checks what a customer still has to pay.
//! SELECT ...;
//! ```

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{HistoryHarnessError, TableGroup, display_table, table_key};

/// Nama folder di bawah folder query (project).
pub const FOLDER_NAME: &str = "Harness History";
const SEPARATOR: &str =
    "-- ==========================================================================";
const WRAP: usize = 96;
const UNDOCUMENTED: &str =
    "-- (Not documented yet. Use Generate with AI in View > Harness History.)";
const WRITE_WARNING: &str = "-- WARNING: this statement changes data. Review it before running.";

/// Asal sebuah case.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CaseSource {
    /// Dari history: jumlah run dan tanggal run terakhir.
    History { runs: usize, last_run: String },
    /// Rekomendasi AI; `origin` menjelaskan dari mana (git, project, tabel).
    Recommended { origin: String },
    /// Ditulis tangan / tidak diketahui.
    #[default]
    Manual,
}

/// Satu query terdokumentasi.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HarnessCase {
    pub label: String,
    pub purpose: String,
    pub use_case: String,
    pub notes: String,
    pub sql: String,
    pub fingerprint: String,
    pub source: CaseSource,
    /// Statement mengubah data.
    pub write: bool,
}

impl HarnessCase {
    pub fn is_documented(&self) -> bool {
        !self.purpose.trim().is_empty() || !self.use_case.trim().is_empty()
    }
}

/// Isi satu file Harness History.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HarnessFile {
    pub connection_id: Option<i64>,
    pub connection_name: String,
    pub database: Option<String>,
    /// Tabel utama di depan.
    pub tables: Vec<String>,
    pub summary: String,
    pub updated: String,
    pub cases: Vec<HarnessCase>,
}

impl HarnessFile {
    pub fn primary_table(&self) -> &str {
        self.tables.first().map(String::as_str).unwrap_or("queries")
    }

    pub fn fingerprints(&self) -> HashSet<String> {
        self.cases
            .iter()
            .filter(|c| !c.fingerprint.is_empty())
            .map(|c| c.fingerprint.clone())
            .collect()
    }
}

/// Label otomatis bila AI tidak dipakai: jenis statement dan tabelnya.
pub fn auto_label(statement: &str, tables: &[String]) -> String {
    let verb = match statement {
        "INSERT" => "Insert into",
        "UPDATE" => "Update",
        "DELETE" => "Delete from",
        _ => "Select from",
    };
    format!("{verb} {}", tables.join(" + "))
}

/// File tanpa dokumentasi AI dari satu kelompok (label otomatis).
pub fn file_from_group(group: &TableGroup, updated: &str) -> HarnessFile {
    HarnessFile {
        connection_id: Some(group.connection_id),
        connection_name: group.connection_name.clone(),
        database: group.database.clone(),
        tables: group.tables.clone(),
        summary: String::new(),
        updated: updated.to_string(),
        cases: group
            .queries
            .iter()
            .map(|q| HarnessCase {
                label: auto_label(&q.statement, &q.tables),
                sql: q.sql.trim().to_string(),
                fingerprint: q.fingerprint.clone(),
                source: CaseSource::History {
                    runs: q.runs,
                    last_run: q.last_run.chars().take(10).collect(),
                },
                write: q.write,
                ..Default::default()
            })
            .collect(),
    }
}

// ─── Render ──────────────────────────────────────────────────────────────────

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Tulis `-- <prefix><teks>`; teks panjang dilanjutkan di baris `--   `.
fn push_wrapped(out: &mut String, prefix: &str, text: &str) {
    let text = one_line(text);
    if text.is_empty() {
        return;
    }
    let mut line = format!("-- {prefix}");
    let mut fresh = true;
    for word in text.split(' ') {
        if !fresh && line.chars().count() + 1 + word.chars().count() > WRAP {
            out.push_str(&line);
            out.push('\n');
            line = "--  ".to_string();
        }
        if !line.ends_with(' ') {
            line.push(' ');
        }
        line.push_str(word);
        fresh = false;
    }
    out.push_str(&line);
    out.push('\n');
}

fn source_line(src: &CaseSource) -> Option<String> {
    match src {
        CaseSource::History { runs, last_run } => {
            let mut s = format!("-- harness: source=history runs={runs}");
            if !last_run.is_empty() {
                s.push_str(&format!(" last={last_run}"));
            }
            Some(s)
        }
        CaseSource::Recommended { origin } => Some(format!(
            "-- harness: source=recommended origin={}",
            one_line(origin)
        )),
        CaseSource::Manual => None,
    }
}

/// Teks file lengkap.
pub fn render(file: &HarnessFile) -> String {
    let mut out = String::new();
    if let Some(id) = file.connection_id {
        out.push_str(&format!("-- tabular: connection_id={id}\n"));
    }
    if !file.connection_name.trim().is_empty() {
        out.push_str(&format!(
            "-- tabular: connection_name={}\n",
            one_line(&file.connection_name)
        ));
    }
    if let Some(db) = file.database.as_deref().filter(|d| !d.trim().is_empty()) {
        out.push_str(&format!("-- tabular: database={}\n", db.trim()));
    }
    if !file.tables.is_empty() {
        out.push_str(&format!("-- harness: tables={}\n", file.tables.join(", ")));
    }
    if !file.updated.is_empty() {
        out.push_str(&format!("-- harness: updated={}\n", file.updated));
    }
    out.push_str("--\n");
    out.push_str(&format!("-- # {}\n", file.tables.join(", ")));
    if !file.summary.trim().is_empty() {
        push_wrapped(&mut out, "", &file.summary);
    }
    for (i, c) in file.cases.iter().enumerate() {
        out.push('\n');
        out.push_str(SEPARATOR);
        out.push('\n');
        out.push_str(&format!("-- ## Case {}: {}\n", i + 1, one_line(&c.label)));
        if !c.fingerprint.is_empty() {
            out.push_str(&format!("-- harness: fingerprint={}\n", c.fingerprint));
        }
        if let Some(s) = source_line(&c.source) {
            out.push_str(&s);
            out.push('\n');
        }
        if c.write {
            out.push_str(WRITE_WARNING);
            out.push('\n');
        }
        if c.is_documented() {
            push_wrapped(&mut out, "Purpose:", &c.purpose);
            push_wrapped(&mut out, "Use case:", &c.use_case);
        } else {
            out.push_str(UNDOCUMENTED);
            out.push('\n');
        }
        push_wrapped(&mut out, "Notes:", &c.notes);
        let sql = c.sql.trim();
        out.push_str(sql);
        if !sql.ends_with(';') {
            out.push(';');
        }
        out.push('\n');
    }
    out
}

// ─── Parse ───────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Field {
    None,
    Summary,
    Purpose,
    UseCase,
    Notes,
}

fn append(target: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if !target.is_empty() {
        target.push(' ');
    }
    target.push_str(text);
}

fn parse_source(rest: &str) -> CaseSource {
    if let Some(origin) = rest.strip_prefix("recommended") {
        let origin = origin.trim();
        let origin = origin.strip_prefix("origin=").unwrap_or(origin);
        return CaseSource::Recommended {
            origin: origin.trim().to_string(),
        };
    }
    if let Some(rest) = rest.strip_prefix("history") {
        let mut runs = 0;
        let mut last_run = String::new();
        for part in rest.split_whitespace() {
            if let Some(v) = part.strip_prefix("runs=") {
                runs = v.parse().unwrap_or(0);
            } else if let Some(v) = part.strip_prefix("last=") {
                last_run = v.to_string();
            }
        }
        return CaseSource::History { runs, last_run };
    }
    CaseSource::Manual
}

fn strip_case_number(label: &str) -> String {
    let label = label.trim();
    if let Some(rest) = label.strip_prefix("Case ")
        && let Some((num, tail)) = rest.split_once(':')
        && !num.trim().is_empty()
        && num.trim().chars().all(|c| c.is_ascii_digit())
    {
        return tail.trim().to_string();
    }
    label.to_string()
}

fn finish_case(file: &mut HarnessFile, case: Option<HarnessCase>, sql: &mut Vec<String>) {
    if let Some(mut c) = case {
        c.sql = sql.join("\n").trim().to_string();
        if c.fingerprint.is_empty() && !c.sql.is_empty() {
            c.fingerprint = crate::query_stats::fingerprint(&c.sql);
        }
        file.cases.push(c);
    }
    sql.clear();
}

/// Baca kembali file hasil [`render`]. Toleran terhadap suntingan tangan:
/// baris yang tidak dikenal di dalam case dianggap bagian SQL.
pub fn parse(text: &str) -> HarnessFile {
    let mut file = HarnessFile::default();
    let mut case: Option<HarnessCase> = None;
    let mut sql: Vec<String> = Vec::new();
    let mut field = Field::None;
    let mut in_header = true;
    for raw in text.lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        if t.starts_with("-- ===") {
            finish_case(&mut file, case.take(), &mut sql);
            in_header = false;
            field = Field::None;
            continue;
        }
        if let Some(label) = t.strip_prefix("-- ## ") {
            finish_case(&mut file, case.take(), &mut sql);
            in_header = false;
            case = Some(HarnessCase {
                label: strip_case_number(label),
                ..Default::default()
            });
            field = Field::None;
            continue;
        }
        if in_header {
            if let Some(rest) = t.strip_prefix("-- tabular:") {
                let rest = rest.trim();
                if let Some(v) = rest.strip_prefix("connection_id=") {
                    file.connection_id = v.trim().parse().ok();
                } else if let Some(v) = rest.strip_prefix("connection_name=") {
                    file.connection_name = v.trim().to_string();
                } else if let Some(v) = rest.strip_prefix("database=") {
                    file.database = Some(v.trim().to_string()).filter(|d| !d.is_empty());
                }
            } else if let Some(rest) = t.strip_prefix("-- harness:") {
                let rest = rest.trim();
                if let Some(v) = rest.strip_prefix("tables=") {
                    file.tables = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                } else if let Some(v) = rest.strip_prefix("updated=") {
                    file.updated = v.trim().to_string();
                }
            } else if t.starts_with("-- # ") {
                field = Field::Summary;
            } else if field == Field::Summary
                && let Some(v) = t.strip_prefix("--")
            {
                append(&mut file.summary, v);
            }
            continue;
        }
        let Some(c) = case.as_mut() else {
            continue;
        };
        // Metadata hanya di atas SQL; setelah SQL dimulai semua baris milik SQL.
        if sql.is_empty() {
            if let Some(rest) = t.strip_prefix("-- harness:") {
                let rest = rest.trim();
                if let Some(v) = rest.strip_prefix("fingerprint=") {
                    c.fingerprint = v.trim().to_string();
                } else if let Some(v) = rest.strip_prefix("source=") {
                    c.source = parse_source(v.trim());
                }
                field = Field::None;
                continue;
            }
            if t == WRITE_WARNING {
                c.write = true;
                continue;
            }
            if t.starts_with("-- (") {
                continue;
            }
            if let Some(v) = t.strip_prefix("-- Purpose:") {
                field = Field::Purpose;
                append(&mut c.purpose, v);
                continue;
            }
            if let Some(v) = t.strip_prefix("-- Use case:") {
                field = Field::UseCase;
                append(&mut c.use_case, v);
                continue;
            }
            if let Some(v) = t.strip_prefix("-- Notes:") {
                field = Field::Notes;
                append(&mut c.notes, v);
                continue;
            }
            if field != Field::None
                && let Some(v) = t.strip_prefix("--  ")
            {
                match field {
                    Field::Purpose => append(&mut c.purpose, v),
                    Field::UseCase => append(&mut c.use_case, v),
                    _ => append(&mut c.notes, v),
                }
                continue;
            }
            if t.is_empty() {
                continue;
            }
        }
        field = Field::None;
        sql.push(line.to_string());
    }
    finish_case(&mut file, case, &mut sql);
    file
}

// ─── Merge ───────────────────────────────────────────────────────────────────

/// Hasil penggabungan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MergeStats {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
}

/// Gabungkan `incoming` ke `existing`. Case lama tidak pernah dihapus atau
/// ditimpa teks SQL-nya; dokumentasi hanya diisi bila case lama belum punya,
/// dan jumlah run history diperbarui.
pub fn merge(existing: &HarnessFile, incoming: &HarnessFile) -> (HarnessFile, MergeStats) {
    let mut out = existing.clone();
    let mut stats = MergeStats::default();
    if out.connection_id.is_none() {
        out.connection_id = incoming.connection_id;
    }
    if out.connection_name.trim().is_empty() {
        out.connection_name = incoming.connection_name.clone();
    }
    if out.database.is_none() {
        out.database = incoming.database.clone();
    }
    for t in &incoming.tables {
        if !out.tables.iter().any(|x| table_key(x) == table_key(t)) {
            out.tables.push(t.clone());
        }
    }
    if out.summary.trim().is_empty() {
        out.summary = incoming.summary.clone();
    }
    if !incoming.updated.is_empty() {
        out.updated = incoming.updated.clone();
    }
    for c in &incoming.cases {
        let fp = if c.fingerprint.is_empty() {
            crate::query_stats::fingerprint(&c.sql)
        } else {
            c.fingerprint.clone()
        };
        match out.cases.iter_mut().find(|e| e.fingerprint == fp) {
            Some(e) => {
                let mut changed = false;
                if !e.is_documented() && c.is_documented() {
                    e.label = c.label.clone();
                    e.purpose = c.purpose.clone();
                    e.use_case = c.use_case.clone();
                    if e.notes.trim().is_empty() {
                        e.notes = c.notes.clone();
                    }
                    changed = true;
                }
                if matches!(c.source, CaseSource::History { .. }) && e.source != c.source {
                    e.source = c.source.clone();
                    changed = true;
                }
                if changed {
                    stats.updated += 1;
                } else {
                    stats.unchanged += 1;
                }
            }
            None => {
                let mut c = c.clone();
                c.fingerprint = fp;
                out.cases.push(c);
                stats.added += 1;
            }
        }
    }
    (out, stats)
}

// ─── Lokasi ──────────────────────────────────────────────────────────────────

/// Nama aman untuk satu segmen path.
pub fn safe_segment(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_matches(|c| c == '.' || c == ' ').to_string();
    if s.is_empty() {
        "unnamed".to_string()
    } else {
        s
    }
}

/// Folder Harness History: di dalam folder query project bila ada.
pub fn harness_root(query_root: &Path, project_query_folder: Option<&str>) -> PathBuf {
    match project_query_folder
        .map(str::trim)
        .filter(|f| !f.is_empty())
    {
        Some(folder) => query_root.join(folder).join(FOLDER_NAME),
        None => query_root.join(FOLDER_NAME),
    }
}

/// Folder satu koneksi/database di bawah `root`.
pub fn connection_dir(root: &Path, connection_name: &str, database: Option<&str>) -> PathBuf {
    let dir = root.join(safe_segment(connection_name));
    match database.map(str::trim).filter(|d| !d.is_empty()) {
        Some(db) => dir.join(safe_segment(db)),
        None => dir,
    }
}

/// Semua file `.sql` di bawah `dir` (rekursif), terurut.
pub fn list_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sql")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Fingerprint semua case yang sudah ada di bawah `root`.
pub fn documented_fingerprints(root: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    for p in list_files(root) {
        if let Ok(text) = std::fs::read_to_string(&p) {
            out.extend(parse(&text).fingerprints());
        }
    }
    out
}

/// File tujuan untuk `incoming`: file di folder koneksi yang tabel utamanya
/// sama, lalu file yang header-nya memuat salah satu tabelnya; selain itu
/// file baru bernama tabel utama.
pub fn target_path(dir: &Path, incoming: &HarnessFile) -> PathBuf {
    let files: Vec<(PathBuf, HarnessFile)> = list_files(dir)
        .into_iter()
        .filter(|p| p.parent() == Some(dir))
        .filter_map(|p| std::fs::read_to_string(&p).ok().map(|t| (p, parse(&t))))
        .collect();
    let primary = table_key(incoming.primary_table());
    if let Some((p, _)) = files
        .iter()
        .find(|(_, f)| f.tables.first().is_some_and(|x| table_key(x) == primary))
    {
        return p.clone();
    }
    for t in &incoming.tables {
        let key = table_key(t);
        if let Some((p, _)) = files
            .iter()
            .find(|(_, f)| f.tables.iter().any(|x| table_key(x) == key))
        {
            return p.clone();
        }
    }
    dir.join(format!(
        "{}.sql",
        safe_segment(&display_table(incoming.primary_table()))
    ))
}

/// Hasil penyimpanan satu file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFile {
    pub path: PathBuf,
    pub created: bool,
    pub stats: MergeStats,
}

/// Simpan `incoming` ke folder koneksinya di bawah `root`, digabung dengan
/// file yang sudah ada. Ditulis lewat file sementara lalu rename supaya file
/// lama tidak rusak bila penulisan gagal di tengah.
pub fn save(root: &Path, incoming: &HarnessFile) -> Result<SavedFile, HistoryHarnessError> {
    let dir = connection_dir(
        root,
        &incoming.connection_name,
        incoming.database.as_deref(),
    );
    std::fs::create_dir_all(&dir)?;
    let path = target_path(&dir, incoming);
    let (merged, stats, created) = match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (m, s) = merge(&parse(&text), incoming);
            (m, s, false)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let (m, s) = merge(&HarnessFile::default(), incoming);
            (m, s, true)
        }
        Err(e) => return Err(e.into()),
    };
    let tmp = path.with_extension("sql.tmp");
    std::fs::write(&tmp, render(&merged))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(SavedFile {
        path,
        created,
        stats,
    })
}
