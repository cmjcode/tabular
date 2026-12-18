//! Subcommand `tabular query`, `tabular schema`, dan `tabular export`:
//! menjalankan query, membaca skema, dan mengekspor hasil memakai koneksi
//! tersimpan, tanpa GUI dan tanpa sesi MCP.
//!
//! Model keamanannya sama dengan server MCP (klien bernama [`CLIENT`]):
//! - Koneksi `Blocked` atau yang allowlist-nya tidak memuat `tabular-cli`
//!   tidak terlihat sama sekali.
//! - Statement baca jalan lewat [`HeadlessSession::run_query`] (engine juga
//!   diminta read-only). Statement tulis diputuskan oleh level akses agent
//!   koneksi ([`HeadlessSession::plan_statement`]) **dan** Safety mode koneksi
//!   ([`crate::connection_safety::assess`]). Yang butuh persetujuan masuk ke
//!   antrean persetujuan yang sama dengan MCP dan harus disetujui di jendela
//!   Tabular; CLI sengaja tidak punya flag `--yes`, karena agent yang memakai
//!   shell bisa saja menambahkannya sendiri.
//! - Password tidak pernah dicetak; kredensial dibaca dari keychain oleh
//!   `HeadlessSession` seperti biasa.
//! - Setiap perintah dicatat di log aktivitas agent (Settings > Agent Access).
//!
//! Semua kode di sini headless: tidak menyentuh `window_egui`.

use std::future::Future;
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use super::access::{self, ActivityEntry, ApprovalStatus, Decision, NewApproval};
use super::classify::StatementKind;
use super::core::{AgentQueryResult, HeadlessSession, open_cache_pool};
use super::ops::{AgentConnection, TableDetail, WritePlan, sample_sql};
use crate::data_transfer::TableData;
use crate::data_transfer::formats::{self, ExportFormat, ExportOptions};
use crate::data_transfer::values::InsertLimits;
use crate::models::enums::DatabaseType;

/// Nama klien di level akses, allowlist, antrean persetujuan, dan log.
pub const CLIENT: &str = "tabular-cli";

/// Sama dengan server MCP: GUI yang berjalan menandai permintaan dalam
/// beberapa detik; bila tidak, berarti Tabular tidak terbuka.
const GUI_PICKUP: Duration = Duration::from_secs(8);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(180);
const APPROVAL_POLL: Duration = Duration::from_millis(500);

const QUERY_DEFAULT_LIMIT: usize = 1_000;
const EXPORT_DEFAULT_LIMIT: usize = 100_000;
const MAX_LIMIT: usize = 1_000_000;
const QUERY_DEFAULT_TIMEOUT_SECS: u64 = 60;
const EXPORT_DEFAULT_TIMEOUT_SECS: u64 = 300;
/// Lebar maksimum satu sel di format `table` (format lain tidak dipotong).
const TABLE_CELL_WIDTH: usize = 60;

pub const QUERY_USAGE: &str = "\
USAGE:
  tabular query --conn <name|id> [SQL] [options]
  tabular query --conn <name|id> --file report.sql --format csv
  echo 'SELECT 1' | tabular query --conn <name|id> -

OPTIONS:
  --conn <name|id>   saved connection (see `tabular connections`); `folder/name` also works
  --db <name>        database to run in (default: the connection's database)
  --sql <text>       SQL to run (or pass it as the positional argument)
  --file <path>      read SQL from a file; `-` (or a pipe) reads stdin
  --format <f>       table (default), json, ndjson, csv, tsv, markdown
  --limit <n>        maximum rows to fetch (default 1000, max 1000000)
  --timeout <secs>   statement timeout on the server (default 60)
  -q, --quiet        no row-count footer or notices; only the result on stdout

Reads always run read-only. Writes follow the connection's agent access level
(Settings > Agent Access; default Read only) and its Safety mode. Statements that
need approval wait for you to approve them in the Tabular window. Nothing is run
when the connection refuses it, and the exit code is 1.
";

pub const SCHEMA_USAGE: &str = "\
USAGE:
  tabular schema --conn <name|id> [--db <name>] [--filter <text>]   list tables and views
  tabular schema --conn <name|id> --table <name> [--ddl]            columns, keys, indexes (or DDL)
  tabular schema --conn <name|id> --databases                       list databases

OPTIONS:
  --format <f>       table (default) or json
  --refresh          reload the schema from the server before answering
  -q, --quiet        no headings

Schema comes from Tabular's local cache; it is loaded from the server when the
cache is empty or when --refresh is given.
";

pub const EXPORT_USAGE: &str = "\
USAGE:
  tabular export --conn <name|id> --sql <text> --out <file> [options]
  tabular export --conn <name|id> --table <name> --out users.parquet
  tabular export --conn <name|id> --file report.sql --out - --format json

OPTIONS:
  --out <file>       output file; `-` writes to stdout (text formats only)
  --format <f>       csv, tsv, json, ndjson, markdown, html, xml, xlsx, parquet, sql
                     (default: from the --out extension, csv for stdout)
  --sql / --file     the query to export (a positional SQL argument also works)
  --table <name>     export a whole table (up to --limit rows)
  --table-name <n>   table name used by --format sql (default: --table, or exported_table)
  --db <name>        database to run in
  --limit <n>        maximum rows (default 100000, max 1000000)
  --timeout <secs>   statement timeout on the server (default 300)
  --force            overwrite an existing --out file
  -q, --quiet        no summary on stderr

Export only runs statements that read data.
";

// ── Argumen ────────────────────────────────────────────────────────────────

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    conn: Option<String>,
    db: Option<String>,
    sql: Option<String>,
    file: Option<String>,
    table: Option<String>,
    out: Option<String>,
    format: Option<String>,
    filter: Option<String>,
    limit: Option<usize>,
    timeout: Option<u64>,
    table_name: Option<String>,
    quiet: bool,
    force: bool,
    ddl: bool,
    databases: bool,
    refresh: bool,
    /// Argumen `-` (SQL dari stdin).
    stdin: bool,
    help: bool,
    positional: Vec<String>,
}

/// Flag per perintah: (flag bernilai, flag boolean).
const QUERY_FLAGS: (&[&str], &[&str]) = (
    &["conn", "db", "sql", "file", "format", "limit", "timeout"],
    &["quiet"],
);
const SCHEMA_FLAGS: (&[&str], &[&str]) = (
    &["conn", "db", "table", "filter", "format", "timeout"],
    &["ddl", "databases", "refresh", "quiet"],
);
const EXPORT_FLAGS: (&[&str], &[&str]) = (
    &[
        "conn",
        "db",
        "sql",
        "file",
        "table",
        "out",
        "format",
        "limit",
        "timeout",
        "table-name",
    ],
    &["force", "quiet"],
);

fn parse_args(
    rest: &[String],
    (value_flags, bool_flags): (&[&str], &[&str]),
    usage: &str,
) -> Result<Args, String> {
    let mut a = Args::default();
    let mut i = 0;
    while i < rest.len() {
        let raw = rest[i].as_str();
        // SQL posisional bisa diawali `--` (komentar) atau `-`; opsi tidak
        // pernah memuat spasi sebelum `=`.
        let looks_like_option = raw.starts_with('-')
            && raw.len() > 1
            && !raw
                .split_once('=')
                .map_or(raw, |(name, _)| name)
                .contains(char::is_whitespace);
        match raw {
            "-h" | "--help" => a.help = true,
            "-q" => a.quiet = true,
            "-" => a.stdin = true,
            _ if looks_like_option && raw.starts_with("--") => {
                let body = &raw[2..];
                let (name, inline) = match body.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_string())),
                    None => (body, None),
                };
                if bool_flags.contains(&name) {
                    if inline.is_some() {
                        return Err(format!("--{name} does not take a value\n\n{usage}"));
                    }
                    match name {
                        "quiet" => a.quiet = true,
                        "force" => a.force = true,
                        "ddl" => a.ddl = true,
                        "databases" => a.databases = true,
                        "refresh" => a.refresh = true,
                        _ => {}
                    }
                } else if value_flags.contains(&name) {
                    let value = match inline {
                        Some(v) => v,
                        None => {
                            i += 1;
                            rest.get(i)
                                .cloned()
                                .ok_or_else(|| format!("--{name} needs a value\n\n{usage}"))?
                        }
                    };
                    set_value(&mut a, name, value)?;
                } else {
                    return Err(format!("unknown option: --{name}\n\n{usage}"));
                }
            }
            _ if looks_like_option => return Err(format!("unknown option: {raw}\n\n{usage}")),
            _ => a.positional.push(raw.to_string()),
        }
        i += 1;
    }
    Ok(a)
}

fn set_value(a: &mut Args, name: &str, value: String) -> Result<(), String> {
    let slot = match name {
        "conn" => &mut a.conn,
        "db" => &mut a.db,
        "sql" => &mut a.sql,
        "file" => &mut a.file,
        "table" => &mut a.table,
        "out" => &mut a.out,
        "format" => &mut a.format,
        "filter" => &mut a.filter,
        "table-name" => &mut a.table_name,
        "limit" => {
            let n: usize = value
                .trim()
                .parse()
                .map_err(|_| format!("--limit must be a positive number, got {value:?}"))?;
            if n == 0 || n > MAX_LIMIT {
                return Err(format!("--limit must be between 1 and {MAX_LIMIT}"));
            }
            a.limit = Some(n);
            return Ok(());
        }
        "timeout" => {
            let n: u64 = value
                .trim()
                .parse()
                .map_err(|_| format!("--timeout must be a number of seconds, got {value:?}"))?;
            if n == 0 {
                return Err("--timeout must be at least 1 second".to_string());
            }
            a.timeout = Some(n);
            return Ok(());
        }
        _ => return Err(format!("unknown option: --{name}")),
    };
    if slot.is_some() {
        return Err(format!("--{name} was given more than once"));
    }
    *slot = Some(value);
    Ok(())
}

/// SQL dari tepat satu sumber: `--sql`, argumen posisional, `--file`, atau
/// stdin (`-`, `--file -`, atau pipa tanpa sumber lain).
fn read_sql(a: &Args, stdin_is_terminal: bool, usage: &str) -> Result<String, String> {
    if a.positional.len() > 1 {
        return Err(format!(
            "pass the SQL as one quoted argument (got {} arguments)\n\n{usage}",
            a.positional.len()
        ));
    }
    let from_stdin = a.stdin || a.file.as_deref() == Some("-");
    let sources = usize::from(a.sql.is_some())
        + a.positional.len()
        + usize::from(a.file.is_some())
        + usize::from(a.stdin && a.file.as_deref() != Some("-"));
    if sources > 1 {
        return Err(format!(
            "give the SQL once: as an argument, --sql, --file or stdin\n\n{usage}"
        ));
    }
    let sql = if let Some(s) = a.sql.clone().or_else(|| a.positional.first().cloned()) {
        s
    } else if from_stdin || (a.file.is_none() && !stdin_is_terminal) {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("cannot read SQL from stdin: {e}"))?;
        s
    } else if let Some(path) = &a.file {
        std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?
    } else {
        return Err(format!("no SQL given\n\n{usage}"));
    };
    if sql.trim().is_empty() {
        return Err("the SQL is empty".to_string());
    }
    Ok(sql)
}

// ── Format ─────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputFormat {
    Table,
    File(ExportFormat),
}

fn export_format_by_name(name: &str) -> Option<ExportFormat> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "csv" => ExportFormat::Csv,
        "tsv" => ExportFormat::Tsv,
        "json" => ExportFormat::Json,
        "ndjson" | "jsonl" => ExportFormat::Ndjson,
        "markdown" | "md" => ExportFormat::Markdown,
        "html" | "htm" => ExportFormat::Html,
        "xml" => ExportFormat::Xml,
        "xlsx" => ExportFormat::Xlsx,
        "parquet" => ExportFormat::Parquet,
        "sql" => ExportFormat::SqlInsert,
        _ => return None,
    })
}

fn parse_query_format(name: &str) -> Result<OutputFormat, String> {
    if name.trim().eq_ignore_ascii_case("table") {
        return Ok(OutputFormat::Table);
    }
    match export_format_by_name(name) {
        Some(
            f @ (ExportFormat::Csv
            | ExportFormat::Tsv
            | ExportFormat::Json
            | ExportFormat::Ndjson
            | ExportFormat::Markdown),
        ) => Ok(OutputFormat::File(f)),
        _ => Err(format!(
            "unknown --format {name:?}; use table, json, ndjson, csv, tsv or markdown \
             (`tabular export` writes the other formats)"
        )),
    }
}

/// Format ekspor: `--format`, lalu ekstensi `--out`, lalu CSV untuk stdout.
fn resolve_export_format(format: Option<&str>, out: &str) -> Result<ExportFormat, String> {
    if let Some(name) = format {
        return export_format_by_name(name).ok_or_else(|| {
            format!(
                "unknown --format {name:?}; use csv, tsv, json, ndjson, markdown, html, xml, \
                 xlsx, parquet or sql"
            )
        });
    }
    if out == "-" {
        return Ok(ExportFormat::Csv);
    }
    let ext = Path::new(out)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    export_format_by_name(ext).ok_or_else(|| {
        format!("cannot tell the format from {out:?}; add --format (csv, json, xlsx, sql, ...)")
    })
}

fn database_type(kind: &str) -> Option<DatabaseType> {
    Some(match kind {
        "MySQL" => DatabaseType::MySQL,
        "PostgreSQL" => DatabaseType::PostgreSQL,
        "SQLite" => DatabaseType::SQLite,
        "MsSQL" => DatabaseType::MsSQL,
        "Redis" => DatabaseType::Redis,
        "MongoDB" => DatabaseType::MongoDB,
        _ => return None,
    })
}

// ── Koneksi ────────────────────────────────────────────────────────────────

/// Cari koneksi menurut id, nama, atau `folder/nama`. Murni supaya mudah diuji.
pub(crate) fn pick_connection<'a>(
    list: &'a [AgentConnection],
    wanted: &str,
) -> Result<&'a AgentConnection, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Err("--conn is empty".to_string());
    }
    if let Ok(id) = wanted.parse::<i64>()
        && let Some(c) = list.iter().find(|c| c.summary.id == id)
    {
        return Ok(c);
    }
    let qualified = |c: &AgentConnection| match &c.summary.folder {
        Some(f) if !f.is_empty() => format!("{f}/{}", c.summary.name),
        _ => c.summary.name.clone(),
    };
    let tiers: [&dyn Fn(&AgentConnection) -> bool; 3] = [
        &|c| c.summary.name == wanted || qualified(c) == wanted,
        &|c| {
            c.summary.name.eq_ignore_ascii_case(wanted) || qualified(c).eq_ignore_ascii_case(wanted)
        },
        &|c| {
            c.summary
                .name
                .to_lowercase()
                .contains(&wanted.to_lowercase())
        },
    ];
    for matches in tiers {
        let found: Vec<&AgentConnection> = list.iter().filter(|c| matches(c)).collect();
        match found.as_slice() {
            [] => continue,
            [one] => return Ok(one),
            many => {
                let names: Vec<String> = many
                    .iter()
                    .map(|c| format!("  {:>4}  {}", c.summary.id, qualified(c)))
                    .collect();
                return Err(format!(
                    "--conn {wanted:?} matches {} connections; pass the id or folder/name:\n{}",
                    many.len(),
                    names.join("\n")
                ));
            }
        }
    }
    Err(format!(
        "no saved connection matches {wanted:?}. Run `tabular connections` to list them \
         (connections blocked for agents, or not allowed for \"{CLIENT}\", are hidden)."
    ))
}

async fn resolve_connection(
    session: &HeadlessSession,
    wanted: &str,
) -> Result<AgentConnection, String> {
    let list = session
        .list_connections_for(CLIENT)
        .await
        .map_err(|e| e.to_string())?;
    pick_connection(&list, wanted).cloned()
}

// ── Sesi, runtime, log ─────────────────────────────────────────────────────

/// Jalankan `fut` di runtime milik proses CLI ini, lalu tutup tunnel SSH.
pub(crate) fn block_on_cli<T>(fut: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    // Titik masuk CLI: proses terpisah dari GUI. Stack worker 8 MB seperti
    // `tabular mcp`, karena rantai future driver + SSH tunnel dalam.
    #[allow(clippy::disallowed_methods)]
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .map_err(|e| format!("failed to start async runtime: {e}"))?;
    let result = runtime.block_on(fut);
    let closed = crate::ssh_tunnel::shutdown_all();
    if closed > 0 {
        log::debug!("[CLI] closed {closed} SSH tunnel(s) at exit");
    }
    result
}

async fn open_session(limit: usize, timeout_secs: u64) -> Result<HeadlessSession, String> {
    let pool = open_cache_pool().await.map_err(|e| e.to_string())?;
    // Supaya `tabular-cli` muncul di daftar klien Settings > Agent Access dan
    // bisa diberi allowlist seperti klien MCP.
    if let Err(e) = access::record_client(&pool, CLIENT, env!("CARGO_PKG_VERSION")).await {
        log::debug!("[CLI] cannot record client: {e}");
    }
    let mut session = HeadlessSession::new(pool);
    session.raw_null_cells = true;
    session.limits.max_rows = limit;
    // Batas sel/byte untuk konteks agent tidak relevan di terminal atau file.
    session.limits.max_cell_chars = usize::MAX;
    session.limits.max_result_bytes = usize::MAX;
    session.limits.query_timeout = Duration::from_secs(timeout_secs);
    Ok(session)
}

struct Audit<'a> {
    session: &'a HeadlessSession,
    command: &'static str,
    started: Instant,
}

impl Audit<'_> {
    async fn log(
        &self,
        connection_id: Option<i64>,
        sql: Option<&str>,
        kind: Option<&str>,
        outcome: &str,
        detail: String,
    ) {
        let entry = ActivityEntry {
            client: CLIENT.to_string(),
            category: "cli".to_string(),
            name: self.command.to_string(),
            connection_id,
            statement_digest: sql.map(access::digest),
            statement_kind: kind.map(str::to_string),
            outcome: outcome.to_string(),
            duration_ms: self.started.elapsed().as_millis() as i64,
            detail,
        };
        if let Err(e) = access::log_activity(self.session.cache_pool(), &entry).await {
            log::debug!("[CLI] cannot write activity log: {e}");
        }
    }
}

// ── Eksekusi dengan gerbang akses ──────────────────────────────────────────

/// Putuskan lalu jalankan `sql`. `reads_only` menolak statement non-baca
/// (dipakai `export`).
async fn execute_checked(
    session: &HeadlessSession,
    audit: &Audit<'_>,
    conn: &AgentConnection,
    db: Option<&str>,
    sql: &str,
    reads_only: bool,
    quiet: bool,
) -> Result<AgentQueryResult, String> {
    let id = conn.summary.id;
    if !conn.summary.supports_query {
        let msg = format!(
            "connection \"{}\" ({}) cannot run queries from the CLI",
            conn.summary.name, conn.summary.kind
        );
        audit
            .log(Some(id), Some(sql), None, "refused", msg.clone())
            .await;
        return Err(msg);
    }
    let plan = match session.plan_statement(CLIENT, id, sql, db).await {
        Ok(p) => p,
        Err(e) => {
            audit
                .log(Some(id), Some(sql), None, "refused", e.to_string())
                .await;
            return Err(e.to_string());
        }
    };
    let kind = access::kind_label(plan.strongest_kind());
    let all_read = plan
        .statements
        .iter()
        .all(|s| s.kind == StatementKind::Read);
    let refuse = |reason: String| async move {
        audit
            .log(Some(id), Some(sql), Some(kind), "refused", reason.clone())
            .await;
        Err(format!("refused: {reason}"))
    };
    if reads_only && !all_read {
        return refuse(format!(
            "`tabular export` only runs statements that read data, and this is a {kind} statement"
        ))
        .await;
    }

    // Gerbang 1: level akses agent untuk koneksi ini.
    let mut approval_reasons: Vec<String> = Vec::new();
    match &plan.decision {
        Decision::Deny(reason) => return refuse(reason.clone()).await,
        Decision::NeedsApproval(reason) => approval_reasons.push(reason.clone()),
        Decision::Allow => {}
    }
    // Gerbang 2: Safety mode koneksi, yang juga berlaku di GUI.
    if let Some(db_type) = database_type(&conn.summary.kind) {
        let pool = session.cache_pool();
        let explicit_mode = crate::connection_safety::load_all(pool)
            .await
            .ok()
            .and_then(|m| m.get(&id).copied());
        let explicit_env = crate::connection_env::load_all(pool)
            .await
            .ok()
            .and_then(|m| m.get(&id).copied());
        let env = crate::connection_env::effective(explicit_env, &conn.summary.name);
        let mode = crate::connection_safety::effective(explicit_mode, env);
        match crate::connection_safety::assess(&db_type, sql, mode) {
            crate::connection_safety::Verdict::Block { reason } => return refuse(reason).await,
            crate::connection_safety::Verdict::Confirm { reason, .. } => {
                approval_reasons.push(reason)
            }
            crate::connection_safety::Verdict::Allow => {}
        }
    }

    let approved = !approval_reasons.is_empty();
    if approved {
        approval_reasons.dedup();
        let reason = approval_reasons.join("; ");
        if let Err(msg) = wait_for_approval(session, &plan, &reason, quiet).await {
            audit
                .log(Some(id), Some(sql), Some(kind), "denied", msg.clone())
                .await;
            return Err(msg);
        }
    }

    let limit = Some(session.limits.max_rows);
    let res = if all_read {
        session.run_query(id, sql, db, limit).await
    } else {
        session.execute_plan(&plan, limit).await
    };
    let (outcome, detail) = match &res {
        Ok(r) => (
            if approved { "approved" } else { "ok" },
            match r.affected_rows {
                Some(n) => format!("{n} rows affected"),
                None => format!("{} rows", r.row_count),
            },
        ),
        Err(e) => ("error", e.to_string()),
    };
    audit
        .log(Some(id), Some(sql), Some(kind), outcome, detail)
        .await;
    res.map_err(|e| e.to_string())
}

/// Antre persetujuan di jendela Tabular dan tunggu keputusannya.
async fn wait_for_approval(
    session: &HeadlessSession,
    plan: &WritePlan,
    reason: &str,
    quiet: bool,
) -> Result<(), String> {
    let pool = session.cache_pool();
    let kind = access::kind_label(plan.strongest_kind());
    let request = NewApproval {
        client: CLIENT,
        connection_id: plan.connection_id,
        connection_name: &plan.connection_name,
        database: plan.database.as_deref().unwrap_or(""),
        kind,
        reason,
        statement: &plan.sql,
    };
    let id = access::request_approval(pool, &request)
        .await
        .map_err(|e| format!("could not queue the approval request: {e}"))?;
    if !quiet {
        eprintln!("This {kind} statement needs approval ({reason}).");
        eprintln!("Approve or deny it in the Tabular window...");
    }
    let started = Instant::now();
    let mut seen_by_gui = false;
    loop {
        tokio::time::sleep(APPROVAL_POLL).await;
        let (status, seen) = access::approval_status(pool, id)
            .await
            .map_err(|e| format!("approval state unavailable: {e}"))?;
        seen_by_gui |= seen;
        match status {
            ApprovalStatus::Approved => return Ok(()),
            ApprovalStatus::Denied => {
                return Err("the statement was denied in Tabular; it was not run".to_string());
            }
            ApprovalStatus::Expired => {
                return Err("the approval request expired; the statement was not run".to_string());
            }
            ApprovalStatus::Pending => {}
        }
        let elapsed = started.elapsed();
        if (!seen_by_gui && elapsed >= GUI_PICKUP) || elapsed >= APPROVAL_TIMEOUT {
            let _ = access::decide_approval(pool, id, ApprovalStatus::Expired).await;
            return Err(if seen_by_gui {
                format!(
                    "no decision within {} seconds; the statement was not run",
                    APPROVAL_TIMEOUT.as_secs()
                )
            } else {
                "this statement needs approval in the Tabular app, but Tabular is not running. \
                 Open Tabular and run the command again, or run the SQL in the app."
                    .to_string()
            });
        }
    }
}

// ── Keluaran ───────────────────────────────────────────────────────────────

fn table_cell(cell: &str) -> String {
    if crate::models::structs::is_null_cell(cell) {
        return crate::models::structs::NULL_DISPLAY.to_string();
    }
    let flat = cell
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
        .replace('\t', " ");
    if flat.chars().count() > TABLE_CELL_WIDTH {
        let cut: String = flat.chars().take(TABLE_CELL_WIDTH - 3).collect();
        format!("{cut}...")
    } else {
        flat
    }
}

/// Tabel teks dengan garis ASCII, seperti `psql`/`mysql`.
pub(crate) fn render_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            (0..headers.len())
                .map(|i| table_cell(r.get(i).map(String::as_str).unwrap_or("")))
                .collect()
        })
        .collect();
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|h| table_cell(h).chars().count())
        .collect();
    for row in &cells {
        for (w, c) in widths.iter_mut().zip(row) {
            *w = (*w).max(c.chars().count());
        }
    }
    let rule = {
        let mut s = String::from("+");
        for w in &widths {
            s.push_str(&"-".repeat(w + 2));
            s.push('+');
        }
        s.push('\n');
        s
    };
    let line = |values: &[String]| {
        let mut s = String::from("|");
        for (v, w) in values.iter().zip(&widths) {
            let pad = w - v.chars().count();
            s.push(' ');
            s.push_str(v);
            s.push_str(&" ".repeat(pad + 1));
            s.push('|');
        }
        s.push('\n');
        s
    };
    let header_cells: Vec<String> = headers.iter().map(|h| table_cell(h)).collect();
    let mut out = String::new();
    out.push_str(&rule);
    out.push_str(&line(&header_cells));
    out.push_str(&rule);
    for row in &cells {
        out.push_str(&line(row));
    }
    out.push_str(&rule);
    out
}

fn write_stdout(bytes: &[u8]) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|_| out.flush()) {
        Ok(()) => Ok(()),
        // `tabular query ... | head` menutup pipa lebih awal; itu bukan galat.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(format!("cannot write to stdout: {e}")),
    }
}

/// Peringatan dari sesi yang masih berguna di terminal (batas baris dan
/// jumlah baris terdampak dilaporkan sendiri).
fn notices(result: &AgentQueryResult, limit: usize) -> Vec<String> {
    let mut out: Vec<String> = result
        .warnings
        .iter()
        .filter(|w| !w.starts_with("result truncated") && !w.starts_with("driver reported"))
        .cloned()
        .collect();
    if result.truncated {
        out.push(format!(
            "stopped at {limit} rows; raise --limit (max {MAX_LIMIT}) to fetch more"
        ));
    }
    out
}

fn render_query_output(
    result: &AgentQueryResult,
    format: OutputFormat,
    quiet: bool,
) -> Result<(String, Option<String>), String> {
    // Statement tanpa result set (INSERT/UPDATE/DDL).
    if result.columns.is_empty() {
        let affected = result.affected_rows;
        let text = match affected {
            Some(n) => format!("{n} row(s) affected"),
            None => "OK".to_string(),
        };
        return Ok(match format {
            OutputFormat::File(ExportFormat::Json | ExportFormat::Ndjson) => (
                format!("{}\n", serde_json::json!({ "affected_rows": affected })),
                None,
            ),
            OutputFormat::Table => (format!("{text}\n"), None),
            OutputFormat::File(_) => (String::new(), (!quiet).then_some(text)),
        });
    }
    Ok(match format {
        OutputFormat::Table => {
            let mut text = render_table(&result.columns, &result.rows);
            if !quiet {
                let n = result.row_count;
                text.push_str(&format!(
                    "({n} row{}, {} ms)\n",
                    if n == 1 { "" } else { "s" },
                    result.execution_ms
                ));
            }
            (text, None)
        }
        OutputFormat::File(f) => {
            let data = TableData::new(result.columns.clone(), result.rows.clone());
            let (bytes, _) = formats::render(f, &data, &ExportOptions::default())?;
            let mut text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            (text, None)
        }
    })
}

// ── tabular query ──────────────────────────────────────────────────────────

/// Titik masuk `tabular query …`.
pub fn run_query(rest: &[String]) -> Result<(), String> {
    let a = parse_args(rest, QUERY_FLAGS, QUERY_USAGE)?;
    if a.help {
        print!("{QUERY_USAGE}");
        return Ok(());
    }
    let conn = a
        .conn
        .clone()
        .ok_or_else(|| format!("--conn is required\n\n{QUERY_USAGE}"))?;
    let format = match a.format.as_deref() {
        Some(f) => parse_query_format(f)?,
        None => OutputFormat::Table,
    };
    let sql = read_sql(&a, std::io::stdin().is_terminal(), QUERY_USAGE)?;
    let limit = a.limit.unwrap_or(QUERY_DEFAULT_LIMIT);
    let timeout = a.timeout.unwrap_or(QUERY_DEFAULT_TIMEOUT_SECS);
    let quiet = a.quiet;
    let result = block_on_cli(async {
        let session = open_session(limit, timeout).await?;
        let audit = Audit {
            session: &session,
            command: "query",
            started: Instant::now(),
        };
        let target = resolve_connection(&session, &conn).await?;
        execute_checked(
            &session,
            &audit,
            &target,
            a.db.as_deref(),
            &sql,
            false,
            quiet,
        )
        .await
    })?;
    let (stdout, stderr_note) = render_query_output(&result, format, quiet)?;
    write_stdout(stdout.as_bytes())?;
    if let Some(note) = stderr_note {
        eprintln!("{note}");
    }
    for n in notices(&result, limit) {
        eprintln!("warning: {n}");
    }
    Ok(())
}

// ── tabular schema ─────────────────────────────────────────────────────────

fn render_table_detail(t: &TableDetail, quiet: bool) -> String {
    let mut out = String::new();
    if !quiet {
        out.push_str(&format!("{} {}.{}\n\n", t.kind, t.database, t.name));
    }
    let headers: Vec<String> = ["column", "type", "key", "references"]
        .map(String::from)
        .to_vec();
    let rows: Vec<Vec<String>> = t
        .columns
        .iter()
        .map(|c| {
            let refs: Vec<String> = t
                .foreign_keys
                .iter()
                .filter(|f| f.column == c.name)
                .map(|f| format!("{}.{}", f.references_table, f.references_column))
                .collect();
            vec![
                c.name.clone(),
                c.data_type.clone(),
                if c.primary_key { "PK" } else { "" }.to_string(),
                refs.join(", "),
            ]
        })
        .collect();
    out.push_str(&render_table(&headers, &rows));
    if !t.indexes.is_empty() {
        out.push_str(if quiet { "\n" } else { "\nIndexes:\n" });
        let headers: Vec<String> = ["index", "columns", "unique", "method"]
            .map(String::from)
            .to_vec();
        let rows: Vec<Vec<String>> = t
            .indexes
            .iter()
            .map(|i| {
                vec![
                    i.name.clone(),
                    i.columns.join(", "),
                    if i.unique { "yes" } else { "" }.to_string(),
                    i.method.clone().unwrap_or_default(),
                ]
            })
            .collect();
        out.push_str(&render_table(&headers, &rows));
    }
    if !t.referenced_by.is_empty() {
        out.push_str(if quiet { "\n" } else { "\nReferenced by:\n" });
        let headers: Vec<String> = ["table", "column", "references"].map(String::from).to_vec();
        let rows: Vec<Vec<String>> = t
            .referenced_by
            .iter()
            .map(|r| {
                vec![
                    r.table.clone(),
                    r.column.clone(),
                    format!("{}.{}", t.name, r.references_column),
                ]
            })
            .collect();
        out.push_str(&render_table(&headers, &rows));
    }
    out
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string_pretty(value)
        .map(|s| s + "\n")
        .map_err(|e| e.to_string())
}

/// Titik masuk `tabular schema …`.
pub fn run_schema(rest: &[String]) -> Result<(), String> {
    let a = parse_args(rest, SCHEMA_FLAGS, SCHEMA_USAGE)?;
    if a.help {
        print!("{SCHEMA_USAGE}");
        return Ok(());
    }
    if let Some(extra) = a.positional.first() {
        return Err(format!("unexpected argument {extra:?}\n\n{SCHEMA_USAGE}"));
    }
    let conn = a
        .conn
        .clone()
        .ok_or_else(|| format!("--conn is required\n\n{SCHEMA_USAGE}"))?;
    let json = match a.format.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("table") => false,
        Some("json") => true,
        Some(other) => return Err(format!("unknown --format {other:?}; use table or json")),
    };
    if a.ddl && a.table.is_none() {
        return Err(format!("--ddl needs --table\n\n{SCHEMA_USAGE}"));
    }
    if a.databases && a.table.is_some() {
        return Err("use either --databases or --table".to_string());
    }
    let timeout = a.timeout.unwrap_or(QUERY_DEFAULT_TIMEOUT_SECS);
    let output = block_on_cli(async {
        let session = open_session(QUERY_DEFAULT_LIMIT, timeout).await?;
        let audit = Audit {
            session: &session,
            command: "schema",
            started: Instant::now(),
        };
        let target = resolve_connection(&session, &conn).await?;
        let id = target.summary.id;
        let db = a.db.as_deref();
        let res: Result<String, String> = async {
            let err = |e: super::core::AgentError| e.to_string();
            if a.refresh {
                session.refresh_schema_cache(id).await.map_err(err)?;
            }
            if a.databases {
                let dbs = session.list_databases(id).await.map_err(err)?;
                return if json {
                    to_json(&dbs)
                } else {
                    Ok(dbs.iter().map(|d| format!("{d}\n")).collect())
                };
            }
            if let Some(table) = a.table.as_deref() {
                if a.ddl {
                    let ddl = session.table_ddl(id, db, table).await.map_err(err)?;
                    return if json {
                        to_json(&ddl)
                    } else {
                        Ok(format!("{}\n", ddl.ddl.trim_end()))
                    };
                }
                let detail = session.describe_table(id, db, table).await.map_err(err)?;
                return if json {
                    to_json(&detail)
                } else {
                    Ok(render_table_detail(&detail, a.quiet))
                };
            }
            let list = session
                .list_tables(id, db, a.filter.as_deref(), Some(2000))
                .await
                .map_err(err)?;
            if json {
                return to_json(&list);
            }
            let rows: Vec<Vec<String>> = list
                .tables
                .iter()
                .map(|t| vec![t.name.clone(), t.kind.clone()])
                .collect();
            let mut text = render_table(&["name".to_string(), "type".to_string()], &rows);
            if !a.quiet {
                text.push_str(&format!(
                    "({} of {} in {}{})\n",
                    list.tables.len(),
                    list.total,
                    list.database,
                    if list.truncated { ", truncated" } else { "" }
                ));
            }
            Ok(text)
        }
        .await;
        let (outcome, detail) = match &res {
            Ok(_) => ("ok", a.table.clone().unwrap_or_default()),
            Err(e) => ("error", e.clone()),
        };
        audit.log(Some(id), None, None, outcome, detail).await;
        res
    })?;
    write_stdout(output.as_bytes())
}

// ── tabular export ─────────────────────────────────────────────────────────

/// Titik masuk `tabular export …`.
pub fn run_export(rest: &[String]) -> Result<(), String> {
    let a = parse_args(rest, EXPORT_FLAGS, EXPORT_USAGE)?;
    if a.help {
        print!("{EXPORT_USAGE}");
        return Ok(());
    }
    let conn = a
        .conn
        .clone()
        .ok_or_else(|| format!("--conn is required\n\n{EXPORT_USAGE}"))?;
    let out = a
        .out
        .clone()
        .ok_or_else(|| format!("--out is required (use `-` for stdout)\n\n{EXPORT_USAGE}"))?;
    let format = resolve_export_format(a.format.as_deref(), &out)?;
    let to_stdout = out == "-";
    if to_stdout && !format.is_text() {
        return Err(format!(
            "{} is a binary format; write it to a file with --out",
            format.label()
        ));
    }
    if !to_stdout && Path::new(&out).exists() && !a.force {
        return Err(format!("{out} already exists; add --force to overwrite it"));
    }
    let sql = if a.table.is_some() {
        if a.sql.is_some() || a.file.is_some() || a.stdin || !a.positional.is_empty() {
            return Err("use either --table or a query (--sql, --file, stdin)".to_string());
        }
        None
    } else {
        Some(read_sql(&a, std::io::stdin().is_terminal(), EXPORT_USAGE)?)
    };
    let limit = a.limit.unwrap_or(EXPORT_DEFAULT_LIMIT);
    let timeout = a.timeout.unwrap_or(EXPORT_DEFAULT_TIMEOUT_SECS);
    let quiet = a.quiet;

    let (result, db_type, table_name) = block_on_cli(async {
        let session = open_session(limit, timeout).await?;
        let audit = Audit {
            session: &session,
            command: "export",
            started: Instant::now(),
        };
        let target = resolve_connection(&session, &conn).await?;
        let db_type = database_type(&target.summary.kind);
        let db = a.db.as_deref();
        let (sql, table_name) = match (&sql, a.table.as_deref()) {
            (Some(sql), _) => (sql.clone(), a.table_name.clone()),
            (None, Some(table)) => {
                let Some(dt) = db_type.as_ref() else {
                    return Err(format!(
                        "connection \"{}\" ({}) does not support --table",
                        target.summary.name, target.summary.kind
                    ));
                };
                let id = target.summary.id;
                // Nama persis dari cache (muat ulang sekali bila belum ada).
                let detail = match session.describe_table(id, db, table).await {
                    Ok(d) => d,
                    Err(_) => {
                        session
                            .refresh_schema_cache(id)
                            .await
                            .map_err(|e| e.to_string())?;
                        session
                            .describe_table(id, db, table)
                            .await
                            .map_err(|e| e.to_string())?
                    }
                };
                (
                    sample_sql(dt, &detail.name, limit),
                    a.table_name.clone().or(Some(detail.name)),
                )
            }
            (None, None) => return Err("no query given".to_string()),
        };
        let result = execute_checked(&session, &audit, &target, db, &sql, true, quiet).await?;
        Ok((result, db_type, table_name))
    })?;

    let data = TableData::new(result.columns.clone(), result.rows.clone());
    let opts = ExportOptions {
        table_name: table_name.unwrap_or_default(),
        insert_limits: match &db_type {
            Some(dt) => InsertLimits::default().for_engine(dt),
            None => InsertLimits::default(),
        },
        db_type,
        ..ExportOptions::default()
    };
    if to_stdout {
        let (bytes, _) = formats::render(format, &data, &opts)?;
        write_stdout(&bytes)?;
    } else {
        let outcome = formats::write_file(Path::new(&out), format, &data, &opts)?;
        if !quiet {
            eprintln!(
                "Exported {} row{} to {} ({}, {} bytes)",
                outcome.rows,
                if outcome.rows == 1 { "" } else { "s" },
                outcome.path.display(),
                format.label(),
                outcome.bytes_written
            );
        }
    }
    for n in notices(&result, limit) {
        eprintln!("warning: {n}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::access::AccessLevel;
    use super::super::core::ConnectionSummary;
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn conn(id: i64, name: &str, folder: Option<&str>) -> AgentConnection {
        AgentConnection {
            summary: ConnectionSummary {
                id,
                name: name.to_string(),
                kind: "PostgreSQL".to_string(),
                host: "localhost".to_string(),
                port: "5432".to_string(),
                database: "app".to_string(),
                folder: folder.map(str::to_string),
                supports_query: true,
            },
            access: AccessLevel::ReadOnly,
            writes_allowed: false,
            environment: None,
        }
    }

    #[test]
    fn parses_flags_inline_values_and_positional_sql() {
        let a = parse_args(
            &args(&[
                "--conn",
                "SuperHub",
                "SELECT count(*) FROM notifications",
                "--format=json",
                "--limit",
                "5",
                "-q",
            ]),
            QUERY_FLAGS,
            QUERY_USAGE,
        )
        .unwrap();
        assert_eq!(a.conn.as_deref(), Some("SuperHub"));
        assert_eq!(a.format.as_deref(), Some("json"));
        assert_eq!(a.limit, Some(5));
        assert!(a.quiet);
        assert_eq!(a.positional, vec!["SELECT count(*) FROM notifications"]);
    }

    #[test]
    fn sql_starting_with_comment_is_positional() {
        let a = parse_args(
            &args(&["--conn", "1", "-- daily\nSELECT 1"]),
            QUERY_FLAGS,
            QUERY_USAGE,
        )
        .unwrap();
        assert_eq!(a.positional, vec!["-- daily\nSELECT 1"]);
    }

    #[test]
    fn rejects_unknown_repeated_and_misplaced_flags() {
        assert!(parse_args(&args(&["--yes"]), QUERY_FLAGS, QUERY_USAGE).is_err());
        assert!(
            parse_args(
                &args(&["--conn", "a", "--conn", "b"]),
                QUERY_FLAGS,
                QUERY_USAGE
            )
            .is_err()
        );
        // `--out` hanya untuk export.
        assert!(parse_args(&args(&["--out", "x.csv"]), QUERY_FLAGS, QUERY_USAGE).is_err());
        assert!(parse_args(&args(&["--limit", "0"]), QUERY_FLAGS, QUERY_USAGE).is_err());
        assert!(parse_args(&args(&["--conn"]), QUERY_FLAGS, QUERY_USAGE).is_err());
        assert!(parse_args(&args(&["--quiet=1"]), QUERY_FLAGS, QUERY_USAGE).is_err());
    }

    #[test]
    fn sql_must_come_from_exactly_one_source() {
        let mut a = Args {
            sql: Some("SELECT 1".into()),
            ..Args::default()
        };
        assert_eq!(read_sql(&a, true, "").unwrap(), "SELECT 1");
        a.positional = vec!["SELECT 2".into()];
        assert!(read_sql(&a, true, "").is_err());
        let none = Args::default();
        assert!(read_sql(&none, true, "").is_err());
        let blank = Args {
            sql: Some("  ".into()),
            ..Args::default()
        };
        assert!(read_sql(&blank, true, "").is_err());
    }

    #[test]
    fn picks_connection_by_id_name_folder_and_reports_ambiguity() {
        let list = vec![
            conn(1, "SuperHub", Some("Prod")),
            conn(2, "SuperHub", Some("Staging")),
            conn(3, "Voltunes Breeding - ITB", None),
        ];
        assert_eq!(pick_connection(&list, "3").unwrap().summary.id, 3);
        assert_eq!(
            pick_connection(&list, "Staging/SuperHub")
                .unwrap()
                .summary
                .id,
            2
        );
        assert_eq!(
            pick_connection(&list, "voltunes breeding - itb")
                .unwrap()
                .summary
                .id,
            3
        );
        assert_eq!(pick_connection(&list, "breeding").unwrap().summary.id, 3);
        let err = pick_connection(&list, "SuperHub").unwrap_err();
        assert!(err.contains("Prod/SuperHub") && err.contains("Staging/SuperHub"));
        assert!(pick_connection(&list, "missing").is_err());
        // Id yang tidak terlihat (diblokir) tidak boleh cocok.
        assert!(pick_connection(&list, "99").is_err());
    }

    #[test]
    fn formats_resolve_from_flag_and_extension() {
        assert_eq!(parse_query_format("table").unwrap(), OutputFormat::Table);
        assert_eq!(
            parse_query_format("JSON").unwrap(),
            OutputFormat::File(ExportFormat::Json)
        );
        assert!(parse_query_format("xlsx").is_err());
        assert_eq!(
            resolve_export_format(None, "out/report.parquet").unwrap(),
            ExportFormat::Parquet
        );
        assert_eq!(resolve_export_format(None, "-").unwrap(), ExportFormat::Csv);
        assert_eq!(
            resolve_export_format(Some("sql"), "x.txt").unwrap(),
            ExportFormat::SqlInsert
        );
        assert!(resolve_export_format(None, "noext").is_err());
    }

    fn result(columns: &[&str], rows: Vec<Vec<String>>) -> AgentQueryResult {
        AgentQueryResult {
            connection_id: 1,
            database: None,
            columns: columns.iter().map(|s| s.to_string()).collect(),
            row_count: rows.len(),
            rows,
            truncated: false,
            execution_ms: 3,
            warnings: Vec::new(),
            affected_rows: None,
        }
    }

    #[test]
    fn null_cells_stay_distinct_from_text_null() {
        let null = crate::models::structs::NULL_CELL.to_string();
        let r = result(
            &["id", "note"],
            vec![
                vec!["1".into(), null.clone()],
                vec!["2".into(), "NULL".into()],
            ],
        );
        let (json, _) =
            render_query_output(&r, OutputFormat::File(ExportFormat::Json), true).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v[0]["note"].is_null());
        assert_eq!(v[1]["note"], "NULL");
        let (csv, _) =
            render_query_output(&r, OutputFormat::File(ExportFormat::Csv), true).unwrap();
        assert!(!csv.contains('\0'), "internal NULL marker leaked: {csv:?}");
        let (table, _) = render_query_output(&r, OutputFormat::Table, false).unwrap();
        assert!(table.contains("| 1  | NULL |"));
        assert!(table.ends_with("(2 rows, 3 ms)\n"));
    }

    #[test]
    fn table_cells_are_flattened_and_capped() {
        let long = "x".repeat(200);
        let t = render_table(&["a".into()], &[vec!["line1\nline2".into()], vec![long]]);
        assert!(t.contains("line1\\nline2"));
        assert!(t.lines().all(|l| l.chars().count() <= TABLE_CELL_WIDTH + 4));
    }

    #[test]
    fn write_results_report_affected_rows() {
        let mut r = result(&[], Vec::new());
        r.affected_rows = Some(4);
        let (table, _) = render_query_output(&r, OutputFormat::Table, false).unwrap();
        assert_eq!(table, "4 row(s) affected\n");
        let (json, _) =
            render_query_output(&r, OutputFormat::File(ExportFormat::Json), false).unwrap();
        assert_eq!(json.trim(), r#"{"affected_rows":4}"#);
        let (csv, note) =
            render_query_output(&r, OutputFormat::File(ExportFormat::Csv), false).unwrap();
        assert!(csv.is_empty());
        assert_eq!(note.as_deref(), Some("4 row(s) affected"));
    }

    #[test]
    fn truncation_notice_replaces_agent_wording() {
        let mut r = result(&["a"], vec![vec!["1".into()]]);
        r.truncated = true;
        r.warnings
            .push("result truncated to 1 rows / 500 chars per cell".into());
        let n = notices(&r, 1);
        assert_eq!(n.len(), 1);
        assert!(n[0].contains("--limit"));
    }

    async fn run(
        session: &HeadlessSession,
        sql: &str,
        reads_only: bool,
    ) -> Result<AgentQueryResult, String> {
        let audit = Audit {
            session,
            command: "query",
            started: Instant::now(),
        };
        let target = resolve_connection(session, "shop").await?;
        execute_checked(session, &audit, &target, None, sql, reads_only, true).await
    }

    async fn set_level(session: &HeadlessSession, level: AccessLevel) {
        let acc = access::ConnectionAccess {
            level,
            allowed_clients: None,
        };
        access::save(session.cache_pool(), 1, &acc)
            .await
            .expect("save access");
    }

    async fn activity(session: &HeadlessSession) -> Vec<(String, String)> {
        sqlx::query_as("SELECT name, outcome FROM agent_activity WHERE client = ? ORDER BY id")
            .bind(CLIENT)
            .fetch_all(session.cache_pool())
            .await
            .expect("activity")
    }

    #[tokio::test]
    async fn access_level_and_safety_mode_gate_writes() {
        let (session, dir) = super::super::mcp::tests::sqlite_fixture().await;

        // Bawaan read-only: baca jalan, tulis ditolak tanpa menyentuh data.
        let read = run(&session, "SELECT name FROM customers ORDER BY id", false)
            .await
            .expect("read");
        assert_eq!(
            read.rows,
            vec![vec!["Ana".to_string()], vec!["Budi".to_string()]]
        );
        let err = run(
            &session,
            "UPDATE orders SET status = 'x' WHERE id = 1",
            false,
        )
        .await
        .unwrap_err();
        assert!(err.starts_with("refused:"), "{err}");

        // Level Edit: DML langsung jalan.
        set_level(&session, AccessLevel::Edit).await;
        let write = run(
            &session,
            "UPDATE orders SET status = 'shipped' WHERE id = 1",
            false,
        )
        .await
        .expect("write allowed at Edit");
        assert!(write.columns.is_empty());

        // Export tetap hanya baca, apa pun level aksesnya.
        let err = run(&session, "DELETE FROM orders WHERE id = 2", true)
            .await
            .unwrap_err();
        assert!(err.contains("only runs statements that read data"), "{err}");

        // Safety mode Read-only koneksi menang atas level akses agent.
        crate::connection_safety::set(
            session.cache_pool(),
            1,
            Some(crate::connection_safety::SafetyMode::ReadOnly),
        )
        .await
        .expect("safety mode");
        let err = run(
            &session,
            "UPDATE orders SET status = 'y' WHERE id = 1",
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("read-only"), "{err}");

        // Koneksi yang diblokir tidak terlihat oleh CLI.
        set_level(&session, AccessLevel::Blocked).await;
        assert!(run(&session, "SELECT 1", false).await.is_err());

        // Koneksi Blocked tidak tercatat (tidak terlihat); entri terakhir
        // adalah SELECT pemeriksaan di `run_status`.
        let status = run_status(&session).await;
        assert_eq!(status, "shipped", "only the allowed write changed data");
        let log = activity(&session).await;
        let outcomes: Vec<&str> = log.iter().map(|(_, o)| o.as_str()).collect();
        assert_eq!(
            outcomes,
            ["ok", "refused", "ok", "refused", "refused", "ok"]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    async fn run_status(session: &HeadlessSession) -> String {
        set_level(session, AccessLevel::ReadOnly).await;
        let r = run(session, "SELECT status FROM orders WHERE id = 1", false)
            .await
            .expect("status");
        r.rows[0][0].clone()
    }

    #[tokio::test]
    async fn write_needing_approval_fails_fast_without_the_app() {
        let (session, dir) = super::super::mcp::tests::sqlite_fixture().await;
        set_level(&session, AccessLevel::Ask).await;
        let started = Instant::now();
        let err = run(
            &session,
            "UPDATE orders SET status = 'z' WHERE id = 1",
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("Tabular is not running"), "{err}");
        assert!(started.elapsed() < GUI_PICKUP + Duration::from_secs(5));
        let (status,): (String,) =
            sqlx::query_as("SELECT status FROM agent_approvals ORDER BY id DESC LIMIT 1")
                .fetch_one(session.cache_pool())
                .await
                .expect("approval row");
        assert_eq!(status, "expired");
        let _ = std::fs::remove_dir_all(dir);
    }
}
