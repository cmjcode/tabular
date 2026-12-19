//! Subcommand `tabular test`: daftar dan jalankan suite integration test dari
//! terminal atau CI, dengan cleanup, verifikasi database, dan laporan
//! (HTML/Markdown/JSON/JUnit). Headless: tidak menyentuh `window_egui`.

use std::sync::atomic::AtomicBool;

use crate::http_test_report::{self as report, ReportFormat, ReportInput, Verdict};
use crate::http_tests::{self, HttpTestSuite, RunScope, TestEvent, TestRun};
use crate::project::{Project, environment, find_project, projects};

pub const USAGE: &str = "\
USAGE:
  tabular test list [--project <name|id>] [--json]
  tabular test run <suite id|name> [options]
  tabular test run --file <suite.json> [--env-file <.env>]... [--var-from-env NAME]...
                   [--var NAME=VALUE]... [options]
  tabular test export <suite id|name> --out <suite.json>

OPTIONS for `run`:
  --group <name>         run only this group (repeatable); required steps from other groups run too
  --env <name>           project environment to use (default: the active one)
  --report <file>        write a report; format from the extension (.html, .md, .json, .xml)
  --junit <file>         write a JUnit XML report for CI
  --allow-production     allow running against a Production environment (also lets
                         database steps read connections marked Production)
  --no-db-check          skip verifying the database for leftover test data
  --load                 also run load steps (steps with a load profile); refused on a
                         Production environment even with --allow-production
  --file <path>          run a suite file (from `tabular test export`) without Tabular's
                         data directory; no project, no saved runs
  --env-file <path>      variables for --file runs (repeatable, later files win)
  --var-from-env NAME    variable NAME for --file runs, read from the environment variable
                         NAME (repeatable); use this or --env-file for secrets, because
                         --var values are visible in the process list and shell history
  --var NAME=VALUE       one variable for --file runs (repeatable, wins over env files)
  --with-saved-connections
                         let a --file run use Tabular's saved connections for database steps

`export` writes a portable suite file: collection auth is applied, literal secrets become
{{variables}} (listed so CI can set them), data set rows are inlined and the OpenAPI
contract file is copied next to the output.

Database steps (kind db_query) read the connection named by an environment variable
such as db_main; values from {{variables}} are bound as parameters, never spliced.

Exit code is 0 when the verdict is PASS or PASS WITH DEVIATIONS, 1 otherwise.
";

fn arg_value(rest: &[String], i: &mut usize, name: &str) -> Result<String, String> {
    *i += 1;
    rest.get(*i)
        .cloned()
        .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
}

/// Titik masuk `tabular test …`.
pub fn run(rest: &[String]) -> Result<(), String> {
    match rest.first().map(String::as_str) {
        Some("list") => list(&rest[1..]),
        Some("run") => {
            let opts = parse_run(&rest[1..])?;
            if opts.file.is_some() {
                run_portable(&opts)
            } else {
                run_suite(opts)
            }
        }
        Some("export") => export(&rest[1..]),
        Some("--help") | Some("-h") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown `tabular test` command: {other}\n\n{USAGE}"
        )),
    }
}

fn project_name(all: &[Project], id: Option<&str>) -> Option<String> {
    id.and_then(|id| all.iter().find(|p| p.id == id))
        .map(|p| p.name.clone())
}

fn list(rest: &[String]) -> Result<(), String> {
    let mut project: Option<String> = None;
    let mut json = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--project" => project = Some(arg_value(rest, &mut i, "--project")?),
            "--json" => json = true,
            other => return Err(format!("unknown option: {other}\n\n{USAGE}")),
        }
        i += 1;
    }
    let all = projects();
    let pid = match &project {
        Some(k) => Some(
            find_project(&all, k)
                .ok_or_else(|| format!("project '{k}' not found"))?
                .id
                .clone(),
        ),
        None => None,
    };
    let suites: Vec<HttpTestSuite> = http_tests::load_suites()
        .into_iter()
        .filter(|s| pid.is_none() || s.project_id == pid)
        .collect();
    if json {
        #[derive(serde::Serialize)]
        struct Item<'a> {
            id: &'a str,
            name: &'a str,
            project: Option<String>,
            groups: Vec<String>,
            steps: usize,
        }
        let items: Vec<Item> = suites
            .iter()
            .map(|s| Item {
                id: &s.id,
                name: &s.name,
                project: project_name(&all, s.project_id.as_deref()),
                groups: s.group_names(),
                steps: s.steps.len(),
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    if suites.is_empty() {
        println!("No integration test suites.");
    }
    for s in &suites {
        let groups = s.group_names();
        println!(
            "{}  {}  [{}]  {} step(s){}",
            s.id,
            s.name,
            project_name(&all, s.project_id.as_deref()).unwrap_or_else(|| "-".into()),
            s.steps.len(),
            if groups.is_empty() {
                String::new()
            } else {
                format!("  groups: {}", groups.join(", "))
            }
        );
    }
    Ok(())
}

#[derive(Debug, Default)]
struct RunOptions {
    suite: String,
    groups: Vec<String>,
    env: Option<String>,
    report: Option<String>,
    junit: Option<String>,
    allow_production: bool,
    db_check: bool,
    /// File suite portabel (`--file`), pengganti id/nama suite.
    file: Option<String>,
    env_files: Vec<String>,
    vars: Vec<(String, String)>,
    saved_connections: bool,
    /// `--load`: jalankan juga langkah load.
    load: bool,
}

/// Keputusan load untuk CLI: tanpa `--load` langkah load dilewati, jadi
/// tidak ada yang dicek; dengan `--load` aturan [`crate::http_test_load::load_allowed`]
/// berlaku, termasuk Production walau `--allow-production` dipakai.
fn check_load(suite: &HttpTestSuite, production: bool, load_flag: bool) -> Result<(), String> {
    if !load_flag {
        return Ok(());
    }
    crate::http_test_load::load_allowed(suite, production)
}

fn parse_run(rest: &[String]) -> Result<RunOptions, String> {
    parse_run_with(rest, &|name| std::env::var(name).ok())
}

/// [`parse_run`] dengan pembaca variabel lingkungan yang bisa diganti (tes).
fn parse_run_with(
    rest: &[String],
    read_env: &dyn Fn(&str) -> Option<String>,
) -> Result<RunOptions, String> {
    let mut o = RunOptions {
        db_check: true,
        ..Default::default()
    };
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--group" => o.groups.push(arg_value(rest, &mut i, "--group")?),
            "--env" => o.env = Some(arg_value(rest, &mut i, "--env")?),
            "--report" => o.report = Some(arg_value(rest, &mut i, "--report")?),
            "--junit" => o.junit = Some(arg_value(rest, &mut i, "--junit")?),
            "--allow-production" => o.allow_production = true,
            "--no-db-check" => o.db_check = false,
            "--file" => o.file = Some(arg_value(rest, &mut i, "--file")?),
            "--env-file" => o.env_files.push(arg_value(rest, &mut i, "--env-file")?),
            "--var" => {
                let pair = arg_value(rest, &mut i, "--var")?;
                let (k, v) = pair
                    .split_once('=')
                    .filter(|(k, _)| !k.trim().is_empty())
                    .ok_or_else(|| format!("--var needs NAME=VALUE, got \"{pair}\""))?;
                o.vars.push((k.trim().to_string(), v.to_string()));
            }
            "--var-from-env" => {
                // Nilai dibaca dari lingkungan proses, tidak lewat argv.
                let name = arg_value(rest, &mut i, "--var-from-env")?;
                let name = name.trim().to_string();
                if name.is_empty() || name.contains('=') {
                    return Err(format!(
                        "--var-from-env needs the name of an environment variable, got \"{name}\""
                    ));
                }
                let value = read_env(&name)
                    .ok_or_else(|| format!("environment variable {name} is not set"))?;
                o.vars.push((name, value));
            }
            "--with-saved-connections" => o.saved_connections = true,
            "--load" => o.load = true,
            s if s.starts_with('-') => return Err(format!("unknown option: {s}\n\n{USAGE}")),
            s if o.suite.is_empty() => o.suite = s.to_string(),
            s => return Err(format!("unexpected argument: {s}\n\n{USAGE}")),
        }
        i += 1;
    }
    if o.file.is_some() {
        if !o.suite.is_empty() {
            return Err(format!(
                "pass either a suite id/name or --file, not both\n\n{USAGE}"
            ));
        }
        let project_only = [
            (o.env.is_some(), "--env"),
            (o.allow_production, "--allow-production"),
            (!o.db_check, "--no-db-check"),
        ];
        if let Some((_, name)) = project_only.iter().find(|(set, _)| *set) {
            return Err(format!(
                "{name} cannot be used with --file: a suite file has no project; \
                 use --env-file or --var for its variables"
            ));
        }
        return Ok(o);
    }
    if !o.env_files.is_empty() || !o.vars.is_empty() || o.saved_connections {
        return Err(format!(
            "--env-file, --var, --var-from-env and --with-saved-connections need --file\n\n{USAGE}"
        ));
    }
    if o.suite.is_empty() {
        return Err(format!("missing suite id or name\n\n{USAGE}"));
    }
    Ok(o)
}

/// `tabular test export <suite> --out <file>`.
fn export(rest: &[String]) -> Result<(), String> {
    let mut suite_key = String::new();
    let mut out: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--out" => out = Some(arg_value(rest, &mut i, "--out")?),
            s if s.starts_with('-') => return Err(format!("unknown option: {s}\n\n{USAGE}")),
            s if suite_key.is_empty() => suite_key = s.to_string(),
            s => return Err(format!("unexpected argument: {s}\n\n{USAGE}")),
        }
        i += 1;
    }
    if suite_key.is_empty() {
        return Err(format!("missing suite id or name\n\n{USAGE}"));
    }
    let out = out.ok_or_else(|| format!("--out is required\n\n{USAGE}"))?;
    let suite = find_suite(&suite_key)?;
    let workspaces = crate::http_collection::load_workspaces();
    let report =
        crate::http_test_portable::export_suite(&suite, &workspaces, std::path::Path::new(&out))?;
    println!("Wrote {out}");
    for f in &report.copied_files {
        println!("Copied {}", f.display());
    }
    for n in &report.notes {
        println!("{n}");
    }
    if !report.kept_literal.is_empty() {
        // Hanya nama: nilainya bisa saja rahasia yang tidak dikenali.
        println!(
            "Suite variables kept as written: {}",
            report.kept_literal.join(", ")
        );
    }
    if report.required_vars.is_empty() {
        println!("No variables or files need to be provided in CI.");
    } else {
        println!("Provide these in the CI environment (--var-from-env or --env-file):");
        for v in &report.required_vars {
            println!("  - {v}");
        }
    }
    Ok(())
}

/// Variabel dari baris perintah: file env berurutan (yang belakangan menang),
/// lalu `--var`. Parser ketat tanpa ekspansi `$`, lihat
/// [`crate::http_test_portable::parse_env`].
fn env_vars(opts: &RunOptions) -> Result<std::collections::HashMap<String, String>, String> {
    let mut vars = std::collections::HashMap::new();
    for path in &opts.env_files {
        for (k, v) in crate::http_test_portable::load_env_file(std::path::Path::new(path))? {
            vars.insert(k, v);
        }
    }
    for (k, v) in &opts.vars {
        vars.insert(k.clone(), v.clone());
    }
    Ok(vars)
}

/// `tabular test run --file …`: tanpa project, tanpa data dir, tanpa simpan run.
fn run_portable(opts: &RunOptions) -> Result<(), String> {
    let file = opts.file.as_deref().unwrap_or_default();
    let path = std::path::Path::new(file);
    let mut suite = crate::http_test_portable::load_suite_file(path)?;
    let known = suite.group_names();
    if let Some(g) = opts.groups.iter().find(|g| !known.contains(g)) {
        return Err(format!(
            "unknown group: {g}. Groups in this suite: {}",
            known.join(", ")
        ));
    }
    http_tests::fill_test_credentials(&mut suite.variables);
    let env_vars = env_vars(opts)?;
    // Baris perintah > file env > file suite.
    let vars = crate::http_test_portable::portable_vars(&suite, &env_vars);
    check_load(&suite, false, opts.load)?;
    let mut scope = RunScope::groups(&suite, opts.groups.clone());
    scope.include_load = opts.load;
    scope.portable = true;
    scope.saved_connections = opts.saved_connections;
    scope.base_dir = Some(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| std::path::PathBuf::from(".")),
    );
    let run_id = vars.get("run_id").cloned().unwrap_or_default();
    if let Err(e) = http_tests::preflight(&suite, &scope, &vars) {
        return preflight_failed(&suite, &scope, run_id, e, opts);
    }
    // Nilai dari file env tidak pernah dicetak, hanya jumlahnya.
    println!(
        "Running '{}' from {file} (run {run_id}) with {} variable(s) from the environment files",
        suite.name,
        env_vars.len()
    );
    let started = chrono::Utc::now();
    let summary = run_printing(&suite, &scope, vars);
    let run = TestRun::from_summary(&suite, &scope, run_id, started, summary);
    finish_run(&suite, &scope, &run, opts, &[])
}

/// Jalankan suite sambil mencetak tiap langkah.
fn run_printing(
    suite: &HttpTestSuite,
    scope: &RunScope,
    vars: std::collections::HashMap<String, String>,
) -> http_tests::RunSummary {
    let cancel = AtomicBool::new(false);
    let abort = AtomicBool::new(false);
    let mut cleanup_announced = false;
    let mut emit = |e: TestEvent| match e {
        TestEvent::StepFinished(r) => print_step(&r),
        TestEvent::CleanupStarted if !cleanup_announced => {
            cleanup_announced = true;
            println!("Cleaning up test data");
        }
        _ => {}
    };
    http_tests::run_with_session(suite, scope, vars, &cancel, &abort, &mut emit)
}

fn find_suite(key: &str) -> Result<HttpTestSuite, String> {
    if let Some(s) = http_tests::load_suite(key) {
        return Ok(s);
    }
    let mut matches: Vec<HttpTestSuite> = http_tests::load_suites()
        .into_iter()
        .filter(|s| s.name.eq_ignore_ascii_case(key.trim()))
        .collect();
    match matches.len() {
        0 => Err(format!("suite '{key}' not found; see `tabular test list`")),
        1 => Ok(matches.remove(0)),
        n => Err(format!("{n} suites are named '{key}'; use the suite id")),
    }
}

fn print_step(r: &http_tests::StepResult) {
    println!("{}", step_line(r));
    if let Some(l) = &r.load {
        println!("            load: {}", l.one_line());
    }
    let details = report::step_details_text(r);
    if !r.passed() && !details.is_empty() {
        println!("            {details}");
    }
}

/// Satu baris hasil langkah untuk terminal.
fn step_line(r: &http_tests::StepResult) -> String {
    let status = if r.status > 0 {
        r.status.to_string()
    } else {
        "-".into()
    };
    let name = match r.iteration {
        Some(n) => format!("{} [#{n}]", r.name),
        None => r.name.clone(),
    };
    format!(
        "  [{:<7}] {:<7} {:<12} {} {} ({status}, {} ms)",
        r.outcome().label(),
        r.phase.label(),
        if r.group.is_empty() {
            "-"
        } else {
            r.group.as_str()
        },
        r.method,
        name,
        r.time_ms
    )
}

fn run_suite(opts: RunOptions) -> Result<(), String> {
    let suite = find_suite(&opts.suite)?;
    let all = projects();
    let project = suite
        .project_id
        .as_deref()
        .and_then(|id| all.iter().find(|p| p.id == id));
    let (env_name, env_vars, production) = environment(project, opts.env.as_deref())?;
    // Load tidak pernah ke Production, juga dengan --allow-production.
    check_load(&suite, production, opts.load)?;
    if production && !opts.allow_production {
        return Err(format!(
            "environment '{}' is Production; integration tests create and delete data. \
             Pass --allow-production to run anyway.",
            env_name.unwrap_or_default()
        ));
    }
    let known = suite.group_names();
    let unknown: Vec<&str> = opts
        .groups
        .iter()
        .filter(|g| !known.contains(g))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "unknown group(s): {}. Groups in this suite: {}",
            unknown.join(", "),
            known.join(", ")
        ));
    }
    let mut scope = RunScope::groups(&suite, opts.groups.clone());
    scope.allow_production = opts.allow_production;
    scope.include_load = opts.load;
    let mut suite = suite;
    http_tests::fill_test_credentials(&mut suite.variables);
    let vars = http_tests::initial_vars_with(&suite, &env_vars);
    let run_id = vars.get("run_id").cloned().unwrap_or_default();
    if let Err(e) = http_tests::preflight(&suite, &scope, &vars) {
        return preflight_failed(&suite, &scope, run_id, e, &opts);
    }
    println!(
        "Running '{}'{} (run {run_id}){}",
        suite.name,
        if opts.groups.is_empty() {
            String::new()
        } else {
            format!(" groups {}", opts.groups.join(", "))
        },
        env_name
            .as_deref()
            .map(|e| format!(" on {e}"))
            .unwrap_or_default()
    );

    let started = chrono::Utc::now();
    let summary = run_printing(&suite, &scope, vars);
    let mut run = TestRun::from_summary(&suite, &scope, run_id.clone(), started, summary);
    run.project_name = project.map(|p| p.name.clone());
    run.environment = env_name;

    if opts.db_check
        && let Some(p) = project
    {
        let tables = http_tests::touched_tables(&suite, &run.results);
        if !tables.is_empty() {
            run.db_checks = db_check(p, &tables, &run_id)?;
        }
    }
    if let Err(e) = http_tests::save_run(&run) {
        eprintln!("warning: {e}");
    }

    let history = http_tests::load_runs(&suite.id, 20);
    finish_run(&suite, &scope, &run, &opts, &history)
}

/// Laporan, ringkasan, dan kode keluar; sama untuk run tersimpan dan portabel.
fn finish_run(
    suite: &HttpTestSuite,
    scope: &RunScope,
    run: &TestRun,
    opts: &RunOptions,
    history: &[TestRun],
) -> Result<(), String> {
    write_reports(suite, scope, run, opts, history)?;
    let run_id = run.run_id.as_str();
    let s = report::compute(run);
    println!(
        "\n{}: {} passed, {} failed, {} error, {} blocked, {} skipped; pass rate {:.1}% (criterion {:.0}%)",
        s.verdict().label(),
        s.tests.passed,
        s.tests.failed,
        s.tests.error,
        s.tests.blocked,
        s.tests.skipped,
        s.tests.pass_rate(),
        s.threshold
    );
    if s.data_clean() {
        println!("Test data: cleaned up");
    } else {
        println!("Test data may be left behind:");
        for r in &run.residue {
            println!("  - {} ({} {}): {}", r.step_name, r.method, r.url, r.reason);
        }
        for c in run.db_checks.iter().filter(|c| c.rows.unwrap_or(0) > 0) {
            println!(
                "  - {}.{}: {} row(s) contain run id {run_id}",
                c.connection,
                c.table,
                c.rows.unwrap_or(0)
            );
        }
    }
    print!(
        "\n{}",
        crate::http_test_findings::to_text(&crate::http_test_findings::findings(suite, run))
    );
    match s.verdict() {
        Verdict::Pass | Verdict::PassWithDeviations => Ok(()),
        v => Err(format!("integration tests {}", v.label())),
    }
}

/// Tulis `--report` dan `--junit`.
fn write_reports(
    suite: &HttpTestSuite,
    scope: &RunScope,
    run: &TestRun,
    opts: &RunOptions,
    history: &[TestRun],
) -> Result<(), String> {
    let contract = crate::http_test_contract::coverage_for(
        suite.contract.as_ref(),
        scope.base_dir.as_deref(),
        &run.results,
    );
    let input = ReportInput {
        suite,
        run,
        history,
        catalog: &[],
        contract: contract.as_ref(),
    };
    for (path, fallback) in [
        (opts.report.as_deref(), ReportFormat::Html),
        (opts.junit.as_deref(), ReportFormat::JUnit),
    ] {
        let Some(path) = path else { continue };
        let format = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .and_then(ReportFormat::parse)
            .unwrap_or(fallback);
        std::fs::write(path, format.render(&input))
            .map_err(|e| format!("cannot write {path}: {e}"))?;
        println!("{} report written to {path}", format.label());
    }
    Ok(())
}

/// Preflight gagal: tetap tulis `--report`/`--junit` (JUnit memuat testcase
/// error) supaya CI melihat sebabnya, lalu kembalikan galatnya.
fn preflight_failed(
    suite: &HttpTestSuite,
    scope: &RunScope,
    run_id: String,
    error: String,
    opts: &RunOptions,
) -> Result<(), String> {
    if opts.report.is_some() || opts.junit.is_some() {
        let summary = http_tests::preflight_failed(suite, scope, error.clone());
        let run = TestRun::from_summary(suite, scope, run_id, chrono::Utc::now(), summary);
        write_reports(suite, scope, &run, opts, &[])?;
    }
    Err(error)
}

/// Verifikasi sisa data di koneksi milik project.
fn db_check(
    project: &Project,
    tables: &[String],
    run_id: &str,
) -> Result<Vec<http_tests::DbResidueCheck>, String> {
    // Titik masuk CLI `tabular test`: proses terpisah dari GUI.
    #[allow(clippy::disallowed_methods)]
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to start async runtime: {e}"))?;
    Ok(runtime.block_on(async {
        let pool = match crate::agent::core::open_cache_pool().await {
            Ok(p) => p,
            Err(e) => {
                eprintln!("warning: database check skipped: {e}");
                return Vec::new();
            }
        };
        let session = crate::agent::core::HeadlessSession::new(pool);
        let targets: Vec<http_tests::DbCheckTarget> = session
            .list_connections()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|c| project.owns_connection_entry(&c.name, c.folder.as_deref()))
            .map(|c| http_tests::DbCheckTarget {
                connection_id: c.id,
                connection_name: c.name,
            })
            .collect();
        http_tests::check_db_residue(&session, &targets, tables, run_id).await
    }))
}

#[cfg(test)]
mod tests {
    fn argv(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_portable_options() {
        let o = super::parse_run(&argv(&[
            "--file",
            "s.json",
            "--env-file",
            "a.env",
            "--env-file",
            "b.env",
            "--var",
            "x=1",
            "--var",
            "url=http://h/?a=b",
            "--with-saved-connections",
        ]))
        .unwrap();
        assert_eq!(o.file.as_deref(), Some("s.json"));
        assert_eq!(o.env_files, ["a.env", "b.env"]);
        assert_eq!(
            o.vars,
            [
                ("x".to_string(), "1".to_string()),
                ("url".to_string(), "http://h/?a=b".to_string())
            ]
        );
        assert!(o.saved_connections);
        assert!(o.suite.is_empty());
    }

    #[test]
    fn parses_var_from_env() {
        let env = |name: &str| match name {
            "API_TOKEN" => Some("tok-from-env".to_string()),
            "BASE" => Some("http://h".to_string()),
            _ => None,
        };
        let o = super::parse_run_with(
            &argv(&[
                "--file",
                "s.json",
                "--var-from-env",
                "API_TOKEN",
                "--var-from-env",
                "BASE",
                "--var",
                "x=1",
            ]),
            &env,
        )
        .unwrap();
        assert_eq!(
            o.vars,
            [
                ("API_TOKEN".to_string(), "tok-from-env".to_string()),
                ("BASE".to_string(), "http://h".to_string()),
                ("x".to_string(), "1".to_string()),
            ]
        );
        let err = super::parse_run_with(
            &argv(&["--file", "s.json", "--var-from-env", "MISSING"]),
            &env,
        )
        .unwrap_err();
        assert!(err.contains("MISSING is not set"), "{err}");
        assert!(
            super::parse_run_with(&argv(&["--file", "s.json", "--var-from-env"]), &env).is_err()
        );
        assert!(
            super::parse_run_with(&argv(&["--file", "s.json", "--var-from-env", "A=b"]), &env)
                .is_err()
        );
        // Tanpa --file ditolak, seperti --var.
        let err = super::parse_run_with(&argv(&["orders", "--var-from-env", "API_TOKEN"]), &env)
            .unwrap_err();
        assert!(err.contains("need --file"), "{err}");
    }

    #[test]
    fn rejects_project_options_with_file() {
        for extra in [
            &["--env", "Staging"][..],
            &["--allow-production"][..],
            &["--no-db-check"][..],
        ] {
            let mut args = argv(&["--file", "s.json"]);
            args.extend(argv(extra));
            let err = super::parse_run(&args).unwrap_err();
            assert!(err.contains("has no project"), "{err}");
            assert!(err.contains(extra[0]), "{err}");
        }
        assert!(super::parse_run(&argv(&["orders", "--file", "s.json"])).is_err());
        assert!(super::parse_run(&argv(&["orders", "--env-file", "a.env"])).is_err());
        assert!(super::parse_run(&argv(&["--file", "s.json", "--var", "novalue"])).is_err());
    }

    #[test]
    fn step_line_names_the_data_row() {
        let r = crate::http_tests::StepResult {
            name: "Create".into(),
            iteration: Some(2),
            ..Default::default()
        };
        let line = super::step_line(&r);
        assert!(line.contains("Create [#2]"), "{line}");
        let r = crate::http_tests::StepResult {
            name: "Create".into(),
            ..Default::default()
        };
        assert!(!super::step_line(&r).contains('#'));
    }

    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_run_options() {
        let o = parse_run(&args(&[
            "ERP flow",
            "--group",
            "Purchasing",
            "--group",
            "Plant",
            "--env",
            "Staging",
            "--junit",
            "out.xml",
            "--no-db-check",
        ]))
        .expect("valid");
        assert_eq!(o.suite, "ERP flow");
        assert_eq!(o.groups, vec!["Purchasing", "Plant"]);
        assert_eq!(o.env.as_deref(), Some("Staging"));
        assert_eq!(o.junit.as_deref(), Some("out.xml"));
        assert!(!o.db_check);
        assert!(!o.allow_production);
    }

    #[test]
    fn parses_load_flag() {
        let o = parse_run(&args(&["s", "--load"])).expect("valid");
        assert!(o.load);
        assert!(!parse_run(&args(&["s"])).expect("valid").load);
        let o = parse_run(&args(&["--file", "s.json", "--load"])).expect("valid");
        assert!(o.load);
    }

    #[test]
    fn cli_refuses_load_on_production() {
        let o = parse_run(&args(&["s", "--load", "--allow-production"])).expect("valid");
        assert!(o.allow_production && o.load);
        let mut step = crate::http_tests::HttpTestStep {
            name: "List".into(),
            enabled: true,
            load: Some(crate::http_test_load::LoadProfile::default()),
            ..Default::default()
        };
        step.request.url = "http://127.0.0.1:1/x".into();
        let suite = HttpTestSuite {
            steps: vec![step],
            ..Default::default()
        };
        let err = check_load(&suite, true, o.load).unwrap_err();
        assert!(err.contains("never run on a Production"), "{err}");
        assert!(check_load(&suite, false, o.load).is_ok());
        // Tanpa --load langkah load dilewati, jadi Production tidak diblokir di sini.
        assert!(check_load(&suite, true, false).is_ok());
    }

    #[test]
    fn rejects_missing_values_and_unknown_options() {
        assert!(parse_run(&args(&[])).is_err());
        assert!(parse_run(&args(&["s", "--group"])).is_err());
        assert!(parse_run(&args(&["s", "--bogus"])).is_err());
        assert!(parse_run(&args(&["a", "b"])).is_err());
    }
}
