//! Job background Integration Testing: run suite berurutan (dengan fase
//! cleanup), verifikasi sisa data di database, dan generate langkah dengan AI.
//!
//! Job dimiliki `Tabular`, bukan tab, sehingga tetap berjalan saat tab ditutup.
//! Keadaannya dicerminkan ke panel Background Tasks. Tab membaca hasil lewat
//! `suite_id`.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;

use super::Tabular;
use super::background_tasks::{Snapshot, TaskId, TaskOwner};
use crate::agent::harness::{ProgressStatus, ProgressStep};
use crate::http_test_repo_plan::{RepoPlan, RepoPlanEvent, RepoPlanHandle, RepoPlanInput};
use crate::http_test_validate::{CodeSource, ValidateInput, ValidateOutcome};
use crate::http_tests::{
    self, DbCheckTarget, DbResidueCheck, HttpTestStep, HttpTestSuite, RunScope, StepGenHandle,
    StepGenMode, StepPhase, StepResult, TestEvent, TestGenHandle, TestRun, TestRunHandle,
};
use crate::models::structs::FlowCard;
use crate::repo_scan::RepoJobEvent;

pub use crate::http_repo::EndpointJobState;

/// Hasil generate langkah: langkah baru + variabel tambahan.
pub type GenResult = Result<(Vec<HttpTestStep>, Vec<(String, String)>), String>;

/// Run suite yang sedang berjalan.
pub struct RunJob {
    pub suite: HttpTestSuite,
    pub scope: RunScope,
    pub run_id: String,
    started_at: chrono::DateTime<chrono::Utc>,
    started: Instant,
    handle: TestRunHandle,
    /// Hasil, langkah aktif dan fase dari event runner.
    pub live: LiveProgress,
    project_name: Option<String>,
    environment: Option<String>,
    db_targets: Vec<DbCheckTarget>,
    task: Option<TaskId>,
    steps: Vec<ProgressStep>,
    /// Selesai: ringkasan (Ok) atau pesan gagal (Err).
    finished: Option<Result<String, String>>,
}

impl RunJob {
    pub fn is_running(&self) -> bool {
        self.finished.is_none()
    }

    pub fn is_cancelling(&self) -> bool {
        self.handle.is_cancelling()
    }

    /// "Running 3/12: Create PO" atau "Cleaning up test data".
    pub fn progress_text(&self) -> String {
        self.live
            .text(&self.suite, &self.scope, self.is_cancelling())
    }
}

/// Kemajuan run yang sedang berjalan, dibangun dari event runner. Satu run
/// data set mengulang semua langkah per baris: hasil per langkah adalah yang
/// terburuk, hitungan selesai per iterasi.
#[derive(Debug, Default)]
pub struct LiveProgress {
    /// Hasil terburuk per id langkah di semua iterasi.
    pub results: HashMap<String, StepResult>,
    /// Indeks langkah (di `suite.steps`) yang sedang dikirim.
    pub current: Option<usize>,
    pub in_cleanup: bool,
    /// Langkah yang selesai di iterasi berjalan.
    done: usize,
    /// Nomor baris data yang sedang berjalan (run data set).
    iteration: Option<u32>,
    /// Bucket per detik langkah load yang sedang/baru berjalan, per indeks
    /// langkah (grafik live).
    pub load_ticks: HashMap<usize, Vec<crate::http_test_load::SecondBucket>>,
}

impl LiveProgress {
    pub fn step_started(&mut self, suite: &HttpTestSuite, i: usize) {
        // Langkah bukan cleanup sesudah cleanup = iterasi berikutnya dimulai.
        if self.in_cleanup
            && suite
                .steps
                .get(i)
                .is_some_and(|s| s.phase != StepPhase::Cleanup)
        {
            self.in_cleanup = false;
            self.done = 0;
        }
        self.current = Some(i);
        self.load_ticks.remove(&i);
    }

    pub fn load_tick(&mut self, index: usize, bucket: crate::http_test_load::SecondBucket) {
        self.load_ticks.entry(index).or_default().push(bucket);
    }

    pub fn step_finished(&mut self, r: StepResult) {
        self.current = None;
        if r.iteration != self.iteration {
            self.iteration = r.iteration;
            self.done = 0;
            if r.phase != StepPhase::Cleanup {
                self.in_cleanup = false;
            }
        }
        self.done += 1;
        http_tests::keep_worst(&mut self.results, r);
    }

    pub fn cleanup_started(&mut self) {
        self.in_cleanup = true;
    }

    pub fn finish(&mut self) {
        self.in_cleanup = false;
        self.current = None;
    }

    pub fn text(&self, suite: &HttpTestSuite, scope: &RunScope, cancelling: bool) -> String {
        let total = (0..suite.steps.len())
            .filter(|i| scope.includes(*i))
            .count();
        let done = self.done;
        let row = self
            .iteration
            .map(|n| format!(", row {n}"))
            .unwrap_or_default();
        let mut text = if self.in_cleanup {
            format!("Cleaning up test data ({done}/{total}{row})")
        } else {
            format!("Running {done}/{total}{row}")
        };
        if let Some(name) = self
            .current
            .and_then(|i| suite.steps.get(i))
            .map(|s| s.name.as_str())
        {
            text.push_str(&format!(": {name}"));
        }
        if cancelling && !self.in_cleanup {
            text.push_str(" (stopping, cleanup will still run)");
        }
        text
    }
}

/// Verifikasi database setelah run.
struct DbCheckJob {
    suite_id: String,
    run: TestRun,
    rx: mpsc::Receiver<Vec<DbResidueCheck>>,
}

/// Generate langkah untuk suite yang ada.
pub struct GenJob {
    pub mode: StepGenMode,
    handle: StepGenHandle,
    pub started: Instant,
    pub status: String,
}

/// Generate suite baru untuk project.
pub struct SuiteGenJob {
    project_id: Option<String>,
    handle: TestGenHandle,
    pub started: Instant,
    pub status: String,
}

/// State Integration Testing milik `Tabular`.
#[derive(Default)]
pub struct IntegrationTestUi {
    pub runs: HashMap<String, RunJob>,
    db_checks: Vec<DbCheckJob>,
    pub gens: HashMap<String, GenJob>,
    pub suite_gen: Option<SuiteGenJob>,
    /// Hasil generate langkah yang belum diambil tab (per suite).
    pub gen_results: HashMap<String, GenResult>,
    /// Run terakhir yang selesai per suite.
    pub finished: HashMap<String, TestRun>,
    /// Naik setiap ada run tersimpan; tab memuat ulang riwayatnya.
    pub runs_rev: u64,
    /// Validasi (run nyata + perbaikan AI) yang sedang berjalan per suite.
    pub validations: HashMap<String, ValidateJob>,
    /// Hasil validasi yang belum diambil tab (per suite).
    pub validate_results: HashMap<String, Result<ValidateOutcome, String>>,
    /// `true` = jangan validasi otomatis setelah AI generate.
    pub skip_auto_validate: bool,
    /// Perbaikan kode API dengan AI yang sedang disiapkan (per suite).
    pub codefixes: HashMap<String, CodeFixJob>,
    /// Usulan perbaikan kode yang menunggu ditinjau (per suite).
    pub proposals: HashMap<String, crate::http_test_codefix::CodeFixProposal>,
    /// Cek build usulan (per suite).
    pub checks: HashMap<String, CheckJob>,
    /// Sidebar disembunyikan otomatis untuk tab ini (id tab, visibilitas
    /// sidebar sebelum disembunyikan).
    pub sidebar_auto: Option<(usize, bool)>,
    /// Percobaan login Quick test (per suite).
    pub login_checks: HashMap<String, LoginCheckJob>,
    /// Hasil percobaan login yang belum diambil tab (per suite).
    pub login_results: HashMap<String, LoginCheckResult>,
    /// Job "baca repository dengan AI" per suite.
    pub repo_plans: HashMap<String, RepoPlanJob>,
    /// Cakupan kontrak OpenAPI run terakhir per suite: (id run, cakupan).
    contract_coverage: HashMap<String, (String, crate::http_test_contract::ContractCoverage)>,
    /// Cache indeks flow card diagram: (id project, waktu muat, kartu per request id).
    flow_card_cache: Option<(String, Instant, HashMap<String, FlowCard>)>,
}

/// Job usulan business flows dari repository.
pub struct RepoPlanJob {
    pub handle: RepoPlanHandle,
    pub started: Instant,
    pub status: String,
    pub result: Option<Result<RepoPlan, String>>,
    /// Project pemilik store business flows (untuk mewarisi id).
    project_id: String,
}

/// Repository project untuk dibaca AI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub repo_path: Option<String>,
    pub repo_url: Option<String>,
    /// Path atau URL (secret disamarkan) untuk ditampilkan.
    pub label: String,
    pub folder_id: Option<String>,
}

/// Perbaikan kode yang sedang disiapkan AI.
pub struct CodeFixJob {
    pub suite_name: String,
    handle: crate::http_test_codefix::CodeFixHandle,
    pub started: Instant,
    pub status: String,
    task: Option<TaskId>,
    steps: Vec<ProgressStep>,
    finished: Option<Result<String, String>>,
}

impl CodeFixJob {
    pub fn is_running(&self) -> bool {
        self.finished.is_none()
    }
}

/// Cek build atas usulan perbaikan.
pub struct CheckJob {
    rx: mpsc::Receiver<Result<String, String>>,
    pub started: Instant,
    pub result: Option<Result<String, String>>,
}

/// Percobaan login Quick test yang sedang berjalan.
pub struct LoginCheckJob {
    rx: mpsc::Receiver<LoginCheckResult>,
    pub started: Instant,
}

/// Hasil percobaan login: langkah login (sudah berisi lokasi token) dan
/// lokasi token, atau pesan error.
pub type LoginCheckResult = Result<(HttpTestStep, crate::http_test_quick::LoginProbe), String>;

/// Validasi suite yang sedang berjalan.
pub struct ValidateJob {
    pub suite_name: String,
    handle: crate::http_test_validate::ValidateHandle,
    pub started: Instant,
    pub status: String,
    task: Option<TaskId>,
    steps: Vec<ProgressStep>,
    finished: Option<Result<String, String>>,
}

impl ValidateJob {
    pub fn is_running(&self) -> bool {
        self.finished.is_none()
    }
}

// ─── Konteks project ────────────────────────────────────────────────────────

/// Project pemilik suite, atau project aktif bila suite belum terikat.
pub fn suite_project<'a>(
    t: &'a Tabular,
    suite: &HttpTestSuite,
) -> Option<&'a crate::project::Project> {
    match &suite.project_id {
        Some(id) => t.projects.list.iter().find(|p| &p.id == id),
        None => super::project_ui::active(t),
    }
}

/// Variabel environment project untuk suite (dengan secret dari keychain).
pub fn project_vars(t: &mut Tabular, suite: &HttpTestSuite) -> HashMap<String, String> {
    let ws = suite_project(t, suite).and_then(|p| p.http_workspace_id.clone());
    super::project_ui::http_vars_for_workspace(t, ws.as_deref())
}

/// Nama variabel environment project (tanpa nilai) untuk lint.
pub fn project_var_names(t: &Tabular, suite: &HttpTestSuite) -> std::collections::HashSet<String> {
    suite_project(t, suite)
        .and_then(|p| p.active_environment())
        .map(|e| {
            e.variables
                .iter()
                .map(|v| v.key.trim().to_string())
                .filter(|k| !k.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Folder request workspace HTTP project (untuk AI dan cakupan). Tanpa
/// workspace project: semua workspace.
pub fn project_catalogs(t: &Tabular, suite: &HttpTestSuite) -> Vec<http_tests::FolderCatalog> {
    let ws_id = suite_project(t, suite).and_then(|p| p.http_workspace_id.clone());
    let mut out = Vec::new();
    for ws in &t.yaak_workspaces {
        if ws_id.as_deref().is_some_and(|id| id != ws.id) {
            continue;
        }
        for f in &ws.folders {
            let c = http_tests::FolderCatalog::from_folder(f);
            if !c.requests.is_empty() {
                out.push(c);
            }
        }
    }
    out
}

/// Semua request katalog (datar).
pub fn project_requests(
    t: &Tabular,
    suite: &HttpTestSuite,
) -> Vec<crate::http_collection::SavedRequest> {
    project_catalogs(t, suite)
        .into_iter()
        .flat_map(|c| c.requests)
        .collect()
}

fn db_targets(t: &Tabular, suite: &HttpTestSuite) -> Vec<DbCheckTarget> {
    let Some(p) = suite_project(t, suite) else {
        return Vec::new();
    };
    p.member_connections(&t.connections)
        .into_iter()
        .filter_map(|c| {
            Some(DbCheckTarget {
                connection_id: c.id?,
                connection_name: c.name.clone(),
            })
        })
        .collect()
}

// ─── Run ────────────────────────────────────────────────────────────────────

/// Mulai run suite (atau sebagian group-nya). Gagal bila suite ini sedang berjalan.
pub fn start_run(t: &mut Tabular, mut suite: HttpTestSuite, scope: RunScope) -> Result<(), String> {
    if is_validating(t, &suite.id) {
        return Err("The suite is being validated; wait for it to finish".into());
    }
    // Kredensial akun uji yang kosong (mis. test_password) diisi dan disimpan.
    let filled = http_tests::fill_test_credentials(&mut suite.variables);
    if !filled.is_empty() {
        if let Err(e) = http_tests::save_suite(&suite) {
            t.toasts.error(e);
        }
        t.toasts.info(format!(
            "Generated a value for {} (account created by the test)",
            filled.join(", ")
        ));
    }
    if t.integration_tests
        .runs
        .get(&suite.id)
        .is_some_and(RunJob::is_running)
    {
        return Err("This suite is already running".into());
    }
    // Satu keputusan untuk GUI, CLI dan MCP: load tidak pernah ke Production
    // dan hanya pada request baca.
    if scope.include_load {
        crate::http_test_load::load_allowed(&suite, is_production(t, &suite))?;
    }
    let env_vars = project_vars(t, &suite);
    let vars = http_tests::initial_vars_with(&suite, &env_vars);
    let run_id = vars.get("run_id").cloned().unwrap_or_default();
    let project = suite_project(t, &suite);
    let project_name = project.map(|p| p.name.clone());
    let environment = project
        .and_then(|p| p.active_environment())
        .map(|e| e.name.clone());
    let targets = db_targets(t, &suite);
    log::info!(
        "[INTEGRATION_TEST] start '{}' run {run_id} groups={:?} env={:?}",
        suite.name,
        scope.groups,
        environment
    );
    let handle = http_tests::spawn_run(suite.clone(), scope.clone(), vars);
    t.integration_tests.runs.insert(
        suite.id.clone(),
        RunJob {
            suite,
            scope,
            run_id,
            started_at: chrono::Utc::now(),
            started: Instant::now(),
            handle,
            live: LiveProgress::default(),
            project_name,
            environment,
            db_targets: targets,
            task: None,
            steps: Vec::new(),
            finished: None,
        },
    );
    Ok(())
}

/// Hentikan langkah Test; cleanup tetap dijalankan.
pub fn stop_run(t: &mut Tabular, suite_id: &str) {
    if let Some(job) = t.integration_tests.runs.get(suite_id) {
        job.handle.cancel();
    }
}

/// Hentikan seketika termasuk cleanup.
pub fn abort_run(t: &mut Tabular, suite_id: &str) {
    if let Some(job) = t.integration_tests.runs.get(suite_id) {
        job.handle.abort();
    }
}

// ─── Generate ───────────────────────────────────────────────────────────────

/// Backend AI aktif, atau pesan kenapa belum siap.
fn backend(t: &Tabular) -> Result<(crate::ai_assistant::ChatBackend, String), String> {
    let target = t.effective_chat_target();
    crate::ai_assistant::backend_ready_for(t, target)?;
    Ok((
        crate::ai_assistant::chat_backend_for(t, target),
        crate::ai_assistant::backend_label_for(t, target),
    ))
}

const NO_API_MESSAGE: &str = "The project has no HTTP API requests yet. Generate endpoints from the repository or add requests to the project's API workspace first.";

/// Generate langkah tambahan (atau cleanup) untuk suite.
pub fn start_step_gen(
    t: &mut Tabular,
    suite: &HttpTestSuite,
    instructions: String,
    mode: StepGenMode,
) -> Result<(), String> {
    let catalogs = project_catalogs(t, suite);
    start_step_gen_with(t, suite, catalogs, instructions, mode)
}

/// Seperti [`start_step_gen`], dengan katalog yang sudah disaring (Quick test).
pub fn start_step_gen_with(
    t: &mut Tabular,
    suite: &HttpTestSuite,
    catalogs: Vec<http_tests::FolderCatalog>,
    instructions: String,
    mode: StepGenMode,
) -> Result<(), String> {
    if t.integration_tests.gens.contains_key(&suite.id) {
        return Err("The AI is already working on this suite".into());
    }
    let (backend, label) = backend(t)?;
    if catalogs.is_empty() && mode == StepGenMode::Append {
        return Err(NO_API_MESSAGE.into());
    }
    let handle = http_tests::spawn_step_generate(
        backend,
        label.clone(),
        catalogs,
        suite.clone(),
        instructions,
        mode,
    );
    t.integration_tests.gens.insert(
        suite.id.clone(),
        GenJob {
            mode,
            handle,
            started: Instant::now(),
            status: format!("Asking {label}"),
        },
    );
    Ok(())
}

/// Generate suite baru dari seluruh API project aktif.
pub fn start_suite_gen(t: &mut Tabular, instructions: String) -> Result<(), String> {
    if t.integration_tests.suite_gen.is_some() {
        return Err("The AI is already designing a suite".into());
    }
    let (backend, label) = backend(t)?;
    let project_id = super::project_ui::active(t).map(|p| p.id.clone());
    let probe = HttpTestSuite {
        project_id: project_id.clone(),
        ..Default::default()
    };
    let catalogs = project_catalogs(t, &probe);
    if catalogs.is_empty() {
        return Err(NO_API_MESSAGE.into());
    }
    let handle = http_tests::spawn_generate(backend, label.clone(), catalogs, instructions);
    t.integration_tests.suite_gen = Some(SuiteGenJob {
        project_id,
        handle,
        started: Instant::now(),
        status: format!("Asking {label}"),
    });
    Ok(())
}

// ─── Quick test: baca repository ────────────────────────────────────────────

fn walk_folders<'a>(
    f: &'a crate::http_collection::HttpFolder,
    out: &mut Vec<&'a crate::http_collection::HttpFolder>,
) {
    out.push(f);
    for c in &f.children {
        walk_folders(c, out);
    }
}

/// Cari repository di pohon folder: path lokal yang ada dulu, lalu URL.
fn find_repo_in(folders: &[&crate::http_collection::HttpFolder]) -> Option<RepoRef> {
    let mut flat: Vec<&crate::http_collection::HttpFolder> = Vec::new();
    for f in folders {
        walk_folders(f, &mut flat);
    }
    for f in &flat {
        if let Some(path) = f
            .local_repo_path()
            .filter(|p| std::path::Path::new(p).is_dir())
        {
            return Some(RepoRef {
                label: crate::repo_scan::redact(&path),
                repo_path: Some(path),
                repo_url: f.shared_repo_url().map(str::to_string),
                folder_id: Some(f.id.clone()),
            });
        }
    }
    flat.iter().find_map(|f| {
        f.shared_repo_url().map(|url| RepoRef {
            label: crate::repo_scan::redact(url),
            repo_path: None,
            repo_url: Some(url.to_string()),
            folder_id: Some(f.id.clone()),
        })
    })
}

/// Repository project suite: folder API workspace project dulu, lalu
/// `repo_url` project.
pub fn project_repo(t: &Tabular, suite: &HttpTestSuite) -> Option<RepoRef> {
    let project = suite_project(t, suite);
    let ws_id = project.and_then(|p| p.http_workspace_id.clone());
    let mut folders: Vec<&crate::http_collection::HttpFolder> = Vec::new();
    for ws in &t.yaak_workspaces {
        if ws_id.as_deref().is_some_and(|id| id != ws.id) {
            continue;
        }
        folders.extend(ws.folders.iter());
    }
    if let Some(r) = find_repo_in(&folders) {
        return Some(r);
    }
    let url = project
        .and_then(|p| p.repo_url.as_deref())
        .map(str::trim)
        .filter(|u| !u.is_empty())?;
    Some(RepoRef {
        repo_path: None,
        repo_url: Some(url.to_string()),
        label: crate::repo_scan::redact(url),
        folder_id: None,
    })
}

/// Mulai AI membaca repository project dan mengusulkan business flows.
pub fn start_repo_plan(t: &mut Tabular, suite: &HttpTestSuite) -> Result<(), String> {
    if t.integration_tests
        .repo_plans
        .get(&suite.id)
        .is_some_and(|j| j.result.is_none())
    {
        return Err("The AI is already reading the repository".into());
    }
    let Some(project_id) = suite_project(t, suite).map(|p| p.id.clone()) else {
        return Err("Add the suite to a project to read its repository".into());
    };
    let Some(repo) = project_repo(t, suite) else {
        return Err(
            "The project has no repository. Set one on an API folder or in the project settings."
                .into(),
        );
    };
    let catalogs = project_catalogs(t, suite);
    if catalogs.is_empty() {
        return Err(NO_API_MESSAGE.into());
    }
    let (backend, label) = backend(t)?;
    let env_vars = project_vars(t, suite);
    let input = RepoPlanInput {
        project_id: project_id.clone(),
        repo_path: repo.repo_path,
        repo_url: repo.repo_url,
        catalogs,
        env_vars,
        suite_vars: suite.variables.clone(),
        backend,
        backend_label: label.clone(),
        cache_root: crate::repo_scan::default_cache_root(),
        skip_checks: is_production(t, suite),
    };
    let handle = crate::http_test_repo_plan::spawn_repo_plan(input);
    t.integration_tests.repo_plans.insert(
        suite.id.clone(),
        RepoPlanJob {
            handle,
            started: Instant::now(),
            status: format!("Asking {label}"),
            result: None,
            project_id,
        },
    );
    Ok(())
}

/// Hentikan job baca repository; job dibuang.
pub fn cancel_repo_plan(t: &mut Tabular, suite_id: &str) {
    if let Some(job) = t.integration_tests.repo_plans.remove(suite_id) {
        job.handle.cancel();
    }
}

/// Teks status job yang sedang berjalan.
pub fn repo_plan_status(t: &Tabular, suite_id: &str) -> Option<String> {
    t.integration_tests
        .repo_plans
        .get(suite_id)
        .filter(|j| j.result.is_none())
        .map(|j| j.status.clone())
}

/// Ambil hasil job yang selesai (id flow diwarisi dari store project).
pub fn take_repo_plan(t: &mut Tabular, suite_id: &str) -> Option<Result<RepoPlan, String>> {
    t.integration_tests
        .repo_plans
        .get(suite_id)?
        .result
        .as_ref()?;
    let job = t.integration_tests.repo_plans.remove(suite_id)?;
    let mut result = job.result?;
    if let Ok(plan) = &mut result {
        plan.set
            .inherit_ids(&crate::business_flows::load_set(&job.project_id));
    }
    Some(result)
}

fn has_open_tab(t: &Tabular, suite_id: &str) -> bool {
    t.query_tabs.iter().any(|q| {
        q.integration_test_state
            .as_ref()
            .is_some_and(|s| s.suite_id() == suite_id)
    })
}

fn poll_repo_plans(t: &mut Tabular) {
    for job in t.integration_tests.repo_plans.values_mut() {
        if job.result.is_some() {
            continue;
        }
        loop {
            match job.handle.rx.try_recv() {
                Ok(RepoPlanEvent::Progress(step)) => job.status = step.description,
                Ok(RepoPlanEvent::Activity) => {}
                Ok(RepoPlanEvent::Finished(r)) => {
                    job.result = Some(r);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    job.result = Some(Err("Reading the repository stopped unexpectedly".into()));
                    break;
                }
            }
        }
    }
    let orphan: Vec<String> = t
        .integration_tests
        .repo_plans
        .iter()
        .filter(|(id, j)| j.result.is_some() && !has_open_tab(t, id))
        .map(|(id, _)| id.clone())
        .collect();
    for id in orphan {
        t.integration_tests.repo_plans.remove(&id);
    }
}

/// Keadaan job generate endpoint sebuah folder API.
pub fn endpoint_job_state(t: &Tabular, folder_id: &str) -> EndpointJobState {
    crate::http_repo::endpoint_job_state(t, folder_id)
}

/// FlowCard diagram per request id; dibaca dari file cache diagram, paling
/// sering sekali per 30 detik per project.
pub fn flow_cards_by_request(t: &mut Tabular, suite: &HttpTestSuite) -> HashMap<String, FlowCard> {
    let key = suite_project(t, suite)
        .map(|p| p.id.clone())
        .unwrap_or_default();
    if let Some((k, at, map)) = &t.integration_tests.flow_card_cache
        && *k == key
        && at.elapsed() < Duration::from_secs(30)
    {
        return map.clone();
    }
    let mut map = HashMap::new();
    if let Some(dir) = crate::http_repo::diagrams_dir(t) {
        for (_, _, _, state) in crate::repo_links::load_diagram_files(&dir) {
            for card in state.flow_cards {
                if let Some(rid) = card.request_id.clone() {
                    map.insert(rid, card);
                }
            }
        }
    }
    t.integration_tests.flow_card_cache = Some((key, Instant::now(), map.clone()));
    map
}

// ─── Quick test: login ──────────────────────────────────────────────────────

/// `true` bila environment aktif project suite bertanda Production.
pub fn is_production(t: &Tabular, suite: &HttpTestSuite) -> bool {
    suite_project(t, suite)
        .and_then(|p| p.active_environment())
        .and_then(|e| e.environment())
        == Some(crate::connection_env::Environment::Production)
}

/// Kirim hanya langkah login di background dan cari lokasi token. `creds`
/// menimpa nilai `login_user`/`login_password` dari environment (nilai yang
/// baru diketik di form). Hasil diambil tab dari `login_results`.
pub fn start_login_check(
    t: &mut Tabular,
    suite: &HttpTestSuite,
    step: HttpTestStep,
    creds: Vec<(String, String)>,
) -> Result<(), String> {
    if t.integration_tests.login_checks.contains_key(&suite.id) {
        return Err("Sign-in is already being checked".into());
    }
    if is_production(t, suite) {
        return Err(
            "The active environment is Production. Switch the project to Development or Staging first."
                .into(),
        );
    }
    let env_vars = project_vars(t, suite);
    let mut vars = http_tests::initial_vars_with(suite, &env_vars);
    for (k, v) in creds {
        if !v.is_empty() {
            vars.insert(k, v);
        }
    }
    let (tx, rx) = mpsc::channel();
    let name = suite.name.clone();
    std::thread::spawn(move || {
        let send = crate::http_send::send_blocking;
        let result = crate::http_test_quick::probe_login(&step, &vars, &send).map(|probe| {
            let mut step = step;
            step.extract
                .retain(|e| e.var != crate::http_test_quick::TOKEN_VAR);
            if let Some(target) = &probe.token_target {
                step.extract.push(http_tests::Extract {
                    var: crate::http_test_quick::TOKEN_VAR.into(),
                    from: target.clone(),
                });
            }
            (step, probe)
        });
        if let Err(e) = &result {
            log::info!("[INTEGRATION_TEST] sign-in check for '{name}' failed: {e}");
        }
        let _ = tx.send(result);
    });
    t.integration_tests.login_checks.insert(
        suite.id.clone(),
        LoginCheckJob {
            rx,
            started: Instant::now(),
        },
    );
    Ok(())
}

pub fn is_checking_login(t: &Tabular, suite_id: &str) -> bool {
    t.integration_tests.login_checks.contains_key(suite_id)
}

fn poll_login_checks(t: &mut Tabular) {
    let mut done: Vec<(String, LoginCheckResult)> = Vec::new();
    for (suite_id, job) in &t.integration_tests.login_checks {
        match job.rx.try_recv() {
            Ok(r) => done.push((suite_id.clone(), r)),
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                done.push((suite_id.clone(), Err("The sign-in check stopped".into())))
            }
        }
    }
    for (suite_id, r) in done {
        t.integration_tests.login_checks.remove(&suite_id);
        t.integration_tests.login_results.insert(suite_id, r);
    }
}

/// Simpan akun login Quick test. Suite milik project dengan environment:
/// `login_user` di environment aktif, `login_password` di keychain. Selain
/// itu di variabel suite (dikembalikan `false` agar form bisa memberi tahu).
/// Password kosong = pertahankan yang tersimpan.
pub fn save_login_credentials(
    t: &mut Tabular,
    suite: &mut HttpTestSuite,
    user: &str,
    password: &str,
) -> Result<bool, String> {
    use crate::http_test_quick::{LOGIN_PASSWORD_VAR, LOGIN_USER_VAR};
    let project_id = suite_project(t, suite)
        .filter(|p| p.active_environment().is_some())
        .map(|p| p.id.clone());
    if let Some(id) = project_id {
        super::project_ui::save_login_vars(
            t,
            &id,
            LOGIN_USER_VAR,
            user,
            LOGIN_PASSWORD_VAR,
            password,
        )?;
        // Nilai lama di suite tidak boleh menimpa environment.
        suite
            .variables
            .retain(|(k, _)| k != LOGIN_USER_VAR && k != LOGIN_PASSWORD_VAR);
        return Ok(true);
    }
    let mut set = |key: &str, value: &str, keep_empty: bool| {
        if value.is_empty() && keep_empty {
            return;
        }
        match suite.variables.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value.to_string(),
            None => suite.variables.push((key.to_string(), value.to_string())),
        }
    };
    set(LOGIN_USER_VAR, user, false);
    set(LOGIN_PASSWORD_VAR, password, true);
    Ok(false)
}

// ─── Validasi ───────────────────────────────────────────────────────────────

pub fn is_validating(t: &Tabular, suite_id: &str) -> bool {
    t.integration_tests
        .validations
        .get(suite_id)
        .is_some_and(ValidateJob::is_running)
}

/// Lokasi kode route untuk request katalog yang dipakai langkah suite.
fn code_sources(t: &Tabular, suite: &HttpTestSuite) -> HashMap<String, CodeSource> {
    fn walk(
        folder: &crate::http_collection::HttpFolder,
        root: Option<std::path::PathBuf>,
        wanted: &std::collections::HashSet<&str>,
        out: &mut HashMap<String, CodeSource>,
    ) {
        let root = folder
            .local_repo_path()
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
            .or(root);
        if let Some(root) = &root {
            for r in &folder.requests {
                if let Some(src) = r.source.as_ref().filter(|_| wanted.contains(r.id.as_str())) {
                    out.insert(
                        r.id.clone(),
                        CodeSource {
                            root: root.clone(),
                            source: src.clone(),
                        },
                    );
                }
            }
        }
        for c in &folder.children {
            walk(c, root.clone(), wanted, out);
        }
    }
    let wanted: std::collections::HashSet<&str> = suite
        .steps
        .iter()
        .filter_map(|s| s.request_id.as_deref())
        .collect();
    let mut out = HashMap::new();
    if wanted.is_empty() {
        return out;
    }
    for ws in &t.yaak_workspaces {
        for f in &ws.folders {
            walk(f, None, &wanted, &mut out);
        }
    }
    out
}

/// Jalankan suite terhadap server dan biarkan AI memperbaiki langkah yang
/// gagal (beberapa putaran). Ditolak untuk environment Production.
pub fn start_validation(t: &mut Tabular, suite: &HttpTestSuite) -> Result<(), String> {
    if is_validating(t, &suite.id) {
        return Err("This suite is already being validated".into());
    }
    if t.integration_tests
        .runs
        .get(&suite.id)
        .is_some_and(RunJob::is_running)
    {
        return Err("The suite is running; wait for it to finish".into());
    }
    if suite.steps.iter().all(|s| !s.enabled) {
        return Err("The suite has no enabled steps to validate".into());
    }
    let project = suite_project(t, suite);
    let env = project.and_then(|p| p.active_environment());
    if env.and_then(|e| e.environment()) == Some(crate::connection_env::Environment::Production) {
        return Err(
            "The active environment is Production. Validation sends real requests that create and delete data; switch the project to Development or Staging first."
                .into(),
        );
    }
    let environment = env.map(|e| e.name.clone());
    let (backend, label) = backend(t)?;
    let input = ValidateInput {
        backend,
        backend_label: label.clone(),
        suite: suite.clone(),
        env_vars: project_vars(t, suite),
        environment,
        catalogs: project_catalogs(t, suite),
        code: code_sources(t, suite),
        max_rounds: crate::http_test_validate::DEFAULT_ROUNDS,
    };
    log::info!(
        "[INTEGRATION_TEST] validating '{}' with {label}",
        suite.name
    );
    let handle = crate::http_test_validate::spawn_validate(input);
    t.integration_tests.validations.insert(
        suite.id.clone(),
        ValidateJob {
            suite_name: suite.name.clone(),
            handle,
            started: Instant::now(),
            status: "Starting".into(),
            task: None,
            steps: Vec::new(),
            finished: None,
        },
    );
    Ok(())
}

/// Validasi otomatis setelah AI generate (bila tidak dimatikan user).
pub fn auto_validate(t: &mut Tabular, suite: &HttpTestSuite) {
    if t.integration_tests.skip_auto_validate {
        return;
    }
    if let Err(e) = start_validation(t, suite) {
        t.toasts
            .warning(format!("'{}' was not validated: {e}", suite.name));
    }
}

pub fn cancel_validation(t: &mut Tabular, suite_id: &str) {
    if let Some(job) = t.integration_tests.validations.get(suite_id) {
        job.handle.cancel();
    }
}

fn poll_validations(t: &mut Tabular) {
    let mut done: Vec<(String, Result<ValidateOutcome, String>)> = Vec::new();
    for (suite_id, job) in t.integration_tests.validations.iter_mut() {
        if !job.is_running() {
            continue;
        }
        loop {
            match job.handle.rx.try_recv() {
                Ok(RepoJobEvent::Progress(step)) => {
                    job.status = match &step.detail {
                        Some(d) => format!("{} ({d})", step.description),
                        None => step.description.clone(),
                    };
                    job.steps = vec![step];
                }
                Ok(RepoJobEvent::Activity) => {}
                Ok(RepoJobEvent::Finished(result)) => {
                    done.push((suite_id.clone(), result));
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done.push((
                        suite_id.clone(),
                        Err("Validation stopped unexpectedly".into()),
                    ));
                    break;
                }
            }
        }
    }
    for (suite_id, result) in done {
        let msg = match &result {
            Ok(o) => {
                let (passed, total) = crate::http_test_validate::counts(&o.run);
                let mut m = format!(
                    "Validated '{}': {passed}/{total} step(s) pass{}",
                    o.suite.name,
                    o.run
                        .environment
                        .as_deref()
                        .map(|e| format!(" on {e}"))
                        .unwrap_or_default()
                );
                if o.fixed > 0 {
                    m.push_str(&format!(
                        ". AI fixed {} step(s) in {} round(s)",
                        o.fixed,
                        o.rounds.len()
                    ));
                }
                if !o.remaining.is_empty() {
                    m.push_str(&format!(". {} still need attention", o.remaining.len()));
                }
                Ok(m)
            }
            Err(e) => Err(e.clone()),
        };
        match &msg {
            Ok(m) if result.as_ref().is_ok_and(|o| o.remaining.is_empty()) => {
                t.toasts.success(m.clone())
            }
            Ok(m) => t.toasts.warning(m.clone()),
            Err(e) => t.toasts.error(format!("Validation failed: {e}")),
        }
        if let Some(job) = t.integration_tests.validations.get_mut(&suite_id) {
            job.finished = Some(msg);
        }
        if let Ok(o) = &result {
            let mut run = o.run.clone();
            run.project_name = suite_project(t, &o.suite).map(|p| p.name.clone());
            if let Err(e) = http_tests::save_run(&run) {
                log::warn!("[INTEGRATION_TEST] cannot save validation run: {e}");
            }
            t.integration_tests.finished.insert(suite_id.clone(), run);
            t.integration_tests.runs_rev += 1;
        }
        let tab_open = t.query_tabs.iter().any(|tab| {
            tab.integration_test_state
                .as_ref()
                .is_some_and(|s| s.suite_id() == suite_id)
        });
        if tab_open {
            t.integration_tests
                .validate_results
                .insert(suite_id, result);
        } else if let Ok(o) = result
            && let Err(e) = http_tests::save_suite(&o.suite)
        {
            t.toasts.error(e);
        }
    }
}

// ─── Perbaikan kode API ─────────────────────────────────────────────────────

pub fn is_fixing_code(t: &Tabular, suite_id: &str) -> bool {
    t.integration_tests
        .codefixes
        .get(suite_id)
        .is_some_and(CodeFixJob::is_running)
}

/// Folder repo lokal pertama dari folder API project (cadangan bila langkah
/// tidak punya lokasi kode).
fn project_repo_fallback(t: &Tabular, suite: &HttpTestSuite) -> Option<std::path::PathBuf> {
    let ws_id = suite_project(t, suite).and_then(|p| p.http_workspace_id.clone());
    t.yaak_workspaces
        .iter()
        .filter(|ws| ws_id.as_deref().is_none_or(|id| id == ws.id))
        .flat_map(|ws| ws.folders.iter())
        .filter_map(|f| f.local_repo_path())
        .map(std::path::PathBuf::from)
        .find(|p| p.is_dir())
}

/// Minta AI memperbaiki kode API agar langkah `step_ids` (yang gagal di `run`)
/// bekerja. Perubahan disiapkan di branch terpisah untuk ditinjau.
pub fn start_code_fix(
    t: &mut Tabular,
    suite: &HttpTestSuite,
    run: &TestRun,
    step_ids: &[String],
    note: String,
) -> Result<(), String> {
    use crate::http_test_codefix::{CodeFixInput, CodeFixTarget};
    if is_fixing_code(t, &suite.id) {
        return Err("The AI is already preparing a code fix for this suite".into());
    }
    if t.integration_tests.proposals.contains_key(&suite.id) {
        return Err("Review, apply or discard the pending code fix first".into());
    }
    let code = code_sources(t, suite);
    let targets: Vec<CodeFixTarget> = step_ids
        .iter()
        .filter_map(|id| {
            let step = suite.steps.iter().find(|s| &s.id == id)?;
            let result = run.results.iter().find(|r| &r.step_id == id)?;
            matches!(
                result.outcome(),
                http_tests::StepOutcome::Failed | http_tests::StepOutcome::Error
            )
            .then(|| CodeFixTarget {
                step_id: id.clone(),
                step_name: step.name.clone(),
                request: step.request.clone(),
                assertions: step.assertions.iter().map(|a| a.describe()).collect(),
                result: result.clone(),
                code: step.request_id.as_ref().and_then(|r| code.get(r)).cloned(),
            })
        })
        .collect();
    if targets.is_empty() {
        return Err("Select a step that failed in the last run".into());
    }
    let repo = crate::http_test_codefix::pick_repo(&targets, project_repo_fallback(t, suite))
        .ok_or_else(|| {
            "No local repository is linked to the project's API folder. Right-click the folder and choose Folder Repository… to set it."
                .to_string()
        })?;
    let (backend, label) = backend(t)?;
    log::info!(
        "[INTEGRATION_TEST] code fix for '{}' ({} step(s)) in {}",
        suite.name,
        targets.len(),
        repo.display()
    );
    let handle = crate::http_test_codefix::spawn_code_fix(CodeFixInput {
        backend,
        backend_label: label,
        repo_root: repo,
        suite_name: suite.name.clone(),
        targets,
        note,
    });
    t.integration_tests.codefixes.insert(
        suite.id.clone(),
        CodeFixJob {
            suite_name: suite.name.clone(),
            handle,
            started: Instant::now(),
            status: "Starting".into(),
            task: None,
            steps: Vec::new(),
            finished: None,
        },
    );
    Ok(())
}

pub fn cancel_code_fix(t: &mut Tabular, suite_id: &str) {
    if let Some(job) = t.integration_tests.codefixes.get(suite_id) {
        job.handle.cancel();
    }
}

/// Keputusan user atas usulan perbaikan kode.
pub enum ProposalAction {
    Apply,
    KeepBranch,
    Discard,
    Check,
}

pub fn resolve_proposal(t: &mut Tabular, suite_id: &str, action: ProposalAction) {
    use crate::http_test_codefix as cf;
    if let ProposalAction::Check = action {
        if let Some(p) = t.integration_tests.proposals.get(suite_id) {
            let rx = cf::spawn_check(p);
            t.integration_tests.checks.insert(
                suite_id.to_string(),
                CheckJob {
                    rx,
                    started: Instant::now(),
                    result: None,
                },
            );
        }
        return;
    }
    let Some(p) = t.integration_tests.proposals.remove(suite_id) else {
        return;
    };
    t.integration_tests.checks.remove(suite_id);
    match action {
        ProposalAction::Apply => match cf::apply_to_working_copy(&p) {
            Ok(()) => t.toasts.success(format!(
                "Applied the fix to {} ({} file(s), not committed). Restart the API server, then run the suite again.",
                p.repo.display(),
                p.files.len()
            )),
            Err(e) => {
                t.toasts.error(e);
                // Usulan tetap bisa ditinjau atau dibuang.
                t.integration_tests
                    .proposals
                    .insert(suite_id.to_string(), p);
            }
        },
        ProposalAction::KeepBranch => match cf::keep_branch(&p) {
            Ok(branch) => t.toasts.success(format!(
                "Saved the fix as branch {branch} in {}. Merge it from the Git client when ready.",
                p.repo.display()
            )),
            Err(e) => {
                t.toasts.error(e);
                t.integration_tests
                    .proposals
                    .insert(suite_id.to_string(), p);
            }
        },
        ProposalAction::Discard => {
            if let Err(e) = cf::discard(&p) {
                t.toasts.warning(format!("Discarded, but cleanup reported: {e}"));
            } else {
                t.toasts.info("Code fix discarded");
            }
        }
        ProposalAction::Check => {}
    }
}

fn poll_code_fixes(t: &mut Tabular) {
    let mut done: Vec<(
        String,
        Result<crate::http_test_codefix::CodeFixProposal, String>,
    )> = Vec::new();
    for (suite_id, job) in t.integration_tests.codefixes.iter_mut() {
        if !job.is_running() {
            continue;
        }
        loop {
            match job.handle.rx.try_recv() {
                Ok(RepoJobEvent::Progress(step)) => {
                    job.status = match &step.detail {
                        Some(d) => format!("{} ({d})", step.description),
                        None => step.description.clone(),
                    };
                    job.steps = vec![step];
                }
                Ok(RepoJobEvent::Activity) => {}
                Ok(RepoJobEvent::Finished(result)) => {
                    done.push((suite_id.clone(), result));
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done.push((
                        suite_id.clone(),
                        Err("Code fix stopped unexpectedly".into()),
                    ));
                    break;
                }
            }
        }
    }
    for (suite_id, result) in done {
        let msg = match &result {
            Ok(p) => Ok(format!(
                "Code fix ready for review: {} file(s) in {}",
                p.files.len(),
                p.repo.display()
            )),
            Err(e) => Err(e.clone()),
        };
        match &msg {
            Ok(m) => t.toasts.success(m.clone()),
            Err(e) => t.toasts.error(format!("Code fix: {e}")),
        }
        if let Some(job) = t.integration_tests.codefixes.get_mut(&suite_id) {
            job.finished = Some(msg);
        }
        if let Ok(p) = result {
            t.integration_tests.proposals.insert(suite_id.clone(), p);
            super::integration_test_ui::open_suite(t, &suite_id);
        }
    }
    for job in t.integration_tests.checks.values_mut() {
        if job.result.is_none() {
            match job.rx.try_recv() {
                Ok(r) => job.result = Some(r),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    job.result = Some(Err("The check stopped unexpectedly".into()))
                }
            }
        }
    }
}

pub fn cancel_gen(t: &mut Tabular, suite_id: &str) {
    if let Some(job) = t.integration_tests.gens.remove(suite_id) {
        job.handle.cancel();
    }
}

pub fn cancel_suite_gen(t: &mut Tabular) {
    if let Some(job) = t.integration_tests.suite_gen.take() {
        job.handle.cancel();
    }
}

// ─── Tick ───────────────────────────────────────────────────────────────────

/// Dipanggil setiap frame dari `app_impl`.
pub fn tick(t: &mut Tabular, ctx: &egui::Context) {
    let ui = &t.integration_tests;
    if ui.runs.is_empty()
        && ui.db_checks.is_empty()
        && ui.gens.is_empty()
        && ui.suite_gen.is_none()
        && ui.validations.is_empty()
        && ui.codefixes.is_empty()
        && ui.checks.is_empty()
        && ui.login_checks.is_empty()
        && ui.repo_plans.is_empty()
    {
        return;
    }
    poll_login_checks(t);
    poll_repo_plans(t);
    poll_runs(t);
    poll_db_checks(t);
    poll_gens(t);
    poll_validations(t);
    poll_code_fixes(t);
    mirror_tasks(t);
    let ui = &t.integration_tests;
    if ui.runs.values().any(RunJob::is_running)
        || !ui.db_checks.is_empty()
        || !ui.gens.is_empty()
        || ui.suite_gen.is_some()
        || ui.validations.values().any(ValidateJob::is_running)
        || ui.codefixes.values().any(CodeFixJob::is_running)
        || ui.checks.values().any(|c| c.result.is_none())
        || !ui.login_checks.is_empty()
        || ui.repo_plans.values().any(|j| j.result.is_none())
    {
        ctx.request_repaint_after(Duration::from_millis(150));
    }
}

fn active_step(text: String) -> Vec<ProgressStep> {
    vec![ProgressStep {
        step_index: None,
        description: text,
        detail: None,
        status: ProgressStatus::Active,
        tool_name: None,
    }]
}

fn poll_runs(t: &mut Tabular) {
    let mut done: Vec<(String, TestRun, Vec<DbCheckTarget>, Vec<String>)> = Vec::new();
    let mut rotated = Vec::new();
    for (suite_id, job) in t.integration_tests.runs.iter_mut() {
        if !job.is_running() {
            continue;
        }
        let mut finished_run = None;
        loop {
            match job.handle.rx.try_recv() {
                Ok(TestEvent::StepStarted(i)) => job.live.step_started(&job.suite, i),
                Ok(TestEvent::StepFinished(r)) => job.live.step_finished(*r),
                Ok(TestEvent::CleanupStarted) => job.live.cleanup_started(),
                Ok(TestEvent::LoadTick { index, bucket }) => job.live.load_tick(index, bucket),
                Ok(TestEvent::Finished(mut summary)) => {
                    rotated.append(&mut summary.oauth_rotations.0);
                    let mut run = TestRun::from_summary(
                        &job.suite,
                        &job.scope,
                        job.run_id.clone(),
                        job.started_at,
                        *summary,
                    );
                    run.project_name = job.project_name.clone();
                    run.environment = job.environment.clone();
                    finished_run = Some(run);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    job.finished = Some(Err("The test run stopped unexpectedly".into()));
                    break;
                }
            }
        }
        if let Some(run) = finished_run {
            job.live.finish();
            let tables = http_tests::touched_tables(&job.suite, &run.results);
            job.steps = active_step("Verifying the database is clean".into());
            done.push((suite_id.clone(), run, job.db_targets.clone(), tables));
        } else if job.is_running() {
            job.steps = active_step(job.progress_text());
        }
    }
    apply_oauth_rotations(t, &rotated);
    for (suite_id, run, targets, tables) in done {
        if !tables.is_empty() && !targets.is_empty() && !run.aborted {
            let rx = spawn_db_check(targets, tables, run.run_id.clone());
            t.integration_tests
                .db_checks
                .push(DbCheckJob { suite_id, run, rx });
        } else {
            finalize(t, &suite_id, run);
        }
    }
}

/// Token OAuth 2.0 yang di-refresh selama run: runner sudah menyimpannya ke
/// file collection; salinan di memori (collection dan tab HTTP yang terbuka)
/// ikut diperbarui supaya simpan berikutnya tidak menulis token lama.
fn apply_oauth_rotations(t: &mut Tabular, rotations: &[(String, crate::http_auth::OAuthUpdate)]) {
    if rotations.is_empty() {
        return;
    }
    let changed = crate::http_collection::rotate_oauth_tokens(&mut t.yaak_workspaces, rotations);
    for tab in &mut t.query_tabs {
        let Some(state) = tab.http_client_state.as_mut() else {
            continue;
        };
        if let Some(u) = crate::http_collection::latest_oauth_rotation(
            rotations,
            &state.auth.oauth2_refresh_token,
        ) {
            state.auth.oauth2_access_token = u.access_token.clone();
            state.auth.oauth2_refresh_token = u.refresh_token.clone();
            state.auth.oauth2_expires_at = u.expires_at;
        }
        if !changed.is_empty() {
            state.workspaces = t.yaak_workspaces.clone();
        }
    }
    if changed.is_empty() {
        return;
    }
    // Simpan lagi dari memori: menutup celah bila GUI sempat menyimpan
    // salinan lama setelah runner menulis file.
    let snapshot: Vec<_> = changed
        .iter()
        .filter_map(|&i| t.yaak_workspaces.get(i).cloned())
        .collect();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || crate::http_collection::save_workspaces(&snapshot))
                .await
                .unwrap_or_else(|e| Err(format!("the save task failed: {e}")))
        },
        |t, result: Result<(), String>| {
            if let Err(e) = result {
                t.toasts.error(format!("Could not save the new token: {e}"));
            }
        },
    );
}

/// Jalankan pemeriksaan sisa data di thread terpisah dengan runtime sendiri.
fn spawn_db_check(
    targets: Vec<DbCheckTarget>,
    tables: Vec<String>,
    run_id: String,
) -> mpsc::Receiver<Vec<DbResidueCheck>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let checks = match crate::runtime::shared() {
            Some(rt) => rt.block_on(async {
                match crate::agent::core::open_cache_pool().await {
                    Ok(pool) => {
                        let session = crate::agent::core::HeadlessSession::new(pool);
                        http_tests::check_db_residue(&session, &targets, &tables, &run_id).await
                    }
                    Err(e) => {
                        log::warn!("[INTEGRATION_TEST] db check unavailable: {e}");
                        Vec::new()
                    }
                }
            }),
            None => {
                log::warn!("[INTEGRATION_TEST] db check runtime unavailable");
                Vec::new()
            }
        };
        let _ = tx.send(checks);
    });
    rx
}

fn poll_db_checks(t: &mut Tabular) {
    let mut ready = Vec::new();
    t.integration_tests
        .db_checks
        .retain_mut(|job| match job.rx.try_recv() {
            Ok(checks) => {
                job.run.db_checks = checks;
                ready.push((job.suite_id.clone(), std::mem::take(&mut job.run)));
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => {
                ready.push((job.suite_id.clone(), std::mem::take(&mut job.run)));
                false
            }
        });
    for (suite_id, run) in ready {
        finalize(t, &suite_id, run);
    }
}

/// Simpan run, kabarkan hasilnya, dan tandai job selesai.
/// Cakupan kontrak run `run_id` suite `suite_id`, bila sudah dihitung.
pub fn contract_coverage(
    t: &Tabular,
    suite_id: &str,
    run_id: &str,
) -> Option<crate::http_test_contract::ContractCoverage> {
    t.integration_tests
        .contract_coverage
        .get(suite_id)
        .filter(|(id, _)| id == run_id)
        .map(|(_, c)| c.clone())
}

/// Hitung cakupan kontrak di job latar (membaca file spesifikasi), bukan di render.
fn start_contract_coverage(t: &mut Tabular, suite_id: &str, run: &TestRun) {
    let Some(contract) = t
        .integration_tests
        .runs
        .get(suite_id)
        .and_then(|j| j.suite.contract.clone())
    else {
        return;
    };
    let suite_id = suite_id.to_string();
    let run_id = run.run_id.clone();
    let results = run.results.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                crate::http_test_contract::coverage_for(Some(&contract), None, &results)
            })
            .await
            .ok()
            .flatten()
        },
        move |t, cov| {
            if let Some(cov) = cov {
                t.integration_tests
                    .contract_coverage
                    .insert(suite_id, (run_id, cov));
            }
        },
    );
}

fn finalize(t: &mut Tabular, suite_id: &str, run: TestRun) {
    use crate::http_test_report::Verdict;
    if let Err(e) = http_tests::save_run(&run) {
        t.toasts.error(e);
    }
    if let Some(e) = &run.preflight_error {
        t.toasts.error(format!("{}: not run. {e}", run.suite_name));
        if let Some(job) = t.integration_tests.runs.get_mut(suite_id) {
            job.finished = Some(Err(e.clone()));
        }
        t.integration_tests
            .finished
            .insert(suite_id.to_string(), run);
        t.integration_tests.runs_rev += 1;
        return;
    }
    start_contract_coverage(t, suite_id, &run);
    let stats = crate::http_test_report::compute(&run);
    let mut msg = format!(
        "{}: {}. {} passed, {} failed, {} blocked.",
        run.suite_name,
        stats.verdict().label(),
        stats.tests.passed,
        stats.tests.failed + stats.tests.error,
        stats.tests.blocked
    );
    if stats.data_clean() {
        msg.push_str(" Test data cleaned up.");
    } else {
        msg.push_str(&format!(
            " {} item(s) of test data may be left behind.",
            stats.residue_items + stats.db_residue_rows as usize
        ));
    }
    log::info!("[INTEGRATION_TEST] {msg}");
    {
        let env = run
            .environment
            .as_deref()
            .map(|e| format!(" against {e}"))
            .unwrap_or_default();
        crate::engram::record(
            crate::engram::ActivityKind::Test,
            run.project_name.as_deref(),
            format!("Ran the integration test suite{env}. {msg}"),
        );
    }
    match stats.verdict() {
        Verdict::Pass => t.toasts.success(msg.clone()),
        Verdict::PassWithDeviations => t.toasts.warning(msg.clone()),
        _ => t.toasts.error(msg.clone()),
    }
    if let Some(job) = t.integration_tests.runs.get_mut(suite_id) {
        job.finished = Some(match stats.verdict() {
            Verdict::Pass | Verdict::PassWithDeviations => Ok(msg),
            _ => Err(msg),
        });
    }
    t.integration_tests
        .finished
        .insert(suite_id.to_string(), run);
    t.integration_tests.runs_rev += 1;
}

fn poll_gens(t: &mut Tabular) {
    let mut done: Vec<(String, GenResult)> = Vec::new();
    for (suite_id, job) in t.integration_tests.gens.iter_mut() {
        loop {
            match job.handle.rx.try_recv() {
                Ok(RepoJobEvent::Progress(step)) => {
                    job.status = step.detail.unwrap_or(step.description);
                }
                Ok(RepoJobEvent::Activity) => {}
                Ok(RepoJobEvent::Finished(result)) => {
                    done.push((suite_id.clone(), result));
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done.push((
                        suite_id.clone(),
                        Err("The AI stopped without a reply".into()),
                    ));
                    break;
                }
            }
        }
    }
    for (suite_id, result) in done {
        t.integration_tests.gens.remove(&suite_id);
        let tab_open = t.query_tabs.iter().any(|tab| {
            tab.integration_test_state
                .as_ref()
                .is_some_and(|s| s.suite_id() == suite_id)
        });
        if tab_open {
            t.integration_tests.gen_results.insert(suite_id, result);
            continue;
        }
        // Tidak ada tab terbuka: gabungkan langsung ke suite di disk.
        match result {
            Ok((steps, vars)) => match http_tests::load_suite(&suite_id) {
                Some(mut suite) => {
                    let n = http_tests::merge_generated_steps(&mut suite, steps, vars);
                    match http_tests::save_suite(&suite) {
                        Ok(()) => {
                            t.toasts
                                .success(format!("Added {n} AI step(s) to '{}'", suite.name));
                            auto_validate(t, &suite);
                        }
                        Err(e) => t.toasts.error(e),
                    }
                }
                None => t.toasts.warning("The suite no longer exists"),
            },
            Err(e) => t.toasts.error(format!("AI step generation failed: {e}")),
        }
    }

    let mut suites_done = None;
    if let Some(job) = t.integration_tests.suite_gen.as_mut() {
        loop {
            match job.handle.rx.try_recv() {
                Ok(RepoJobEvent::Progress(step)) => {
                    job.status = step.detail.unwrap_or(step.description);
                }
                Ok(RepoJobEvent::Activity) => {}
                Ok(RepoJobEvent::Finished(result)) => {
                    suites_done = Some((job.project_id.clone(), result));
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    suites_done = Some((
                        job.project_id.clone(),
                        Err("The AI stopped without a reply".into()),
                    ));
                    break;
                }
            }
        }
    }
    if let Some((project_id, result)) = suites_done {
        t.integration_tests.suite_gen = None;
        match result {
            Ok(mut suites) => {
                let mut first = None;
                let mut saved = Vec::new();
                for s in &mut suites {
                    s.project_id = project_id.clone();
                    match http_tests::save_suite(s) {
                        Ok(()) => {
                            first.get_or_insert_with(|| s.id.clone());
                            saved.push(s.clone());
                        }
                        Err(e) => t.toasts.error(e),
                    }
                }
                for s in &saved {
                    auto_validate(t, s);
                }
                let steps: usize = suites.iter().map(|s| s.steps.len()).sum();
                t.toasts.success(format!(
                    "AI designed {} suite(s) with {steps} step(s)",
                    suites.len()
                ));
                if let Some(id) = first {
                    super::integration_test_ui::open_suite(t, &id);
                }
            }
            Err(e) => t.toasts.error(format!("AI suite generation failed: {e}")),
        }
    }
}

fn mirror_tasks(t: &mut Tabular) {
    let bg = &mut t.background_tasks;
    let mut show: Option<String> = None;
    for (suite_id, job) in t.integration_tests.runs.iter_mut() {
        let out = bg.mirror(
            &mut job.task,
            Snapshot {
                owner: TaskOwner::IntegrationTest,
                title: &job.suite.name,
                subtitle: "Integration test run",
                steps: &job.steps,
                started_at: Some(job.started),
                last_activity_at: None,
                hidden: true,
                result: job.finished.clone(),
            },
        );
        if out.show {
            show = Some(suite_id.clone());
        }
        if out.cancel {
            job.handle.cancel();
        }
    }
    for (suite_id, job) in t.integration_tests.validations.iter_mut() {
        let title = format!("Validate {}", job.suite_name);
        let out = bg.mirror(
            &mut job.task,
            Snapshot {
                owner: TaskOwner::IntegrationTest,
                title: &title,
                subtitle: "Run against the server and fix failing steps with AI",
                steps: &job.steps,
                started_at: Some(job.started),
                last_activity_at: None,
                hidden: true,
                result: job.finished.clone(),
            },
        );
        if out.show {
            show = Some(suite_id.clone());
        }
        if out.cancel {
            job.handle.cancel();
        }
    }
    t.integration_tests
        .validations
        .retain(|_, j| j.is_running() || j.task.is_some_and(|id| bg.contains(id)));
    for (suite_id, job) in t.integration_tests.codefixes.iter_mut() {
        let title = format!("Fix API code: {}", job.suite_name);
        let out = bg.mirror(
            &mut job.task,
            Snapshot {
                owner: TaskOwner::IntegrationTest,
                title: &title,
                subtitle: "AI code fix in a separate git branch",
                steps: &job.steps,
                started_at: Some(job.started),
                last_activity_at: None,
                hidden: true,
                result: job.finished.clone(),
            },
        );
        if out.show {
            show = Some(suite_id.clone());
        }
        if out.cancel {
            job.handle.cancel();
        }
    }
    t.integration_tests
        .codefixes
        .retain(|_, j| j.is_running() || j.task.is_some_and(|id| bg.contains(id)));
    // Run selesai dibuang setelah entrinya hilang dari panel.
    t.integration_tests
        .runs
        .retain(|_, j| j.is_running() || j.task.is_some_and(|id| bg.contains(id)));
    if let Some(id) = show {
        super::integration_test_ui::open_suite(t, &id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_tests::AssertResult;

    fn suite() -> HttpTestSuite {
        let st = |id: &str, phase: StepPhase| HttpTestStep {
            id: id.into(),
            name: id.into(),
            phase,
            enabled: true,
            ..Default::default()
        };
        HttpTestSuite {
            steps: vec![
                st("login", StepPhase::Setup),
                st("create", StepPhase::Test),
                st("del", StepPhase::Cleanup),
            ],
            ..Default::default()
        }
    }

    fn done(id: &str, it: u32, pass: bool) -> StepResult {
        StepResult {
            step_id: id.into(),
            iteration: Some(it),
            status: if pass { 200 } else { 500 },
            assertions: vec![AssertResult {
                passed: pass,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn live_progress_follows_iterations() {
        let s = suite();
        let scope = RunScope::default();
        let mut p = LiveProgress::default();
        // Iterasi 1: create gagal.
        p.step_started(&s, 0);
        p.step_finished(done("login", 1, true));
        p.step_started(&s, 1);
        p.step_finished(done("create", 1, false));
        p.cleanup_started();
        p.step_started(&s, 2);
        p.step_finished(done("del", 1, true));
        // Iterasi 2 dimulai: bukan cleanup lagi, hitungan mulai dari nol.
        p.step_started(&s, 0);
        assert!(!p.in_cleanup);
        let text = p.text(&s, &scope, false);
        assert!(text.starts_with("Running 0/3"), "{text}");
        p.step_finished(done("login", 2, true));
        p.step_started(&s, 1);
        p.step_finished(done("create", 2, true));
        let text = p.text(&s, &scope, false);
        assert!(text.starts_with("Running 2/3"), "{text}");
        assert!(text.contains("row 2"), "{text}");
        // Kegagalan baris 1 tetap terlihat.
        assert!(!p.results["create"].passed());
        assert_eq!(p.results["create"].iteration, Some(1));
    }
}
