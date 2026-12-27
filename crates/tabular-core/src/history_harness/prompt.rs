//! Prompt untuk AI aktif: mendokumentasikan query dari history (label,
//! tujuan, use case) dan merekomendasikan query baru dari tabel, project,
//! atau git. Juga pengurai balasan JSON dan validasinya.
//!
//! Untuk kurasi, AI tidak pernah mengirim balik SQL: ia hanya merujuk id
//! query (`q1`, `q2`, ...) sehingga teks SQL di file selalu SQL asli user.
//! Literal string disamarkan (`'?'`) sebelum dikirim. Untuk rekomendasi, SQL
//! dari AI diurai dan tabelnya dicocokkan dengan skema yang diketahui.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Deserialize;
use sqlx::SqlitePool;

use super::file::{CaseSource, HarnessCase, HarnessFile, auto_label, file_from_group};
use super::{HistoryHarnessError, TableGroup, statement_tables, table_key};
use crate::models::enums::DatabaseType;

/// Batas konteks skema per prompt.
const MAX_SCHEMA_BYTES: usize = 6_000;
/// Batas konteks tambahan (git/project/tabel) per prompt rekomendasi.
const MAX_CONTEXT_BYTES: usize = 14_000;
/// Batas teks satu query di prompt.
const MAX_SQL_CHARS: usize = 2_000;
/// Jumlah rekomendasi bawaan per permintaan.
pub const DEFAULT_RECOMMENDATIONS: usize = 6;

/// Label engine untuk prompt.
pub fn engine_label(db: &DatabaseType) -> &'static str {
    match db {
        DatabaseType::MySQL => "MySQL",
        DatabaseType::PostgreSQL => "PostgreSQL",
        DatabaseType::SQLite => "SQLite",
        DatabaseType::MsSQL => "SQL Server",
        DatabaseType::MongoDB => "MongoDB",
        DatabaseType::Redis => "Redis",
        _ => "SQL",
    }
}

/// Samarkan isi literal string (`'abc'` jadi `'?'`) supaya nilai data user
/// tidak ikut terkirim. Angka dibiarkan; struktur query tetap terbaca.
pub fn mask_literals(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    while let Some(c) = chars.next() {
        if in_line_comment {
            out.push(c);
            if c == '\n' {
                in_line_comment = false;
            }
            continue;
        }
        if in_block_comment {
            out.push(c);
            if c == '*' && chars.peek() == Some(&'/') {
                out.push(chars.next().unwrap_or('/'));
                in_block_comment = false;
            }
            continue;
        }
        match c {
            '-' if chars.peek() == Some(&'-') => {
                in_line_comment = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'*') => {
                in_block_comment = true;
                out.push(c);
            }
            '\'' => {
                // Lewati sampai kutip penutup; `''` di dalam string adalah escape.
                loop {
                    match chars.next() {
                        Some('\'') if chars.peek() == Some(&'\'') => {
                            chars.next();
                        }
                        Some('\'') | None => break,
                        Some(_) => {}
                    }
                }
                out.push_str("'?'");
            }
            _ => out.push(c),
        }
    }
    out
}

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}\n-- …", &text[..cut]),
        None => text.to_string(),
    }
}

fn push_within(out: &mut String, item: &str, max: usize) -> bool {
    if out.len() + item.len() > max {
        return false;
    }
    out.push_str(item);
    true
}

/// Ambil potongan JSON objek dari teks bebas (balasan bisa dibungkus prosa
/// atau blok ```json).
fn json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| &text[start..=end])
}

// ─── Konteks skema ───────────────────────────────────────────────────────────

/// Kolom (dengan tipe, PK) dan foreign key tabel-tabel dari cache lokal.
/// Tabel yang belum ada di cache dilewati.
pub async fn schema_markdown(
    pool: &SqlitePool,
    connection_id: i64,
    database: &str,
    tables: &[String],
) -> String {
    let mut out = String::new();
    for table in tables {
        let cols: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT column_name, data_type, is_primary_key FROM column_cache \
             WHERE connection_id = ? AND database_name = ? COLLATE NOCASE \
             AND (table_name = ? COLLATE NOCASE OR table_name LIKE ?) \
             ORDER BY ordinal_position",
        )
        .bind(connection_id)
        .bind(database)
        .bind(table)
        .bind(format!("%.{table}"))
        .fetch_all(pool)
        .await
        .unwrap_or_default();
        if cols.is_empty() {
            continue;
        }
        let cols: Vec<String> = cols
            .iter()
            .map(|(n, t, pk)| {
                if *pk != 0 {
                    format!("{n} {t} PK")
                } else {
                    format!("{n} {t}")
                }
            })
            .collect();
        let fks: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT column_name, referenced_table_name, referenced_column_name \
             FROM foreign_key_cache WHERE connection_id = ? AND database_name = ? COLLATE NOCASE \
             AND table_name = ? COLLATE NOCASE",
        )
        .bind(connection_id)
        .bind(database)
        .bind(table)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
        let mut block = format!("- {table}({})\n", cols.join(", "));
        for (c, rt, rc) in fks {
            block.push_str(&format!("  - FK {c} -> {rt}.{rc}\n"));
        }
        if !push_within(&mut out, &block, MAX_SCHEMA_BYTES) {
            break;
        }
    }
    out
}

/// Nama tabel yang diketahui di cache (kunci [`table_key`]) untuk validasi
/// rekomendasi. Kosong bila cache belum terisi.
pub async fn known_tables(
    pool: &SqlitePool,
    connection_id: i64,
    database: &str,
) -> HashSet<String> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT table_name FROM table_cache \
         WHERE connection_id = ? AND database_name = ? COLLATE NOCASE",
    )
    .bind(connection_id)
    .bind(database)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    rows.into_iter().map(|(t,)| table_key(&t)).collect()
}

/// Ringkasan project untuk prompt rekomendasi: deskripsi, memory tim, dan
/// file query yang sudah ada (agar AI tidak mengusulkan yang sama).
pub fn project_markdown(
    project: &crate::project::Project,
    app_dir: &Path,
    query_root: &Path,
) -> String {
    let mut out = format!("## Project: {}\n", project.name);
    if !project.description.trim().is_empty() {
        out.push_str(&format!("{}\n", project.description.trim()));
    }
    let memory = crate::project_memory::list(app_dir, &project.id);
    if !memory.is_empty() {
        out.push_str("\n### Team memory (durable facts)\n");
        for m in memory.iter().take(20) {
            let body: String = m.body.chars().take(400).collect();
            let item = format!("- {}: {}\n", m.description.trim(), body.trim());
            if !push_within(&mut out, &item, MAX_CONTEXT_BYTES / 2) {
                break;
            }
        }
    }
    let root = query_root.join(&project.query_folder);
    let files = super::file::list_files(&root);
    if !files.is_empty() {
        out.push_str("\n### Saved query files\n");
        for p in files.iter().take(60) {
            if let Ok(rel) = p.strip_prefix(&root) {
                out.push_str(&format!("- {}\n", rel.to_string_lossy().replace('\\', "/")));
            }
        }
    }
    out
}

// ─── Kurasi query history ────────────────────────────────────────────────────

/// System prompt untuk mendokumentasikan satu kelompok query.
pub fn curation_system_prompt() -> String {
    "You document SQL queries that a developer runs often, so that teammates can find and reuse \
     them. You receive the queries of one group of related tables (queries may join several of \
     them). For every query id give:\n\
     - label: its function in 3 to 8 words, Title Case, e.g. \"Unpaid Orders of a Customer\". \
       Name the business purpose, not the SQL syntax.\n\
     - purpose: what it returns or changes, in 1 or 2 sentences.\n\
     - use_case: a concrete situation in which someone runs it, in 1 or 2 sentences.\n\
     - notes: optional; values to change before running, performance caveats, or the risk of a \
       statement that changes data. Empty string when there is nothing useful.\n\
     Also write `summary`: 1 to 3 sentences on what these tables hold and how they relate.\n\
     String literals are masked as '?'. Do not invent columns or tables. Write in English.\n\
     Reply with JSON only, no prose: \
     {\"summary\": \"...\", \"cases\": [{\"id\": \"q1\", \"label\": \"...\", \"purpose\": \"...\", \
     \"use_case\": \"...\", \"notes\": \"...\"}]}"
        .to_string()
}

/// User prompt: tabel, skema, konteks tambahan, lalu query bernomor.
pub fn curation_user_prompt(
    group: &TableGroup,
    engine: &str,
    schema: &str,
    extra_context: &str,
) -> String {
    let mut out = format!("Engine: {engine}\nConnection: {}\n", group.connection_name);
    if let Some(db) = &group.database {
        out.push_str(&format!("Database: {db}\n"));
    }
    out.push_str(&format!(
        "Tables in this group: {}\n\n",
        group.tables.join(", ")
    ));
    if !schema.trim().is_empty() {
        out.push_str("## Schema\n");
        out.push_str(schema);
        out.push('\n');
    }
    if !extra_context.trim().is_empty() {
        out.push_str(extra_context.trim());
        out.push_str("\n\n");
    }
    out.push_str("## Queries\n");
    for (i, q) in group.queries.iter().enumerate() {
        let mut meta = format!("run {} times", q.runs);
        if !q.last_run.is_empty() {
            let day: String = q.last_run.chars().take(10).collect();
            meta.push_str(&format!(", last {day}"));
        }
        if let Some(ms) = q.avg_ms {
            meta.push_str(&format!(", avg {ms:.0} ms"));
        }
        if q.write {
            meta.push_str(", changes data");
        }
        out.push_str(&format!(
            "### q{} ({meta})\n```sql\n{}\n```\n",
            i + 1,
            clip(&mask_literals(q.sql.trim()), MAX_SQL_CHARS)
        ));
    }
    out
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct CuratedCase {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default, alias = "useCase")]
    pub use_case: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct CurationReply {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub cases: Vec<CuratedCase>,
}

pub fn parse_curation_reply(text: &str) -> Result<CurationReply, HistoryHarnessError> {
    let json = json_object(text)
        .ok_or_else(|| HistoryHarnessError::AiReply("no JSON object in the reply".to_string()))?;
    let reply: CurationReply =
        serde_json::from_str(json).map_err(|e| HistoryHarnessError::AiReply(e.to_string()))?;
    if reply.cases.is_empty() {
        return Err(HistoryHarnessError::AiReply(
            "the reply documents no query".to_string(),
        ));
    }
    Ok(reply)
}

fn id_index(id: &str) -> Option<usize> {
    let digits: String = id.chars().filter(|c| c.is_ascii_digit()).collect();
    digits
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .map(|n| n - 1)
}

/// Terapkan dokumentasi AI ke file dari kelompok. Id yang tidak dikenal
/// diabaikan; query tanpa dokumentasi tetap masuk dengan label otomatis.
/// Mengembalikan file dan jumlah query yang terdokumentasi.
pub fn apply_curation(
    group: &TableGroup,
    reply: &CurationReply,
    updated: &str,
) -> (HarnessFile, usize) {
    let mut file = file_from_group(group, updated);
    file.summary = reply.summary.trim().to_string();
    for c in &reply.cases {
        let Some(case) = id_index(&c.id).and_then(|i| file.cases.get_mut(i)) else {
            continue;
        };
        if !c.label.trim().is_empty() {
            case.label = c.label.trim().to_string();
        }
        case.purpose = c.purpose.trim().to_string();
        case.use_case = c.use_case.trim().to_string();
        case.notes = c.notes.trim().to_string();
    }
    let documented = file.cases.iter().filter(|c| c.is_documented()).count();
    (file, documented)
}

// ─── Rekomendasi ─────────────────────────────────────────────────────────────

/// Sumber rekomendasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecommendSource {
    /// Struktur tabel: kolom, FK, index, query serupa.
    Table,
    /// Project aktif: memory tim, file query, koneksi.
    Project,
    /// Kode di repository yang di-link dan commit terbaru.
    Git,
}

impl RecommendSource {
    pub const ALL: [RecommendSource; 3] = [
        RecommendSource::Table,
        RecommendSource::Project,
        RecommendSource::Git,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RecommendSource::Table => "Table",
            RecommendSource::Project => "Project",
            RecommendSource::Git => "Git",
        }
    }

    fn instruction(self) -> &'static str {
        match self {
            RecommendSource::Table => {
                "Base the queries on the table structure: lookups by primary and foreign keys, \
                 joins along the foreign keys, aggregates on numeric and date columns, data \
                 quality checks (orphans, duplicates, NULLs in required columns)."
            }
            RecommendSource::Project => {
                "Base the queries on the project: the team memory describes business rules, the \
                 saved files show what the team already queries. Propose what is missing for \
                 daily work, reports and support."
            }
            RecommendSource::Git => {
                "Base the queries on the application code: reproduce what the code reads and \
                 writes (repositories, ORM models, endpoints) so a developer can inspect the \
                 same data by hand, and cover recently changed code first. Put the file and \
                 line in `origin`."
            }
        }
    }
}

pub fn recommend_system_prompt(source: RecommendSource, engine: &str, max: usize) -> String {
    format!(
        "You propose useful {engine} queries that a developer will save and reuse. {}\n\
         Rules: use only tables and columns that appear in the context; prefer read-only SELECT \
         statements with a row limit where the engine supports it; queries may join several \
         tables; when a query must change data, say so in notes. Use placeholders such as \
         :customer_id for values the user must fill in. Do not repeat the existing queries \
         listed in the context. Propose at most {max} queries. Write in English.\n\
         Reply with JSON only, no prose: {{\"cases\": [{{\"label\": \"Function in 3-8 words\", \
         \"purpose\": \"...\", \"use_case\": \"...\", \"notes\": \"...\", \"origin\": \"where the \
         idea comes from, e.g. fk orders.customer_id or src/orders/repo.rs:42\", \"sql\": \
         \"...\"}}]}}",
        source.instruction()
    )
}

pub fn recommend_user_prompt(
    connection_name: &str,
    database: Option<&str>,
    focus_tables: &[String],
    schema: &str,
    context: &str,
    existing: &[String],
) -> String {
    let mut out = format!("Connection: {connection_name}\n");
    if let Some(db) = database {
        out.push_str(&format!("Database: {db}\n"));
    }
    if !focus_tables.is_empty() {
        out.push_str(&format!("Focus tables: {}\n", focus_tables.join(", ")));
    }
    out.push('\n');
    if !schema.trim().is_empty() {
        out.push_str("## Schema\n");
        out.push_str(schema);
        out.push('\n');
    }
    if !context.trim().is_empty() {
        let mut ctx = String::new();
        for line in context.lines() {
            if !push_within(&mut ctx, &format!("{line}\n"), MAX_CONTEXT_BYTES) {
                ctx.push_str("…\n");
                break;
            }
        }
        out.push_str(&ctx);
        out.push('\n');
    }
    if !existing.is_empty() {
        out.push_str("## Existing queries (do not repeat)\n");
        for e in existing.iter().take(60) {
            out.push_str(&format!("- {e}\n"));
        }
    }
    out
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct RecommendedCase {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default, alias = "useCase")]
    pub use_case: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub sql: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RecommendReply {
    #[serde(default)]
    cases: Vec<RecommendedCase>,
}

pub fn parse_recommend_reply(text: &str) -> Result<Vec<RecommendedCase>, HistoryHarnessError> {
    let json = json_object(text)
        .ok_or_else(|| HistoryHarnessError::AiReply("no JSON object in the reply".to_string()))?;
    let reply: RecommendReply =
        serde_json::from_str(json).map_err(|e| HistoryHarnessError::AiReply(e.to_string()))?;
    Ok(reply.cases)
}

/// Rekomendasi yang lolos validasi, dikelompokkan per file (tabel utama).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ValidatedRecommendations {
    pub files: Vec<HarnessFile>,
    /// Alasan rekomendasi yang dibuang (English, tampil di UI).
    pub rejected: Vec<String>,
}

/// Tujuan rekomendasi: koneksi dan database file hasil.
#[derive(Debug, Clone, PartialEq)]
pub struct RecommendTarget {
    pub connection_id: i64,
    pub connection_name: String,
    pub database: Option<String>,
    pub db_type: DatabaseType,
}

/// Urai SQL rekomendasi, buang yang kosong, tidak bisa diurai, sudah ada,
/// atau menyebut tabel yang tidak dikenal (bila `known` terisi). Hasil
/// dikelompokkan per tabel utama.
pub fn validate_recommendations(
    cases: &[RecommendedCase],
    target: &RecommendTarget,
    known: &HashSet<String>,
    existing_fingerprints: &HashSet<String>,
    source: RecommendSource,
    updated: &str,
) -> ValidatedRecommendations {
    let mut out = ValidatedRecommendations::default();
    let mut by_primary: HashMap<String, usize> = HashMap::new();
    let mut seen: HashSet<String> = existing_fingerprints.clone();
    for c in cases {
        let sql = c.sql.trim().trim_end_matches(';').trim();
        let label = c.label.trim().to_string();
        let shown = if label.is_empty() {
            "Untitled query".to_string()
        } else {
            label.clone()
        };
        if sql.is_empty() {
            out.rejected.push(format!("{shown}: no SQL"));
            continue;
        }
        let Some((statement, write, tables)) = statement_tables(sql, &target.db_type) else {
            out.rejected
                .push(format!("{shown}: the SQL could not be parsed"));
            continue;
        };
        if !known.is_empty()
            && let Some(unknown) = tables.iter().find(|t| !known.contains(&table_key(t)))
        {
            out.rejected
                .push(format!("{shown}: table {unknown} is not in the schema"));
            continue;
        }
        let fp = crate::query_stats::fingerprint(sql);
        if !seen.insert(fp.clone()) {
            out.rejected
                .push(format!("{shown}: the same query already exists"));
            continue;
        }
        let kind = source.label().to_lowercase();
        let origin = if c.origin.trim().is_empty() {
            kind
        } else {
            format!("{kind}: {}", c.origin.trim())
        };
        let case = HarnessCase {
            label: if label.is_empty() {
                auto_label(&statement, &tables)
            } else {
                label
            },
            purpose: c.purpose.trim().to_string(),
            use_case: c.use_case.trim().to_string(),
            notes: c.notes.trim().to_string(),
            sql: sql.to_string(),
            fingerprint: fp,
            source: CaseSource::Recommended { origin },
            write,
        };
        let idx = *by_primary.entry(table_key(&tables[0])).or_insert_with(|| {
            out.files.push(HarnessFile {
                connection_id: Some(target.connection_id),
                connection_name: target.connection_name.clone(),
                database: target.database.clone(),
                updated: updated.to_string(),
                ..Default::default()
            });
            out.files.len() - 1
        });
        let file = &mut out.files[idx];
        for t in &tables {
            if !file.tables.iter().any(|x| table_key(x) == table_key(t)) {
                file.tables.push(t.clone());
            }
        }
        file.cases.push(case);
    }
    out
}
