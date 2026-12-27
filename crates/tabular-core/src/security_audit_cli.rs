//! Subcommand `tabular audit`: Security Audit project dari terminal atau CI.
//! Hanya aturan deterministik (tanpa AI); tinjauan AI ada di aplikasi.
//! Headless: tidak menyentuh `window_egui`.

use std::sync::atomic::AtomicBool;

use crate::project::{environment, find_project, projects};
use crate::security_audit::code::project_repos;
use crate::security_audit::run::{AuditRequest, Progress, Stage, run_and_save};
use crate::security_audit::{AuditRun, AuditSettings, Scope, Severity, report, store};

pub const USAGE: &str = "\
USAGE:
  tabular audit <project> [options]

OPTIONS:
  --env <name>                 project environment to audit (default: the active one)
  --scope db,api,code          what to check (default: db,api,code)
  --allow-production           send the saved GET requests to a Production API
  --fail-on <severity>         exit 1 when an open finding is at or above this
                               severity: info, low, medium, high, critical (default: high)
  --report <file>              write a report; format from the extension
                               (.pdf, .md, .json, .sarif, otherwise HTML); repeatable
  --active                     also run the Active API tests (two accounts, rate limits,
                               injection probes); needs --env and a permission given
                               in Project > Security Audit; never on Production
  --osv                        check dependencies against OSV.dev (sends only package
                               names, versions and ecosystems; answers are cached 7 days)
  --osv-db <path>              check dependencies against a local OSV database: a folder
                               of OSV JSON files or an ecosystem all.zip

Every check is read-only: database catalogs are read with SELECT statements, only the
saved GET and HEAD requests are sent, and the project's local repository folders are
scanned with fixed patterns. AI review is available in the app (Project > Security Audit).
";

#[derive(Debug, Clone, PartialEq)]
pub struct AuditArgs {
    pub project: String,
    pub env: Option<String>,
    pub scopes: Vec<Scope>,
    pub allow_production: bool,
    pub fail_on: Severity,
    pub reports: Vec<String>,
    /// `--osv` / `--osv-db`.
    pub osv: crate::security_audit::osv::OsvChoice,
    /// `--active`: tambahkan scope Active API (butuh persetujuan tersimpan).
    pub active: bool,
}

fn value(rest: &[String], i: &mut usize, name: &str) -> Result<String, String> {
    *i += 1;
    rest.get(*i)
        .filter(|v| !v.starts_with("--"))
        .cloned()
        .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
}

pub fn parse_args(rest: &[String]) -> Result<AuditArgs, String> {
    let mut project: Option<String> = None;
    let mut args = AuditArgs {
        project: String::new(),
        env: None,
        scopes: vec![Scope::Database, Scope::Api, Scope::Code],
        allow_production: false,
        fail_on: Severity::High,
        reports: Vec::new(),
        osv: crate::security_audit::osv::OsvChoice::Off,
        active: false,
    };
    let mut osv_online = false;
    let mut osv_db: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--env" => args.env = Some(value(rest, &mut i, "--env")?),
            "--scope" => {
                let v = value(rest, &mut i, "--scope")?;
                let mut scopes = Vec::new();
                for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    let s = Scope::parse(part).ok_or_else(|| {
                        format!("unknown scope '{part}': use db, api or code\n\n{USAGE}")
                    })?;
                    if !scopes.contains(&s) {
                        scopes.push(s);
                    }
                }
                if scopes.is_empty() {
                    return Err(format!("--scope needs db, api or code\n\n{USAGE}"));
                }
                args.scopes = scopes;
            }
            "--allow-production" => args.allow_production = true,
            "--fail-on" => {
                let v = value(rest, &mut i, "--fail-on")?;
                args.fail_on = Severity::parse(&v).ok_or_else(|| {
                    format!("unknown severity '{v}': use info, low, medium, high or critical")
                })?;
            }
            "--report" => args.reports.push(value(rest, &mut i, "--report")?),
            "--osv" => osv_online = true,
            "--active" => args.active = true,
            "--osv-db" => osv_db = Some(value(rest, &mut i, "--osv-db")?),
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option {flag}\n\n{USAGE}"));
            }
            name => {
                if project.is_some() {
                    return Err(format!(
                        "only one project can be audited at a time\n\n{USAGE}"
                    ));
                }
                project = Some(name.to_string());
            }
        }
        i += 1;
    }
    args.project = project.ok_or_else(|| format!("name the project to audit\n\n{USAGE}"))?;
    args.osv = match (osv_online, osv_db) {
        (true, Some(_)) => {
            return Err(format!("use either --osv or --osv-db, not both\n\n{USAGE}"));
        }
        (true, None) => crate::security_audit::osv::OsvChoice::Online,
        (false, Some(p)) => crate::security_audit::osv::OsvChoice::Offline(p.into()),
        (false, None) => crate::security_audit::osv::OsvChoice::Off,
    };
    Ok(args)
}

/// Err bila ada temuan aturan terbuka pada atau di atas `fail_on`.
fn exit_result(run: &AuditRun, settings: &AuditSettings, fail_on: Severity) -> Result<(), String> {
    let n = run
        .open_findings(settings)
        .iter()
        .filter(|f| f.severity >= fail_on)
        .count();
    if n > 0 {
        Err(format!("{n} finding(s) at or above {}", fail_on.label()))
    } else if run.incomplete() {
        Err("the audit is incomplete: some areas could not be checked (see Not checked)".into())
    } else {
        Ok(())
    }
}

fn stage_text(s: Stage) -> Option<&'static str> {
    match s {
        Stage::Databases => Some("Reading databases..."),
        Stage::Api => Some("Probing API..."),
        Stage::Code => Some("Scanning source code..."),
        Stage::ActiveApi => Some("Running active API tests..."),
        _ => None,
    }
}

/// Gerbang `--active`: environment wajib, lalu `active::allowed`.
fn active_gate(
    project: &crate::project::Project,
    env: Option<&str>,
    settings: &crate::security_audit::AuditSettings,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let env = env.ok_or_else(|| "--active needs --env <environment>".to_string())?;
    crate::security_audit::active::allowed(project, env, settings, now)
}

/// Titik masuk `tabular audit …`.
pub fn run(rest: &[String]) -> Result<(), String> {
    if matches!(rest.first().map(String::as_str), Some("--help" | "-h")) {
        print!("{USAGE}");
        return Ok(());
    }
    let args = parse_args(rest)?;
    let all = projects();
    let project = find_project(&all, &args.project)
        .cloned()
        .ok_or_else(|| format!("project '{}' not found", args.project))?;
    let (env, vars, production) = environment(Some(&project), args.env.as_deref())?;
    let needs_repos = args.scopes.contains(&Scope::Api) || args.scopes.contains(&Scope::Code);
    let (repos, repo_skips) = if needs_repos {
        let workspaces = crate::http_collection::load_workspaces();
        let setups = crate::repo_setup::store::RepoSetupStore::default().setups;
        project_repos(&project, &workspaces, &setups)
    } else {
        (Vec::new(), Vec::new())
    };
    let dir = store::audit_dir();
    let settings = store::load_settings_in(&dir, &project.id);
    let mut scopes = args.scopes.clone();
    let active = if args.active {
        // Gerbang sebelum apa pun dikirim; --allow-production tidak berlaku di sini.
        active_gate(&project, env.as_deref(), &settings, chrono::Utc::now())?;
        let requests = crate::security_audit::api::project_requests(
            &project,
            &crate::http_collection::load_workspaces(),
        );
        let suites = crate::http_tests::load_project_suites(&project.id);
        let plan = crate::security_audit::active::build_plan(&settings, &requests, &suites)?;
        if !scopes.contains(&Scope::ActiveApi) {
            scopes.push(Scope::ActiveApi);
        }
        Some(plan)
    } else {
        scopes.retain(|s| *s != Scope::ActiveApi);
        None
    };
    let previous = store::load_runs_in(&dir, &project.id, 1).into_iter().next();
    let req = AuditRequest {
        project: project.clone(),
        environment: env,
        vars,
        production,
        scopes,
        allow_production_probes: args.allow_production,
        repos,
        operator: crate::http_tests::operator_and_host().0,
        extra_skipped: repo_skips,
        previous: None,
        changed_code_only: false,
        osv: args.osv.clone(),
        scan_history: true,
        active,
        scheduled: false,
    };
    let cancel = AtomicBool::new(false);
    let run = run_and_save(
        &req,
        None,
        None,
        &mut |p| match p {
            Progress::Stage(s) => {
                if let Some(t) = stage_text(s) {
                    eprintln!("{t}");
                }
            }
            Progress::Item {
                index,
                total,
                label,
                ..
            } => eprintln!("  [{}/{total}] {label}", index + 1),
        },
        &cancel,
    )?;
    for f in run.open_findings(&settings) {
        println!(
            "[{}] {} {}  {}",
            f.severity.label().to_ascii_uppercase(),
            f.check,
            f.target,
            f.title
        );
    }
    let doc = report::build(&run, &settings, previous.as_ref());
    for s in &doc.summary {
        println!("{s}");
    }
    if !run.skipped.is_empty() {
        println!(
            "{} check(s) could not run; see the report's Not checked section.",
            run.skipped.len()
        );
    }
    println!("AI review is available in the app (Project > Security Audit)");
    for path in &args.reports {
        let bytes = report::render_report_file(path, &run, &settings, previous.as_ref());
        std::fs::write(path, bytes).map_err(|e| format!("cannot write report {path}: {e}"))?;
        println!("Report written to {path}");
    }
    exit_result(&run, &settings, args.fail_on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::model::{Category, Finding, FindingSource, fingerprint};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn args_parse_with_defaults() {
        let a = parse_args(&s(&["shop"])).unwrap();
        assert_eq!(
            (a.scopes, a.fail_on, a.allow_production),
            (
                vec![Scope::Database, Scope::Api, Scope::Code],
                Severity::High,
                false
            )
        );
        let a = parse_args(&s(&[
            "shop",
            "--scope",
            "api",
            "--fail-on",
            "medium",
            "--report",
            "out.pdf",
            "--report",
            "out.md",
        ]))
        .unwrap();
        assert_eq!(
            (a.scopes, a.fail_on, a.reports),
            (
                vec![Scope::Api],
                Severity::Medium,
                vec!["out.pdf".to_string(), "out.md".to_string()]
            )
        );
        let a = parse_args(&s(&[
            "shop",
            "--env",
            "Prod",
            "--allow-production",
            "--scope",
            "db,code",
        ]))
        .unwrap();
        assert_eq!(a.env.as_deref(), Some("Prod"));
        assert!(a.allow_production);
        assert_eq!(a.scopes, vec![Scope::Database, Scope::Code]);
        assert!(parse_args(&[]).is_err());
        assert!(parse_args(&s(&["shop", "--scope", "files"])).is_err());
        assert!(parse_args(&s(&["shop", "--fail-on"])).is_err());
        assert!(parse_args(&s(&["shop", "--bogus"])).is_err());
    }

    fn finding(sev: Severity, target: &str, source: FindingSource) -> Finding {
        Finding {
            check: "DB-ACC-001".into(),
            fingerprint: fingerprint("DB-ACC-001", target),
            scope: Scope::Database,
            category: Category::Access,
            severity: sev,
            target: target.into(),
            source,
            ..Default::default()
        }
    }

    #[test]
    fn cli_active_requires_consent() {
        use crate::connection_env::Environment;
        let project = crate::project::Project {
            id: "p1".into(),
            name: "Shop".into(),
            environments: vec![
                crate::project::ProjectEnv::new("Staging", Some(Environment::Staging)),
                crate::project::ProjectEnv::new("Production", Some(Environment::Production)),
            ],
            ..Default::default()
        };
        let now = chrono::Utc::now();
        let mut settings = crate::security_audit::AuditSettings::default();
        assert!(parse_args(&s(&["shop", "--active"])).unwrap().active);
        assert!(active_gate(&project, None, &settings, now).is_err());
        let err = active_gate(&project, Some("Staging"), &settings, now).unwrap_err();
        assert!(err.contains("not allowed"), "{err}");
        crate::security_audit::active::give_consent(&mut settings, &project, "Staging", "t", now)
            .unwrap();
        assert_eq!(
            active_gate(&project, Some("Staging"), &settings, now),
            Ok(())
        );
        assert!(active_gate(&project, Some("Production"), &settings, now).is_err());
    }

    #[test]
    fn osv_flags_parse() {
        use crate::security_audit::osv::OsvChoice;
        assert_eq!(parse_args(&s(&["shop"])).unwrap().osv, OsvChoice::Off);
        assert_eq!(
            parse_args(&s(&["shop", "--osv"])).unwrap().osv,
            OsvChoice::Online
        );
        assert_eq!(
            parse_args(&s(&["shop", "--osv-db", "x"])).unwrap().osv,
            OsvChoice::Offline("x".into())
        );
        let err = parse_args(&s(&["shop", "--osv", "--osv-db", "x"])).unwrap_err();
        assert!(err.contains("not both"), "{err}");
        assert!(parse_args(&s(&["shop", "--osv-db"])).is_err());
    }

    #[test]
    fn exit_follows_fail_on() {
        let settings = AuditSettings::default();
        let run = AuditRun {
            findings: vec![finding(Severity::High, "a", FindingSource::Rule)],
            ..Default::default()
        };
        assert_eq!(
            exit_result(&run, &settings, Severity::High),
            Err("1 finding(s) at or above High".to_string())
        );
        let run = AuditRun {
            findings: vec![finding(Severity::Medium, "a", FindingSource::Rule)],
            ..Default::default()
        };
        assert_eq!(exit_result(&run, &settings, Severity::High), Ok(()));
        let crit = AuditRun {
            findings: vec![finding(Severity::Critical, "c", FindingSource::Rule)],
            ..Default::default()
        };
        let mut accepted = AuditSettings::default();
        accepted
            .accept(
                &crit.findings[0].fingerprint,
                "tracked in the risk register",
                "2026-12-10",
            )
            .unwrap();
        assert_eq!(exit_result(&crit, &accepted, Severity::High), Ok(()));
        let ai = AuditRun {
            findings: vec![finding(Severity::Critical, "x", FindingSource::Ai)],
            ..Default::default()
        };
        assert_eq!(exit_result(&ai, &settings, Severity::Info), Ok(()));
    }

    #[test]
    fn incomplete_run_fails_the_cli() {
        let run = AuditRun {
            skipped: vec![crate::security_audit::Skipped {
                check: "facts:connect".into(),
                target: "main".into(),
                reason: "connection refused".into(),
            }],
            ..Default::default()
        };
        let err = exit_result(&run, &AuditSettings::default(), Severity::High).unwrap_err();
        assert!(err.contains("incomplete"), "{err}");
    }
}
