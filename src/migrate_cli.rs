//! Subcommand `tabular migrate status|up|down`: migrasi project dari
//! terminal atau CI. Memakai koneksi tersimpan, level akses klien
//! `tabular-cli` dan mode Safety koneksi seperti `tabular query`.
//! Headless: tidak menyentuh `window_egui`.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use crate::agent::access::AccessLevel;
use crate::agent::query_cli::{CLIENT, block_on_cli, pick_connection, render_table};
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
  --yes            confirm writes that the connection's Safety mode asks about
  --check          with `status`: exit code 1 when a migration is pending (for CI)
  --json           with `status`: print JSON

`up` and `down` need the Agent access level for tabular-cli on the connection
(Settings > Agent Access), because migrations run DDL without an approval step.
A Read-only Safety mode always refuses.
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Status,
    Up,
    Down,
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
    let session = crate::agent::core::HeadlessSession::new(pool.clone());
    let list = session
        .list_connections_for(CLIENT)
        .await
        .map_err(|e| e.to_string())?;
    let conn = pick_connection(&list, &o.connection)?.clone();
    let id = conn.summary.id;
    let config = crate::connection::pool::load_connection_by_id(id, &pool)
        .await
        .ok_or_else(|| format!("connection {id} not found"))?;
    if !crate::data_transfer::catalog::supports_sql(&config.connection_type) {
        return Err(format!(
            "connection \"{}\" ({}) does not support SQL migrations",
            conn.summary.name, conn.summary.kind
        ));
    }
    let explicit_mode = crate::connection_safety::load_all(&pool)
        .await
        .ok()
        .and_then(|m| m.get(&id).copied());
    let explicit_env = crate::connection_env::load_all(&pool)
        .await
        .ok()
        .and_then(|m| m.get(&id).copied());
    let env = crate::connection_env::effective(explicit_env, &conn.summary.name);
    let mode = crate::connection_safety::effective(explicit_mode, env);
    let ep = Endpoint::new(config, None, o.database.clone())
        .connect()
        .await?;

    if o.command == Command::Status {
        let report = run::load_status(&ep, &dir).await?;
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
        return Ok(());
    }

    // Menulis: butuh level akses Agent (DDL tanpa persetujuan di aplikasi).
    if conn.access != AccessLevel::Agent {
        return Err(format!(
            "refused: `tabular migrate {}` runs DDL, which needs the Agent access level for {CLIENT} on \"{}\" (now {:?}). \
             Change it in Settings > Agent Access, or apply from the Migrations tab.",
            if o.command == Command::Up {
                "up"
            } else {
                "down"
            },
            conn.summary.name,
            conn.access
        ));
    }
    let plan: RunPlan = match o.command {
        Command::Up => run::plan_up(&ep, &dir, o.to, mode).await?,
        _ => run::plan_down(&ep, &dir, o.steps, mode).await?,
    };
    if plan.versions.is_empty() {
        println!("Nothing to do.");
        return Ok(());
    }
    if let Some(reason) = &plan.preflight.blocked {
        return Err(format!("refused: {reason}"));
    }
    if !plan.preflight.confirmations.is_empty() && !o.yes {
        let reasons: Vec<String> = plan
            .preflight
            .confirmations
            .iter()
            .map(|(t, r)| format!("  {t}: {r}"))
            .collect();
        return Err(format!(
            "refused: these statements need confirmation; rerun with --yes:\n{}",
            reasons.join("\n")
        ));
    }
    let versions: Vec<String> = plan.versions.iter().map(|v| format!("{v:06}")).collect();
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
    // `--yes` (atau tidak ada konfirmasi yang diminta mode Safety) adalah
    // persetujuan untuk seluruh rencana ini.
    let cancel = AtomicBool::new(false);
    let report = run::execute(&ep, &dir, &plan, mode, true, &cancel).await?;
    println!("{}", report.summary(plan.direction));
    match report.failed {
        Some(_) => Err("a migration failed".to_string()),
        None => Ok(()),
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
}
