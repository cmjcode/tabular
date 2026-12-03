//! Harness History: mengubah query yang sering dijalankan user menjadi file
//! query terdokumentasi di folder Queries.
//!
//! Alurnya:
//! 1. [`load_raw_queries`] membaca `query_stats` (setiap run, 30 hari) dan
//!    `query_history` (teks unik, termasuk yang lebih lama) lalu menggabungkan
//!    per fingerprint SQL.
//! 2. [`analyze`] mengekstrak tabel tiap query (analyzer `query_diagram`),
//!    menyaring yang jarang dijalankan atau sudah terdokumentasi, lalu
//!    mengelompokkan query per kluster tabel: query JOIN menyatukan tabelnya
//!    ke satu kelompok sehingga satu file bisa memuat beberapa tabel.
//! 3. [`prompt`] menyusun permintaan ke AI aktif (label, tujuan, use case per
//!    query) dan rekomendasi query baru dari tabel, project, atau git.
//! 4. [`file`] menulis/membaca format file `.sql` dan menggabungkan hasil baru
//!    dengan file yang sudah ada tanpa menimpa case lama.
//!
//! Headless: tidak bergantung pada `window_egui`; dipakai UI dan MCP.
//! Bukan `agent::harness` (itu backend CLI agent untuk panel AI Assistant).

pub mod file;
pub mod prompt;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use sqlx::{Row, SqlitePool};

use crate::models::enums::DatabaseType;
use crate::query_stats::{self, RunKind};

/// Rentang hari bawaan yang dianalisis.
pub const DEFAULT_WINDOW_DAYS: i64 = 30;
/// Minimal run bawaan agar query dianggap "sering".
pub const DEFAULT_MIN_RUNS: usize = 2;
/// Batas tabel dalam satu kluster/file; JOIN yang melewati batas ini tidak
/// menggabungkan kluster.
pub const MAX_TABLES_PER_FILE: usize = 6;
/// Batas query per kelompok (yang paling sering dijalankan didahulukan).
pub const MAX_CASES_PER_GROUP: usize = 30;
/// Teks query yang lebih panjang dari ini dilewati (dump, migrasi besar).
const MAX_QUERY_CHARS: usize = 6_000;
/// Baris `query_history` maksimum yang dibaca.
const MAX_HISTORY_ROWS: i64 = 2_000;

#[derive(Debug, thiserror::Error)]
pub enum HistoryHarnessError {
    #[error("local database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the AI reply could not be read: {0}")]
    AiReply(String),
}

/// Data koneksi yang dibutuhkan analisis (tanpa rahasia).
#[derive(Debug, Clone, PartialEq)]
pub struct ConnInfo {
    pub name: String,
    pub db_type: DatabaseType,
}

/// Satu teks query unik per koneksi, sebelum ekstraksi tabel.
#[derive(Debug, Clone, PartialEq)]
pub struct RawQuery {
    pub connection_id: i64,
    pub database: Option<String>,
    pub fingerprint: String,
    /// Teks terbaru dari query ini.
    pub sql: String,
    /// Jumlah run dalam rentang (dari `query_stats`); minimal 1.
    pub runs: usize,
    pub failures: usize,
    pub avg_ms: Option<f64>,
    /// `YYYY-MM-DD HH:MM:SS` (UTC untuk `query_stats`, lokal untuk history).
    pub last_run: String,
}

/// Query yang lolos penyaringan, beserta tabel yang disentuhnya.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct QueryCandidate {
    pub fingerprint: String,
    /// SQL dengan kata sandi disamarkan.
    pub sql: String,
    pub runs: usize,
    pub failures: usize,
    pub avg_ms: Option<f64>,
    pub last_run: String,
    /// Tabel fisik; tabel utama (target tulis atau FROM pertama) di depan.
    pub tables: Vec<String>,
    /// `SELECT`, `INSERT`, `UPDATE`, `DELETE`.
    pub statement: String,
    /// Statement mengubah data.
    pub write: bool,
}

/// Kelompok query untuk satu file: satu kluster tabel di satu koneksi/database.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TableGroup {
    pub connection_id: i64,
    pub connection_name: String,
    pub database: Option<String>,
    /// Tabel paling dominan; menjadi nama file.
    pub primary_table: String,
    /// Semua tabel di kluster, tabel utama di depan.
    pub tables: Vec<String>,
    pub queries: Vec<QueryCandidate>,
    pub total_runs: usize,
}

impl TableGroup {
    /// Kunci stabil untuk UI (pilihan checkbox).
    pub fn key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.connection_id,
            self.database.as_deref().unwrap_or("").to_lowercase(),
            table_key(&self.primary_table)
        )
    }
}

/// Opsi analisis.
#[derive(Debug, Clone, PartialEq)]
pub struct AnalyzeOptions {
    pub min_runs: usize,
    pub max_tables_per_file: usize,
    pub max_cases_per_group: usize,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self {
            min_runs: DEFAULT_MIN_RUNS,
            max_tables_per_file: MAX_TABLES_PER_FILE,
            max_cases_per_group: MAX_CASES_PER_GROUP,
        }
    }
}

/// Hasil analisis beserta hitungan yang dilewati (untuk pesan di UI).
#[derive(Debug, Clone, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct AnalysisReport {
    pub groups: Vec<TableGroup>,
    /// Query unik yang dibaca.
    pub total_queries: usize,
    /// Dilewati karena run kurang dari `min_runs`.
    pub skipped_rare: usize,
    /// Dilewati karena sudah ada di file Harness History.
    pub skipped_documented: usize,
    /// Dilewati karena bukan SELECT/INSERT/UPDATE/DELETE atau tidak bisa diurai.
    pub skipped_unparsed: usize,
}

// ─── Pembacaan ───────────────────────────────────────────────────────────────

/// Gabungkan `query_stats` dan `query_history` menjadi satu baris per
/// (koneksi, fingerprint). Query yang dijalankan agent tidak ikut.
pub async fn load_raw_queries(
    pool: &SqlitePool,
    connection_id: Option<i64>,
    days: i64,
) -> Result<Vec<RawQuery>, HistoryHarnessError> {
    load_raw_queries_for_connections(pool, None, connection_id, days).await
}

/// Gabungkan `query_stats` dan `query_history` dengan batasan koneksi milik
/// project (`allowed_connection_ids`). Bila `allowed_connection_ids` adalah
/// `Some(set)`, hanya query dari koneksi di dalam `set` yang dibaca; set kosong
/// langsung mengembalikan hasil kosong agar query project lain tidak pernah bocor.
pub async fn load_raw_queries_for_connections(
    pool: &SqlitePool,
    allowed_connection_ids: Option<&HashSet<i64>>,
    connection_id: Option<i64>,
    days: i64,
) -> Result<Vec<RawQuery>, HistoryHarnessError> {
    if let Some(allowed) = allowed_connection_ids {
        if allowed.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(cid) = connection_id
            && !allowed.contains(&cid)
        {
            return Ok(Vec::new());
        }
    }

    let samples =
        query_stats::load_samples(pool, connection_id, Some(RunKind::Query), days).await?;
    let mut by_key: HashMap<(i64, String), RawQuery> = HashMap::new();
    let mut durations: HashMap<(i64, String), (f64, usize)> = HashMap::new();
    // Sampel terurut terbaru dulu: run pertama yang terlihat memberi teks terbaru.
    for s in samples {
        if let Some(allowed) = allowed_connection_ids
            && !allowed.contains(&s.connection_id)
        {
            continue;
        }
        let key = (s.connection_id, s.fingerprint.clone());
        let entry = by_key.entry(key.clone()).or_insert_with(|| RawQuery {
            connection_id: s.connection_id,
            database: s.database_name.clone().filter(|d| !d.trim().is_empty()),
            fingerprint: s.fingerprint.clone(),
            sql: s.query_text.clone(),
            runs: 0,
            failures: 0,
            avg_ms: None,
            last_run: s.executed_at.clone(),
        });
        entry.runs += 1;
        if !s.success {
            entry.failures += 1;
        }
        let d = durations.entry(key).or_insert((0.0, 0));
        d.0 += s.duration_ms;
        d.1 += 1;
    }
    for (key, (sum, n)) in durations {
        if let Some(e) = by_key.get_mut(&key)
            && n > 0
        {
            e.avg_ms = Some(sum / n as f64);
        }
    }

    let rows = if let Some(allowed) = allowed_connection_ids
        && connection_id.is_none()
    {
        let mut ids: Vec<i64> = allowed.iter().copied().collect();
        ids.sort_unstable();
        let mut qb: sqlx::QueryBuilder<sqlx::Sqlite> = sqlx::QueryBuilder::new(
            "SELECT query_text, connection_id, CAST(executed_at AS TEXT) AS executed_at \
             FROM query_history \
             WHERE connection_name NOT LIKE '% (agent)' AND connection_id IN (",
        );
        let mut sep = qb.separated(", ");
        for id in ids {
            sep.push_bind(id);
        }
        qb.push(") ORDER BY executed_at DESC LIMIT ");
        qb.push_bind(MAX_HISTORY_ROWS);
        qb.build().fetch_all(pool).await?
    } else {
        sqlx::query(
            "SELECT query_text, connection_id, CAST(executed_at AS TEXT) AS executed_at
             FROM query_history
             WHERE connection_name NOT LIKE '% (agent)'
               AND (? IS NULL OR connection_id = ?)
             ORDER BY executed_at DESC LIMIT ?",
        )
        .bind(connection_id)
        .bind(connection_id)
        .bind(MAX_HISTORY_ROWS)
        .fetch_all(pool)
        .await?
    };
    for row in rows {
        let text: String = row.try_get("query_text")?;
        let cid: i64 = row.try_get("connection_id")?;
        if let Some(allowed) = allowed_connection_ids
            && !allowed.contains(&cid)
        {
            continue;
        }
        let at: Option<String> = row.try_get("executed_at")?;
        let fp = query_stats::fingerprint(&text);
        by_key.entry((cid, fp.clone())).or_insert_with(|| RawQuery {
            connection_id: cid,
            database: None,
            fingerprint: fp,
            sql: text,
            runs: 1,
            failures: 0,
            avg_ms: None,
            last_run: at.unwrap_or_default(),
        });
    }

    let mut out: Vec<RawQuery> = by_key.into_values().collect();
    out.sort_by(|a, b| {
        b.runs
            .cmp(&a.runs)
            .then_with(|| b.last_run.cmp(&a.last_run))
    });
    Ok(out)
}

/// Nama dan jenis koneksi dari tabel `connections` (untuk pemakai headless).
pub async fn load_connection_infos(
    pool: &SqlitePool,
) -> Result<HashMap<i64, ConnInfo>, HistoryHarnessError> {
    let rows = sqlx::query("SELECT id, name, connection_type FROM connections")
        .fetch_all(pool)
        .await?;
    let mut out = HashMap::new();
    for row in rows {
        let id: i64 = row.try_get("id")?;
        let name: String = row.try_get("name")?;
        let kind: String = row.try_get("connection_type")?;
        if let Some(db_type) = DatabaseType::from_db_str(&kind) {
            out.insert(id, ConnInfo { name, db_type });
        }
    }
    Ok(out)
}

// ─── Ekstraksi tabel ─────────────────────────────────────────────────────────

fn strip_ident(name: &str) -> &str {
    let last = name.rsplit('.').next().unwrap_or(name).trim();
    last.trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']')
}

/// Kunci pembanding tabel: segmen terakhir, tanpa pembungkus, huruf kecil.
pub fn table_key(name: &str) -> String {
    strip_ident(name).to_lowercase()
}

/// Nama tampilan tabel: segmen terakhir tanpa pembungkus, case asli.
pub fn display_table(name: &str) -> String {
    strip_ident(name).to_string()
}

/// Statement yang dikenali analyzer: jenis, tulis/baca, dan tabel fisik
/// (tabel utama di depan). `None` untuk DDL, perintah sesi, atau SQL yang
/// tidak bisa diurai.
pub fn statement_tables(sql: &str, db_type: &DatabaseType) -> Option<(String, bool, Vec<String>)> {
    match crate::query_diagram::analyze_statement(sql, db_type) {
        Ok(model) => {
            let mut tables: Vec<String> = Vec::new();
            if let Some(t) = &model.target
                && t.kind == crate::query_diagram::SourceKind::Table
            {
                tables.push(display_table(&t.table));
            }
            for t in model.physical_tables() {
                let d = display_table(&t);
                if !tables.iter().any(|x| x.eq_ignore_ascii_case(&d)) {
                    tables.push(d);
                }
            }
            if tables.is_empty() {
                return None;
            }
            let write =
                model.kind != crate::query_diagram::StatementKind::Select || model.verb.is_some();
            Some((model.kind.label().to_string(), write, tables))
        }
        Err(_) => query_stats::single_table_of_select(sql)
            .map(|t| ("SELECT".to_string(), false, vec![display_table(&t)])),
    }
}

// ─── Analisis & pengelompokan ────────────────────────────────────────────────

/// Saring dan kelompokkan query. `documented` berisi fingerprint yang sudah
/// ada di file Harness History.
pub fn analyze(
    raw: &[RawQuery],
    conns: &HashMap<i64, ConnInfo>,
    documented: &HashSet<String>,
    opts: &AnalyzeOptions,
) -> AnalysisReport {
    let mut report = AnalysisReport {
        total_queries: raw.len(),
        ..Default::default()
    };
    // (koneksi, database lowercase) -> (database asli, kandidat)
    type Bucket = Vec<(Option<String>, QueryCandidate)>;
    let mut buckets: BTreeMap<(i64, String), Bucket> = BTreeMap::new();
    for q in raw {
        let Some(conn) = conns.get(&q.connection_id) else {
            report.skipped_unparsed += 1;
            continue;
        };
        if q.runs < opts.min_runs.max(1) {
            report.skipped_rare += 1;
            continue;
        }
        if documented.contains(&q.fingerprint) {
            report.skipped_documented += 1;
            continue;
        }
        let sql = q.sql.trim();
        if sql.is_empty() || sql.chars().count() > MAX_QUERY_CHARS {
            report.skipped_unparsed += 1;
            continue;
        }
        let Some((statement, write, tables)) = statement_tables(sql, &conn.db_type) else {
            report.skipped_unparsed += 1;
            continue;
        };
        let cand = QueryCandidate {
            fingerprint: q.fingerprint.clone(),
            sql: crate::agent::knowledge::redact_sql_secrets(sql),
            runs: q.runs,
            failures: q.failures,
            avg_ms: q.avg_ms,
            last_run: q.last_run.clone(),
            tables,
            statement,
            write,
        };
        let db_key = q.database.clone().unwrap_or_default().to_lowercase();
        buckets
            .entry((q.connection_id, db_key))
            .or_default()
            .push((q.database.clone(), cand));
    }

    for ((connection_id, _), items) in buckets {
        let conn_name = conns
            .get(&connection_id)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let database = items.iter().find_map(|(d, _)| d.clone());
        let cands: Vec<QueryCandidate> = items.into_iter().map(|(_, c)| c).collect();
        for (primary, tables, mut queries) in cluster(cands, opts.max_tables_per_file) {
            queries.sort_by(|a, b| b.runs.cmp(&a.runs).then(b.last_run.cmp(&a.last_run)));
            queries.truncate(opts.max_cases_per_group.max(1));
            let total_runs = queries.iter().map(|q| q.runs).sum();
            report.groups.push(TableGroup {
                connection_id,
                connection_name: conn_name.clone(),
                database: database.clone(),
                primary_table: primary,
                tables,
                queries,
                total_runs,
            });
        }
    }
    report
        .groups
        .sort_by_key(|g| std::cmp::Reverse(g.total_runs));
    report
}

/// Kluster tabel: tabel yang di-JOIN dalam satu query disatukan selama ukuran
/// kluster tidak melewati `max_tables`. Query masuk ke kluster tabel utamanya.
/// Mengembalikan `(tabel utama, tabel kluster, query)` per kluster.
fn cluster(
    mut cands: Vec<QueryCandidate>,
    max_tables: usize,
) -> Vec<(String, Vec<String>, Vec<QueryCandidate>)> {
    cands.sort_by_key(|c| std::cmp::Reverse(c.runs));
    let max_tables = max_tables.max(1);
    let mut display: HashMap<String, String> = HashMap::new();
    let mut members: Vec<Vec<String>> = Vec::new();
    let mut owner: HashMap<String, usize> = HashMap::new();
    for q in &cands {
        let keys: Vec<String> = q.tables.iter().map(|t| table_key(t)).collect();
        for (k, t) in keys.iter().zip(&q.tables) {
            display.entry(k.clone()).or_insert_with(|| t.clone());
            if !owner.contains_key(k) {
                owner.insert(k.clone(), members.len());
                members.push(vec![k.clone()]);
            }
        }
        let mut ids: Vec<usize> = keys.iter().map(|k| owner[k]).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() < 2 {
            continue;
        }
        let size: usize = ids.iter().map(|i| members[*i].len()).sum();
        if size > max_tables {
            continue;
        }
        let target = ids[0];
        for &i in &ids[1..] {
            let moved = std::mem::take(&mut members[i]);
            for k in &moved {
                owner.insert(k.clone(), target);
            }
            members[target].extend(moved);
        }
    }

    // Bobot tabel: jumlah run query yang menyentuhnya; bobot sebagai tabel
    // utama menentukan nama file.
    let mut weight: HashMap<String, usize> = HashMap::new();
    let mut primary_weight: HashMap<String, usize> = HashMap::new();
    let mut per_cluster: BTreeMap<usize, Vec<QueryCandidate>> = BTreeMap::new();
    for q in cands {
        let Some(first) = q.tables.first().map(|t| table_key(t)) else {
            continue;
        };
        for t in &q.tables {
            *weight.entry(table_key(t)).or_default() += q.runs;
        }
        *primary_weight.entry(first.clone()).or_default() += q.runs;
        per_cluster.entry(owner[&first]).or_default().push(q);
    }

    let mut out = Vec::new();
    for (idx, queries) in per_cluster {
        let mut tables = members[idx].clone();
        tables.sort_by(|a, b| weight.get(b).cmp(&weight.get(a)).then_with(|| a.cmp(b)));
        let primary = tables
            .iter()
            .max_by(|a, b| {
                primary_weight
                    .get(*a)
                    .cmp(&primary_weight.get(*b))
                    .then_with(|| weight.get(*a).cmp(&weight.get(*b)))
                    .then_with(|| b.cmp(a))
            })
            .cloned()
            .unwrap_or_default();
        let name = |k: &String| display.get(k).cloned().unwrap_or_else(|| k.clone());
        let mut ordered = vec![name(&primary)];
        ordered.extend(tables.iter().filter(|t| **t != primary).map(name));
        out.push((name(&primary), ordered, queries));
    }
    out
}

#[cfg(test)]
mod tests;
