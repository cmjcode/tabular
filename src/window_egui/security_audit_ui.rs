//! Tab "Security Audit" per project: memilih scope (database, REST API,
//! kode sumber), menjalankan audit di thread latar dengan tinjauan AI
//! opsional, menampilkan temuan, menerima risiko dengan alasan, dan
//! mengekspor laporan (PDF, Markdown, HTML, JSON).
//!
//! State disimpan di memori egui seperti Data Health. Render hanya membaca
//! hasil yang sudah ada; baca disk, jaringan dan AI berjalan di thread latar.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;
use egui_icons::icons as ic;

use super::{Tabular, style};
use crate::security_audit::code::{CodeFacts, RepoTarget};
use crate::security_audit::model::{
    AiStatus, AuditRun, AuditSettings, AuditSetup, Finding, FindingSource, RunDiff, Scope,
    Severity, Skipped, diff,
};
#[cfg(not(target_os = "ios"))]
use crate::security_audit::report;
use crate::security_audit::run::{AuditRequest, Progress, Stage};
use crate::security_audit::trend::{self, TrendPoint};
use crate::security_audit::{code, run, store};

type Slot<T> = Arc<Mutex<Option<T>>>;

/// Hasil pemuatan awal dari disk.
#[derive(Clone, Default)]
struct Loaded {
    settings: AuditSettings,
    latest: Option<AuditRun>,
    previous: Option<AuditRun>,
    repos: Vec<RepoTarget>,
    repo_skips: Vec<Skipped>,
    /// Request project dan suite (untuk target uji Active API).
    requests: Vec<crate::http_collection::SavedRequest>,
    suites: Vec<crate::http_tests::HttpTestSuite>,
    /// Run terbaru dulu, paling banyak `TREND_RUNS` (Arc: state disalin tiap frame).
    history: Arc<Vec<AuditRun>>,
    /// Seri tren dari `history` dan pengaturan saat ini.
    trend: Arc<Vec<TrendPoint>>,
}

impl Loaded {
    /// Hitung ulang tren setelah riwayat atau penerimaan risiko berubah.
    fn refresh_trend(&mut self) {
        self.trend = Arc::new(trend::series(&self.history, &self.settings));
    }

    /// Run baru selesai: masuk ke depan riwayat.
    fn push_run(&mut self, run: AuditRun) {
        let history = Arc::make_mut(&mut self.history);
        history.insert(0, run);
        history.truncate(trend::TREND_RUNS);
        self.refresh_trend();
    }
}

/// Penanda tab Security Audit; state lengkapnya ada di memori egui per project.
#[derive(Clone, Debug)]
pub struct SecurityAuditTabState {
    pub project_id: String,
}

#[derive(Clone)]
struct State {
    project_id: Option<String>,
    load_job: Option<Slot<Loaded>>,
    loaded: bool,
    data: Loaded,
    env: Option<String>,
    db: bool,
    api: bool,
    code: bool,
    /// AI hanya membaca kode yang berubah sejak tinjauan AI terakhir.
    changed_only: bool,
    /// Tanyakan kerentanan dependensi ke OSV.dev (opt-in).
    osv_online: bool,
    /// Pindai riwayat git untuk rahasia yang sudah dihapus.
    scan_history: bool,
    /// Scope Active API dicentang (hanya bisa bila gerbang lolos).
    active: bool,
    active_ui: super::security_audit_active_ui::ActiveUiState,
    run_job: Option<Slot<Result<AuditRun, String>>>,
    /// Kemajuan audit yang sedang berjalan, ditulis thread latar.
    live: Arc<Mutex<Live>>,
    /// Daftar langkah audit yang sedang berjalan (dibuat saat mulai).
    plan: Vec<PlanStep>,
    started: Option<std::time::Instant>,
    cancel: Arc<AtomicBool>,
    confirm_production: bool,
    filter_scope: Option<Scope>,
    min_severity: Severity,
    search: String,
    expanded: HashSet<String>,
    /// (fingerprint, alasan yang sedang ditulis)
    accepting: Option<(String, String)>,
    export_job: Option<Slot<Result<PathBuf, String>>>,
    last_export: Option<PathBuf>,
    /// Teks jam jadwal yang sedang diketik (HH:MM).
    schedule_time: String,
    /// Fokus ke baris jadwal pada frame berikutnya (menu Audit Schedule…).
    focus_schedule: bool,
    /// Tren juga menampilkan Low dan Info.
    trend_all: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            project_id: None,
            load_job: None,
            loaded: false,
            data: Loaded::default(),
            env: None,
            db: true,
            api: true,
            code: true,
            changed_only: true,
            osv_online: false,
            scan_history: true,
            active: false,
            active_ui: Default::default(),
            run_job: None,
            live: Arc::new(Mutex::new(Live::default())),
            plan: Vec::new(),
            started: None,
            cancel: Arc::new(AtomicBool::new(false)),
            confirm_production: false,
            filter_scope: None,
            min_severity: Severity::Info,
            search: String::new(),
            expanded: HashSet::new(),
            accepting: None,
            export_job: None,
            last_export: None,
            schedule_time: crate::data_checks::CheckSchedule::default().daily_at,
            focus_schedule: false,
            trend_all: false,
        }
    }
}

/// State semua project yang pernah dibuka, per id project.
#[derive(Clone, Default)]
struct States(std::collections::HashMap<String, State>);

fn states_id() -> egui::Id {
    egui::Id::new("security_audit_states")
}

fn load(ctx: &egui::Context, project_id: &str) -> State {
    ctx.data_mut(|d| {
        d.get_temp::<States>(states_id())
            .and_then(|all| all.0.get(project_id).cloned())
    })
    .unwrap_or_default()
}

fn store_state(ctx: &egui::Context, st: State) {
    let Some(id) = st.project_id.clone() else {
        return;
    };
    ctx.data_mut(|d| {
        let mut all = d.get_temp::<States>(states_id()).unwrap_or_default();
        all.0.insert(id, st);
        d.insert_temp(states_id(), all);
    });
}

fn project_ids(ctx: &egui::Context) -> Vec<String> {
    ctx.data_mut(|d| {
        d.get_temp::<States>(states_id())
            .map(|all| all.0.keys().cloned().collect())
            .unwrap_or_default()
    })
}

/// Ada audit yang sedang berjalan (ikon header menyala).
pub fn is_running(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| {
        d.get_temp::<States>(states_id())
            .is_some_and(|all| all.0.values().any(|s| s.run_job.is_some()))
    })
}

/// Audit project ini sedang berjalan atau dimuat dari tab (dipakai penjadwal).
pub(crate) fn project_running(ctx: &egui::Context, project_id: &str) -> bool {
    ctx.data_mut(|d| {
        d.get_temp::<States>(states_id())
            .and_then(|all| all.0.get(project_id).map(|s| s.run_job.is_some()))
            .unwrap_or(false)
    })
}

/// Muat ulang tab yang terbuka setelah run di luar tab (run terjadwal),
/// kecuali tab itu sedang menjalankan atau memuat sesuatu.
pub(crate) fn reload_if_idle(t: &Tabular, ctx: &egui::Context, project_id: &str) {
    let mut st = load(ctx, project_id);
    if st.project_id.is_none() || st.run_job.is_some() || st.load_job.is_some() {
        return;
    }
    let Some(project) = t.projects.list.iter().find(|p| p.id == project_id).cloned() else {
        return;
    };
    begin_load(t, &mut st, &project);
    store_state(ctx, st);
}

fn take<T>(slot: &Option<Slot<T>>) -> Option<T> {
    slot.as_ref()
        .and_then(|s| s.lock().ok().and_then(|mut g| g.take()))
}

fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Slot<T> {
    let slot: Slot<T> = Arc::new(Mutex::new(None));
    let out = slot.clone();
    std::thread::spawn(move || {
        let v = f();
        if let Ok(mut g) = out.lock() {
            *g = Some(v);
        }
    });
    slot
}

// ─── Helper murni (dites) ───────────────────────────────────────────────────

/// Satu baris di daftar langkah audit.
#[derive(Clone, Debug, PartialEq)]
struct PlanStep {
    stage: Stage,
    /// Indeks item (repository) bila tahap punya satu baris per item.
    item: Option<usize>,
    title: String,
    detail: String,
}

/// Kemajuan yang dilaporkan runner: tahap yang sudah dimulai dan kabar terakhir.
#[derive(Clone, Debug, Default)]
struct Live {
    seen: Vec<Stage>,
    last: Option<Progress>,
}

impl Live {
    fn push(&mut self, p: Progress) {
        let stage = match &p {
            Progress::Stage(s) | Progress::Item { stage: s, .. } => *s,
        };
        if !self.seen.contains(&stage) {
            self.seen.push(stage);
        }
        self.last = Some(p);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepState {
    Pending,
    Running,
    Done,
    Skipped,
}

/// Langkah yang akan dijalankan, urut sesuai `run::run_audit`.
fn plan_steps(db: bool, api: bool, code: bool, repos: &[RepoTarget], ai: bool) -> Vec<PlanStep> {
    let step = |stage, item, title: String, detail: &str| PlanStep {
        stage,
        item,
        title,
        detail: detail.to_string(),
    };
    let mut out = Vec::new();
    if db {
        out.push(step(
            Stage::Databases,
            None,
            "Database configuration".into(),
            "Users, privileges, transport encryption and table settings",
        ));
    }
    if api || code {
        let detail = if code {
            "Secrets, risky code patterns, Docker files, dependencies, git history and routes"
        } else {
            "Routes for the API inventory"
        };
        for (i, r) in repos.iter().enumerate() {
            out.push(step(
                Stage::Code,
                Some(i),
                format!("Scan {}", r.label),
                detail,
            ));
        }
    }
    if api {
        out.push(step(
            Stage::Api,
            None,
            "REST API".into(),
            "Saved GET requests, sent with and without credentials",
        ));
    }
    if ai && (db || api) {
        out.push(step(
            Stage::Ai,
            None,
            "AI review of databases and API".into(),
            "Confirms the findings and suggests what the rules missed",
        ));
    }
    if ai && code {
        for (i, r) in repos.iter().enumerate() {
            out.push(step(
                Stage::CodeAi,
                Some(i),
                format!("AI reads {}", r.label),
                "A private copy of the last commit",
            ));
        }
    }
    out
}

/// Keterangan langkah "AI reads": hanya perubahan sejak commit tinjauan
/// sebelumnya, atau seluruh repository bila belum pernah ditinjau.
fn describe_code_review(plan: &mut [PlanStep], repos: &[RepoTarget], latest: Option<&AuditRun>) {
    for step in plan.iter_mut().filter(|p| p.stage == Stage::CodeAi) {
        let Some(repo) = step.item.and_then(|i| repos.get(i)) else {
            continue;
        };
        let since = latest.and_then(|r| {
            r.code_basis
                .iter()
                .find(|b| b.repo == repo.label && b.ai_reviewed)
                .and_then(|b| b.commit.clone())
        });
        step.detail = match since {
            Some(c) => format!("Only files changed since commit {c}"),
            None => "First review: the whole repository (private copy of the last commit)".into(),
        };
    }
}

/// Keadaan tiap langkah, pecahan untuk progress bar, dan keterangan item
/// yang sedang dikerjakan (mis. nama koneksi) bila langkahnya tidak per item.
fn step_states(plan: &[PlanStep], live: &Live) -> (Vec<StepState>, f32, Option<String>) {
    let n = plan.len();
    let mut sub = 0.0f32;
    let mut note = None;
    let current = match &live.last {
        None => None,
        Some(Progress::Stage(Stage::Done)) => Some(n),
        Some(Progress::Stage(s)) => plan.iter().position(|p| p.stage == *s),
        Some(Progress::Item {
            stage,
            index,
            total,
            label,
        }) => plan
            .iter()
            .position(|p| p.stage == *stage && p.item == Some(*index))
            .or_else(|| {
                let i = plan
                    .iter()
                    .position(|p| p.stage == *stage && p.item.is_none())?;
                sub = *index as f32 / (*total).max(1) as f32;
                note = Some(format!("{label} ({} of {total})", index + 1));
                Some(i)
            }),
    };
    let states = (0..n)
        .map(|i| match current {
            Some(c) if i < c => {
                if live.seen.contains(&plan[i].stage) {
                    StepState::Done
                } else {
                    StepState::Skipped
                }
            }
            Some(c) if i == c => StepState::Running,
            _ => StepState::Pending,
        })
        .collect();
    let fraction = match current {
        Some(c) if n > 0 => ((c as f32 + sub) / n as f32).min(1.0),
        Some(_) => 1.0,
        None => 0.0,
    };
    (states, fraction, note)
}

fn elapsed_text(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// "At risk: 1 critical, 2 high, ..." dari temuan aturan yang terbuka.
fn summary_line(run: &AuditRun, settings: &AuditSettings) -> String {
    let open = run.open_findings(settings);
    if open.is_empty() {
        return "Clean: no open findings".to_string();
    }
    let parts: Vec<String> = Severity::ALL
        .iter()
        .map(|s| {
            let n = open.iter().filter(|f| f.severity == *s).count();
            format!("{n} {}", s.label().to_ascii_lowercase())
        })
        .collect();
    format!("{}: {}", run.verdict(settings), parts.join(", "))
}

fn matches_filter(f: &Finding, scope: Option<Scope>, min: Severity, search: &str) -> bool {
    if scope.is_some_and(|s| s != f.scope) || f.severity < min {
        return false;
    }
    let q = search.trim().to_lowercase();
    q.is_empty()
        || [&f.title, &f.target, &f.check, &f.evidence]
            .iter()
            .any(|s| s.to_lowercase().contains(&q))
}

/// Teks monospace; `RichText::monospace()` tidak berefek karena font UI di-override.
fn mono(text: &str) -> egui::RichText {
    egui::RichText::new(text).family(egui::FontFamily::Monospace)
}

fn severity_color(s: Severity) -> egui::Color32 {
    match s {
        Severity::Critical => egui::Color32::from_rgb(170, 30, 40),
        Severity::High => egui::Color32::from_rgb(204, 72, 40),
        Severity::Medium => egui::Color32::from_rgb(200, 140, 30),
        Severity::Low => egui::Color32::from_rgb(60, 120, 180),
        Severity::Info => egui::Color32::from_rgb(120, 128, 138),
    }
}

fn ai_status_line(label: &str, s: &AiStatus) -> String {
    match s {
        AiStatus::NotRequested => format!("{label}: AI review not requested"),
        AiStatus::Used { backend } => format!("{label}: reviewed by {backend}"),
        AiStatus::Failed { reason } => format!("{label}: AI review did not complete ({reason})"),
    }
}

// ─── Buka / muat ────────────────────────────────────────────────────────────

/// Muat settings, run terakhir (sampai `TREND_RUNS`, untuk tren) dan daftar repository di thread latar.
fn begin_load(t: &Tabular, st: &mut State, project: &crate::project::Project) {
    st.loaded = false;
    let workspaces = t.yaak_workspaces.clone();
    let project = project.clone();
    st.load_job = Some(spawn(move || {
        let dir = store::audit_dir();
        let settings = store::load_settings_in(&dir, &project.id);
        // Dua run terbaru untuk tampilan sekarang, sisanya untuk tren.
        let history = store::load_runs_in(&dir, &project.id, trend::TREND_RUNS);
        let setups = crate::repo_setup::store::RepoSetupStore::default().setups;
        let (repos, repo_skips) = code::project_repos(&project, &workspaces, &setups);
        let requests = crate::security_audit::api::project_requests(&project, &workspaces);
        let suites = crate::http_tests::load_project_suites(&project.id);
        let mut loaded = Loaded {
            settings,
            latest: history.first().cloned(),
            previous: history.get(1).cloned(),
            repos,
            repo_skips,
            requests,
            suites,
            history: Arc::new(history),
            trend: Arc::default(),
        };
        loaded.refresh_trend();
        loaded
    }));
}

/// Buka tab Security Audit project aktif (ikon header, menu bar, palette).
/// Tab yang sudah ada untuk project itu diaktifkan saja.
pub fn open_for_active_project(t: &mut Tabular, ctx: &egui::Context) {
    super::project_ui::ensure_loaded(t);
    let Some(id) = super::project_ui::active(t).map(|p| p.id.clone()) else {
        t.toasts
            .error("Select a project first: a Security Audit belongs to a project.".to_string());
        return;
    };
    open_for_project(t, ctx, &id);
}

/// Menu Project > Audit Schedule…: buka tab audit project aktif dengan
/// baris jadwal difokuskan.
pub fn open_schedule_for_active_project(t: &mut Tabular, ctx: &egui::Context) {
    open_for_active_project(t, ctx);
    let Some(id) = super::project_ui::active(t).map(|p| p.id.clone()) else {
        return;
    };
    let mut st = load(ctx, &id);
    if st.project_id.is_some() {
        st.focus_schedule = true;
        store_state(ctx, st);
    }
}

/// Buka tab Security Audit untuk `project_id` (dipakai juga pemulihan sesi).
/// `false` bila project itu tidak ada.
pub fn open_for_project(t: &mut Tabular, ctx: &egui::Context, project_id: &str) -> bool {
    super::project_ui::ensure_loaded(t);
    let Some(p) = t.projects.list.iter().find(|p| p.id == project_id).cloned() else {
        return false;
    };
    if let Some(idx) = t.query_tabs.iter().position(|tab| {
        tab.security_audit_state
            .as_ref()
            .is_some_and(|s| s.project_id == p.id)
    }) {
        crate::editor::switch_to_tab(t, idx);
        return true;
    }
    let mut st = load(ctx, &p.id);
    if st.project_id.is_none() {
        st = State {
            project_id: Some(p.id.clone()),
            env: p.active_environment().map(|e| e.name.clone()),
            ..Default::default()
        };
    }
    if st.run_job.is_none() {
        begin_load(t, &mut st, &p);
    }
    store_state(ctx, st);
    crate::editor::create_new_tab(t, format!("Security Audit: {}", p.name), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.security_audit_state = Some(SecurityAuditTabState {
            project_id: p.id.clone(),
        });
    }
    true
}

// ─── Job latar ──────────────────────────────────────────────────────────────

enum Action {
    Run,
    Cancel,
    ProductionAnswer(bool),
    SetUseAi(bool),
    SetSchedule(crate::data_checks::CheckSchedule),
    Accept(String, String),
    Reopen(String),
    // Tombol ekspor tidak dirender di iOS (tidak ada dialog simpan file).
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    Export,
    OpenExport,
    Active(super::security_audit_active_ui::ActiveAction),
}

/// Status AI: Ok(label backend) atau Err(alasan tidak tersedia).
fn ai_availability(t: &Tabular) -> Result<String, String> {
    let target = t.effective_chat_target();
    if matches!(target, crate::config::ChatTarget::Api)
        && !crate::privacy::allowed(crate::privacy::NetCategory::Ai)
    {
        return Err("AI network access is turned off in Privacy settings".to_string());
    }
    crate::ai_assistant::backend_ready_for(t, target)?;
    Ok(crate::ai_assistant::backend_label_for(t, target))
}

/// Ambil hasil job yang sudah selesai (muat, audit, ekspor).
fn collect_jobs(t: &mut Tabular, st: &mut State) {
    if let Some(data) = take(&st.load_job) {
        st.load_job = None;
        // Setup tersimpan dipulihkan; environment hanya bila masih ada.
        if let (Some(setup), None) = (&data.settings.setup, &st.run_job) {
            st.db = setup.databases;
            st.api = setup.api;
            st.code = setup.code;
            st.changed_only = setup.changed_code_only;
            st.osv_online = setup.osv_online;
            st.scan_history = setup.scan_history;
            if let Some(env) = &setup.environment
                && let Some(p) = st
                    .project_id
                    .as_deref()
                    .and_then(|id| t.projects.list.iter().find(|p| p.id == id))
                && p.env(env).is_some()
            {
                st.env = Some(env.clone());
            }
        }
        if let Some(s) = &data.settings.schedule {
            st.schedule_time = s.daily_at.clone();
        }
        st.data = data;
        st.loaded = true;
    }
    if let Some(res) = take(&st.run_job) {
        st.run_job = None;
        match res {
            Ok(run) => {
                let line = summary_line(&run, &st.data.settings);
                crate::engram::record(
                    crate::engram::ActivityKind::Test,
                    Some(&run.project_name),
                    format!("Ran the Security Audit: {line}"),
                );
                if run.worst(&st.data.settings) >= Some(Severity::High) {
                    t.toasts.error(format!("Security Audit: {line}"));
                } else {
                    t.toasts.info(format!("Security Audit: {line}"));
                }
                st.data.previous = st.data.latest.take();
                st.data.latest = Some(run.clone());
                st.data.push_run(run);
            }
            Err(e) => t.toasts.error(format!("Security Audit: {e}")),
        }
    }
    if let Some(res) = take(&st.export_job) {
        st.export_job = None;
        match res {
            Ok(path) => {
                t.toasts
                    .success(format!("Report saved to {}", path.display()));
                st.last_export = Some(path);
            }
            Err(e) => t.toasts.error(format!("Export report: {e}")),
        }
    }
}

/// Dipanggil tiap frame: menyelesaikan job semua project (juga saat tab
/// tidak aktif) dan menampilkan konfirmasi probe Production.
pub fn poll(t: &mut Tabular, ctx: &egui::Context) {
    for id in project_ids(ctx) {
        let mut st = load(ctx, &id);
        let busy = st.load_job.is_some() || st.run_job.is_some() || st.export_job.is_some();
        if !busy && !st.confirm_production {
            continue;
        }
        collect_jobs(t, &mut st);
        if st.run_job.is_some() || st.load_job.is_some() || st.export_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if st.confirm_production {
            let answer = match style::confirm_dialog(
                ctx,
                &format!("security_audit_production_{id}"),
                "Probe a Production API?",
                "Security Audit will send the saved GET requests of this project to the Production servers, each once with and once without credentials. Nothing is written.",
                "Probe Production",
            ) {
                style::ConfirmChoice::Pending => None,
                style::ConfirmChoice::Confirmed => Some(true),
                style::ConfirmChoice::Cancelled => Some(false),
            };
            if let Some(allow) = answer
                && let Some(project) = t.projects.list.iter().find(|p| p.id == id).cloned()
            {
                apply(t, &mut st, &project, Action::ProductionAnswer(allow));
            }
        }
        store_state(ctx, st);
    }
}

// ─── Render tab ─────────────────────────────────────────────────────────────

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    render_tab(t, ui, t.active_tab_index);
}

/// Render tab Security Audit pada index `idx` (panel utama atau panel kanan).
pub fn render_tab(t: &mut Tabular, ui: &mut egui::Ui, idx: usize) {
    let Some(id) = t
        .query_tabs
        .get(idx)
        .and_then(|tab| tab.security_audit_state.as_ref())
        .map(|s| s.project_id.clone())
    else {
        return;
    };
    let ctx = ui.ctx().clone();
    let Some(project) = t.projects.list.iter().find(|p| p.id == id).cloned() else {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| ui.label("This project no longer exists."));
        return;
    };
    let mut st = load(&ctx, &id);
    if st.project_id.is_none() {
        st.project_id = Some(id.clone());
        st.env = project.active_environment().map(|e| e.name.clone());
        begin_load(t, &mut st, &project);
    }
    let ai = ai_availability(t);
    let mut actions: Vec<Action> = Vec::new();
    page(ui, &mut st, &project, &ai, &mut actions);
    for a in actions {
        // Satu audit per project: run manual menunggu run terjadwal.
        if matches!(a, Action::Run) && super::security_audit_schedule::scheduled_running(&ctx, &id)
        {
            t.toasts.info(
                "A scheduled audit of this project is running. Try again when it finishes."
                    .to_string(),
            );
            continue;
        }
        apply(t, &mut st, &project, a);
    }
    persist_setup(t, &mut st, &project);
    store_state(&ctx, st);
}

fn page(
    ui: &mut egui::Ui,
    st: &mut State,
    project: &crate::project::Project,
    ai: &Result<String, String>,
    actions: &mut Vec<Action>,
) {
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: 16,
            right: 16,
            top: 12,
            bottom: 8,
        })
        .show(ui, |ui| {
            header(ui, st, project, actions);
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(8.0);
            if !st.loaded {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading…");
                });
                return;
            }
            let avail = ui.available_size();
            let setup_w = 300.0_f32.min((avail.x * 0.4).max(240.0));
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(setup_w, avail.y),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("sa_setup_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| setup_panel(ui, st, project, ai, actions));
                    },
                );
                ui.add_space(12.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), avail.y),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("sa_main_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if st.run_job.is_some() {
                                    progress_panel(ui, st);
                                } else if let Some(run) = st.data.latest.clone() {
                                    let changes = diff(st.data.previous.as_ref(), &run);
                                    summary_card(ui, st, &run, &changes);
                                    ui.add_space(12.0);
                                    findings_list(ui, st, &run, &changes, actions);
                                    ui.add_space(12.0);
                                    lower_sections(ui, st, &run, actions);
                                } else {
                                    ui.add_space(60.0);
                                    style::empty_state(
                                        ui,
                                        ic::ICON_SHIELD.codepoint,
                                        "No audit yet",
                                        "Choose what to check on the left, then press Run audit.",
                                    );
                                }
                            });
                    },
                );
            });
        });
}

fn header(
    ui: &mut egui::Ui,
    st: &State,
    project: &crate::project::Project,
    actions: &mut Vec<Action>,
) {
    let running = st.run_job.is_some();
    let muted = style::theme_muted_text(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(ic::ICON_SECURITY.codepoint)
                .size(26.0)
                .color(style::theme_accent(ui.ctx())),
        );
        ui.vertical(|ui| {
            ui.label(egui::RichText::new("Security Audit").strong().size(18.0));
            ui.label(
                egui::RichText::new(format!(
                    "{}  ·  read-only checks of databases, REST API and source code",
                    project.name
                ))
                .size(12.0)
                .color(muted),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if running {
                if ui
                    .add_enabled(
                        !st.cancel.load(Ordering::SeqCst),
                        egui::Button::new(format!("{} Cancel", ic::ICON_STOP.codepoint)),
                    )
                    .on_hover_text("Stop after the current step. Checks already done are kept.")
                    .clicked()
                {
                    actions.push(Action::Cancel);
                }
                return;
            }
            let any = st.loaded && (st.db || st.api || (st.code && !st.data.repos.is_empty()));
            if ui
                .add_enabled(
                    any,
                    style::btn_primary_ctx(
                        ui.ctx(),
                        format!("{} Run audit", ic::ICON_PLAY_ARROW.codepoint),
                    ),
                )
                .on_disabled_hover_text("Choose at least one area to check")
                .clicked()
            {
                actions.push(Action::Run);
            }
            #[cfg(not(target_os = "ios"))]
            if st.data.latest.is_some()
                && ui
                    .add_enabled(
                        st.export_job.is_none(),
                        egui::Button::new(format!(
                            "{} Export report…",
                            ic::ICON_DOWNLOAD.codepoint
                        )),
                    )
                    .on_hover_text("PDF, Markdown, HTML or JSON")
                    .clicked()
            {
                actions.push(Action::Export);
            }
            if st.last_export.is_some()
                && ui
                    .button(format!("{} Open report", ic::ICON_OPEN_IN_NEW.codepoint))
                    .on_hover_text(
                        st.last_export
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    )
                    .clicked()
            {
                actions.push(Action::OpenExport);
            }
        });
    });
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(11.0)
            .strong()
            .color(style::theme_muted_text(ui.ctx())),
    );
    ui.add_space(2.0);
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(11.5)
                .color(style::theme_muted_text(ui.ctx())),
        )
        .wrap(),
    );
}

/// Jam jadwal: `H:MM` atau `HH:MM`, dinormalkan ke `HH:MM`.
pub(crate) fn validate_daily_at(s: &str) -> Result<String, &'static str> {
    crate::data_checks::parse_hhmm(s)
        .map(|m| format!("{:02}:{:02}", m / 60, m % 60))
        .ok_or("Use HH:MM, for example 06:00")
}

/// Baris jadwal harian: jam, aktif, environment. Disimpan saat jam selesai
/// diketik, kotak centang berubah, atau environment dipilih.
fn schedule_row(
    ui: &mut egui::Ui,
    st: &mut State,
    project: &crate::project::Project,
    actions: &mut Vec<Action>,
) {
    let saved = st.data.settings.schedule.clone().unwrap_or_default();
    let mut enabled = saved.enabled;
    let mut env = saved.environment.clone();
    let mut changed = false;
    let muted = style::theme_muted_text(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(ic::ICON_SCHEDULE.codepoint).color(muted));
        ui.label(egui::RichText::new("Run daily at").strong());
        let field = ui.add(
            egui::TextEdit::singleline(&mut st.schedule_time)
                .hint_text("06:00")
                .desired_width(52.0),
        );
        if std::mem::take(&mut st.focus_schedule) {
            field.request_focus();
            field.scroll_to_me(Some(egui::Align::Center));
        }
        if field.lost_focus() {
            changed = true;
        }
        if ui.checkbox(&mut enabled, "Enabled").changed() {
            changed = true;
        }
    });
    let invalid = validate_daily_at(&st.schedule_time).err();
    if let Some(e) = invalid {
        ui.label(
            egui::RichText::new(e)
                .size(style::tokens::TEXT_CAPTION)
                .color(style::tone_color(ui.ctx(), style::Tone::Warning)),
        );
    }
    ui.add_space(4.0);
    const SAME: &str = "Same as Audit setup";
    egui::ComboBox::from_id_salt("security_audit_schedule_env")
        .width(ui.available_width() - 8.0)
        .selected_text(env.clone().unwrap_or_else(|| SAME.to_string()))
        .show_ui(ui, |ui| {
            changed |= ui.selectable_value(&mut env, None, SAME).changed();
            for e in &project.environments {
                changed |= ui
                    .selectable_value(&mut env, Some(e.name.clone()), &e.name)
                    .changed();
            }
        });
    ui.add_space(4.0);
    hint(
        ui,
        "Rules only, no AI. Runs while Tabular is open; use the tabular audit command from cron when it is closed.",
    );
    if !changed {
        return;
    }
    // Jam tidak valid: tidak disimpan, pesan di atas tetap tampil.
    let Ok(daily_at) = validate_daily_at(&st.schedule_time) else {
        return;
    };
    st.schedule_time = daily_at.clone();
    let next = crate::data_checks::CheckSchedule {
        enabled,
        daily_at,
        environment: env,
    };
    if st.data.settings.schedule.as_ref() != Some(&next) {
        actions.push(Action::SetSchedule(next));
    }
}

/// Kolom kiri: environment, scope, repository, AI.
fn setup_panel(
    ui: &mut egui::Ui,
    st: &mut State,
    project: &crate::project::Project,
    ai: &Result<String, String>,
    actions: &mut Vec<Action>,
) {
    let running = st.run_job.is_some();
    style::theme_card_frame(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new("Audit setup").strong().size(14.0));
        hint(ui, "Saved for this project and restored next time.");
        ui.add_space(10.0);
        ui.add_enabled_ui(!running, |ui| {
            section_label(ui, "ENVIRONMENT");
            egui::ComboBox::from_id_salt("security_audit_env")
                .width(ui.available_width() - 8.0)
                .selected_text(st.env.clone().unwrap_or_else(|| "All".to_string()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.env, None, "All");
                    for e in &project.environments {
                        ui.selectable_value(&mut st.env, Some(e.name.clone()), &e.name);
                    }
                });
            let production = st
                .env
                .as_deref()
                .and_then(|n| project.env(n))
                .and_then(|e| e.environment())
                == Some(crate::connection_env::Environment::Production);
            if production {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let c = style::theme_warning(ui.ctx());
                    style::render_badge(ui, "PRODUCTION", c.gamma_multiply(0.2), c);
                    hint(ui, "API probes ask for confirmation first");
                });
            }
            ui.add_space(12.0);

            section_label(ui, "SCOPE");
            let has_repos = !st.data.repos.is_empty();
            let scope_row = |ui: &mut egui::Ui, value: &mut bool, label: &str, desc: &str, on: bool| {
                ui.add_enabled_ui(on, |ui| {
                    ui.checkbox(value, egui::RichText::new(label).strong());
                    ui.indent(label, |ui| hint(ui, desc));
                });
                ui.add_space(4.0);
            };
            scope_row(
                ui,
                &mut st.db,
                "Databases",
                "Users, privileges, transport encryption, table settings",
                true,
            );
            scope_row(
                ui,
                &mut st.api,
                "REST API",
                "Saved GET requests, with and without credentials",
                true,
            );
            scope_row(
                ui,
                &mut st.code,
                "Source code",
                if has_repos {
                    "Secrets, risky code patterns, dependencies"
                } else {
                    "No local repository folder in this project"
                },
                has_repos,
            );
            {
                let actx = super::security_audit_active_ui::ActiveContext::new(
                    project,
                    st.env.clone(),
                    &st.data.settings,
                    &st.data.requests,
                    &st.data.suites,
                );
                if actx.gate.is_err() {
                    st.active = false;
                }
                ui.add_enabled(
                    actx.gate.is_ok(),
                    egui::Checkbox::new(&mut st.active, "Active API"),
                );
                ui.indent("sa_active_section", |ui| {
                    for a in super::security_audit_active_ui::active_section(
                        ui,
                        &mut st.active_ui,
                        &actx,
                    ) {
                        actions.push(Action::Active(a));
                    }
                });
                ui.add_space(style::tokens::SPACE_XS);
            }
            ui.indent("sa_code_options", |ui| {
                ui.add_enabled_ui(st.code && has_repos, |ui| {
                    ui.checkbox(&mut st.osv_online, "Check dependencies online (OSV.dev)");
                    ui.indent("sa_osv_hint", |ui| {
                        hint(
                            ui,
                            "Sends package names and versions to osv.dev; nothing else.",
                        )
                    });
                    ui.add_space(style::tokens::SPACE_XS);
                    ui.checkbox(&mut st.scan_history, "Scan git history");
                    ui.indent("sa_history_hint", |ui| {
                        hint(
                            ui,
                            "Finds secrets that were removed from the files but stay in old commits. Read locally.",
                        )
                    });
                });
            });
            ui.add_space(8.0);

            section_label(ui, "REPOSITORIES");
            if !has_repos {
                hint(ui, "None. Set one up with Project > Set Up from Git Folder.");
            }
            for r in &st.data.repos {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(ic::ICON_FOLDER.codepoint)
                            .color(style::theme_muted_text(ui.ctx())),
                    );
                    ui.label(&r.label)
                        .on_hover_text(r.root.display().to_string());
                });
            }
            ui.add_space(12.0);

            section_label(ui, "AI REVIEW");
            let mut use_ai = st.data.settings.use_ai;
            match ai {
                Ok(label) => {
                    if ui
                        .checkbox(&mut use_ai, egui::RichText::new("Use AI review").strong())
                        .changed()
                    {
                        actions.push(Action::SetUseAi(use_ai));
                    }
                    ui.indent("sa_ai_label", |ui| hint(ui, label));
                    ui.add_space(4.0);
                    ui.add_enabled_ui(use_ai && st.code && has_repos, |ui| {
                        ui.checkbox(&mut st.changed_only, "Only code changed since the last review");
                        ui.indent("sa_changed_hint", |ui| {
                            hint(
                                ui,
                                "The AI reads only files changed since the commit it last reviewed. Rule checks still scan every file, locally.",
                            )
                        });
                    });
                }
                Err(reason) => {
                    let mut off = false;
                    ui.add_enabled(false, egui::Checkbox::new(&mut off, "Use AI review"));
                    ui.indent("sa_ai_reason", |ui| hint(ui, reason));
                }
            }
            ui.add_space(12.0);

            section_label(ui, "SCHEDULE");
            schedule_row(ui, st, project, actions);
        });
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(ic::ICON_INFO.codepoint)
                    .color(style::theme_muted_text(ui.ctx())),
            );
            hint(
                ui,
                "Nothing is written. Secrets, row values and response bodies never reach the AI or the report.",
            );
        });
    });
}

/// Panel kemajuan selama audit berjalan: progress bar dan daftar langkah.
fn progress_panel(ui: &mut egui::Ui, st: &State) {
    let live = st.live.lock().map(|g| g.clone()).unwrap_or_default();
    let (states, fraction, note) = step_states(&st.plan, &live);
    let finished = states
        .iter()
        .filter(|s| matches!(s, StepState::Done | StepState::Skipped))
        .count();
    let cancelling = st.cancel.load(Ordering::SeqCst);
    let muted = style::theme_muted_text(ui.ctx());
    let accent = style::theme_info(ui.ctx());
    let elapsed = st.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);

    style::theme_card_frame(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(ic::ICON_SECURITY.codepoint)
                    .size(18.0)
                    .color(accent),
            );
            ui.label(
                egui::RichText::new(if cancelling {
                    "Cancelling audit…"
                } else {
                    "Audit in progress"
                })
                .strong()
                .size(16.0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        ic::ICON_TIMER.codepoint,
                        elapsed_text(elapsed)
                    ))
                    .color(muted),
                );
            });
        });
        ui.label(
            egui::RichText::new(
                "Read-only checks. You can keep working; the result appears here when it is done.",
            )
            .size(12.0)
            .color(muted),
        );
        ui.add_space(8.0);
        ui.add(egui::ProgressBar::new(fraction).fill(accent).text(format!(
            "Step {} of {}  ·  {:.0}%",
            (finished + 1).min(st.plan.len().max(1)),
            st.plan.len(),
            fraction * 100.0
        )));
        ui.add_space(10.0);

        egui::ScrollArea::vertical()
            .max_height(ui.available_height().max(160.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, (step, state)) in st.plan.iter().zip(&states).enumerate() {
                    if i > 0 {
                        ui.add_space(2.0);
                    }
                    step_row(ui, step, *state, note.as_deref(), muted);
                }
            });
    });
}

fn step_row(
    ui: &mut egui::Ui,
    step: &PlanStep,
    state: StepState,
    note: Option<&str>,
    muted: egui::Color32,
) {
    let ctx = ui.ctx().clone();
    let (fill, title) = match state {
        StepState::Running => (
            style::theme_info(&ctx).gamma_multiply(0.12),
            egui::RichText::new(&step.title).strong(),
        ),
        StepState::Pending => (
            egui::Color32::TRANSPARENT,
            egui::RichText::new(&step.title).color(muted),
        ),
        _ => (egui::Color32::TRANSPARENT, egui::RichText::new(&step.title)),
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(20.0, 18.0),
                    egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                    |ui| match state {
                        StepState::Running => {
                            ui.add(egui::Spinner::new().size(14.0));
                        }
                        StepState::Done => {
                            ui.label(
                                egui::RichText::new(ic::ICON_CHECK_CIRCLE.codepoint)
                                    .color(style::theme_success(&ctx)),
                            );
                        }
                        StepState::Skipped => {
                            ui.label(
                                egui::RichText::new(ic::ICON_DO_NOT_DISTURB_ON.codepoint)
                                    .color(muted),
                            );
                        }
                        StepState::Pending => {
                            ui.label(
                                egui::RichText::new(ic::ICON_RADIO_BUTTON_UNCHECKED.codepoint)
                                    .color(muted),
                            );
                        }
                    },
                );
                ui.vertical(|ui| {
                    ui.label(title);
                    let detail = match (state, note) {
                        (StepState::Running, Some(n)) if step.item.is_none() => {
                            format!("{} · now: {n}", step.detail)
                        }
                        _ => step.detail.clone(),
                    };
                    ui.label(egui::RichText::new(detail).size(11.5).color(muted));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (text, color) = match state {
                        StepState::Running => ("Running", style::theme_info(&ctx)),
                        StepState::Done => ("Done", style::theme_success(&ctx)),
                        StepState::Skipped => ("Skipped", muted),
                        StepState::Pending => ("Waiting", muted),
                    };
                    ui.label(egui::RichText::new(text).size(12.0).color(color));
                });
            });
        });
}

/// Waktu RFC 3339 dalam zona lokal, mis. "11 Dec 2026, 14:03".
fn local_time(rfc: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%d %b %Y, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| rfc.to_string())
}

fn verdict_color(verdict: &str) -> egui::Color32 {
    match verdict {
        "At risk" => severity_color(Severity::High),
        "Attention" | "Incomplete" => severity_color(Severity::Medium),
        _ => egui::Color32::from_rgb(46, 140, 87),
    }
}

/// Kartu ringkasan: verdict, jumlah per severity, perubahan sejak run lalu.
fn summary_card(ui: &mut egui::Ui, st: &State, run: &AuditRun, changes: &RunDiff) {
    let settings = &st.data.settings;
    let verdict = run.verdict(settings);
    let color = verdict_color(verdict);
    let muted = style::theme_muted_text(ui.ctx());
    let open = run.open_findings(settings);
    style::theme_card_frame(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let icon = if verdict == "Clean" {
                ic::ICON_GPP_GOOD.codepoint
            } else {
                ic::ICON_POLICY.codepoint
            };
            ui.label(egui::RichText::new(icon).size(30.0).color(color));
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new(verdict)
                        .strong()
                        .size(20.0)
                        .color(color),
                );
                let changed = if st.data.previous.is_some() {
                    let new = open
                        .iter()
                        .filter(|f| changes.new.contains(&f.fingerprint))
                        .count();
                    format!(
                        "{new} new, {} fixed since the previous run",
                        changes.fixed.len()
                    )
                } else {
                    "First audit of this project".to_string()
                };
                ui.label(
                    egui::RichText::new(format!(
                        "{}  ·  {}{}",
                        local_time(&run.finished_at),
                        run.environment
                            .as_deref()
                            .map(|e| format!("{e}  ·  "))
                            .unwrap_or_default(),
                        changed
                    ))
                    .size(12.0)
                    .color(muted),
                );
            });
        });
        ui.add_space(10.0);
        ui.columns(Severity::ALL.len(), |cols| {
            for (col, sev) in cols.iter_mut().zip(Severity::ALL.iter()) {
                let n = open.iter().filter(|f| f.severity == *sev).count();
                let c = severity_color(*sev);
                egui::Frame::new()
                    .fill(c.gamma_multiply(if n > 0 { 0.18 } else { 0.06 }))
                    .stroke(egui::Stroke::new(
                        1.0,
                        c.gamma_multiply(if n > 0 { 0.6 } else { 0.2 }),
                    ))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new(n.to_string())
                                .strong()
                                .size(20.0)
                                .color(if n > 0 { c } else { muted }),
                        );
                        ui.label(egui::RichText::new(sev.label()).size(11.5).color(muted));
                    });
            }
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{} connection(s)  ·  {} request(s)  ·  {} repository(ies)  ·  {} not checked",
                    run.counts.connections,
                    run.counts.requests,
                    run.counts.repositories,
                    run.skipped.len()
                ))
                .size(12.0)
                .color(muted),
            );
        });
        let mut lines = Vec::new();
        if run.scopes.contains(&Scope::Database) || run.scopes.contains(&Scope::Api) {
            lines.push(ai_status_line("Databases and API", &run.ai));
        }
        if run.scopes.contains(&Scope::Code) {
            lines.push(ai_status_line("Source code", &run.ai_code));
        }
        lines.extend(run.code_basis.iter().map(|b| b.describe()));
        if !lines.is_empty() {
            egui::CollapsingHeader::new(egui::RichText::new("Review details").size(12.0))
                .id_salt("sa_review_details")
                .show(ui, |ui| {
                    for l in lines {
                        hint(ui, &l);
                    }
                    hint(ui, &format!("Run {}", run.run_id));
                });
        }
    });
}

fn finding_body(ui: &mut egui::Ui, f: &Finding) {
    egui::Grid::new(("sa_finding_grid", &f.fingerprint))
        .num_columns(2)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            for (k, v) in [
                ("Category", f.category.label().to_string()),
                ("Target", f.target.clone()),
                ("Evidence", f.evidence.clone()),
                ("Recommendation", f.advice.clone()),
                ("Reference", f.reference.clone()),
            ] {
                if v.is_empty() {
                    continue;
                }
                ui.label(
                    egui::RichText::new(k)
                        .size(12.0)
                        .color(style::theme_muted_text(ui.ctx())),
                );
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            }
        });
    if let Some(note) = &f.ai {
        ui.add_space(6.0);
        let accent = style::theme_info(ui.ctx());
        egui::Frame::new()
            .fill(accent.gamma_multiply(0.08))
            .stroke(egui::Stroke::new(1.0, accent.gamma_multiply(0.35)))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(ic::ICON_AUTO_AWESOME.codepoint).color(accent));
                    ui.label(
                        egui::RichText::new(format!("AI review: {}", note.verdict.label()))
                            .strong(),
                    );
                });
                if !note.note.is_empty() {
                    ui.add(egui::Label::new(&note.note).wrap());
                }
                if !note.fix.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(mono(&note.fix));
                        if ui.small_button("Copy fix").clicked() {
                            ui.ctx().copy_text(note.fix.clone());
                        }
                    });
                }
                if let Some(s) = note.severity
                    && s != f.severity
                {
                    hint(ui, &format!("AI proposed severity: {}", s.label()));
                }
            });
    }
}

fn severity_tag(ui: &mut egui::Ui, s: Severity) {
    let c = severity_color(s);
    egui::Frame::new()
        .fill(c)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(s.label().to_uppercase())
                    .size(10.5)
                    .strong()
                    .color(egui::Color32::WHITE),
            );
        });
}

/// Satu baris temuan dalam kartu; klik judul untuk membuka detail.
fn finding_row(
    ui: &mut egui::Ui,
    f: &Finding,
    expanded: &mut bool,
    is_new: bool,
    trailing: impl FnOnce(&mut egui::Ui),
) {
    let muted = style::theme_muted_text(ui.ctx());
    let frame = egui::Frame::new()
        .fill(if *expanded {
            ui.visuals().faint_bg_color
        } else {
            egui::Color32::TRANSPARENT
        })
        .stroke(egui::Stroke::new(
            1.0,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            severity_tag(ui, f.severity);
            let arrow = if *expanded {
                ic::ICON_EXPAND_LESS.codepoint
            } else {
                ic::ICON_EXPAND_MORE.codepoint
            };
            if ui
                .add(
                    egui::Label::new(egui::RichText::new(format!("{}  {arrow}", f.title)).strong())
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                *expanded = !*expanded;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                trailing(ui);
                if is_new {
                    let c = severity_color(Severity::Low);
                    style::render_badge(ui, "NEW", c.gamma_multiply(0.2), c);
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(mono(&f.check).size(11.5).color(muted));
            ui.label(egui::RichText::new("·").color(muted));
            ui.label(egui::RichText::new(&f.target).size(11.5).color(muted));
        });
        if *expanded {
            ui.add_space(6.0);
            ui.separator();
            finding_body(ui, f);
        }
    });
    ui.add_space(4.0);
}

fn findings_list(
    ui: &mut egui::Ui,
    st: &mut State,
    run: &AuditRun,
    changes: &RunDiff,
    actions: &mut Vec<Action>,
) {
    let open = run.open_findings(&st.data.settings);
    let shown: Vec<&&Finding> = open
        .iter()
        .filter(|f| matches_filter(f, st.filter_scope, st.min_severity, &st.search))
        .collect();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("Findings  {}", shown.len()))
                .strong()
                .size(15.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut st.search)
                    .hint_text(format!("{} Search", ic::ICON_SEARCH.codepoint))
                    .desired_width(180.0),
            );
            egui::ComboBox::from_id_salt("security_audit_min")
                .selected_text(format!("Min: {}", st.min_severity.label()))
                .show_ui(ui, |ui| {
                    for s in Severity::ALL.iter().rev() {
                        ui.selectable_value(&mut st.min_severity, *s, s.label());
                    }
                });
            egui::ComboBox::from_id_salt("security_audit_scope")
                .selected_text(st.filter_scope.map(|s| s.label()).unwrap_or("All scopes"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.filter_scope, None, "All scopes");
                    for s in [Scope::Database, Scope::Api, Scope::Code, Scope::ActiveApi] {
                        ui.selectable_value(&mut st.filter_scope, Some(s), s.label());
                    }
                });
        });
    });
    ui.add_space(6.0);
    if shown.is_empty() {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(ic::ICON_CHECK_CIRCLE.codepoint)
                    .color(style::theme_success(ui.ctx())),
            );
            hint(ui, "No open finding matches the filter.");
        });
    }
    for f in shown {
        let fp = f.fingerprint.clone();
        let mut expanded = st.expanded.contains(&fp);
        let is_new = st.data.previous.is_some() && changes.new.contains(&fp);
        let mut accept = false;
        finding_row(ui, f, &mut expanded, is_new, |ui| {
            if ui
                .small_button("Accept risk…")
                .on_hover_text("Keep this finding out of the verdict, with a reason")
                .clicked()
            {
                accept = true;
            }
        });
        if accept {
            st.accepting = Some((fp.clone(), String::new()));
        }
        if expanded {
            st.expanded.insert(fp.clone());
        } else {
            st.expanded.remove(&fp);
        }
        if let Some((afp, reason)) = st.accepting.as_mut()
            && *afp == fp
        {
            ui.indent(("sa_accept", &fp), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Reason");
                    ui.add(egui::TextEdit::singleline(reason).desired_width(320.0));
                    let ok = reason.trim().chars().count() >= 10;
                    if ui
                        .add_enabled(ok, egui::Button::new("Accept risk"))
                        .clicked()
                    {
                        actions.push(Action::Accept(fp.clone(), reason.trim().to_string()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::Accept(String::new(), String::new()));
                    }
                    if !ok {
                        hint(ui, "at least 10 characters");
                    }
                });
            });
            ui.add_space(4.0);
        }
    }
}

/// Bagian "Trend": temuan terbuka per severity di run-run terakhir.
fn trend_section(ui: &mut egui::Ui, st: &mut State) {
    use egui_plot::{Legend, Line, Plot, PlotPoints, Points};
    let points = st.data.trend.clone();
    egui::CollapsingHeader::new(
        egui::RichText::new(format!("{}  Trend", ic::ICON_TRENDING_UP.codepoint))
            .strong()
            .size(14.0),
    )
    .id_salt("sa_trend")
    .default_open(points.len() >= 2)
    .show(ui, |ui| {
        if points.len() < 2 {
            hint(ui, "Run the audit at least twice to see a trend.");
            return;
        }
        ui.checkbox(&mut st.trend_all, "Show Low and Info");
        // Warna sama dengan tag severity di daftar temuan.
        let series: Vec<(usize, &str, egui::Color32)> = trend::TREND_ORDER
            .iter()
            .enumerate()
            .map(|(i, s)| (i, s.label(), severity_color(*s)))
            .collect();
        let shown = if st.trend_all { 5 } else { 3 };
        let labels = points.clone();
        Plot::new(("sa_trend_plot", st.project_id.clone()))
            .height(160.0)
            .allow_zoom(false)
            .allow_drag(false)
            .allow_scroll(false)
            .include_y(0.0)
            .legend(Legend::default())
            .label_formatter(move |pos| {
                let egui_plot::HoverPosition::NearDataPoint {
                    plot_name,
                    position,
                    ..
                } = pos
                else {
                    return None;
                };
                // x = index run; index titik per item bisa berbeda (titik
                // lengkap dan tidak lengkap digambar terpisah).
                let i = position.x.round();
                if i < 0.0 {
                    return None;
                }
                let p = labels.get(i as usize)?;
                let mut text = format!(
                    "{}\n{plot_name}: {}\n{} new, {} fixed",
                    local_time(&p.at),
                    p.by_severity
                        .get(series_index(plot_name))
                        .copied()
                        .unwrap_or_default(),
                    p.new,
                    p.fixed
                );
                if p.scheduled {
                    text.push_str("\nScheduled run");
                }
                if p.incomplete {
                    text.push_str("\nIncomplete: some areas were not checked");
                }
                Some(text)
            })
            .show(ui, |plot| {
                for (idx, name, color) in series.iter().take(shown) {
                    let xy = |filter: &dyn Fn(&TrendPoint) -> bool| -> Vec<[f64; 2]> {
                        points
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| filter(*p))
                            .map(|(i, p)| [i as f64, p.by_severity[*idx] as f64])
                            .collect()
                    };
                    plot.line(Line::new(*name, PlotPoints::from(xy(&|_| true))).color(*color));
                    // Run tidak lengkap: titik berongga.
                    plot.points(
                        Points::new(*name, PlotPoints::from(xy(&|p| !p.incomplete)))
                            .color(*color)
                            .radius(3.0)
                            .filled(true),
                    );
                    plot.points(
                        Points::new(*name, PlotPoints::from(xy(&|p| p.incomplete)))
                            .color(*color)
                            .radius(3.0)
                            .filled(false),
                    );
                }
            });
        let (new, fixed) = trend::recent_changes(&points, chrono::Utc::now(), 30);
        hint(ui, &format!("Last 30 days: {new} new, {fixed} fixed"));
        if points.iter().any(|p| p.incomplete) {
            hint(
                ui,
                "Hollow points are incomplete runs: some areas were not checked.",
            );
        }
    });
}

/// Index kolom `TrendPoint::by_severity` dari nama seri plot.
fn series_index(name: &str) -> usize {
    trend::TREND_ORDER
        .iter()
        .position(|s| s.label() == name)
        .unwrap_or(trend::TREND_ORDER.len() - 1)
}

fn lower_sections(ui: &mut egui::Ui, st: &mut State, run: &AuditRun, actions: &mut Vec<Action>) {
    trend_section(ui, st);
    ui.add_space(6.0);
    let suggestions: Vec<&Finding> = run
        .findings
        .iter()
        .filter(|f| f.source == FindingSource::Ai)
        .collect();
    egui::CollapsingHeader::new(
        egui::RichText::new(format!("AI suggestions  {}", suggestions.len()))
            .strong()
            .size(14.0),
    )
    .id_salt("sa_ai_suggestions")
    .default_open(!suggestions.is_empty())
    .show(ui, |ui| {
        hint(
            ui,
            "Found by the AI, not by a rule: verify before acting. They do not change the verdict.",
        );
        ui.add_space(4.0);
        if suggestions.is_empty() {
            hint(ui, "None.");
        }
        for f in suggestions {
            let key = format!("ai:{}", f.fingerprint);
            let mut expanded = st.expanded.contains(&key);
            finding_row(ui, f, &mut expanded, false, |_| {});
            if expanded {
                st.expanded.insert(key);
            } else {
                st.expanded.remove(&key);
            }
        }
    });
    ui.add_space(6.0);
    let accepted: Vec<&Finding> = run
        .findings
        .iter()
        .filter(|f| f.source == FindingSource::Rule && st.data.settings.is_accepted(&f.fingerprint))
        .collect();
    egui::CollapsingHeader::new(
        egui::RichText::new(format!("Accepted risks  {}", accepted.len()))
            .strong()
            .size(14.0),
    )
    .id_salt("sa_accepted")
    .show(ui, |ui| {
        if accepted.is_empty() {
            hint(ui, "None.");
        }
        for f in accepted {
            let entry = st.data.settings.accepted_entry(&f.fingerprint).cloned();
            let key = format!("acc:{}", f.fingerprint);
            let mut expanded = st.expanded.contains(&key);
            let mut reopen = false;
            finding_row(ui, f, &mut expanded, false, |ui| {
                if ui.small_button("Reopen").clicked() {
                    reopen = true;
                }
            });
            if reopen {
                actions.push(Action::Reopen(f.fingerprint.clone()));
            }
            if expanded {
                st.expanded.insert(key);
            } else {
                st.expanded.remove(&key);
            }
            if let Some(e) = entry {
                ui.indent(("sa_acc", &f.fingerprint), |ui| {
                    hint(ui, &format!("Accepted {}: {}", e.day(), e.reason));
                });
            }
        }
    });
    ui.add_space(6.0);
    egui::CollapsingHeader::new(
        egui::RichText::new(format!("Not checked  {}", run.skipped.len()))
            .strong()
            .size(14.0),
    )
    .id_salt("sa_skipped")
    .show(ui, |ui| {
        if run.skipped.is_empty() {
            hint(ui, "None.");
        }
        egui::Grid::new("sa_skipped_grid")
            .striped(true)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                for s in &run.skipped {
                    ui.label(mono(&s.check));
                    ui.label(&s.target);
                    ui.add(egui::Label::new(&s.reason).wrap());
                    ui.end_row();
                }
            });
    });
}

// ─── Aksi ───────────────────────────────────────────────────────────────────

/// Simpan setup saat berubah, supaya jendela berikutnya terbuka dengan
/// pilihan yang sama. Hanya ditulis bila berbeda dari yang tersimpan.
fn persist_setup(t: &mut Tabular, st: &mut State, project: &crate::project::Project) {
    if !st.loaded || st.run_job.is_some() {
        return;
    }
    let setup = AuditSetup {
        environment: st.env.clone(),
        databases: st.db,
        api: st.api,
        code: st.code,
        changed_code_only: st.changed_only,
        osv_online: st.osv_online,
        scan_history: st.scan_history,
        scheduled: false,
    };
    if st.data.settings.setup.as_ref() == Some(&setup) {
        return;
    }
    let mut next = st.data.settings.clone();
    next.project_id = project.id.clone();
    next.setup = Some(setup);
    save_settings(t, st, next);
}

fn save_settings(t: &mut Tabular, st: &mut State, next: AuditSettings) {
    match store::save_settings_in(&store::audit_dir(), &next) {
        Ok(()) => {
            st.data.settings = next;
            st.data.refresh_trend();
        }
        Err(e) => t
            .toasts
            .error(format!("Security Audit settings were not saved: {e}")),
    }
}

fn apply(t: &mut Tabular, st: &mut State, project: &crate::project::Project, a: Action) {
    match a {
        Action::Run => {
            let production = crate::project::environment(Some(project), st.env.as_deref())
                .map(|(_, _, p)| p)
                .unwrap_or(false);
            if production && st.api {
                st.confirm_production = true;
            } else {
                start_run(t, st, project, false);
            }
        }
        Action::ProductionAnswer(allow) => {
            st.confirm_production = false;
            start_run(t, st, project, allow);
        }
        Action::Cancel => st.cancel.store(true, Ordering::SeqCst),
        Action::SetUseAi(v) => {
            let mut next = st.data.settings.clone();
            next.project_id = project.id.clone();
            next.use_ai = v;
            save_settings(t, st, next);
        }
        Action::SetSchedule(schedule) => {
            let mut next = st.data.settings.clone();
            next.project_id = project.id.clone();
            next.schedule = Some(schedule);
            save_settings(t, st, next);
        }
        Action::Accept(fp, reason) => {
            if fp.is_empty() {
                st.accepting = None;
                return;
            }
            let mut next = st.data.settings.clone();
            next.project_id = project.id.clone();
            // Waktu lengkap: sync tim membandingkan penerimaan dengan Reopen.
            let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            match next.accept(&fp, &reason, &now) {
                Ok(()) => {
                    save_settings(t, st, next);
                    st.accepting = None;
                }
                Err(e) => t.toasts.error(e),
            }
        }
        Action::Reopen(fp) => {
            let mut next = st.data.settings.clone();
            next.project_id = project.id.clone();
            next.unaccept(&fp);
            save_settings(t, st, next);
        }
        Action::OpenExport => {
            if let Some(p) = st.last_export.clone() {
                super::file_viewer_ui::open_path(t, &p);
            }
        }
        Action::Export => export(t, st, project),
        Action::Active(a) => apply_active(t, st, project, a),
    }
}

#[cfg(not(target_os = "ios"))]
fn export(t: &mut Tabular, st: &mut State, project: &crate::project::Project) {
    let Some(run) = st.data.latest.clone() else {
        return;
    };
    let date = chrono::Local::now().format("%Y-%m-%d");
    let name =
        format!("Security Audit - {} - {date}.pdf", project.name).replace(['/', '\\', ':'], "-");
    let Some(path) = crate::rfd::FileDialog::new()
        .set_title("Export Security Audit report")
        .set_file_name(&name)
        .add_filter("PDF", &["pdf"])
        .add_filter("Markdown", &["md"])
        .add_filter("HTML", &["html"])
        .add_filter("JSON", &["json"])
        .add_filter("SARIF", &["sarif"])
        .save_file()
    else {
        return;
    };
    let _ = t;
    let settings = st.data.settings.clone();
    let previous = st.data.previous.clone();
    st.export_job = Some(spawn(move || {
        let bytes =
            report::render_report_file(&path.to_string_lossy(), &run, &settings, previous.as_ref());
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        Ok(path)
    }));
}

#[cfg(target_os = "ios")]
fn export(_t: &mut Tabular, _st: &mut State, _project: &crate::project::Project) {}

/// Aksi bagian Active API: persetujuan, akun B, dan target probe.
fn apply_active(
    t: &mut Tabular,
    st: &mut State,
    project: &crate::project::Project,
    a: super::security_audit_active_ui::ActiveAction,
) {
    use super::security_audit_active_ui::ActiveAction as A;
    use crate::security_audit::active;
    let Some(env) = st.env.clone() else {
        t.toasts
            .error("Choose one environment for active tests".to_string());
        return;
    };
    let mut next = st.data.settings.clone();
    next.project_id = project.id.clone();
    match a {
        A::Allow => {
            let operator = crate::http_tests::operator_and_host().0;
            if let Err(e) =
                active::give_consent(&mut next, project, &env, &operator, chrono::Utc::now())
            {
                t.toasts.error(e);
                return;
            }
        }
        A::Revoke => {
            active::revoke_consent(&mut next, &env);
            st.active = false;
        }
        A::SaveAccountB { user, password } => {
            match super::project_ui::save_login_vars_in(
                t,
                &project.id,
                &env,
                active::USER_B_VAR,
                &user,
                active::PASSWORD_B_VAR,
                &password,
            ) {
                Ok(()) => {
                    st.active_ui.user_b.clear();
                    t.toasts.success(format!("Account B saved for {env}"));
                }
                Err(e) => t.toasts.error(format!("Account B was not saved: {e}")),
            }
            return;
        }
        A::PickLogin(id) => next.active.login_request_id = Some(id),
        A::AddMassTarget(s, step) => {
            if !next
                .active
                .mass_assignment
                .contains(&(s.clone(), step.clone()))
            {
                next.active.mass_assignment.push((s, step));
            }
        }
        A::RemoveMassTarget(i) => {
            if i < next.active.mass_assignment.len() {
                next.active.mass_assignment.remove(i);
            }
        }
        A::PickRateLimit(id) => next.active.rate_limit_request_id = id,
    }
    save_settings(t, st, next);
}

/// Rencana Active API bila dicentang dan gerbang lolos; Err berisi alasan.
fn active_plan(
    st: &State,
    project: &crate::project::Project,
) -> Option<Result<crate::security_audit::active::ActivePlan, String>> {
    if !st.active {
        return None;
    }
    let env = st.env.as_deref()?;
    Some(
        crate::security_audit::active::allowed(project, env, &st.data.settings, chrono::Utc::now())
            .and_then(|()| {
                crate::security_audit::active::build_plan(
                    &st.data.settings,
                    &st.data.requests,
                    &st.data.suites,
                )
            }),
    )
}

fn start_run(t: &mut Tabular, st: &mut State, project: &crate::project::Project, allow: bool) {
    let (environment, vars, production) =
        match crate::project::environment(Some(project), st.env.as_deref()) {
            Ok(v) => v,
            Err(e) => {
                t.toasts.error(format!("Security Audit: {e}"));
                return;
            }
        };
    let mut scopes = Vec::new();
    if st.db {
        scopes.push(Scope::Database);
    }
    if st.api {
        scopes.push(Scope::Api);
    }
    if st.code && !st.data.repos.is_empty() {
        scopes.push(Scope::Code);
    }
    let active = match active_plan(st, project) {
        Some(Ok(plan)) => {
            scopes.push(Scope::ActiveApi);
            Some(plan)
        }
        Some(Err(e)) => {
            t.toasts.error(format!("Active API tests: {e}"));
            return;
        }
        None => None,
    };
    // Backend ditangkap sebelum thread mulai; None bila AI tidak diminta atau tidak siap.
    let backend = if st.data.settings.use_ai {
        ai_availability(t).ok().map(|label| {
            (
                label,
                crate::ai_assistant::chat_backend_for(t, t.effective_chat_target()),
            )
        })
    } else {
        None
    };
    let req = AuditRequest {
        project: project.clone(),
        environment,
        vars,
        production,
        scopes,
        allow_production_probes: allow,
        repos: st.data.repos.clone(),
        operator: crate::http_tests::operator_and_host().0,
        extra_skipped: st.data.repo_skips.clone(),
        previous: st.data.latest.clone(),
        changed_code_only: st.changed_only,
        osv: if st.code && st.osv_online {
            crate::security_audit::osv::OsvChoice::Online
        } else {
            crate::security_audit::osv::OsvChoice::Off
        },
        scan_history: st.scan_history,
        active,
    };
    st.plan = plan_steps(
        req.scopes.contains(&Scope::Database),
        req.scopes.contains(&Scope::Api),
        req.scopes.contains(&Scope::Code),
        &req.repos,
        backend.is_some(),
    );
    if st.changed_only {
        describe_code_review(&mut st.plan, &req.repos, st.data.latest.as_ref());
    }
    if req.active.is_some() {
        // Tahap Active berjalan setelah API pasif dan sebelum giliran AI.
        let at = st
            .plan
            .iter()
            .position(|p| matches!(p.stage, Stage::Ai | Stage::CodeAi))
            .unwrap_or(st.plan.len());
        st.plan.insert(
            at,
            PlanStep {
                stage: Stage::ActiveApi,
                item: None,
                title: "Active API tests".into(),
                detail: "Two accounts, rate limits, injection probes, mass assignment".into(),
            },
        );
    }
    st.started = Some(std::time::Instant::now());
    st.cancel = Arc::new(AtomicBool::new(false));
    st.live = Arc::new(Mutex::new(Live::default()));
    let cancel = st.cancel.clone();
    let live = st.live.clone();
    st.run_job = Some(spawn(move || {
        let mut progress = |p: Progress| {
            if let Ok(mut g) = live.lock() {
                g.push(p);
            }
        };
        let Some((label, backend)) = backend else {
            return run::run_and_save(&req, None, None, &mut progress, &cancel);
        };
        let ask = |system: String, user: String| -> Result<String, String> {
            let (tx, _rx) = std::sync::mpsc::channel::<crate::repo_scan::RepoJobEvent<()>>();
            crate::repo_scan::ask_ai(
                &backend,
                system,
                user,
                crate::ai_assistant::ChatWorkspace {
                    without_mcp: true,
                    ..Default::default()
                },
                &tx,
                &cancel,
            )
            .map_err(|e| e.to_string())
        };
        let ask_code = |facts: &CodeFacts, findings: &[Finding]| -> Result<String, String> {
            crate::security_audit::code_ai::ask(
                &backend,
                facts,
                findings,
                &crate::repo_scan::default_cache_root(),
                &cancel,
            )
        };
        run::run_and_save(
            &req,
            Some((label.as_str(), &ask)),
            Some((label.as_str(), &ask_code)),
            &mut progress,
            &cancel,
        )
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_daily_at_normalises_and_rejects() {
        assert_eq!(validate_daily_at("6:00"), Ok("06:00".to_string()));
        assert_eq!(validate_daily_at(" 18:30 "), Ok("18:30".to_string()));
        assert!(validate_daily_at("24:00").is_err());
        assert!(validate_daily_at("12:60").is_err());
        assert_eq!(validate_daily_at("ab"), Err("Use HH:MM, for example 06:00"));
    }
    use crate::security_audit::model::{Category, FindingSource, fingerprint};

    fn f(check: &str, scope: Scope, sev: Severity, target: &str, source: FindingSource) -> Finding {
        Finding {
            check: check.into(),
            fingerprint: fingerprint(check, target),
            scope,
            category: Category::Access,
            severity: sev,
            title: format!("{check} title"),
            target: target.into(),
            source,
            ..Default::default()
        }
    }

    #[test]
    fn summary_line_counts_open_rule_findings_only() {
        let run = AuditRun {
            findings: vec![
                f(
                    "DB-ACC-004",
                    Scope::Database,
                    Severity::Critical,
                    "a",
                    FindingSource::Rule,
                ),
                f(
                    "DB-ACC-001",
                    Scope::Database,
                    Severity::High,
                    "b",
                    FindingSource::Rule,
                ),
                f(
                    "DB-ACC-001",
                    Scope::Database,
                    Severity::High,
                    "c",
                    FindingSource::Rule,
                ),
                f(
                    "AI",
                    Scope::Database,
                    Severity::High,
                    "d",
                    FindingSource::Ai,
                ),
            ],
            ..Default::default()
        };
        let mut settings = AuditSettings::default();
        settings
            .accept(
                &run.findings[2].fingerprint,
                "known and tracked elsewhere",
                "2026-12-10",
            )
            .unwrap();
        assert_eq!(
            summary_line(&run, &settings),
            "At risk: 1 critical, 1 high, 0 medium, 0 low, 0 info"
        );
        assert_eq!(
            summary_line(&AuditRun::default(), &AuditSettings::default()),
            "Clean: no open findings"
        );
    }

    #[test]
    fn filter_matches_scope_severity_and_text() {
        let db = f(
            "DB-GOV-001",
            Scope::Database,
            Severity::High,
            "main / t",
            FindingSource::Rule,
        );
        let api = f(
            "API-AUT-001",
            Scope::Api,
            Severity::Medium,
            "GET /orders",
            FindingSource::Rule,
        );
        assert!(!matches_filter(&db, Some(Scope::Api), Severity::Info, ""));
        assert!(matches_filter(&api, Some(Scope::Api), Severity::Info, ""));
        assert!(!matches_filter(&api, None, Severity::High, ""));
        assert!(matches_filter(&db, None, Severity::High, ""));
        assert!(matches_filter(&api, None, Severity::Info, "ORDERS"));
        assert!(!matches_filter(&db, None, Severity::Info, "orders"));
        let mut titled = db.clone();
        titled.title = "Orders table has no key".into();
        assert!(matches_filter(&titled, None, Severity::Info, "orders"));
    }

    #[test]
    fn plan_lists_one_row_per_repository_in_run_order() {
        let repos = vec![
            RepoTarget {
                label: "api".into(),
                root: PathBuf::from("/x/api"),
            },
            RepoTarget {
                label: "web".into(),
                root: PathBuf::from("/x/web"),
            },
        ];
        let plan = plan_steps(true, true, true, &repos, true);
        let keys: Vec<(Stage, Option<usize>)> = plan.iter().map(|p| (p.stage, p.item)).collect();
        assert_eq!(
            keys,
            [
                (Stage::Databases, None),
                (Stage::Code, Some(0)),
                (Stage::Code, Some(1)),
                (Stage::Api, None),
                (Stage::Ai, None),
                (Stage::CodeAi, Some(0)),
                (Stage::CodeAi, Some(1)),
            ]
        );
        assert_eq!(plan[2].title, "Scan web");
        // Tanpa AI dan tanpa kode: hanya database.
        assert_eq!(plan_steps(true, false, false, &repos, false).len(), 1);
    }

    #[test]
    fn step_states_follow_progress_and_mark_skipped_stages() {
        let repos = vec![RepoTarget {
            label: "api".into(),
            root: PathBuf::from("/x/api"),
        }];
        let plan = plan_steps(true, true, true, &repos, true);
        let mut live = Live::default();
        let (s, f, _) = step_states(&plan, &live);
        assert!(s.iter().all(|x| *x == StepState::Pending));
        assert_eq!(f, 0.0);

        live.push(Progress::Stage(Stage::Databases));
        live.push(Progress::Item {
            stage: Stage::Databases,
            index: 1,
            total: 2,
            label: "main".into(),
        });
        let (s, f, note) = step_states(&plan, &live);
        assert_eq!(s[0], StepState::Running);
        assert_eq!(note.as_deref(), Some("main (2 of 2)"));
        assert!(f > 0.0 && f < 1.0 / plan.len() as f32);

        // Tahap Ai dilewati runner: langsung ke CodeAi.
        live.push(Progress::Stage(Stage::Code));
        live.push(Progress::Stage(Stage::Api));
        live.push(Progress::Item {
            stage: Stage::CodeAi,
            index: 0,
            total: 1,
            label: "api".into(),
        });
        let (s, _, _) = step_states(&plan, &live);
        assert_eq!(
            s,
            [
                StepState::Done,
                StepState::Done,
                StepState::Done,
                StepState::Skipped,
                StepState::Running,
            ]
        );
        live.push(Progress::Stage(Stage::Done));
        let (s, f, _) = step_states(&plan, &live);
        assert_eq!(s[4], StepState::Done);
        assert_eq!(f, 1.0);
    }

    #[test]
    fn saved_setup_round_trips_and_old_files_still_load() {
        let mut settings = AuditSettings {
            project_id: "p1".into(),
            ..Default::default()
        };
        settings.setup = Some(AuditSetup {
            environment: Some("Production".into()),
            databases: false,
            api: true,
            code: true,
            changed_code_only: false,
            osv_online: true,
            scan_history: false,
        });
        let json = serde_json::to_string(&settings).unwrap();
        let back: AuditSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
        let old: AuditSettings =
            serde_json::from_str(r#"{"project_id":"p1","accepted":[],"use_ai":true}"#).unwrap();
        assert!(old.setup.is_none());
        // Setup lama tanpa opsi OSV/riwayat: OSV mati, riwayat git menyala.
        let old_setup: AuditSetup = serde_json::from_str(r#"{"databases":true}"#).unwrap();
        assert!(!old_setup.osv_online);
        assert!(old_setup.scan_history);
    }

    #[test]
    fn elapsed_is_short() {
        assert_eq!(elapsed_text(7), "7s");
        assert_eq!(elapsed_text(125), "2m 05s");
    }
}
