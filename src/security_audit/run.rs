//! Runner Security Audit: menjalankan tahap database, kode, API dan AI
//! secara berurutan dengan dependensi yang bisa diganti (tes memakai palsu).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::http_collection::SavedRequest;
use crate::http_send::RequestSpec;
use crate::models::structs::HttpClientResponse;

use super::ai::{AiInput, apply_reply, build_prompts, known_targets, review_order};
use super::api::{ApiFacts, check_api, collect};
use super::code::{CodeFacts, CodeHit, RepoTarget, check_code};
use super::code_ai::{MAX_CODE_REVIEWED, apply_code_reply};
use super::db_checks::check_db;
use super::db_facts::DbFacts;
use super::model::{AiStatus, AuditRun, Finding, Scope, Skipped, finding_order};

/// Fungsi AI untuk fakta database/API: (system, user) -> balasan.
pub type AiFn<'a> = &'a dyn Fn(String, String) -> Result<String, String>;
/// Fungsi AI pembaca kode: fakta satu repository + temuannya -> balasan.
pub type CodeAiFn<'a> = &'a dyn Fn(&CodeFacts, &[Finding]) -> Result<String, String>;

#[derive(Debug, Clone, Default)]
pub struct AuditRequest {
    pub project: crate::project::Project,
    pub environment: Option<String>,
    pub vars: HashMap<String, String>,
    pub production: bool,
    pub scopes: Vec<Scope>,
    pub allow_production_probes: bool,
    pub repos: Vec<RepoTarget>,
    pub operator: String,
    /// Lewatan yang sudah diketahui sebelum audit (mis. project hanya punya URL repo).
    pub extra_skipped: Vec<Skipped>,
}

pub struct AuditDeps<'a> {
    pub db_facts:
        &'a dyn Fn(&crate::project::Project, Option<&str>) -> Result<Vec<DbFacts>, String>,
    pub requests: &'a dyn Fn(&crate::project::Project) -> Vec<SavedRequest>,
    pub send: &'a dyn Fn(RequestSpec) -> HttpClientResponse,
    /// Dipanggil bila scope memuat Api atau Code (route dipakai cek inventaris API).
    pub code: &'a dyn Fn(&RepoTarget, &AtomicBool) -> (CodeFacts, Vec<CodeHit>),
    /// None = AI tidak diminta. Err = AI gagal; audit tetap selesai.
    pub ai: Option<(&'a str, AiFn<'a>)>,
    /// Giliran AI membaca kode, per repository. None = tidak diminta.
    pub ai_code: Option<(&'a str, CodeAiFn<'a>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Databases,
    Api,
    Code,
    Ai,
    CodeAi,
    Done,
}

const CANCELLED: &str = super::model::CANCELLED_REASON;

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn finish(mut run: AuditRun, progress: &mut dyn FnMut(Stage)) -> AuditRun {
    run.findings.sort_by(finding_order);
    run.finished_at = now();
    progress(Stage::Done);
    run
}

fn cancelled(cancel: &AtomicBool, run: &mut AuditRun) -> bool {
    if cancel.load(Ordering::SeqCst) {
        run.skipped.push(Skipped {
            check: "audit".into(),
            target: "remaining stages".into(),
            reason: CANCELLED.into(),
        });
        true
    } else {
        false
    }
}

pub fn run_audit(
    req: &AuditRequest,
    deps: &AuditDeps<'_>,
    progress: &mut dyn FnMut(Stage),
    cancel: &AtomicBool,
) -> AuditRun {
    let started = chrono::Utc::now();
    let mut run = AuditRun {
        run_id: format!(
            "{}-{:04x}",
            started.format("%Y%m%dT%H%M%S"),
            started.timestamp_subsec_micros() & 0xffff
        ),
        project_id: req.project.id.clone(),
        project_name: req.project.name.clone(),
        environment: req.environment.clone(),
        started_at: now(),
        operator: req.operator.clone(),
        scopes: req.scopes.clone(),
        skipped: req.extra_skipped.clone(),
        ..Default::default()
    };
    let has = |s: Scope| req.scopes.contains(&s);
    let mut db: Vec<DbFacts> = Vec::new();
    let mut api: Option<ApiFacts> = None;
    let mut repos: Vec<(CodeFacts, Vec<CodeHit>)> = Vec::new();

    // 1. Database.
    if has(Scope::Database) {
        progress(Stage::Databases);
        match (deps.db_facts)(&req.project, req.environment.as_deref()) {
            Ok(facts) => {
                for f in &facts {
                    run.targets.push(format!("db: {}", f.conn.name));
                    let (found, skipped) = check_db(f);
                    run.findings.extend(found);
                    run.skipped.extend(skipped);
                }
                db = facts;
            }
            Err(reason) => run.skipped.push(Skipped {
                check: "facts".into(),
                target: "databases".into(),
                reason,
            }),
        }
        run.counts.connections = db.len();
        if cancelled(cancel, &mut run) {
            return finish(run, progress);
        }
    }

    // 2. Repository: route untuk inventaris API, temuan hanya untuk scope Code.
    if has(Scope::Api) || has(Scope::Code) {
        if !req.repos.is_empty() {
            progress(Stage::Code);
        }
        for target in &req.repos {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let (facts, hits) = (deps.code)(target, cancel);
            if has(Scope::Code) {
                run.targets.push(match &facts.commit {
                    Some(c) => format!("code: {} @ {c}", facts.repo),
                    None => format!("code: {} (not a git repository)", facts.repo),
                });
                let (found, skipped) = check_code(&facts, &hits);
                run.findings.extend(found);
                run.skipped.extend(skipped);
            }
            repos.push((facts, hits));
        }
        if has(Scope::Code) {
            run.counts.repositories = repos.len();
            if req.repos.is_empty() {
                run.skipped.push(Skipped {
                    check: "code".into(),
                    target: "repositories".into(),
                    reason: "this project has no local repository folder".into(),
                });
            }
        }
        if cancelled(cancel, &mut run) {
            return finish(run, progress);
        }
    }

    // 3. API.
    if has(Scope::Api) {
        progress(Stage::Api);
        let requests = (deps.requests)(&req.project);
        let routes: Vec<(String, String, String)> = repos
            .iter()
            .flat_map(|(f, _)| f.routes.iter().cloned())
            .collect();
        let facts = if req.production && !req.allow_production_probes {
            run.skipped.push(Skipped {
                check: "probe".into(),
                target: "all requests".into(),
                reason: "probing a Production API needs --allow-production".into(),
            });
            // Fakta statis saja: dengan cancel menyala `collect` tidak mengirim apa pun.
            let never = |_: RequestSpec| -> HttpClientResponse {
                unreachable!("no request is sent without consent")
            };
            collect(
                &requests,
                &req.vars,
                &routes,
                &never,
                &AtomicBool::new(true),
            )
        } else {
            collect(&requests, &req.vars, &routes, deps.send, cancel)
        };
        let origins: BTreeSet<String> = facts.requests.iter().filter_map(|r| r.origin()).collect();
        run.targets
            .extend(origins.into_iter().map(|o| format!("api: {o}")));
        let (found, skipped) = check_api(&facts);
        run.findings.extend(found);
        run.skipped.extend(skipped);
        run.counts.requests = facts.requests.len();
        api = Some(facts);
        if cancelled(cancel, &mut run) {
            return finish(run, progress);
        }
    }

    // 4. AI atas fakta database dan API.
    if let Some((label, ask)) = deps.ai {
        if !db.is_empty() || api.as_ref().is_some_and(|a| !a.requests.is_empty()) {
            progress(Stage::Ai);
            let reviewed: Vec<Finding> = run
                .findings
                .iter()
                .filter(|f| f.scope != Scope::Code)
                .cloned()
                .collect();
            let input = AiInput {
                findings: &reviewed,
                db: &db,
                api: api.as_ref(),
            };
            let (system, user) = build_prompts(&input);
            let ids = review_order(&reviewed);
            let known = known_targets(&input);
            run.ai = match ask(system, user)
                .and_then(|reply| apply_reply(&reply, &mut run.findings, &ids, &known))
            {
                Ok(_) => AiStatus::Used {
                    backend: label.to_string(),
                },
                Err(reason) => AiStatus::Failed { reason },
            };
            if cancelled(cancel, &mut run) {
                return finish(run, progress);
            }
        }
    }

    // 5. AI yang membaca kode, per repository.
    if let (Some((label, ask)), true) = (deps.ai_code, has(Scope::Code)) {
        if !repos.is_empty() {
            progress(Stage::CodeAi);
            let mut used = false;
            let mut first_error: Option<String> = None;
            for (facts, _) in &repos {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let prefix = format!("{} / ", facts.repo);
                let mine: Vec<Finding> = run
                    .findings
                    .iter()
                    .filter(|f| f.scope == Scope::Code && f.target.starts_with(&prefix))
                    .cloned()
                    .collect();
                let ids: Vec<String> = review_order(&mine)
                    .into_iter()
                    .take(MAX_CODE_REVIEWED)
                    .collect();
                match ask(facts, &mine)
                    .and_then(|reply| apply_code_reply(&reply, &mut run.findings, &ids, facts))
                {
                    Ok(_) => used = true,
                    Err(e) => {
                        first_error.get_or_insert(e);
                    }
                }
            }
            run.ai_code = if used {
                AiStatus::Used {
                    backend: label.to_string(),
                }
            } else {
                AiStatus::Failed {
                    reason: first_error.unwrap_or_else(|| CANCELLED.to_string()),
                }
            };
            let _ = cancelled(cancel, &mut run);
        }
    }

    finish(run, progress)
}

/// Dependensi nyata: sesi headless, koleksi HTTP dari disk,
/// `api::no_redirect_send`, `code::scan_repo`. Hasil disimpan ke riwayat.
pub fn run_and_save(
    req: &AuditRequest,
    ai: Option<(&str, AiFn<'_>)>,
    ai_code: Option<(&str, CodeAiFn<'_>)>,
    progress: &mut dyn FnMut(Stage),
    cancel: &AtomicBool,
) -> Result<AuditRun, String> {
    let db_facts = |project: &crate::project::Project, env: Option<&str>| {
        crate::runtime::block_on(async {
            let pool = crate::agent::core::open_cache_pool()
                .await
                .map_err(|e| e.to_string())?;
            let session = crate::agent::core::HeadlessSession::new(pool);
            let conns = session
                .audit_project_connections(project, env)
                .await
                .map_err(|e| e.to_string())?;
            let mut out = Vec::with_capacity(conns.len());
            for (id, _name) in conns {
                out.push(session.audit_db_facts(id).await);
            }
            Ok::<_, String>(out)
        })
        .ok_or_else(|| "async runtime unavailable".to_string())?
    };
    let requests = |project: &crate::project::Project| {
        super::api::project_requests(project, &crate::http_collection::load_workspaces())
    };
    let deps = AuditDeps {
        db_facts: &db_facts,
        requests: &requests,
        send: &super::api::no_redirect_send,
        code: &super::code::scan_repo,
        ai,
        ai_code,
    };
    let run = run_audit(req, &deps, progress, cancel);
    super::store::save_run_in(&super::store::audit_dir(), &run)?;
    Ok(run)
}

/// Lokasi tembolok salinan repository untuk giliran AI kode.
pub fn code_cache_root() -> PathBuf {
    super::store::audit_dir().join("repo_copies")
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::{HttpAuthType, HttpMethod};
    use crate::security_audit::db_facts::{ConnFacts, UserFact};
    use crate::security_audit::model::RunCounts;
    use crate::security_audit::model::{FindingSource, Severity};
    use std::cell::{Cell, RefCell};

    fn mysql_facts() -> DbFacts {
        DbFacts {
            conn: ConnFacts {
                name: "main".into(),
                engine: "mysql".into(),
                host_is_local: true,
                has_password: true,
                ..Default::default()
            },
            users: Some(vec![UserFact {
                name: "old".into(),
                host: Some("localhost".into()),
                can_login: true,
                empty_password: Some(true),
                ..Default::default()
            }]),
            ..Default::default()
        }
    }

    fn get_orders() -> SavedRequest {
        SavedRequest {
            id: "r1".into(),
            name: "orders".into(),
            method: HttpMethod::GET,
            url: "https://api.test/orders".into(),
            auth_type: HttpAuthType::BearerToken,
            bearer_token: "tok-9f8e7d".into(),
            ..Default::default()
        }
    }

    fn ok_json(body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status: 200,
            status_text: String::new(),
            body: body.into(),
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("set-cookie".into(), "sid=abc123; Path=/".into()),
            ],
            time_ms: 1,
            size_bytes: 0,
            error: None,
        }
    }

    fn request(scopes: Vec<Scope>) -> AuditRequest {
        AuditRequest {
            project: crate::project::Project {
                id: "p1".into(),
                name: "Shop".into(),
                ..Default::default()
            },
            scopes,
            operator: "tester".into(),
            ..Default::default()
        }
    }

    fn no_code(_: &RepoTarget, _: &AtomicBool) -> (CodeFacts, Vec<CodeHit>) {
        panic!("code scan must not run")
    }

    struct Calls {
        db: Cell<usize>,
        requests: Cell<usize>,
        send: Cell<usize>,
        code: Cell<usize>,
        ai: Cell<usize>,
        ai_code: Cell<usize>,
    }

    impl Calls {
        fn new() -> Self {
            Self {
                db: Cell::new(0),
                requests: Cell::new(0),
                send: Cell::new(0),
                code: Cell::new(0),
                ai: Cell::new(0),
                ai_code: Cell::new(0),
            }
        }
    }

    fn bump(c: &Cell<usize>) {
        c.set(c.get() + 1);
    }

    fn run_with(
        req: &AuditRequest,
        db: &dyn Fn(&crate::project::Project, Option<&str>) -> Result<Vec<DbFacts>, String>,
        requests: &dyn Fn(&crate::project::Project) -> Vec<SavedRequest>,
        send: &dyn Fn(RequestSpec) -> HttpClientResponse,
        code: &dyn Fn(&RepoTarget, &AtomicBool) -> (CodeFacts, Vec<CodeHit>),
        ai: Option<(&str, &dyn Fn(String, String) -> Result<String, String>)>,
        ai_code: Option<(
            &str,
            &dyn Fn(&CodeFacts, &[Finding]) -> Result<String, String>,
        )>,
    ) -> (AuditRun, Vec<Stage>) {
        let deps = AuditDeps {
            db_facts: db,
            requests,
            send,
            code,
            ai,
            ai_code,
        };
        let stages = RefCell::new(Vec::new());
        let run = run_audit(
            req,
            &deps,
            &mut |s| stages.borrow_mut().push(s),
            &AtomicBool::new(false),
        );
        (run, stages.into_inner())
    }

    fn checks(run: &AuditRun) -> Vec<&str> {
        run.findings.iter().map(|f| f.check.as_str()).collect()
    }

    #[test]
    fn full_run_with_fake_deps() {
        let req = request(vec![Scope::Database, Scope::Api]);
        let ai = |_s: String, user: String| -> Result<String, String> {
            assert!(user.contains("f1 | DB-ACC-004"));
            Ok(r#"{"review":[{"id":"f1","verdict":"confirmed","note":"n","fix":"x"}],
                   "suggestions":[{"scope":"database","category":"access","severity":"low","title":"t","target":"main","evidence":"e","advice":"a"}]}"#.into())
        };
        let (run, stages) = run_with(
            &req,
            &|_, _| Ok(vec![mysql_facts()]),
            &|_| vec![get_orders()],
            &|_| ok_json(r#"{"id":1,"total":2}"#),
            &no_code,
            Some(("Test AI", &ai)),
            None,
        );
        let c = checks(&run);
        assert!(
            c.contains(&"DB-ACC-004") && c.contains(&"API-AUT-001") && c.contains(&"AI"),
            "{c:?}"
        );
        assert_eq!(run.findings[0].check, "DB-ACC-004");
        assert_eq!(run.findings[0].severity, Severity::Critical);
        assert!(run.findings[0].ai.is_some());
        assert_eq!(
            run.ai,
            AiStatus::Used {
                backend: "Test AI".into()
            }
        );
        assert_eq!(run.ai_code, AiStatus::NotRequested);
        assert_eq!(
            stages,
            [Stage::Databases, Stage::Api, Stage::Ai, Stage::Done]
        );
        assert_eq!(
            run.counts,
            RunCounts {
                connections: 1,
                requests: 1,
                repositories: 0
            }
        );
        assert!(run.targets.contains(&"db: main".to_string()));
        assert!(run.targets.contains(&"api: https://api.test".to_string()));
        assert_eq!(run.project_name, "Shop");
        assert!(!run.run_id.is_empty() && !run.finished_at.is_empty());
    }

    #[test]
    fn code_scope_runs_rules_and_the_code_turn() {
        let mut req = request(vec![Scope::Code]);
        req.repos = vec![RepoTarget {
            label: "shop".into(),
            root: PathBuf::from("/nonexistent/shop"),
        }];
        let code = |t: &RepoTarget, _: &AtomicBool| {
            let facts = CodeFacts {
                repo: t.label.clone(),
                files: vec![("src/a.py".into(), 20)],
                tracked: Some(vec![]),
                commit: Some("abc123def456".into()),
                ..Default::default()
            };
            let hits = crate::security_audit::code::scan_text(
                "src/a.py",
                "q = \"SELECT * FROM t WHERE id = \" + uid",
            );
            (facts, hits)
        };
        let ai_code = |_f: &CodeFacts, findings: &[Finding]| -> Result<String, String> {
            assert_eq!(findings.len(), 1);
            Ok(r#"{"review":[{"id":"c1","verdict":"confirmed","note":"n","fix":"x"}],
                   "suggestions":[{"category":"access","severity":"medium","title":"No owner check","file":"src/a.py","line":7,"evidence":"e","advice":"a"}]}"#.into())
        };
        let (run, stages) = run_with(
            &req,
            &|_, _| panic!("no db"),
            &|_| panic!("no api"),
            &|_| panic!("no send"),
            &code,
            None,
            Some(("Agent", &ai_code)),
        );
        let inj = run
            .findings
            .iter()
            .find(|f| f.check == "CODE-INJ-001")
            .unwrap();
        assert!(inj.ai.is_some());
        let ai: Vec<&Finding> = run
            .findings
            .iter()
            .filter(|f| f.source == FindingSource::Ai)
            .collect();
        assert_eq!(ai.len(), 1);
        assert_eq!(ai[0].scope, Scope::Code);
        assert!(matches!(run.ai_code, AiStatus::Used { .. }));
        assert_eq!(run.ai, AiStatus::NotRequested);
        assert_eq!(stages, [Stage::Code, Stage::CodeAi, Stage::Done]);
        assert!(
            run.targets
                .contains(&"code: shop @ abc123def456".to_string())
        );
        assert_eq!(run.counts.repositories, 1);

        let failing = |_f: &CodeFacts, _: &[Finding]| -> Result<String, String> {
            Err("agent not installed".into())
        };
        let (run, _) = run_with(
            &req,
            &|_, _| panic!("no db"),
            &|_| panic!("no api"),
            &|_| panic!("no send"),
            &code,
            None,
            Some(("Agent", &failing)),
        );
        assert_eq!(
            run.ai_code,
            AiStatus::Failed {
                reason: "agent not installed".into()
            }
        );
        assert!(checks(&run).contains(&"CODE-INJ-001"));

        let empty = request(vec![Scope::Code]);
        let (run, _) = run_with(
            &empty,
            &|_, _| panic!("no db"),
            &|_| panic!("no api"),
            &|_| panic!("no send"),
            &no_code,
            None,
            None,
        );
        assert!(
            run.skipped
                .iter()
                .any(|s| s.reason == "this project has no local repository folder")
        );
    }

    #[test]
    fn api_scope_uses_repository_routes_without_code_findings() {
        let mut req = request(vec![Scope::Api]);
        req.repos = vec![RepoTarget {
            label: "shop".into(),
            root: PathBuf::from("/nonexistent/shop"),
        }];
        let code = |t: &RepoTarget, _: &AtomicBool| {
            let facts = CodeFacts {
                repo: t.label.clone(),
                routes: vec![("GET".into(), "/admin/export".into(), "src/r.js:3".into())],
                tracked: Some(vec![]),
                ..Default::default()
            };
            let hits = crate::security_audit::code::scan_text(
                "src/c.py",
                "password = \"s3cret-Pa55w0rd\"",
            );
            (facts, hits)
        };
        let never = |_f: &CodeFacts, _: &[Finding]| -> Result<String, String> {
            panic!("ai_code must not run for the API scope")
        };
        let (run, _) = run_with(
            &req,
            &|_, _| panic!("no db"),
            &|_| vec![get_orders()],
            &|_| ok_json("{}"),
            &code,
            None,
            Some(("Agent", &never)),
        );
        let inv = run
            .findings
            .iter()
            .find(|f| f.check == "API-GOV-001")
            .expect("inventory");
        assert!(inv.evidence.contains("GET /admin/export"));
        assert!(!checks(&run).iter().any(|c| c.starts_with("CODE-")));
        assert!(
            !serde_json::to_string(&run)
                .unwrap()
                .contains("s3cret-Pa55w0rd")
        );
    }

    #[test]
    fn ai_failure_does_not_fail_the_audit() {
        let req = request(vec![Scope::Database]);
        for (answer, reason) in [
            (Err("timeout".to_string()), "timeout".to_string()),
            (Ok("not json".to_string()), String::new()),
        ] {
            let ai = move |_s: String, _u: String| answer.clone();
            let (run, _) = run_with(
                &req,
                &|_, _| Ok(vec![mysql_facts()]),
                &|_| panic!("no api"),
                &|_| panic!("no send"),
                &no_code,
                Some(("Test AI", &ai)),
                None,
            );
            match &run.ai {
                AiStatus::Failed { reason: r } => {
                    if !reason.is_empty() {
                        assert_eq!(r, &reason);
                    }
                }
                other => panic!("{other:?}"),
            }
            assert!(checks(&run).contains(&"DB-ACC-004"));
        }
    }

    #[test]
    fn ai_is_not_called_when_not_requested() {
        let req = request(vec![Scope::Database]);
        let (run, stages) = run_with(
            &req,
            &|_, _| Ok(vec![mysql_facts()]),
            &|_| panic!("no api"),
            &|_| panic!("no send"),
            &no_code,
            None,
            None,
        );
        assert_eq!(run.ai, AiStatus::NotRequested);
        assert!(!stages.contains(&Stage::Ai));
    }

    #[test]
    fn production_api_is_not_probed_without_consent() {
        let mut req = request(vec![Scope::Api]);
        req.production = true;
        let pay = SavedRequest {
            id: "p".into(),
            name: "pay".into(),
            method: HttpMethod::POST,
            url: "https://api.test/pay".into(),
            ..Default::default()
        };
        let calls = Calls::new();
        let send = |_s: RequestSpec| {
            bump(&calls.send);
            ok_json("{}")
        };
        let reqs = || vec![get_orders(), pay.clone()];
        let (run, _) = run_with(
            &req,
            &|_, _| panic!("no db"),
            &|_| reqs(),
            &send,
            &no_code,
            None,
            None,
        );
        assert_eq!(calls.send.get(), 0);
        assert!(
            run.skipped
                .iter()
                .any(|s| s.reason == "probing a Production API needs --allow-production")
        );
        assert!(checks(&run).contains(&"API-AUT-002"));
        req.allow_production_probes = true;
        let _ = run_with(
            &req,
            &|_, _| panic!("no db"),
            &|_| reqs(),
            &send,
            &no_code,
            None,
            None,
        );
        assert!(calls.send.get() > 0);
    }

    #[test]
    fn scope_selection() {
        let calls = Calls::new();
        let db = |_: &crate::project::Project, _: Option<&str>| {
            bump(&calls.db);
            Ok(vec![])
        };
        let requests = |_: &crate::project::Project| {
            bump(&calls.requests);
            vec![get_orders()]
        };
        let send = |_s: RequestSpec| {
            bump(&calls.send);
            ok_json("{}")
        };
        let _ = run_with(
            &request(vec![Scope::Database]),
            &db,
            &requests,
            &send,
            &no_code,
            None,
            None,
        );
        assert_eq!(
            (calls.db.get(), calls.requests.get(), calls.send.get()),
            (1, 0, 0)
        );
        let _ = run_with(
            &request(vec![Scope::Api]),
            &db,
            &requests,
            &send,
            &no_code,
            None,
            None,
        );
        assert_eq!(calls.db.get(), 1);
        assert_eq!(calls.requests.get(), 1);
        let _ = (calls.code.get(), calls.ai.get(), calls.ai_code.get());
    }

    #[test]
    fn db_fact_error_is_reported_not_swallowed() {
        let (run, _) = run_with(
            &request(vec![Scope::Database]),
            &|_, _| Err("cannot open connections.db".into()),
            &|_| panic!("no api"),
            &|_| panic!("no send"),
            &no_code,
            None,
            None,
        );
        assert!(run.skipped.iter().any(|s| s.check == "facts"
            && s.target == "databases"
            && s.reason == "cannot open connections.db"));
    }

    #[test]
    fn prompt_and_run_hold_no_secrets() {
        let (run, _) = run_with(
            &request(vec![Scope::Api]),
            &|_, _| panic!("no db"),
            &|_| vec![get_orders()],
            &|_| ok_json(r#"{"password":"hunter2"}"#),
            &no_code,
            None,
            None,
        );
        let json = serde_json::to_string(&run).unwrap();
        for secret in ["tok-9f8e7d", "abc123", "hunter2"] {
            assert!(!json.contains(secret), "{secret}");
        }
        assert!(checks(&run).contains(&"API-EXP-001"));
    }

    #[test]
    fn cancelled_run_stops_between_stages() {
        let deps = AuditDeps {
            db_facts: &|_, _| Ok(vec![mysql_facts()]),
            requests: &|_| panic!("API stage must not start"),
            send: &|_| panic!("no send"),
            code: &no_code,
            ai: None,
            ai_code: None,
        };
        let cancel = AtomicBool::new(false);
        let run = run_audit(
            &request(vec![Scope::Database, Scope::Api]),
            &deps,
            &mut |s| {
                if s == Stage::Databases {
                    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            },
            &cancel,
        );
        assert!(!run.finished_at.is_empty());
        assert!(
            run.skipped
                .iter()
                .any(|s| s.reason == "the audit was cancelled")
        );
    }

    #[test]
    fn transport_errors_do_not_leak_urls() {
        let send = |_s: RequestSpec| HttpClientResponse {
            status: 0,
            status_text: String::new(),
            body: String::new(),
            headers: vec![],
            time_ms: 1,
            size_bytes: 0,
            error: Some(
                "error sending request for url (https://u:pw9zz@api.test/orders?api_key=KEY123abc)"
                    .into(),
            ),
        };
        let (run, _) = run_with(
            &request(vec![Scope::Api]),
            &|_, _| panic!("no db"),
            &|_| vec![get_orders()],
            &send,
            &no_code,
            None,
            None,
        );
        let json = serde_json::to_string(&run).unwrap();
        assert!(!json.contains("KEY123abc"), "{json}");
        assert!(!json.contains("pw9zz"), "{json}");
        assert!(run.skipped.iter().any(|s| s.check == "probe"));
    }

    #[test]
    fn each_skip_is_listed_once() {
        let mut facts = mysql_facts();
        facts.skipped.push(Skipped {
            check: "facts:settings".into(),
            target: "main".into(),
            reason: "denied".into(),
        });
        let (run, _) = run_with(
            &request(vec![Scope::Database]),
            &|_, _| Ok(vec![facts.clone()]),
            &|_| panic!("no api"),
            &|_| panic!("no send"),
            &no_code,
            None,
            None,
        );
        let n = run
            .skipped
            .iter()
            .filter(|s| s.check == "facts:settings")
            .count();
        assert_eq!(n, 1, "{:?}", run.skipped);
    }
}
