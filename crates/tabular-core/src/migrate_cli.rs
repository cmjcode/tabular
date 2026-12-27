//! Subcommand `tabular migrate status|up|down`: migrasi project dari
//! terminal atau CI. Memakai koneksi tersimpan, level akses klien
//! `tabular-cli` dan mode Safety koneksi seperti `tabular query`.
//! Headless: tidak menyentuh `window_egui`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use sqlx::SqlitePool;

use crate::agent::access::{self, AccessLevel, ActivityEntry};
use crate::agent::query_cli::{CLIENT, block_on_cli, pick_connection, render_table};
use crate::connection_env::Environment;
use crate::connection_safety::SafetyMode;
use crate::data_transfer::catalog::Endpoint;
use crate::migrations::run::{self, Direction, RunPlan};
use crate::migrations::{self, MigrationState, StatusReport};

pub const USAGE: &str = "\
USAGE:
  tabular migrate status --connection <name|id> [--project <name|id>] [--database <db>] [--json] [--check]
  tabular migrate up     --connection <name|id> [--project <name|id>] [--database <db>] [--to <version>] [--yes]
  tabular migrate down   --connection <name|id> [--project <name|id>] [--database <db>] [--steps <n>] [--yes]

Migrations are the numbered files in <query folder>/<project>/Migrations
(000001_name.up.sql and 000001_name.down.sql). Applied versions are stored in the
table tabular_schema_migrations in the target database.

OPTIONS:
  --to <version>   apply pending migrations up to this version (default: all)
  --steps <n>      number of migrations to roll back (default: 1)
  --yes            required for `up` and `down`: confirms the schema change
  --check          with `status`: exit code 1 when a migration is pending (for CI)
  --json           with `status`: print JSON

`up` and `down` need the Agent access level for tabular-cli on the connection
(Settings > Agent Access), because migrations run DDL without an approval step.
A Read-only Safety mode always refuses. Every `up` and `down` is recorded in the
agent Activity Log.
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Status,
    Up,
    Down,
}

impl Command {
    fn name(self) -> &'static str {
        match self {
            Command::Status => "status",
            Command::Up => "up",
            Command::Down => "down",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    command: Command,
    connection: String,
    project: Option<String>,
    database: Option<String>,
    to: Option<u64>,
    steps: usize,
    yes: bool,
    json: bool,
    check: bool,
}

fn arg_value(rest: &[String], i: &mut usize, name: &str) -> Result<String, String> {
    *i += 1;
    rest.get(*i)
        .cloned()
        .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
}

fn parse(rest: &[String]) -> Result<Options, String> {
    let command = match rest.first().map(String::as_str) {
        Some("status") => Command::Status,
        Some("up") => Command::Up,
        Some("down") => Command::Down,
        Some(other) => {
            return Err(format!(
                "unknown `tabular migrate` command: {other}\n\n{USAGE}"
            ));
        }
        None => return Err(USAGE.to_string()),
    };
    let mut o = Options {
        command,
        connection: String::new(),
        project: None,
        database: None,
        to: None,
        steps: 1,
        yes: false,
        json: false,
        check: false,
    };
    let mut i = 1;
    while i < rest.len() {
        match rest[i].as_str() {
            "--connection" | "--conn" => o.connection = arg_value(rest, &mut i, "--connection")?,
            "--project" => o.project = Some(arg_value(rest, &mut i, "--project")?),
            "--database" | "--db" => o.database = Some(arg_value(rest, &mut i, "--database")?),
            "--to" if command == Command::Up => {
                let v = arg_value(rest, &mut i, "--to")?;
                o.to = Some(
                    v.parse()
                        .map_err(|_| format!("--to needs a version number, got {v:?}"))?,
                );
            }
            "--steps" if command == Command::Down => {
                let v = arg_value(rest, &mut i, "--steps")?;
                o.steps = v
                    .parse()
                    .ok()
                    .filter(|n: &usize| *n > 0)
                    .ok_or_else(|| format!("--steps needs a positive number, got {v:?}"))?;
            }
            "--yes" | "-y" if command != Command::Status => o.yes = true,
            "--json" if command == Command::Status => o.json = true,
            "--check" if command == Command::Status => o.check = true,
            other => return Err(format!("unknown option: {other}\n\n{USAGE}")),
        }
        i += 1;
    }
    if o.connection.trim().is_empty() {
        return Err(format!("--connection is required\n\n{USAGE}"));
    }
    Ok(o)
}

/// Titik masuk `tabular migrate …`.
pub fn run(rest: &[String]) -> Result<(), String> {
    if matches!(
        rest.first().map(String::as_str),
        Some("--help") | Some("-h") | None
    ) {
        print!("{USAGE}");
        return Ok(());
    }
    let o = parse(rest)?;
    let dir = folder(o.project.as_deref())?;
    block_on_cli(execute(o, dir))
}

/// Folder migrasi project (atau `<query root>/Migrations` tanpa project).
fn folder(project: Option<&str>) -> Result<PathBuf, String> {
    let query_root = crate::directory::get_query_dir();
    let Some(key) = project else {
        return Ok(migrations::migrations_root(&query_root, None));
    };
    let all = crate::project::projects();
    let p = crate::project::find_project(&all, key)
        .ok_or_else(|| format!("project '{key}' not found"))?;
    Ok(migrations::migrations_root(
        &query_root,
        Some(&p.query_folder),
    ))
}

fn status_table(report: &StatusReport) -> String {
    let headers: Vec<String> = ["Version", "Name", "State", "Applied at", "Note"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let rows: Vec<Vec<String>> = report
        .rows
        .iter()
        .map(|r| {
            let (state, at) = match &r.state {
                MigrationState::Pending => ("Pending", ""),
                MigrationState::Applied { at } => ("Applied", at.as_str()),
                MigrationState::Dirty => ("Failed (partially applied)", ""),
                MigrationState::ChecksumMismatch { at } => ("Changed after apply", at.as_str()),
                MigrationState::MissingFile { at } => ("Missing file", at.as_str()),
            };
            vec![
                format!("{:06}", r.version),
                r.name.clone(),
                state.to_string(),
                at.to_string(),
                r.note.clone().unwrap_or_default(),
            ]
        })
        .collect();
    render_table(&headers, &rows)
}

async fn execute(o: Options, dir: PathBuf) -> Result<(), String> {
    let pool = crate::agent::core::open_cache_pool()
        .await
        .map_err(|e| e.to_string())?;
    execute_in(&pool, &o, &dir).await
}

/// Mode Safety koneksi `id`. Gagal membaca pengaturan = tolak (fail closed),
/// bukan jatuh ke Standard.
fn safety_mode_for(
    id: i64,
    name: &str,
    modes: Result<HashMap<i64, SafetyMode>, String>,
    envs: Result<HashMap<i64, Environment>, String>,
) -> Result<SafetyMode, String> {
    let explicit = modes
        .map_err(|e| format!("refused: cannot read the Safety mode of \"{name}\": {e}"))?
        .get(&id)
        .copied();
    let explicit_env = envs
        .map_err(|e| format!("refused: cannot read the environment of \"{name}\": {e}"))?
        .get(&id)
        .copied();
    let env = crate::connection_env::effective(explicit_env, name);
    Ok(crate::connection_safety::effective(explicit, env))
}

/// Jalankan perintah dan catat `up`/`down` di Activity Log agent (klien
/// `tabular-cli`): ditolak, gagal, atau selesai.
async fn execute_in(pool: &SqlitePool, o: &Options, dir: &Path) -> Result<(), String> {
    let started = Instant::now();
    let mut connection_id = None;
    let result = run_command(pool, o, dir, &mut connection_id).await;
    if o.command != Command::Status {
        let (outcome, detail) = match &result {
            Ok(summary) => ("ok", summary.clone()),
            Err(e) if e.starts_with("refused") => ("refused", e.clone()),
            Err(e) => ("error", e.clone()),
        };
        let entry = ActivityEntry {
            client: CLIENT.to_string(),
            category: "cli".to_string(),
            name: format!("migrate {}", o.command.name()),
            connection_id,
            statement_digest: None,
            statement_kind: Some("ddl".to_string()),
            outcome: outcome.to_string(),
            duration_ms: started.elapsed().as_millis() as i64,
            detail,
        };
        if let Err(e) = access::log_activity(pool, &entry).await {
            log::warn!("[CLI] cannot write activity log: {e}");
        }
    }
    result.map(|_| ())
}

/// Isi perintah; `Ok` berisi ringkasan untuk Activity Log.
async fn run_command(
    pool: &SqlitePool,
    o: &Options,
    dir: &Path,
    connection_id: &mut Option<i64>,
) -> Result<String, String> {
    let session = crate::agent::core::HeadlessSession::new(pool.clone());
    let list = session
        .list_connections_for(CLIENT)
        .await
        .map_err(|e| e.to_string())?;
    let conn = pick_connection(&list, &o.connection)?.clone();
    let id = conn.summary.id;
    *connection_id = Some(id);
    let config = crate::connection::pool::load_connection_by_id(id, pool)
        .await
        .ok_or_else(|| format!("connection {id} not found"))?;
    if !crate::data_transfer::catalog::supports_sql(&config.connection_type) {
        return Err(format!(
            "connection \"{}\" ({}) does not support SQL migrations",
            conn.summary.name, conn.summary.kind
        ));
    }
    let mode = safety_mode_for(
        id,
        &conn.summary.name,
        crate::connection_safety::load_all(pool)
            .await
            .map_err(|e| e.to_string()),
        crate::connection_env::load_all(pool)
            .await
            .map_err(|e| e.to_string()),
    )?;
    let database = run::effective_database(o.database.as_deref(), &config.database);
    let ep = Endpoint::new(config, None, database).connect().await?;

    if o.command == Command::Status {
        let report = run::load_status(&ep, dir).await?;
        if o.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        } else {
            println!("Migrations in {}", dir.display());
            print!("{}", status_table(&report));
            if let Some(b) = &report.blocking {
                println!("\n{b}");
            }
        }
        let pending = report.pending_count();
        if o.check && pending > 0 {
            return Err(format!("{pending} pending migrations"));
        }
        if o.check
            && let Some(b) = report.blocking
        {
            return Err(b);
        }
        return Ok(String::new());
    }

    // Menulis: butuh level akses Agent (DDL tanpa persetujuan di aplikasi).
    if conn.access != AccessLevel::Agent {
        return Err(format!(
            "refused: `tabular migrate {}` runs DDL, which needs the Agent access level for {CLIENT} on \"{}\" (now {:?}). \
             Change it in Settings > Agent Access, or apply from the Migrations tab.",
            o.command.name(),
            conn.summary.name,
            conn.access
        ));
    }
    let plan: RunPlan = match o.command {
        Command::Up => run::plan_up(&ep, dir, o.to, mode).await?,
        _ => run::plan_down(&ep, dir, o.steps, mode).await?,
    };
    if plan.versions.is_empty() {
        println!("Nothing to do.");
        return Ok("nothing to do".to_string());
    }
    if let Some(reason) = &plan.preflight.blocked {
        return Err(format!("refused: {reason}"));
    }
    let versions: Vec<String> = plan.versions.iter().map(|v| format!("{v:06}")).collect();
    // Setiap up/down butuh --yes, termasuk di Production.
    if !o.yes {
        let mut reasons: Vec<String> = plan
            .preflight
            .confirmations
            .iter()
            .map(|(t, r)| format!("  {t}: {r}"))
            .collect();
        reasons.insert(
            0,
            format!(
                "  {} migrations on {}: {}",
                plan.versions.len(),
                ep.label(),
                versions.join(", ")
            ),
        );
        return Err(format!(
            "refused: `tabular migrate {}` changes the database schema; rerun with --yes to confirm:\n{}",
            o.command.name(),
            reasons.join("\n")
        ));
    }
    println!(
        "{} {} on {} ({} statements): {}",
        if plan.direction == Direction::Up {
            "Applying"
        } else {
            "Rolling back"
        },
        plan.versions.len(),
        ep.label(),
        plan.statements,
        versions.join(", ")
    );
    // `--yes` adalah persetujuan untuk seluruh rencana ini; `execute` tetap
    // menilai ulang status, isi file dan mode Safety.
    let cancel = AtomicBool::new(false);
    let report = run::execute(&ep, dir, &plan, mode, true, &cancel).await?;
    let summary = report.summary(plan.direction);
    println!("{summary}");
    match report.failed {
        Some(_) => Err(format!("a migration failed: {summary}")),
        None => Ok(summary),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_up_with_target() {
        let o = parse(&args(&[
            "up",
            "--connection",
            "shop-dev",
            "--project",
            "Shop",
            "--to",
            "12",
            "--yes",
        ]))
        .expect("parse");
        assert_eq!(o.command, Command::Up);
        assert_eq!(o.connection, "shop-dev");
        assert_eq!(o.project.as_deref(), Some("Shop"));
        assert_eq!(o.to, Some(12));
        assert!(o.yes);
        assert!(parse(&args(&["up", "--connection", "x", "--to", "abc"])).is_err());
        assert!(
            parse(&args(&["up", "--to", "3"])).is_err(),
            "connection required"
        );
    }

    #[test]
    fn down_requires_steps_default_one() {
        let o = parse(&args(&["down", "--conn", "7"])).expect("parse");
        assert_eq!(o.command, Command::Down);
        assert_eq!(o.steps, 1);
        let o = parse(&args(&["down", "--conn", "7", "--steps", "3"])).expect("parse");
        assert_eq!(o.steps, 3);
        assert!(parse(&args(&["down", "--conn", "7", "--steps", "0"])).is_err());
        // --to hanya untuk up; --steps hanya untuk down.
        assert!(parse(&args(&["down", "--conn", "7", "--to", "2"])).is_err());
        assert!(parse(&args(&["up", "--conn", "7", "--steps", "2"])).is_err());
    }

    #[test]
    fn unknown_subcommand_is_error() {
        let err = parse(&args(&["sideways", "--conn", "x"])).expect_err("unknown");
        assert!(err.contains("unknown `tabular migrate` command"), "{err}");
        assert!(parse(&args(&["status", "--conn", "x", "--bogus"])).is_err());
        let o = parse(&args(&["status", "--conn", "x", "--check", "--json"])).expect("status");
        assert!(o.check && o.json);
    }

    #[test]
    fn unreadable_safety_settings_fail_closed() {
        let ok = |m: &[(i64, SafetyMode)]| Ok(m.iter().copied().collect());
        let no_env = || Ok(HashMap::new());
        assert_eq!(
            safety_mode_for(1, "dev", ok(&[(1, SafetyMode::ReadOnly)]), no_env()),
            Ok(SafetyMode::ReadOnly)
        );
        assert_eq!(
            safety_mode_for(1, "Production DB", ok(&[]), no_env()),
            Ok(SafetyMode::ConfirmWrites)
        );
        let err = safety_mode_for(1, "dev", Err("disk I/O error".into()), no_env())
            .expect_err("fails closed");
        assert!(err.starts_with("refused"), "{err}");
        assert!(err.contains("disk I/O error"), "{err}");
        assert!(safety_mode_for(1, "dev", ok(&[]), Err("locked".into())).is_err());
    }

    fn opts(command: Command, yes: bool) -> Options {
        Options {
            command,
            connection: "shop".into(),
            project: None,
            database: None,
            to: None,
            steps: 1,
            yes,
            json: false,
            check: false,
        }
    }

    #[tokio::test]
    async fn up_needs_agent_level_and_yes_and_is_logged() {
        let (session, dir) = crate::agent::mcp::tests::sqlite_fixture().await;
        let pool = session.cache_pool().clone();
        let mig = dir.join("Migrations");
        std::fs::create_dir_all(&mig).expect("dir");
        std::fs::write(
            mig.join("000001_notes.up.sql"),
            "CREATE TABLE notes (id INTEGER);\n",
        )
        .expect("file");
        // Level bawaan Read only: ditolak.
        let err = execute_in(&pool, &opts(Command::Up, true), &mig)
            .await
            .expect_err("read only");
        assert!(err.contains("Agent access level"), "{err}");
        access::save(
            &pool,
            1,
            &access::ConnectionAccess {
                level: AccessLevel::Agent,
                allowed_clients: None,
            },
        )
        .await
        .expect("level");
        // Standard mode tanpa --yes: tetap ditolak.
        let err = execute_in(&pool, &opts(Command::Up, false), &mig)
            .await
            .expect_err("needs --yes");
        assert!(err.contains("--yes"), "{err}");
        assert!(err.contains("000001"), "{err}");
        execute_in(&pool, &opts(Command::Up, true), &mig)
            .await
            .expect("applied");
        let rows: Vec<(String, String, Option<i64>)> = sqlx::query_as(
            "SELECT name, outcome, connection_id FROM agent_activity WHERE client = ? ORDER BY id",
        )
        .bind(CLIENT)
        .fetch_all(&pool)
        .await
        .expect("activity");
        assert_eq!(
            rows,
            vec![
                ("migrate up".to_string(), "refused".to_string(), Some(1)),
                ("migrate up".to_string(), "refused".to_string(), Some(1)),
                ("migrate up".to_string(), "ok".to_string(), Some(1)),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
