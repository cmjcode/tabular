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
use super::model::{
    AiStatus, AuditRun, CodeBasis, Finding, FindingSource, Scope, Skipped, finding_order,
};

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
    /// Run sebelumnya: dasar tinjauan AI kode yang hanya membaca perubahan.
    pub previous: Option<AuditRun>,
    /// AI hanya membaca file yang berubah sejak tinjauan AI sebelumnya.
    pub changed_code_only: bool,
    /// Sumber kerentanan dependensi (OSV). MCP selalu `Off`.
    pub osv: super::osv::OsvChoice,
    /// Pindai riwayat git untuk rahasia yang sudah dihapus (CODE-SEC-003).
    pub scan_history: bool,
    /// Rencana uji Active API; hanya diisi pemanggil yang lolos `active::allowed`.
    pub active: Option<super::active::ActivePlan>,
    /// Run dimulai oleh jadwal harian (bukan oleh pengguna).
    pub scheduled: bool,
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
    /// File yang berubah antara commit dan HEAD; None = tidak diketahui
    /// (AI lalu membaca seluruh repository).
    pub changed_since: ChangedFn<'a>,
    /// Sumber OSV; None = pencarian kerentanan dependensi mati.
    pub osv: Option<&'a dyn super::osv::OsvSource>,
    /// Pemindai riwayat git; None = tidak tersedia (dicatat sebagai lewatan).
    pub history: Option<HistoryFn<'a>>,
    /// Fakta TLS satu origin HTTPS; None = tidak dicek (dicatat sebagai lewatan).
    pub tls: Option<&'a dyn Fn(&str) -> super::tls::TlsFacts>,
    /// Tahap Active API; None = tidak tersedia (dicatat sebagai lewatan).
    pub active: Option<ActiveFn<'a>>,
}

pub use super::active::ActivePlan;

/// (rencana, request project, variabel environment, batal) -> fakta Active API.
pub type ActiveFn<'a> = &'a dyn Fn(
    &ActivePlan,
    &[SavedRequest],
    &HashMap<String, String>,
    &AtomicBool,
) -> super::active::ActiveFacts;

/// Alasan lewatan bila scope Active diminta tanpa rencana yang sah.
pub const ACTIVE_NOT_ALLOWED: &str = "active tests were not allowed for this environment";

/// (repository, hit HEAD, batal) -> hit riwayat git dan lewatan.
pub type HistoryFn<'a> = &'a dyn Fn(
    &RepoTarget,
    &[CodeHit],
    &AtomicBool,
) -> (Vec<super::history::HistoryHit>, Vec<Skipped>);

/// Fakta TLS untuk tiap origin HTTPS; dua koneksi per origin, dihitung dalam
/// batas `MAX_PROBES` bersama probe API.
fn tls_stage(
    facts: &mut ApiFacts,
    tls: Option<&dyn Fn(&str) -> super::tls::TlsFacts>,
    cancel: &AtomicBool,
) {
    let origins: BTreeSet<String> = facts
        .requests
        .iter()
        .filter_map(|r| r.origin())
        .filter(|o| o.starts_with("https://"))
        .collect();
    if origins.is_empty() {
        return;
    }
    let Some(tls) = tls else {
        facts.skipped.push(Skipped {
            check: "API-TLS-001".into(),
            target: "all origins".into(),
            reason: "the TLS check is not available here".into(),
        });
        return;
    };
    let sent: usize = facts
        .requests
        .iter()
        .map(|r| usize::from(r.with_auth.is_some()) + usize::from(r.without_auth.is_some()))
        .sum();
    let budget = super::api::MAX_PROBES.saturating_sub(sent) / 2;
    let total = origins.len();
    for (i, origin) in origins.into_iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if i >= budget {
            facts.skipped.push(Skipped {
                check: "API-TLS-001".into(),
                target: format!("{} origin(s)", total - i),
                reason: format!(
                    "not checked: the limit of {} connections per run was reached",
                    super::api::MAX_PROBES
                ),
            });
            break;
        }
        facts.tls.push(tls(&origin));
    }
}

/// Tahap riwayat git untuk satu repository (CODE-SEC-003).
fn history_stage(
    target: &RepoTarget,
    facts: &CodeFacts,
    hits: &[CodeHit],
    history: Option<HistoryFn<'_>>,
    run: &mut AuditRun,
    cancel: &AtomicBool,
) {
    let skip = |reason: &str| Skipped {
        check: "CODE-SEC-003".into(),
        target: facts.repo.clone(),
        reason: reason.into(),
    };
    if facts.tracked.is_none() {
        run.skipped.push(skip("not a git repository"));
        return;
    }
    let Some(scan) = history else {
        run.skipped
            .push(skip("the git history scan is not available here"));
        return;
    };
    let (found, skipped) = scan(target, hits, cancel);
    let (findings, more) = super::code::check_history(&facts.repo, &found);
    run.findings.extend(findings);
    run.skipped.extend(more);
    // Lewatan dari pemindai memakai path folder; tampilkan nama repository.
    run.skipped.extend(skipped.into_iter().map(|mut s| {
        s.target = facts.repo.clone();
        s
    }));
}

/// Alasan "Not checked" bila pencarian OSV mati.
pub const OSV_OFF_REASON: &str = "dependency vulnerability lookup is off (use --osv or --osv-db, or turn it on in the audit setup)";

/// Tahap dependensi untuk satu repository: lockfile → OSV → CODE-DEP-001.
fn dependency_stage(
    facts: &CodeFacts,
    osv: Option<&dyn super::osv::OsvSource>,
    run: &mut AuditRun,
    cancel: &AtomicBool,
) {
    let Some(tracked) = &facts.tracked else {
        run.skipped.push(Skipped {
            check: "CODE-DEP-001".into(),
            target: facts.repo.clone(),
            reason: "not a git repository".into(),
        });
        return;
    };
    let Some(source) = osv else {
        run.skipped.push(Skipped {
            check: "CODE-DEP-001".into(),
            target: facts.repo.clone(),
            reason: OSV_OFF_REASON.into(),
        });
        return;
    };
    let (pkgs, skipped) = super::deps::collect(&facts.root, tracked);
    run.skipped.extend(skipped);
    run.osv_mode = Some(source.mode().to_string());
    if pkgs.is_empty() {
        return;
    }
    let ans = source.lookup(&pkgs, cancel);
    let (found, skipped) = super::code::check_dependencies(&facts.repo, &pkgs, &ans);
    run.findings.extend(found);
    run.skipped.extend(skipped);
}

/// (root repository, commit dasar) -> file yang berubah sejak commit itu.
pub type ChangedFn<'a> = &'a dyn Fn(&std::path::Path, &str, &AtomicBool) -> Option<Vec<String>>;

/// Dasar tinjauan AI sebelumnya untuk repository ini: commit-nya, bila
/// tinjauan itu lengkap.
fn previous_basis<'r>(previous: Option<&'r AuditRun>, repo: &str) -> Option<&'r CodeBasis> {
    previous?
        .code_basis
        .iter()
        .find(|b| b.repo == repo && b.ai_reviewed && b.commit.is_some())
}

/// Bawa hasil AI run sebelumnya untuk file yang tidak berubah: catatan AI
/// pada temuan aturan yang sama (fingerprint) dan saran AI di file yang
/// masih ada. File di `changed` ditinjau ulang, jadi tidak dibawa.
fn carry_ai_results(
    previous: &AuditRun,
    facts: &CodeFacts,
    changed: &[String],
    findings: &mut Vec<Finding>,
) -> usize {
    let prefix = format!("{} / ", facts.repo);
    let unchanged = |target: &str| {
        target.starts_with(&prefix)
            && super::code::finding_file(target).is_some_and(|f| {
                !changed.iter().any(|c| c == f) && facts.files.iter().any(|(x, _)| x == f)
            })
    };
    let mut carried = 0;
    for old in previous
        .findings
        .iter()
        .filter(|f| f.scope == Scope::Code && f.target.starts_with(&prefix))
    {
        match old.source {
            FindingSource::Ai => {
                if unchanged(&old.target)
                    && !findings.iter().any(|f| f.fingerprint == old.fingerprint)
                {
                    findings.push(old.clone());
                    carried += 1;
                }
            }
            FindingSource::Rule => {
                let Some(note) = &old.ai else { continue };
                // Temuan tanpa file (tingkat repository) juga dibawa: isinya
                // tidak bergantung pada satu file yang berubah.
                let keep =
                    super::code::finding_file(&old.target).is_none() || unchanged(&old.target);
                if !keep {
                    continue;
                }
                if let Some(f) = findings
                    .iter_mut()
                    .find(|f| f.fingerprint == old.fingerprint && f.ai.is_none())
                {
                    f.ai = Some(note.clone());
                    carried += 1;
                }
            }
        }
    }
    carried
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Databases,
    Api,
    Code,
    Ai,
    CodeAi,
    /// Uji Active API (ADR 0053).
    ActiveApi,
    Done,
}

/// Kabar kemajuan audit untuk UI/CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// Tahap dimulai.
    Stage(Stage),
    /// Item ke-`index` (mulai 0) dari `total` di tahap `stage` mulai dikerjakan:
    /// satu koneksi database, satu repository yang dipindai, atau satu
    /// repository yang dibaca AI.
    Item {
        stage: Stage,
        index: usize,
        total: usize,
        label: String,
    },
}

const CANCELLED: &str = super::model::CANCELLED_REASON;

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn finish(mut run: AuditRun, progress: &mut dyn FnMut(Progress)) -> AuditRun {
    run.findings.sort_by(finding_order);
    run.finished_at = now();
    progress(Progress::Stage(Stage::Done));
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
    progress: &mut dyn FnMut(Progress),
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
        scheduled: req.scheduled,
        ..Default::default()
    };
    let has = |s: Scope| req.scopes.contains(&s);
    let mut db: Vec<DbFacts> = Vec::new();
    let mut api: Option<ApiFacts> = None;
    let mut repos: Vec<(CodeFacts, Vec<CodeHit>)> = Vec::new();

    // 1. Database.
    if has(Scope::Database) {
        progress(Progress::Stage(Stage::Databases));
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
            progress(Progress::Stage(Stage::Code));
        }
        for (index, target) in req.repos.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            progress(Progress::Item {
                stage: Stage::Code,
                index,
                total: req.repos.len(),
                label: target.label.clone(),
            });
            let (facts, hits) = (deps.code)(target, cancel);
            if has(Scope::Code) {
                run.targets.push(match &facts.commit {
                    Some(c) => format!("code: {} @ {c}", facts.repo),
                    None => format!("code: {} (not a git repository)", facts.repo),
                });
                let (found, skipped) = check_code(&facts, &hits);
                run.findings.extend(found);
                run.skipped.extend(skipped);
                dependency_stage(&facts, deps.osv, &mut run, cancel);
                if req.scan_history {
                    history_stage(target, &facts, &hits, deps.history, &mut run, cancel);
                }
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
        progress(Progress::Stage(Stage::Api));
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
            let mut facts = collect(&requests, &req.vars, &routes, deps.send, cancel);
            tls_stage(&mut facts, deps.tls, cancel);
            facts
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

    // 3b. Active API: hanya dengan rencana yang lolos gerbang, tidak pernah Production.
    if has(Scope::ActiveApi) {
        progress(Progress::Stage(Stage::ActiveApi));
        let not = |reason: &str| Skipped {
            check: "active".into(),
            target: "all".into(),
            reason: reason.into(),
        };
        match (&req.active, deps.active) {
            // Pertahanan berlapis: rencana dari pemanggil mana pun ditolak di Production.
            _ if req.production => {
                run.skipped
                    .push(not("active API tests never run on Production"));
            }
            (Some(plan), Some(active)) => {
                let all = (deps.requests)(&req.project);
                // Hanya origin dari environment yang disetujui; origin
                // environment Production selalu ditolak.
                let scope = super::active::OriginScope::for_project(
                    &req.project,
                    req.environment.as_deref(),
                    &req.vars,
                );
                let (limited, origin_skips) = super::active::limit_to_origins(plan, &all, &scope);
                run.skipped.extend(origin_skips);
                if let Some((plan, requests)) = limited {
                    let facts = active(&plan, &requests, &req.vars, cancel);
                    let origins: BTreeSet<String> = requests
                        .iter()
                        .filter_map(|r| {
                            let url = crate::http_tests::substitute(&r.url, &req.vars);
                            url.split_once("://").map(|(s, rest)| {
                                let host = rest.split(['/', '?', '#']).next().unwrap_or("");
                                let host = host.rsplit('@').next().unwrap_or(host);
                                format!(
                                    "{}://{}",
                                    s.to_ascii_lowercase(),
                                    host.to_ascii_lowercase()
                                )
                            })
                        })
                        .collect();
                    run.targets
                        .extend(origins.into_iter().map(|o| format!("active: {o}")));
                    let (found, skipped) = super::active::check_active(&facts);
                    run.findings.extend(found);
                    run.skipped.extend(skipped);
                }
            }
            _ => run.skipped.push(not(ACTIVE_NOT_ALLOWED)),
        }
        if cancelled(cancel, &mut run) {
            return finish(run, progress);
        }
    }

    // 4. AI atas fakta database dan API.
    if let Some((label, ask)) = deps.ai {
        if !db.is_empty() || api.as_ref().is_some_and(|a| !a.requests.is_empty()) {
            progress(Progress::Stage(Stage::Ai));
            let reviewed: Vec<Finding> = run
                .findings
                .iter()
                // Temuan Active belum ditinjau AI (ADR 0053).
                .filter(|f| f.scope != Scope::Code && f.scope != Scope::ActiveApi)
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

    // 5. AI yang membaca kode, per repository. Dengan `changed_code_only`
    // AI hanya membaca file yang berubah sejak tinjauan AI sebelumnya;
    // hasil AI untuk file lain dibawa dari run sebelumnya.
    if has(Scope::Code) {
        run.code_basis = repos
            .iter()
            .map(|(f, _)| CodeBasis {
                repo: f.repo.clone(),
                commit: f.commit.clone(),
                ..Default::default()
            })
            .collect();
    }
    if let (Some((label, ask)), true) = (deps.ai_code, has(Scope::Code)) {
        if !repos.is_empty() {
            progress(Progress::Stage(Stage::CodeAi));
            let mut used = false;
            let mut first_error: Option<String> = None;
            let previous = req.previous.as_ref().filter(|_| req.changed_code_only);
            for (index, (facts, _)) in repos.iter().enumerate() {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                progress(Progress::Item {
                    stage: Stage::CodeAi,
                    index,
                    total: repos.len(),
                    label: facts.repo.clone(),
                });
                // Hanya perubahan bila ada dasar dan git bisa menyebut bedanya.
                let delta = previous_basis(previous, &facts.repo).and_then(|b| {
                    let since = b.commit.clone()?;
                    let changed = if facts.commit.as_deref() == Some(since.as_str()) {
                        Vec::new()
                    } else {
                        (deps.changed_since)(&facts.root, &since, cancel)?
                    };
                    Some((since, changed))
                });
                let mut focused = facts.clone();
                if let (Some((since, changed)), Some(prev)) = (&delta, previous) {
                    carry_ai_results(prev, facts, changed, &mut run.findings);
                    focused.focus = Some(changed.clone());
                    focused.focus_since = Some(since.clone());
                }
                let prefix = format!("{} / ", facts.repo);
                let mine: Vec<Finding> = run
                    .findings
                    .iter()
                    .filter(|f| {
                        f.scope == Scope::Code
                            && f.source == FindingSource::Rule
                            && f.target.starts_with(&prefix)
                            && match super::code::finding_file(&f.target) {
                                Some(file) => focused.in_focus(file),
                                None => f.ai.is_none(),
                            }
                    })
                    .cloned()
                    .collect();
                let basis = run.code_basis.iter_mut().find(|b| b.repo == facts.repo);
                if let (Some(b), Some((since, changed))) = (basis, &delta) {
                    b.since = Some(since.clone());
                    b.changed_files = changed.len();
                }
                // Tidak ada yang berubah dan tidak ada temuan baru: AI tidak dipanggil.
                if delta.as_ref().is_some_and(|(_, c)| c.is_empty()) && mine.is_empty() {
                    used = true;
                    if let Some(b) = run.code_basis.iter_mut().find(|b| b.repo == facts.repo) {
                        b.ai_reviewed = true;
                    }
                    continue;
                }
                let ids: Vec<String> = review_order(&mine)
                    .into_iter()
                    .take(MAX_CODE_REVIEWED)
                    .collect();
                match ask(&focused, &mine)
                    .and_then(|reply| apply_code_reply(&reply, &mut run.findings, &ids, &focused))
                {
                    Ok(_) => {
                        used = true;
                        if let Some(b) = run.code_basis.iter_mut().find(|b| b.repo == facts.repo) {
                            b.ai_reviewed = true;
                        }
                    }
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
    progress: &mut dyn FnMut(Progress),
    cancel: &AtomicBool,
) -> Result<AuditRun, String> {
    // Kemajuan dipakai bersama oleh runner dan pembaca fakta database (per
    // koneksi); keduanya tidak pernah memanggilnya bersamaan.
    let progress = std::cell::RefCell::new(progress);
    let db_facts = |project: &crate::project::Project, env: Option<&str>| {
        let unavailable = || "async runtime unavailable".to_string();
        let (session, conns) = crate::runtime::block_on(async {
            let pool = crate::agent::core::open_cache_pool()
                .await
                .map_err(|e| e.to_string())?;
            let session = crate::agent::core::HeadlessSession::new(pool);
            let conns = session
                .audit_project_connections(project, env)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((session, conns))
        })
        .ok_or_else(unavailable)??;
        // Per koneksi di luar blok async: callback kemajuan bukan `Send`.
        let total = conns.len();
        let mut out = Vec::with_capacity(total);
        for (index, (id, name)) in conns.into_iter().enumerate() {
            if let Ok(mut p) = progress.try_borrow_mut() {
                (*p)(Progress::Item {
                    stage: Stage::Databases,
                    index,
                    total,
                    label: name,
                });
            }
            out.push(crate::runtime::block_on(session.audit_db_facts(id)).ok_or_else(unavailable)?);
        }
        Ok::<_, String>(out)
    };
    let requests = |project: &crate::project::Project| {
        super::api::project_requests(project, &crate::http_collection::load_workspaces())
    };
    let osv = super::osv::source_for(&req.osv);
    let active_stage = |plan: &ActivePlan,
                        requests: &[SavedRequest],
                        vars: &HashMap<String, String>,
                        c: &AtomicBool| {
        let run_id = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
        super::active::run_active(
            plan,
            requests,
            vars,
            &super::api::no_redirect_send,
            &run_id,
            c,
        )
    };
    let history_scan = |t: &RepoTarget, hits: &[CodeHit], c: &AtomicBool| {
        super::history::scan_history(&t.root, hits, c)
    };
    let deps = AuditDeps {
        db_facts: &db_facts,
        requests: &requests,
        send: &super::api::no_redirect_send,
        code: &super::code::scan_repo,
        ai,
        ai_code,
        changed_since: &crate::repo_scan::changed_files,
        osv: osv.as_deref(),
        history: Some(&history_scan),
        tls: Some(&super::tls::collect_tls),
        active: Some(&active_stage),
    };
    let run = run_audit(
        req,
        &deps,
        &mut |p| {
            if let Ok(mut f) = progress.try_borrow_mut() {
                (*f)(p);
            }
        },
        cancel,
    );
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
            ..Default::default()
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
            changed_since: &|_, _, _| None,
            osv: None,
            history: None,
            tls: None,
            active: None,
        };
        let stages = RefCell::new(Vec::new());
        let run = run_audit(
            req,
            &deps,
            &mut |p| {
                if let Progress::Stage(s) = p {
                    stages.borrow_mut().push(s);
                }
            },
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

    /// Repo "shop" dengan dua file; temuan injeksi di a.py.
    fn shop_scan(
        commit: &'static str,
    ) -> impl Fn(&RepoTarget, &AtomicBool) -> (CodeFacts, Vec<CodeHit>) {
        move |t: &RepoTarget, _: &AtomicBool| {
            let facts = CodeFacts {
                repo: t.label.clone(),
                files: vec![("src/a.py".into(), 20), ("src/b.py".into(), 20)],
                tracked: Some(vec![]),
                commit: Some(commit.into()),
                ..Default::default()
            };
            let hits = crate::security_audit::code::scan_text(
                "src/a.py",
                "q = \"SELECT * FROM t WHERE id = \" + uid",
            );
            (facts, hits)
        }
    }

    fn shop_request(previous: Option<AuditRun>) -> AuditRequest {
        let mut req = request(vec![Scope::Code]);
        req.repos = vec![RepoTarget {
            label: "shop".into(),
            root: PathBuf::from("/nonexistent/shop"),
        }];
        req.previous = previous;
        req.changed_code_only = true;
        req
    }

    fn run_code(
        req: &AuditRequest,
        commit: &'static str,
        changed: &dyn Fn(&std::path::Path, &str, &AtomicBool) -> Option<Vec<String>>,
        ai: &dyn Fn(&CodeFacts, &[Finding]) -> Result<String, String>,
    ) -> AuditRun {
        let scan = shop_scan(commit);
        let deps = AuditDeps {
            db_facts: &|_, _| panic!("no db"),
            requests: &|_| panic!("no api"),
            send: &|_| panic!("no send"),
            code: &scan,
            ai: None,
            ai_code: Some(("Agent", ai)),
            changed_since: changed,
            osv: None,
            history: None,
            tls: None,
            active: None,
        };
        run_audit(req, &deps, &mut |_| {}, &AtomicBool::new(false))
    }

    #[test]
    fn changed_code_only_reviews_changes_and_keeps_earlier_ai_results() {
        // Run pertama: tanpa dasar, AI membaca seluruh repository.
        let first_ai = |f: &CodeFacts, findings: &[Finding]| -> Result<String, String> {
            assert!(f.focus.is_none());
            assert_eq!(findings.len(), 1);
            Ok(r#"{"review":[{"id":"c1","verdict":"confirmed","note":"n","fix":"x"}],
                   "suggestions":[{"category":"access","severity":"medium","title":"No owner check","file":"src/b.py","line":3,"evidence":"e","advice":"a"}]}"#.into())
        };
        let first = run_code(
            &shop_request(None),
            "aaaaaaaaaaaa",
            &|_, _, _| panic!("no base"),
            &first_ai,
        );
        assert_eq!(first.code_basis[0].commit.as_deref(), Some("aaaaaaaaaaaa"));
        assert!(first.code_basis[0].ai_reviewed && first.code_basis[0].since.is_none());

        // Commit sama: AI tidak dipanggil, hasil lama dibawa.
        let same = run_code(
            &shop_request(Some(first.clone())),
            "aaaaaaaaaaaa",
            &|_, _, _| panic!("no diff needed"),
            &|_, _| panic!("AI must not run"),
        );
        assert!(same.findings.iter().any(|f| f.check == "AI"));
        assert!(
            same.findings
                .iter()
                .any(|f| f.check == "CODE-INJ-001" && f.ai.is_some())
        );
        assert_eq!(same.code_basis[0].since.as_deref(), Some("aaaaaaaaaaaa"));
        assert!(same.code_basis[0].ai_reviewed);

        // b.py berubah: AI hanya membaca b.py; catatan a.py dibawa, saran lama di b.py tidak.
        let calls = Cell::new(0);
        let second_ai = |f: &CodeFacts, findings: &[Finding]| -> Result<String, String> {
            calls.set(calls.get() + 1);
            assert_eq!(f.focus.as_deref(), Some(&["src/b.py".to_string()][..]));
            assert!(findings.is_empty(), "a.py did not change");
            Ok(r#"{"review":[],"suggestions":[{"category":"access","severity":"low","title":"Other","file":"src/a.py","line":2,"evidence":"e","advice":"a"}]}"#.into())
        };
        let second = run_code(
            &shop_request(Some(first.clone())),
            "bbbbbbbbbbbb",
            &|_, since, _| {
                assert_eq!(since, "aaaaaaaaaaaa");
                Some(vec!["src/b.py".into()])
            },
            &second_ai,
        );
        assert_eq!(calls.get(), 1);
        let inj = second
            .findings
            .iter()
            .find(|f| f.check == "CODE-INJ-001")
            .unwrap();
        assert!(inj.ai.is_some(), "note on the unchanged file is kept");
        // Saran di luar file yang berubah ditolak; saran lama di b.py dibuang.
        assert!(
            !second
                .findings
                .iter()
                .any(|f| f.source == FindingSource::Ai)
        );
        assert_eq!(second.code_basis[0].changed_files, 1);

        // Tanpa pilihan "only changed": seluruh repository lagi.
        let mut full = shop_request(Some(first));
        full.changed_code_only = false;
        let full_run = run_code(
            &full,
            "bbbbbbbbbbbb",
            &|_, _, _| panic!("no diff"),
            &|f, _| {
                assert!(f.focus.is_none());
                Ok(r#"{"review":[],"suggestions":[]}"#.into())
            },
        );
        assert!(full_run.code_basis[0].since.is_none());
    }

    #[test]
    fn progress_reports_each_repository_for_scan_and_ai() {
        let mut req = request(vec![Scope::Code]);
        req.repos = ["api", "web"]
            .iter()
            .map(|l| RepoTarget {
                label: (*l).into(),
                root: PathBuf::from(format!("/nonexistent/{l}")),
            })
            .collect();
        let code = |t: &RepoTarget, _: &AtomicBool| {
            let facts = CodeFacts {
                repo: t.label.clone(),
                ..Default::default()
            };
            (facts, Vec::new())
        };
        let ai_code = |_f: &CodeFacts, _: &[Finding]| -> Result<String, String> {
            Ok(r#"{"review":[],"suggestions":[]}"#.into())
        };
        let deps = AuditDeps {
            db_facts: &|_, _| panic!("no db"),
            requests: &|_| panic!("no api"),
            send: &|_| panic!("no send"),
            code: &code,
            ai: None,
            ai_code: Some(("Agent", &ai_code)),
            changed_since: &|_, _, _| None,
            osv: None,
            history: None,
            tls: None,
            active: None,
        };
        let events = RefCell::new(Vec::new());
        run_audit(
            &req,
            &deps,
            &mut |p| events.borrow_mut().push(p),
            &AtomicBool::new(false),
        );
        let item = |stage, index: usize, label: &str| Progress::Item {
            stage,
            index,
            total: 2,
            label: label.into(),
        };
        assert_eq!(
            events.into_inner(),
            vec![
                Progress::Stage(Stage::Code),
                item(Stage::Code, 0, "api"),
                item(Stage::Code, 1, "web"),
                Progress::Stage(Stage::CodeAi),
                item(Stage::CodeAi, 0, "api"),
                item(Stage::CodeAi, 1, "web"),
                Progress::Stage(Stage::Done),
            ]
        );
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

    struct FakeOsv(super::super::osv::OsvAnswer);

    impl super::super::osv::OsvSource for FakeOsv {
        fn lookup(
            &self,
            _pkgs: &[super::super::deps::Package],
            _cancel: &AtomicBool,
        ) -> super::super::osv::OsvAnswer {
            self.0.clone()
        }
    }

    /// Repository palsu dengan satu Cargo.lock.
    fn lock_repo(tag: &str) -> CodeFacts {
        let root = std::env::temp_dir().join(format!("tabular-dep-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("Cargo.lock"),
            "version = 3\n\n[[package]]\nname = \"time\"\nversion = \"0.1.40\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
        )
        .unwrap();
        CodeFacts {
            repo: "shop".into(),
            root,
            tracked: Some(vec!["Cargo.lock".into()]),
            ..Default::default()
        }
    }

    #[test]
    fn dep_findings_from_fake_osv() {
        let facts = lock_repo("found");
        let fake = FakeOsv(super::super::osv::OsvAnswer {
            found: vec![(
                0,
                super::super::osv::Vuln {
                    id: "RUSTSEC-2020-0071".into(),
                    aliases: vec!["CVE-2020-26235".into()],
                    summary: "Potential segfault in the time crate".into(),
                    severity: Severity::Medium,
                    fixed: vec!["0.2.23".into()],
                },
            )],
            ..Default::default()
        });
        let mut run = AuditRun::default();
        dependency_stage(&facts, Some(&fake), &mut run, &AtomicBool::new(false));
        assert_eq!(run.osv_mode.as_deref(), Some("offline"));
        let f = run
            .findings
            .iter()
            .find(|f| f.check == "CODE-DEP-001")
            .expect("dependency finding");
        assert_eq!(f.severity, Severity::Medium);
        assert!(f.target.contains("Cargo.lock"), "{}", f.target);
        assert!(f.target.contains("time@0.1.40"), "{}", f.target);
        assert!(f.evidence.contains("RUSTSEC-2020-0071"), "{}", f.evidence);
        assert!(!run.incomplete());
        let _ = std::fs::remove_dir_all(&facts.root);
    }

    #[test]
    fn lookup_off_is_not_incomplete() {
        let facts = lock_repo("off");
        let mut run = AuditRun::default();
        dependency_stage(&facts, None, &mut run, &AtomicBool::new(false));
        assert!(run.findings.is_empty());
        assert!(run.osv_mode.is_none());
        assert!(
            run.skipped
                .iter()
                .any(|s| s.check == "CODE-DEP-001" && s.reason == OSV_OFF_REASON)
        );
        assert!(!run.incomplete());

        // OSV tidak terjangkau: paket yang tidak dicek membuat run tidak lengkap.
        let fake = FakeOsv(super::super::osv::OsvAnswer {
            unchecked: vec![0],
            note: Some(super::super::osv::OSV_UNREACHABLE.into()),
            ..Default::default()
        });
        let mut run = AuditRun::default();
        dependency_stage(&facts, Some(&fake), &mut run, &AtomicBool::new(false));
        assert!(run.incomplete());
        let _ = std::fs::remove_dir_all(&facts.root);
    }

    fn active_plan() -> ActivePlan {
        let login = crate::http_tests::HttpTestStep {
            request: SavedRequest {
                url: "{{base_url}}/login".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        ActivePlan {
            login,
            mass_assignment: Vec::new(),
            rate_limit_request: None,
        }
    }

    /// Permintaan dengan environment Staging (`base_url` = https://api.test)
    /// dan environment Production (`base_url` = https://api.shop.example).
    fn staged_request() -> AuditRequest {
        use crate::connection_env::Environment;
        use crate::project::{EnvVar, ProjectEnv};
        let env = |name: &str, kind: Environment, url: &str| {
            let mut e = ProjectEnv::new(name, Some(kind));
            e.variables.push(EnvVar {
                key: "base_url".into(),
                value: url.into(),
                ..Default::default()
            });
            e
        };
        let mut req = request(vec![Scope::ActiveApi]);
        req.project.environments = vec![
            env("Staging", Environment::Staging, "https://api.test"),
            env(
                "Production",
                Environment::Production,
                "https://api.shop.example",
            ),
        ];
        req.environment = Some("Staging".into());
        req.vars = [("base_url".to_string(), "https://api.test".to_string())]
            .into_iter()
            .collect();
        req.active = Some(active_plan());
        req
    }

    fn run_active_with(req: &AuditRequest, calls: &Cell<usize>) -> AuditRun {
        let active =
            |_: &ActivePlan, _: &[SavedRequest], _: &HashMap<String, String>, _: &AtomicBool| {
                bump(calls);
                super::super::active::ActiveFacts {
                    bola: vec![super::super::active::BolaFact {
                        target: "GET https://api.test/orders/{id}".into(),
                        status_a: 200,
                        status_b: 200,
                        shared_keys: 5,
                        keys_a: 5,
                    }],
                    ..Default::default()
                }
            };
        let deps = AuditDeps {
            db_facts: &|_, _| panic!("no db"),
            requests: &|_| vec![get_orders()],
            send: &|_| panic!("no passive send"),
            code: &no_code,
            ai: None,
            ai_code: None,
            changed_since: &|_, _, _| None,
            osv: None,
            history: None,
            tls: None,
            active: Some(&active),
        };
        run_audit(req, &deps, &mut |_| {}, &AtomicBool::new(false))
    }

    #[test]
    fn active_stage_runs_only_with_plan_and_scope() {
        let calls = Cell::new(0);
        // Scope tanpa rencana: lewatan, tanpa panggilan.
        let run = run_active_with(&request(vec![Scope::ActiveApi]), &calls);
        assert_eq!(calls.get(), 0);
        assert!(
            run.skipped
                .iter()
                .any(|s| s.check == "active" && s.reason == ACTIVE_NOT_ALLOWED)
        );
        // Rencana tanpa scope: tidak dijalankan.
        let mut req = request(vec![Scope::Database]);
        req.active = Some(active_plan());
        req.scopes = vec![];
        let run = run_active_with(&req, &calls);
        assert_eq!(calls.get(), 0);
        assert!(run.findings.is_empty());
        // Keduanya: dijalankan sekali, temuan BOLA.
        let run = run_active_with(&staged_request(), &calls);
        assert_eq!(calls.get(), 1);
        assert_eq!(checks(&run), ["API-ACT-001"]);
        assert!(run.targets.iter().any(|t| t == "active: https://api.test"));
    }

    #[test]
    fn active_stage_probes_only_origins_of_the_consented_environment() {
        let seen: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let active = |_: &ActivePlan,
                      requests: &[SavedRequest],
                      _: &HashMap<String, String>,
                      _: &AtomicBool| {
            seen.borrow_mut()
                .extend(requests.iter().map(|r| r.url.clone()));
            super::super::active::ActiveFacts::default()
        };
        let saved = |id: &str, url: &str| SavedRequest {
            id: id.into(),
            method: HttpMethod::GET,
            url: url.into(),
            ..Default::default()
        };
        let all = vec![
            saved("a", "{{base_url}}/orders/{{id}}"),
            saved("b", "https://api.shop.example/orders/{{id}}"),
            saved("c", "https://elsewhere.example/orders/{{id}}"),
        ];
        let deps = AuditDeps {
            db_facts: &|_, _| panic!("no db"),
            requests: &|_| all.clone(),
            send: &|_| panic!("no passive send"),
            code: &no_code,
            ai: None,
            ai_code: None,
            changed_since: &|_, _, _| None,
            osv: None,
            history: None,
            tls: None,
            active: Some(&active),
        };
        let run = run_audit(
            &staged_request(),
            &deps,
            &mut |_| {},
            &AtomicBool::new(false),
        );
        assert_eq!(*seen.borrow(), ["{{base_url}}/orders/{{id}}"]);
        assert_eq!(
            run.skipped
                .iter()
                .filter(|s| s.check == "active" && s.reason.starts_with("not probed"))
                .count(),
            2
        );
        assert!(run.targets.iter().all(|t| !t.contains("shop.example")));

        // Login di luar environment: tahap tidak dipanggil sama sekali.
        seen.borrow_mut().clear();
        let mut req = staged_request();
        if let Some(plan) = req.active.as_mut() {
            plan.login.request.url = "https://api.shop.example/login".into();
        }
        let run = run_audit(&req, &deps, &mut |_| {}, &AtomicBool::new(false));
        assert!(seen.borrow().is_empty());
        assert!(
            run.skipped
                .iter()
                .any(|s| s.check == "active" && s.reason.contains("sign-in request is outside"))
        );
    }

    #[test]
    fn active_stage_refuses_production_even_with_plan() {
        let calls = Cell::new(0);
        let mut req = request(vec![Scope::ActiveApi]);
        req.active = Some(active_plan());
        req.production = true;
        req.allow_production_probes = true;
        let run = run_active_with(&req, &calls);
        assert_eq!(calls.get(), 0);
        assert!(run.findings.is_empty());
        assert!(
            run.skipped
                .iter()
                .any(|s| s.check == "active" && s.reason.contains("never run on Production"))
        );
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
            changed_since: &|_, _, _| None,
            osv: None,
            history: None,
            tls: None,
            active: None,
        };
        let cancel = AtomicBool::new(false);
        let run = run_audit(
            &request(vec![Scope::Database, Scope::Api]),
            &deps,
            &mut |p| {
                if p == Progress::Stage(Stage::Databases) {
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
            ..Default::default()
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
