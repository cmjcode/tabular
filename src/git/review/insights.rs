//! Insights Merge Review: hasil pemeriksaan Tabular sendiri sebelum AI
//! menjawab. Menggabungkan fakta merge lokal (`local`), SQL/DDL di diff
//! (`sql_in_diff`), skema dari cache koneksi project (`agent::schema_snapshot`,
//! `agent::context`), dan dampak API (`api_impact`) menjadi peringatan dan
//! Markdown untuk kartu UI serta prompt review.
//!
//! Headless: dipanggil dari thread latar; tidak pernah panic, setiap sumber
//! yang gagal menjadi catatan, bukan error.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use sqlx::SqlitePool;

use super::api_impact::{
    CoverageKind, CoverageRef, EndpointRef, RouteDelta, affected_requests, covering_flows,
    covering_suites, removed_routes_in_use, route_delta, route_users,
};
use super::local::{self, MergeFacts};
use super::sql_in_diff::{
    DdlChange, DdlKind, SqlSnippet, ddl_changes, extract_sql, orm_ddl_changes,
};
use super::types::{ChangedFile, FileStatus, MergeRequest};
use crate::agent::schema_snapshot::{
    SqlFinding, cached_database, cached_snapshot, cached_table_names, lint_snippets,
};
use crate::http_collection::HttpWorkspace;
use crate::models::enums::DatabaseType;
use crate::query_diagnostics::{SchemaSnapshot, dialect_for_type};
use crate::query_tools::LintSeverity;

pub const MAX_INSIGHTS_CHARS: usize = 20_000;
pub const MAX_LINT_FINDINGS: usize = 40;
/// Penanda akhir Markdown yang dipotong.
pub const TRUNCATED: &str = "… (insights truncated)";
/// Catatan bila repository tidak punya folder lokal.
pub const NO_LOCAL_CLONE: &str = "No local clone of this repository on this computer";
/// Batas file kode yang dibaca dari git untuk perbandingan route.
const MAX_ROUTE_FILES: usize = 200;
/// Commit behind di atas ini menjadi peringatan.
const BEHIND_WARNING: u64 = 50;

/// Koneksi project yang dipakai untuk korelasi database.
#[derive(Debug, Clone)]
pub struct ReviewConnection {
    pub id: i64,
    pub name: String,
    pub db_type: DatabaseType,
    pub database: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableTouch {
    pub table: String,
    pub connection_id: i64,
    pub connection_name: String,
    /// "ddl", "sql", "code", "api"
    pub via: Vec<&'static str>,
}

#[derive(Debug, Clone, Default)]
pub struct ReviewInsights {
    pub local: Option<MergeFacts>,
    /// Alasan bila `local` kosong ("No local clone…", error fetch).
    pub local_note: Option<String>,
    pub sql: Vec<SqlSnippet>,
    pub ddl: Vec<DdlChange>,
    pub lint: Vec<SqlFinding>,
    pub tables: Vec<TableTouch>,
    /// Markdown dari `table_context` (relasi, index, endpoint, proses,
    /// history) untuk tabel tersentuh; sudah disamarkan.
    pub schema_context: String,
    pub routes: RouteDelta,
    pub endpoints: Vec<EndpointRef>,
    pub coverage: Vec<CoverageRef>,
    /// Route dihapus yang masih dipanggil suite/flow.
    pub route_warnings: Vec<String>,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
}

pub struct InsightsInput {
    pub mr: MergeRequest,
    pub files: Vec<ChangedFile>,
    /// `host/owner/name` (lowercase) repository MR.
    pub repo_key: String,
    pub repo_path: Option<PathBuf>,
    pub gitlab_host: String,
    pub data_dir: PathBuf,
    pub cache_pool: Option<SqlitePool>,
    pub connections: Vec<ReviewConnection>,
    pub project_id: Option<String>,
    pub local_checks: bool,
    /// Workspace HTTP; `None` = muat dari disk di thread ini.
    pub workspaces: Option<Vec<HttpWorkspace>>,
}

fn short_lower(name: &str) -> String {
    name.rsplit('.').next().unwrap_or(name).to_ascii_lowercase()
}

/// Token identifier (lowercase) di baris tambah/hapus diff: token utuh
/// `a.b` dan tiap bagiannya.
fn changed_tokens(files: &[ChangedFile]) -> HashSet<String> {
    let mut out = HashSet::new();
    for f in files {
        let Some(patch) = &f.patch else {
            continue;
        };
        for line in patch.lines() {
            let body = match line.as_bytes().first() {
                Some(b'+') if !line.starts_with("+++") => &line[1..],
                Some(b'-') if !line.starts_with("---") => &line[1..],
                _ => continue,
            };
            for tok in body.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')) {
                let tok = tok.trim_matches('.').to_ascii_lowercase();
                if tok.is_empty() {
                    continue;
                }
                for part in tok.split('.') {
                    out.insert(part.to_string());
                }
                out.insert(tok);
            }
        }
    }
    out
}

/// Nama tabel cache yang disebut di baris +/- diff (token identifier ≥ 3
/// huruf, tanpa peka huruf, nama pendek juga cocok). Terurut.
pub fn tables_in_diff(files: &[ChangedFile], cached: &[String]) -> Vec<String> {
    let tokens = changed_tokens(files);
    let mut out: Vec<String> = cached
        .iter()
        .filter(|t| {
            let short = short_lower(t);
            short.len() >= 3
                && (tokens.contains(&short) || tokens.contains(&t.to_ascii_lowercase()))
        })
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Cocokkan nama tabel (boleh ber-schema) ke nama di cache.
fn resolve_table<'a>(name: &str, cached: &'a [String]) -> Option<&'a String> {
    let lower = name.to_ascii_lowercase();
    cached
        .iter()
        .find(|c| c.to_ascii_lowercase() == lower)
        .or_else(|| cached.iter().find(|c| short_lower(c) == short_lower(name)))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn ddl_target(d: &DdlChange) -> String {
    match &d.column {
        Some(c) => format!("{}.{c}", d.table),
        None => d.table.clone(),
    }
}

/// Aturan peringatan (urutan tetap): konflik; behind > 50; DDL breaking (+
/// endpoint yang membaca tabel itu); route dihapus yang masih dipakai; lint
/// Error.
pub fn warnings(i: &ReviewInsights) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(local) = &i.local {
        if let Some(files) = local.conflicts.as_ref().filter(|f| !f.is_empty()) {
            out.push(format!(
                "{} if merged now: {}",
                plural(files.len(), "conflicting file", "conflicting files"),
                files.join(", ")
            ));
        }
        if local.behind > BEHIND_WARNING {
            out.push(format!(
                "The branch is {} commits behind the target branch; rebase or merge it first",
                local.behind
            ));
        }
    }
    for d in i.ddl.iter().filter(|d| d.kind.is_breaking()) {
        let table = short_lower(&d.table);
        let users: Vec<String> = i
            .endpoints
            .iter()
            .filter(|e| e.tables.iter().any(|t| short_lower(t) == table))
            .map(|e| format!("{} {}", e.method, e.path))
            .collect();
        let mut w = format!(
            "Breaking schema change: {} {} ({}:{})",
            d.kind.label(),
            ddl_target(d),
            d.file,
            d.line
        );
        if !users.is_empty() {
            let _ = write!(w, "; endpoints that use this table: {}", users.join(", "));
        }
        out.push(w);
    }
    out.extend(i.route_warnings.iter().cloned());
    for f in i.lint.iter().filter(|f| f.severity == LintSeverity::Error) {
        out.push(format!("SQL error at {}:{}: {}", f.file, f.line, f.message));
    }
    out
}

fn truncate_md(mut s: String, max_chars: usize) -> String {
    if s.len() <= max_chars {
        return s;
    }
    let mut end = max_chars;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    // potong di akhir baris terakhir yang utuh bila ada
    if let Some(nl) = s[..end].rfind('\n') {
        end = nl + 1;
    }
    s.truncate(end);
    s.push_str(TRUNCATED);
    s
}

fn bullet_list(out: &mut String, items: impl IntoIterator<Item = String>) {
    let mut any = false;
    for it in items {
        any = true;
        let _ = writeln!(out, "- {it}");
    }
    if !any {
        out.push_str("None\n");
    }
}

/// Markdown untuk prompt dan kartu: bagian "Merge status", "Schema changes",
/// "SQL findings", "Tables touched", "API changes", "Tests covering this
/// change", "Warnings" (dan "Database context" bila ada); disamarkan lalu
/// dipotong di `max_chars` dengan [`TRUNCATED`].
pub fn to_markdown(i: &ReviewInsights, max_chars: usize) -> String {
    let mut s = String::new();
    s.push_str("## Merge status\n");
    match (&i.local, &i.local_note) {
        (Some(l), _) => {
            let conflicts = match &l.conflicts {
                None => "conflicts unknown (git is too old for merge-tree)".to_string(),
                Some(f) if f.is_empty() => "merges cleanly".to_string(),
                Some(f) => format!(
                    "{}: {}",
                    plural(f.len(), "conflicting file", "conflicting files"),
                    f.join(", ")
                ),
            };
            let _ = writeln!(
                s,
                "- {conflicts}; {} ahead, {} behind the target branch",
                l.ahead, l.behind
            );
        }
        (None, Some(note)) => {
            let _ = writeln!(s, "- {note}");
        }
        (None, None) => s.push_str("- Not checked\n"),
    }

    s.push_str("\n## Schema changes\n");
    bullet_list(
        &mut s,
        i.ddl.iter().map(|d| {
            format!(
                "{} `{}` ({}:{}){}",
                d.kind.label(),
                ddl_target(d),
                d.file,
                d.line,
                if d.kind.is_breaking() {
                    " **breaking**"
                } else {
                    ""
                }
            )
        }),
    );

    s.push_str("\n## SQL findings\n");
    let _ = writeln!(
        s,
        "{} in the added lines.",
        plural(i.sql.len(), "SQL statement", "SQL statements")
    );
    bullet_list(
        &mut s,
        i.lint
            .iter()
            .map(|f| format!("{}:{}: {} ({:?})", f.file, f.line, f.message, f.severity)),
    );

    s.push_str("\n## Tables touched\n");
    bullet_list(
        &mut s,
        i.tables.iter().map(|t| {
            format!(
                "`{}` on {} (via {})",
                t.table,
                t.connection_name,
                t.via.join(", ")
            )
        }),
    );

    s.push_str("\n## API changes\n");
    let route = |h: &crate::repo_endpoints::RouteHit| {
        format!("{} {} ({}:{})", h.method, h.path, h.file, h.line)
    };
    bullet_list(
        &mut s,
        i.routes
            .added
            .iter()
            .map(|h| format!("added {}", route(h)))
            .chain(
                i.routes
                    .removed
                    .iter()
                    .map(|h| format!("removed {}", route(h))),
            )
            .chain(
                i.routes
                    .touched
                    .iter()
                    .map(|h| format!("changed {}", route(h))),
            )
            .chain(i.endpoints.iter().map(|e| {
                let tables = if e.tables.is_empty() {
                    String::new()
                } else {
                    format!(", tables: {}", e.tables.join(", "))
                };
                format!(
                    "saved request {} {} \"{}\" in {}{tables}",
                    e.method, e.path, e.name, e.folder
                )
            })),
    );

    s.push_str("\n## Tests covering this change\n");
    bullet_list(
        &mut s,
        i.coverage.iter().map(|c| {
            let kind = match c.kind {
                CoverageKind::Suite => "integration test suite",
                CoverageKind::Flow => "business flow",
            };
            format!(
                "{kind} \"{}\" ({})",
                c.name,
                plural(c.matched_steps, "matching step", "matching steps")
            )
        }),
    );

    s.push_str("\n## Warnings\n");
    bullet_list(&mut s, i.warnings.iter().cloned());

    if !i.schema_context.trim().is_empty() {
        s.push_str("\n## Database context\n");
        s.push_str(i.schema_context.trim());
        s.push('\n');
    }
    truncate_md(crate::repo_endpoints::redact_code_secrets(&s), max_chars)
}

/// Fetch head MR ke clone lokal lalu hitung fakta merge.
fn local_facts(
    repo: &Path,
    mr: &MergeRequest,
    repo_key: &str,
    cancel: &AtomicBool,
) -> Result<MergeFacts, String> {
    let remotes = crate::git::refs::remotes(repo).map_err(|e| e.to_string())?;
    let remote = local::remote_for(&remotes, repo_key)
        .ok_or_else(|| format!("No remote of your local clone points to {repo_key}"))?;
    let (head, target) = local::fetch_mr(repo, mr, &remote, cancel).map_err(|e| e.to_string())?;
    local::merge_facts(repo, &head, &target).map_err(|e| e.to_string())
}

/// Isi sisi lama (hapus + konteks) dan sisi baru (tambah + konteks) dari patch.
fn patch_sides(patch: &str) -> (String, String) {
    let mut base = String::new();
    let mut head = String::new();
    for line in patch.lines() {
        if line.starts_with("@@") || line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        match line.as_bytes().first() {
            Some(b'+') => {
                head.push_str(&line[1..]);
                head.push('\n');
            }
            Some(b'-') => {
                base.push_str(&line[1..]);
                base.push('\n');
            }
            _ => {
                let l = line.strip_prefix(' ').unwrap_or(line);
                base.push_str(l);
                base.push('\n');
                head.push_str(l);
                head.push('\n');
            }
        }
    }
    (base, head)
}

type FileSides = (String, Option<String>, Option<String>);

/// (path, isi base, isi head) per file berubah, dari git bila ada fakta lokal,
/// kalau tidak dari patch.
fn route_files(files: &[ChangedFile], local: Option<(&Path, &MergeFacts)>) -> Vec<FileSides> {
    files
        .iter()
        .take(MAX_ROUTE_FILES)
        .map(|f| {
            if let Some((repo, facts)) = local {
                let old = f.old_filename.as_deref().unwrap_or(&f.filename);
                let base = (f.status != FileStatus::Added)
                    .then(|| local::file_at(repo, &facts.merge_base, old).ok().flatten())
                    .flatten();
                let head = (f.status != FileStatus::Deleted)
                    .then(|| {
                        local::file_at(repo, &facts.head_sha, &f.filename)
                            .ok()
                            .flatten()
                    })
                    .flatten();
                return (f.filename.clone(), base, head);
            }
            let (base, head) = f.patch.as_deref().map(patch_sides).unwrap_or_default();
            (
                f.filename.clone(),
                (f.status != FileStatus::Added).then_some(base),
                (f.status != FileStatus::Deleted).then_some(head),
            )
        })
        .collect()
}

/// Tabel dan lint per koneksi dari cache; konteks tabel dari `table_context`.
fn database_section(input: &InsightsInput, i: &mut ReviewInsights, pool: &SqlitePool) {
    struct Conn {
        id: i64,
        name: String,
        dialect: crate::autocomplete::lexer::Dialect,
        database: String,
        names: Vec<String>,
        snapshot: SchemaSnapshot,
    }
    let pool = pool.clone();
    let wanted: Vec<_> = input
        .connections
        .iter()
        .filter_map(|c| dialect_for_type(&c.db_type).map(|d| (c.clone(), d)))
        .collect();
    let conns: Vec<Conn> = crate::runtime::block_on(async move {
        let mut out = Vec::new();
        for (c, dialect) in wanted {
            let Some(database) = cached_database(&pool, c.id, c.database.as_deref()).await else {
                continue;
            };
            let names = cached_table_names(&pool, c.id, &database).await;
            let snapshot = cached_snapshot(&pool, c.id, &database).await;
            out.push(Conn {
                id: c.id,
                name: c.name,
                dialect,
                database,
                names,
                snapshot,
            });
        }
        out
    })
    .unwrap_or_default();
    if conns.is_empty() {
        return;
    }
    // Tabel/kolom yang dibuat MR ini belum ada di cache: jangan dilaporkan "unknown".
    let conns: Vec<Conn> = conns
        .into_iter()
        .map(|mut c| {
            c.snapshot = with_created(&c.snapshot, &i.ddl);
            c
        })
        .collect();

    // Tabel tersentuh per koneksi
    let mut first_with_tables: Option<(i64, String, Vec<String>)> = None;
    for c in &conns {
        let mut via: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
        for t in tables_in_diff(&input.files, &c.names) {
            via.entry(t).or_default().insert("code");
        }
        for s in &i.sql {
            for t in tables_in_diff(
                &[ChangedFile {
                    filename: s.file.clone(),
                    old_filename: None,
                    status: FileStatus::Modified,
                    additions: 0,
                    deletions: 0,
                    patch: Some(format!("+{}", s.sql)),
                }],
                &c.names,
            ) {
                via.entry(t).or_default().insert("sql");
            }
        }
        for d in &i.ddl {
            if let Some(t) = resolve_table(&d.table, &c.names) {
                via.entry(t.clone()).or_default().insert("ddl");
            }
        }
        for e in &i.endpoints {
            for t in &e.tables {
                if let Some(t) = resolve_table(t, &c.names) {
                    via.entry(t.clone()).or_default().insert("api");
                }
            }
        }
        if !via.is_empty() && first_with_tables.is_none() {
            first_with_tables = Some((c.id, c.database.clone(), via.keys().cloned().collect()));
        }
        for (table, v) in via {
            // "code" berarti hanya disebut; sumber lain lebih kuat
            let mut v: Vec<&'static str> = v.into_iter().collect();
            if v.len() > 1 {
                v.retain(|x| *x != "code");
            }
            i.tables.push(TableTouch {
                table,
                connection_id: c.id,
                connection_name: c.name.clone(),
                via: v,
            });
        }
    }

    // Lint: tiap snippet ke koneksi yang paling banyak mengenal tabelnya
    let empty = SchemaSnapshot::default();
    for s in &i.sql {
        if i.lint.len() >= MAX_LINT_FINDINGS {
            break;
        }
        let tokens = changed_tokens(&[ChangedFile {
            filename: s.file.clone(),
            old_filename: None,
            status: FileStatus::Modified,
            additions: 0,
            deletions: 0,
            patch: Some(format!("+{}", s.sql)),
        }]);
        let best = conns
            .iter()
            .map(|c| {
                let hits = c
                    .names
                    .iter()
                    .filter(|n| tokens.contains(&short_lower(n)))
                    .count();
                (hits, c)
            })
            .max_by_key(|(hits, _)| *hits);
        let (snapshot, dialect) = match best {
            Some((h, c)) if h > 0 => (&c.snapshot, c.dialect),
            // tidak ada tabel yang dikenal: hanya sintaks dan gaya
            _ => (&empty, conns[0].dialect),
        };
        let left = MAX_LINT_FINDINGS - i.lint.len();
        i.lint.extend(lint_snippets(
            &[(s.file.clone(), s.line, s.sql.clone())],
            dialect,
            snapshot,
            left,
        ));
    }

    // Konteks tabel (relasi, index, endpoint, proses, history)
    if let (Some((id, database, tables)), Some(pool)) =
        (first_with_tables, input.cache_pool.clone())
    {
        let req = crate::agent::context::ContextRequest {
            connection_id: id,
            database: Some(database),
            question: input.mr.title.clone(),
            tables: tables
                .into_iter()
                .take(crate::agent::context::MAX_FOCUS_TABLES)
                .collect(),
            options: crate::agent::context::ContextOptions {
                api: true,
                git: false,
                history: true,
                code_snippets: false,
                project_id: input.project_id.clone(),
            },
            ..Default::default()
        };
        let session =
            crate::agent::core::HeadlessSession::new(pool).with_app_dir(input.data_dir.clone());
        match crate::runtime::block_on(async move { session.table_context(&req).await }) {
            Some(Ok(bundle)) => {
                i.schema_context = crate::repo_endpoints::redact_code_secrets(&bundle.markdown);
            }
            Some(Err(e)) => log::warn!("[GIT] review table context: {e}"),
            None => log::warn!("[GIT] review table context: runtime unavailable"),
        }
    }
}

/// Orkestrasi headless; blocking, dipanggil dari thread latar. Tidak pernah
/// panic; setiap sumber yang gagal menjadi catatan, bukan error.
/// `snap` ditambah tabel (`CREATE TABLE`) dan kolom (`ADD COLUMN`) yang dibuat
/// MR ini. Tabel baru tidak diberi daftar kolom, jadi kolomnya tidak diperiksa;
/// tabel yang dibuat ulang kehilangan daftar kolom lamanya.
pub fn with_created(snap: &SchemaSnapshot, ddl: &[DdlChange]) -> SchemaSnapshot {
    let mut out = snap.clone();
    for d in ddl {
        let table = short_lower(&d.table);
        match d.kind {
            DdlKind::CreateTable => {
                if let Some(tables) = &mut out.tables
                    && !tables.iter().any(|t| short_lower(t) == table)
                {
                    tables.push(table.clone());
                }
                out.columns.retain(|k, _| short_lower(k) != table);
            }
            DdlKind::AddColumn => {
                let Some(col) = d.column.as_deref() else {
                    continue;
                };
                let col = col.to_ascii_lowercase();
                for (k, cols) in out.columns.iter_mut() {
                    if short_lower(k) == table && !cols.iter().any(|c| c.eq_ignore_ascii_case(&col))
                    {
                        cols.push(col.clone());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn build_insights(input: InsightsInput, cancel: &AtomicBool) -> ReviewInsights {
    let started = Instant::now();
    let mut i = ReviewInsights {
        sql: extract_sql(&input.files),
        ..Default::default()
    };
    i.ddl = ddl_changes(&i.sql);
    i.ddl.extend(orm_ddl_changes(&input.files));

    // 1. Fakta merge lokal
    let repo = input.repo_path.as_deref().filter(|p| p.is_dir());
    match (repo, input.local_checks) {
        (_, false) => {
            i.local_note = Some("Local merge checks are off (Preferences > Git)".to_string());
        }
        (None, true) => i.local_note = Some(NO_LOCAL_CLONE.to_string()),
        (Some(p), true) => match local_facts(p, &input.mr, &input.repo_key, cancel) {
            Ok(f) => i.local = Some(f),
            Err(e) => {
                i.local_note = Some(format!(
                    "Could not check the request against your local clone: {e}"
                ));
            }
        },
    }
    if cancel.load(Ordering::Relaxed) {
        return i;
    }

    // 2. Route dan request yang terpengaruh
    let local_pair = match (repo, &i.local) {
        (Some(p), Some(f)) => Some((p, f)),
        _ => None,
    };
    i.routes = route_delta(&route_files(&input.files, local_pair));
    let workspaces = input
        .workspaces
        .clone()
        .unwrap_or_else(crate::http_collection::load_workspaces);
    let changed: Vec<String> = input.files.iter().map(|f| f.filename.clone()).collect();
    let broken: Vec<String> = i
        .ddl
        .iter()
        .filter(|d| d.kind.is_breaking())
        .map(|d| d.table.clone())
        .collect();
    i.endpoints = affected_requests(&workspaces, &input.repo_key, &changed, &i.routes, &broken);
    if let Some(pid) = input.project_id.as_deref() {
        let suites = crate::http_tests::load_project_suites(pid);
        let flows = crate::business_flows::load_set(pid);
        i.coverage = covering_suites(&suites, &i.endpoints, &i.routes);
        i.coverage
            .extend(covering_flows(&flows, &i.endpoints, &i.routes));
        i.route_warnings = removed_routes_in_use(&i.routes, &route_users(&suites, &flows));
    }
    if cancel.load(Ordering::Relaxed) {
        return i;
    }

    // 3. Database project
    if let Some(pool) = input.cache_pool.clone() {
        database_section(&input, &mut i, &pool);
    }

    i.warnings = warnings(&i);
    i.elapsed_ms = started.elapsed().as_millis() as u64;
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_created_in_the_request_are_known_to_lint() {
        let mut snap = SchemaSnapshot {
            tables: Some(vec!["users".into()]),
            ..Default::default()
        };
        snap.columns.insert("users".into(), vec!["id".into()]);
        let ddl = vec![
            DdlChange {
                file: "m.sql".into(),
                line: 1,
                kind: DdlKind::CreateTable,
                table: "public.orders".into(),
                column: None,
            },
            DdlChange {
                file: "m.sql".into(),
                line: 2,
                kind: DdlKind::AddColumn,
                table: "users".into(),
                column: Some("email".into()),
            },
        ];
        let got = with_created(&snap, &ddl);
        let tables = got.tables.clone().unwrap_or_default();
        assert!(tables.iter().any(|t| t == "orders"), "{tables:?}");
        // tabel baru: kolomnya tidak diperiksa (belum ada daftar kolom)
        assert!(!got.columns.contains_key("orders"));
        assert!(got.columns["users"].iter().any(|c| c == "email"));
        let found = crate::agent::schema_snapshot::lint_snippets(
            &[(
                "a.sql".into(),
                1,
                "SELECT email FROM users JOIN orders ON 1 = 1".into(),
            )],
            crate::autocomplete::lexer::Dialect::Postgres,
            &got,
            10,
        );
        assert!(
            found
                .iter()
                .all(|f| !f.message.to_lowercase().contains("unknown")),
            "{found:?}"
        );
    }
    use crate::git::review::api_impact::{CoverageKind, CoverageRef, EndpointRef, RouteDelta};
    use crate::git::review::local::MergeFacts;
    use crate::git::review::sql_in_diff::{DdlChange, DdlKind};
    use crate::git::review::types::{FileStatus, MergeRequest, MrState, Provider};

    fn file(name: &str, patch: &str) -> ChangedFile {
        ChangedFile {
            filename: name.into(),
            old_filename: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 0,
            patch: Some(patch.into()),
        }
    }

    fn mr() -> MergeRequest {
        MergeRequest {
            id: 1,
            number: 7,
            title: "Drop legacy flag".into(),
            description: String::new(),
            author: "ann".into(),
            source_branch: "feat".into(),
            target_branch: "main".into(),
            state: MrState::Open,
            url: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            provider: Provider::GitHub,
            repo_full_name: "org/app".into(),
            labels: vec![],
            reviewers: vec![],
            comment_count: 0,
            additions: 1,
            deletions: 0,
            changed_files_count: 1,
            is_draft: false,
            gitlab_project_id: None,
            head_sha: None,
        }
    }

    fn drop_column() -> DdlChange {
        DdlChange {
            file: "db/migrations/1.sql".into(),
            line: 1,
            kind: DdlKind::DropColumn,
            table: "orders".into(),
            column: Some("legacy_flag".into()),
        }
    }

    fn endpoint(method: &str, path: &str, tables: &[&str]) -> EndpointRef {
        EndpointRef {
            folder: "App".into(),
            request_id: path.into(),
            name: path.into(),
            method: method.into(),
            path: path.into(),
            tables: tables.iter().map(|t| t.to_string()).collect(),
        }
    }

    #[test]
    fn tables_in_diff_matches_cached_names_case_insensitively() {
        let files = [file(
            "src/a.ts",
            "+ repo.find(Orders).where('customer_id')\n- old shop.Customers\n  context invoices",
        )];
        let cached = vec![
            "public.orders".to_string(),
            "customers".to_string(),
            "id".to_string(),
            "invoices".to_string(),
        ];
        assert_eq!(
            tables_in_diff(&files, &cached),
            vec!["customers".to_string(), "public.orders".to_string()]
        );
    }

    #[test]
    fn insights_without_local_repo_have_note_and_no_merge_facts() {
        let input = InsightsInput {
            mr: mr(),
            files: vec![file(
                "db/migrations/0012_x.sql",
                "@@ -0,0 +1,1 @@\n+ALTER TABLE orders DROP COLUMN legacy_flag;",
            )],
            repo_key: "github.com/org/app".into(),
            repo_path: None,
            gitlab_host: "gitlab.com".into(),
            data_dir: std::env::temp_dir(),
            cache_pool: None,
            connections: vec![],
            project_id: None,
            local_checks: true,
            workspaces: Some(vec![]),
        };
        let i = build_insights(input, &AtomicBool::new(false));
        assert_eq!(i.local, None);
        assert_eq!(i.local_note.as_deref(), Some(NO_LOCAL_CLONE));
        assert_eq!(i.ddl.len(), 1);
        assert!(
            i.warnings.iter().any(|w| w.contains("legacy_flag")),
            "{:?}",
            i.warnings
        );
    }

    #[test]
    fn warning_for_breaking_ddl_on_table_with_endpoints() {
        let mut i = ReviewInsights {
            ddl: vec![drop_column()],
            endpoints: vec![
                endpoint("GET", "/orders", &["public.orders"]),
                endpoint("GET", "/health", &[]),
            ],
            ..Default::default()
        };
        let w = warnings(&i);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(
            w[0].contains("orders") && w[0].contains("legacy_flag"),
            "{}",
            w[0]
        );
        assert!(w[0].contains("GET /orders"), "{}", w[0]);
        assert!(!w[0].contains("/health"), "{}", w[0]);

        i.ddl[0].kind = DdlKind::AddColumn;
        assert!(warnings(&i).is_empty());
    }

    #[test]
    fn warnings_order_and_conflicts() {
        let i = ReviewInsights {
            local: Some(MergeFacts {
                conflicts: Some(vec!["a.rs".into()]),
                behind: 80,
                ..Default::default()
            }),
            route_warnings: vec![
                "GET /x was removed but suite \"S\" (1 step) still call it".into(),
            ],
            ..Default::default()
        };
        let w = warnings(&i);
        assert!(w[0].contains("1 conflicting file"), "{w:?}");
        assert!(w[1].contains("80 commits behind"), "{w:?}");
        assert!(w[2].contains("GET /x was removed"), "{w:?}");
    }

    #[test]
    fn markdown_sections_and_truncation() {
        let mut i = ReviewInsights {
            ddl: vec![drop_column()],
            routes: RouteDelta::default(),
            coverage: vec![CoverageRef {
                kind: CoverageKind::Suite,
                id: "s".into(),
                name: "Checkout".into(),
                project_id: None,
                matched_steps: 2,
            }],
            local_note: Some(NO_LOCAL_CLONE.into()),
            ..Default::default()
        };
        i.warnings = warnings(&i);
        let full = to_markdown(&i, MAX_INSIGHTS_CHARS);
        for h in [
            "## Merge status",
            "## Schema changes",
            "## SQL findings",
            "## Tables touched",
            "## API changes",
            "## Tests covering this change",
            "## Warnings",
        ] {
            assert!(full.contains(h), "missing {h}:\n{full}");
        }
        assert!(full.contains("Checkout"));
        let cut = to_markdown(&i, 300);
        assert!(cut.ends_with(TRUNCATED), "{cut}");
        assert!(cut.len() <= 300 + TRUNCATED.len() + 1, "{}", cut.len());
    }

    #[test]
    fn markdown_redacts_secrets() {
        let i = ReviewInsights {
            schema_context: "password = 'hunter2-secret-value'".into(),
            ..Default::default()
        };
        assert!(!to_markdown(&i, MAX_INSIGHTS_CHARS).contains("hunter2-secret-value"));
    }
}
