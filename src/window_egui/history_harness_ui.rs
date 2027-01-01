//! Jendela "Harness History": analisis query yang sering dijalankan, kurasi
//! dokumentasinya oleh AI aktif, rekomendasi query dari tabel/project/git,
//! lalu penyimpanan sebagai file query di folder project.
//!
//! Semua kerja berat (baca SQLite, panggilan AI, grep repository) berjalan di
//! thread latar; UI hanya mem-poll `Receiver`. Logika ada di
//! `crate::history_harness` (headless).

use crate::window_egui::style::WindowFit as _;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::background_tasks::{Snapshot, TaskOwner};
use crate::ai_assistant::ChatBackend;
use crate::history_harness::file::{self as hfile, HarnessFile};
use crate::history_harness::prompt::{self as hprompt, RecommendSource, RecommendTarget};
use crate::history_harness::{
    self as harness, AnalysisReport, AnalyzeOptions, ConnInfo, TableGroup,
};

/// Batas waktu satu panggilan AI.
const AI_TIMEOUT: Duration = Duration::from_secs(300);
/// Tabel fokus maksimum untuk rekomendasi tanpa tabel yang dipilih.
const MAX_FOCUS_TABLES: usize = 5;
/// Kelompok yang langsung dipilih setelah analisis.
const PRESELECTED_GROUPS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HarnessTab {
    History,
    Recommend,
}

/// Satu file hasil (dari history atau rekomendasi) yang menunggu disimpan.
pub struct GeneratedFile {
    pub file: HarnessFile,
    /// Jumlah case yang terdokumentasi.
    pub documented: usize,
    /// Pesan bila AI gagal untuk file ini (file tetap ada tanpa dokumentasi).
    pub warning: Option<String>,
    pub include: bool,
    pub saved: Option<PathBuf>,
}

impl GeneratedFile {
    fn new(file: HarnessFile, warning: Option<String>) -> Self {
        let documented = file.cases.iter().filter(|c| c.is_documented()).count();
        Self {
            file,
            documented,
            warning,
            include: true,
            saved: None,
        }
    }
}

enum JobMsg {
    Progress {
        done: usize,
        total: usize,
        label: String,
    },
    File(GeneratedFile),
    Rejected(Vec<String>),
    Finished(Result<String, String>),
}

struct Job {
    title: &'static str,
    rx: Receiver<JobMsg>,
    cancel: Arc<AtomicBool>,
    started: Instant,
    progress: String,
    result: Option<Result<String, String>>,
}

pub struct HistoryHarnessState {
    pub open: bool,
    pub tab: HarnessTab,
    pub connection_filter: Option<i64>,
    pub days: i64,
    pub min_runs: usize,
    project_name: Option<String>,
    project_id: Option<String>,
    root: PathBuf,
    analysis: Option<Receiver<Result<AnalysisReport, String>>>,
    pub report: Option<AnalysisReport>,
    selected: HashSet<String>,
    focus: Option<usize>,
    job: Option<Job>,
    pub results: Vec<GeneratedFile>,
    rejected: Vec<String>,
    preview: Option<usize>,
    rec_source: RecommendSource,
    rec_connection: Option<i64>,
    rec_database: String,
    rec_table: String,
    rec_count: usize,
    task_id: Option<u64>,
    hidden: bool,
}

/// Project aktif untuk Harness History: utamakan project di switcher; bila
/// "All projects", baru jatuh ke project pemilik tab aktif.
fn resolve_project(t: &Tabular) -> Option<&crate::project::Project> {
    super::project_ui::active(t).or_else(|| super::project_ui::current_project(t))
}

impl HistoryHarnessState {
    fn new(t: &Tabular) -> Self {
        let project = resolve_project(t);
        let project_id = project.map(|p| p.id.clone());
        let root = hfile::harness_root(
            &crate::directory::get_query_dir(),
            project.map(|p| p.query_folder.as_str()),
        );
        let allowed = super::project_ui::scoped_connections(t, project_id.as_deref());
        let current = t
            .query_tabs
            .get(t.active_tab_index)
            .and_then(|tab| tab.connection_id)
            .or(t.current_connection_id)
            .filter(|cid| allowed.iter().any(|c| c.id == Some(*cid)));
        let fallback_rec = allowed
            .iter()
            .find(|c| crate::query_diagram::supports_database(&c.connection_type))
            .and_then(|c| c.id);
        Self {
            open: true,
            tab: HarnessTab::History,
            connection_filter: None,
            days: harness::DEFAULT_WINDOW_DAYS,
            min_runs: harness::DEFAULT_MIN_RUNS,
            project_name: project.map(|p| p.name.clone()),
            project_id,
            root,
            analysis: None,
            report: None,
            selected: HashSet::new(),
            focus: None,
            job: None,
            results: Vec::new(),
            rejected: Vec::new(),
            preview: None,
            rec_source: RecommendSource::Table,
            rec_connection: current.or(fallback_rec),
            rec_database: String::new(),
            rec_table: String::new(),
            rec_count: hprompt::DEFAULT_RECOMMENDATIONS,
            task_id: None,
            hidden: false,
        }
    }

    fn busy(&self) -> bool {
        self.analysis.is_some() || self.job.as_ref().is_some_and(|j| j.result.is_none())
    }
}

fn now_label() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

/// Jalankan future di runtime bersama dari thread latar biasa (bukan worker
/// tokio), tanpa syarat `Send`.
fn run_blocking<F: std::future::Future>(fut: F) -> Option<F::Output> {
    crate::runtime::shared().map(|rt| rt.block_on(fut))
}

/// Peta informasi koneksi yang hanya mencakup koneksi milik `project_id`
/// (atau semua koneksi bila mode "All projects").
fn conn_infos(t: &Tabular, project_id: Option<&str>) -> HashMap<i64, ConnInfo> {
    super::project_ui::scoped_connections(t, project_id)
        .into_iter()
        .filter_map(|c| {
            c.id.map(|id| {
                (
                    id,
                    ConnInfo {
                        name: c.name.clone(),
                        db_type: c.connection_type.clone(),
                    },
                )
            })
        })
        .collect()
}

fn default_database(t: &Tabular, connection_id: i64) -> String {
    t.connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .map(|c| c.database.clone())
        .unwrap_or_default()
}

fn load_project(id: Option<&str>) -> Option<crate::project::Project> {
    let id = id?;
    crate::project::load_all(&crate::config::get_data_dir())
        .into_iter()
        .find(|p| p.id == id)
}

// ─── Titik masuk ─────────────────────────────────────────────────────────────

/// Reset state Harness History saat project aktif berganti (selama tidak ada
/// job yang sedang berjalan) agar hasil dari project lama tidak pernah terbawa.
pub fn on_project_changed(t: &mut Tabular) {
    let Some(s) = t.history_harness.as_ref() else {
        return;
    };
    if s.busy() {
        return;
    }
    let was_visible = s.open && !s.hidden;
    let was_history = s.tab == HarnessTab::History;
    if was_visible {
        t.history_harness = Some(HistoryHarnessState::new(t));
        if was_history {
            start_analysis(t);
        }
    } else {
        t.history_harness = None;
    }
}

/// Buka jendela (tab Frequent Queries) dan langsung analisis bila belum pernah.
pub fn open(t: &mut Tabular) {
    let desired_pid = resolve_project(t).map(|p| p.id.clone());
    let stale_project = t
        .history_harness
        .as_ref()
        .is_some_and(|s| s.project_id != desired_pid && !s.busy());
    if t.history_harness.is_none() || stale_project {
        t.history_harness = Some(HistoryHarnessState::new(t));
    }
    let needs_analysis = match t.history_harness.as_mut() {
        Some(s) => {
            s.open = true;
            s.hidden = false;
            s.tab = HarnessTab::History;
            s.report.is_none() && !s.busy()
        }
        None => false,
    };
    if needs_analysis {
        start_analysis(t);
    }
}

/// Buka tab Recommendations, opsional dengan tabel yang sudah dipilih.
pub fn open_recommend(
    t: &mut Tabular,
    connection_id: Option<i64>,
    database: Option<String>,
    table: Option<String>,
) {
    let desired_pid = resolve_project(t).map(|p| p.id.clone());
    let stale_project = t
        .history_harness
        .as_ref()
        .is_some_and(|s| s.project_id != desired_pid && !s.busy());
    if t.history_harness.is_none() || stale_project {
        t.history_harness = Some(HistoryHarnessState::new(t));
    }
    let allowed_ids = t
        .history_harness
        .as_ref()
        .and_then(|s| super::project_ui::project_connection_ids(t, s.project_id.as_deref()));
    let Some(s) = t.history_harness.as_mut() else {
        return;
    };
    s.open = true;
    s.hidden = false;
    s.tab = HarnessTab::Recommend;
    if let Some(id) = connection_id
        && allowed_ids.as_ref().is_none_or(|set| set.contains(&id))
    {
        s.rec_connection = Some(id);
    }
    if let Some(db) = database {
        s.rec_database = db;
    }
    if let Some(table) = table {
        s.rec_table = table;
        s.rec_source = RecommendSource::Table;
    }
}

// ─── Analisis ────────────────────────────────────────────────────────────────

fn start_analysis(t: &mut Tabular) {
    let Some(pool) = t.db_pool.clone() else {
        t.toasts
            .error("The local database is not available yet; try again in a moment.");
        return;
    };
    let project_id = t
        .history_harness
        .as_ref()
        .and_then(|s| s.project_id.clone());
    let conns = conn_infos(t, project_id.as_deref());
    let allowed_ids: Option<HashSet<i64>> = project_id
        .as_deref()
        .map(|_| conns.keys().copied().collect());
    let Some(s) = t.history_harness.as_mut() else {
        return;
    };
    if let Some(cid) = s.connection_filter
        && allowed_ids.as_ref().is_some_and(|a| !a.contains(&cid))
    {
        s.connection_filter = None;
    }
    let (tx, rx) = mpsc::channel();
    let filter = s.connection_filter;
    let days = s.days;
    let opts = AnalyzeOptions {
        min_runs: s.min_runs,
        ..Default::default()
    };
    let root = s.root.clone();
    let spawned = std::thread::Builder::new()
        .name("harness-analyze".into())
        .spawn(move || {
            let documented = hfile::documented_fingerprints(&root);
            let res = run_blocking(harness::load_raw_queries_for_connections(
                &pool,
                allowed_ids.as_ref(),
                filter,
                days,
            ))
            .ok_or_else(|| "the background runtime is not available".to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
            .map(|raw| harness::analyze(&raw, &conns, &documented, &opts));
            let _ = tx.send(res);
        });
    match spawned {
        Ok(_) => {
            s.analysis = Some(rx);
            s.report = None;
            s.results.clear();
            s.selected.clear();
            s.focus = None;
        }
        Err(e) => t
            .toasts
            .error(format!("Could not start the history analysis: {e}")),
    }
}

fn poll_analysis(t: &mut Tabular) {
    let Some(s) = t.history_harness.as_mut() else {
        return;
    };
    let Some(rx) = &s.analysis else { return };
    let res = match rx.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("the analysis stopped unexpectedly".to_string()),
    };
    s.analysis = None;
    match res {
        Ok(report) => {
            // Kelompok teratas dipilih supaya Generate bisa langsung dipakai.
            s.selected = report
                .groups
                .iter()
                .take(PRESELECTED_GROUPS)
                .map(TableGroup::key)
                .collect();
            s.focus = (!report.groups.is_empty()).then_some(0);
            s.report = Some(report);
        }
        Err(e) => {
            log::warn!("[HARNESS] analisis history gagal: {e}");
            t.toasts.error(format!("History analysis failed: {e}"));
        }
    }
}

// ─── Job: kurasi & rekomendasi ───────────────────────────────────────────────

/// Tunggu balasan AI sambil memeriksa pembatalan. `None` = dibatalkan.
fn wait_ai(
    rx: &Receiver<Result<String, String>>,
    cancel: &AtomicBool,
) -> Option<Result<String, String>> {
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(r) => return Some(r),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if started.elapsed() > AI_TIMEOUT {
                    return Some(Err("the AI did not answer within 5 minutes".to_string()));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Some(Err("the AI backend stopped without a reply".to_string()));
            }
        }
    }
}

fn spawn_job(
    t: &mut Tabular,
    title: &'static str,
    work: impl FnOnce(mpsc::Sender<JobMsg>, Arc<AtomicBool>) + Send + 'static,
) {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let spawned = std::thread::Builder::new()
        .name("harness-job".into())
        .spawn(move || work(tx, flag));
    match spawned {
        Ok(_) => {
            if let Some(s) = t.history_harness.as_mut() {
                s.job = Some(Job {
                    title,
                    rx,
                    cancel,
                    started: Instant::now(),
                    progress: String::new(),
                    result: None,
                });
                s.task_id = None;
                s.rejected.clear();
                s.results.clear();
                s.preview = None;
            }
        }
        Err(e) => t.toasts.error(format!("Could not start {title}: {e}")),
    }
}

/// Memory project sebagai konteks kurasi (aturan bisnis membantu label).
fn project_memory_context(project: Option<&crate::project::Project>) -> String {
    let Some(p) = project else {
        return String::new();
    };
    let memory = crate::project_memory::list(&crate::config::get_data_dir(), &p.id);
    if memory.is_empty() {
        return String::new();
    }
    let mut out = String::from("## Team memory of the project\n");
    for m in memory.iter().take(12) {
        let body: String = m.body.chars().take(300).collect();
        out.push_str(&format!("- {}: {}\n", m.description.trim(), body.trim()));
    }
    out
}

/// Buat file dari kelompok terpilih; dengan AI, dokumentasinya diminta ke
/// backend AI aktif satu kelompok per permintaan.
fn start_generate(t: &mut Tabular, with_ai: bool) {
    let Some(pool) = t.db_pool.clone() else {
        t.toasts
            .error("The local database is not available yet; try again in a moment.");
        return;
    };
    let (groups, project_id) = match t.history_harness.as_ref() {
        Some(s) => (
            s.report
                .as_ref()
                .map(|r| {
                    r.groups
                        .iter()
                        .filter(|g| s.selected.contains(&g.key()))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            s.project_id.clone(),
        ),
        None => return,
    };
    if groups.is_empty() {
        t.toasts.info("Select at least one table group first.");
        return;
    }
    let cfg: Option<ChatBackend> = if with_ai {
        let target = t.effective_chat_target();
        if let Err(msg) = crate::gui_glue::ai::backend_ready_for(t, target) {
            t.toasts.error(msg);
            return;
        }
        Some(crate::gui_glue::ai::chat_backend_for(t, target))
    } else {
        None
    };
    let conns = conn_infos(t, project_id.as_deref());
    let defaults: HashMap<i64, String> = groups
        .iter()
        .map(|g| (g.connection_id, default_database(t, g.connection_id)))
        .collect();
    let project_ctx = project_memory_context(load_project(project_id.as_deref()).as_ref());
    let title = if with_ai {
        "Document queries with AI"
    } else {
        "Create query files"
    };
    spawn_job(t, title, move |tx, cancel| {
        let total = groups.len();
        let mut documented_total = 0;
        let mut failed = 0;
        for (i, group) in groups.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                let _ = tx.send(JobMsg::Finished(Err("Cancelled".to_string())));
                return;
            }
            let label = group.tables.join(", ");
            let _ = tx.send(JobMsg::Progress {
                done: i,
                total,
                label: label.clone(),
            });
            let updated = now_label();
            let Some(cfg) = &cfg else {
                let file = hfile::file_from_group(group, &updated);
                let _ = tx.send(JobMsg::File(GeneratedFile::new(file, None)));
                continue;
            };
            let database = group
                .database
                .clone()
                .or_else(|| defaults.get(&group.connection_id).cloned())
                .unwrap_or_default();
            let schema = run_blocking(hprompt::schema_markdown(
                &pool,
                group.connection_id,
                &database,
                &group.tables,
            ))
            .unwrap_or_default();
            let engine = conns
                .get(&group.connection_id)
                .map(|c| hprompt::engine_label(&c.db_type))
                .unwrap_or("SQL");
            let rx = crate::ai_assistant::request_text(
                cfg,
                hprompt::curation_system_prompt(),
                hprompt::curation_user_prompt(group, engine, &schema, &project_ctx),
            );
            let Some(reply) = wait_ai(&rx, &cancel) else {
                let _ = tx.send(JobMsg::Finished(Err("Cancelled".to_string())));
                return;
            };
            let parsed = reply
                .and_then(|text| hprompt::parse_curation_reply(&text).map_err(|e| e.to_string()));
            let generated = match parsed {
                Ok(parsed) => {
                    let (file, documented) = hprompt::apply_curation(group, &parsed, &updated);
                    documented_total += documented;
                    GeneratedFile::new(file, None)
                }
                Err(e) => {
                    failed += 1;
                    log::warn!("[HARNESS] kurasi AI gagal untuk {label}: {e}");
                    GeneratedFile::new(
                        hfile::file_from_group(group, &updated),
                        Some(format!("AI documentation failed: {e}")),
                    )
                }
            };
            let _ = tx.send(JobMsg::File(generated));
        }
        let summary = if cfg.is_some() {
            let mut s = format!("{total} files ready, {documented_total} queries documented");
            if failed > 0 {
                s.push_str(&format!(", AI failed for {failed}"));
            }
            s
        } else {
            format!("{total} files ready")
        };
        let _ = tx.send(JobMsg::Finished(Ok(summary)));
    });
}

/// Minta rekomendasi query dari sumber yang dipilih.
fn start_recommend(t: &mut Tabular) {
    let Some(pool) = t.db_pool.clone() else {
        t.toasts
            .error("The local database is not available yet; try again in a moment.");
        return;
    };
    let Some(s) = t.history_harness.as_ref() else {
        return;
    };
    let Some(connection_id) = s.rec_connection else {
        t.toasts.info("Pick a connection first.");
        return;
    };
    let source = s.rec_source;
    let mut tables: Vec<String> = s
        .rec_table
        .split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect();
    if tables.is_empty()
        && let Some(report) = &s.report
    {
        tables = report
            .groups
            .iter()
            .filter(|g| g.connection_id == connection_id)
            .map(|g| g.primary_table.clone())
            .take(MAX_FOCUS_TABLES)
            .collect();
    }
    let rec_database = s.rec_database.trim().to_string();
    let root = s.root.clone();
    let max = s.rec_count.clamp(1, 20);
    let project_id = s.project_id.clone();

    let Some(conn) = super::project_ui::scoped_connections(t, project_id.as_deref())
        .into_iter()
        .find(|c| c.id == Some(connection_id))
        .cloned()
    else {
        t.toasts
            .error("The selected connection does not belong to the active project.");
        return;
    };
    if tables.is_empty() && source != RecommendSource::Project {
        t.toasts.info(
            "Enter a table name, or run Analyze on the Frequent Queries tab so the most used tables are known.",
        );
        return;
    }
    let project = load_project(project_id.as_deref());
    if source == RecommendSource::Project && project.is_none() {
        t.toasts
            .info("Open a query tab of a project connection, or activate a project, first.");
        return;
    }
    let target_kind = t.effective_chat_target();
    if let Err(msg) = crate::gui_glue::ai::backend_ready_for(t, target_kind) {
        t.toasts.error(msg);
        return;
    }
    let cfg = crate::gui_glue::ai::chat_backend_for(t, target_kind);
    let database = if rec_database.is_empty() {
        conn.database.clone()
    } else {
        rec_database
    };
    let target = RecommendTarget {
        connection_id,
        connection_name: conn.name.clone(),
        database: Some(database.clone()).filter(|d| !d.is_empty()),
        db_type: conn.connection_type.clone(),
    };
    spawn_job(t, "Recommend queries", move |tx, cancel| {
        let _ = tx.send(JobMsg::Progress {
            done: 0,
            total: 2,
            label: format!("Gathering {} context", source.label().to_lowercase()),
        });
        let app_dir = crate::config::get_data_dir();
        let query_root = crate::directory::get_query_dir();
        let mut context = String::new();
        if let Some(p) = &project
            && source == RecommendSource::Project
        {
            context.push_str(&hprompt::project_markdown(p, &app_dir, &query_root));
            context.push('\n');
        }
        if !tables.is_empty() {
            let session =
                crate::agent::core::HeadlessSession::new((*pool).clone()).with_app_dir(app_dir);
            let req = crate::agent::context::ContextRequest {
                connection_id,
                database: target.database.clone(),
                question: String::new(),
                editor_text: String::new(),
                tables: tables.clone(),
                options: crate::agent::context::ContextOptions {
                    api: source != RecommendSource::Table,
                    git: source == RecommendSource::Git,
                    history: source == RecommendSource::Table,
                    code_snippets: source == RecommendSource::Git,
                    project_id,
                },
            };
            match run_blocking(session.table_context(&req)) {
                Some(Ok(bundle)) => context.push_str(&bundle.markdown),
                Some(Err(e)) => log::warn!("[HARNESS] konteks rekomendasi gagal: {e}"),
                None => log::warn!("[HARNESS] runtime latar tidak tersedia untuk konteks"),
            }
        }
        if source == RecommendSource::Git && !context.contains("## Code") {
            let _ = tx.send(JobMsg::Finished(Err(
                "No code was found for these tables. Link a repository to the diagram group of these tables (Project > Set Up from Git Folder), then try again."
                    .to_string(),
            )));
            return;
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = tx.send(JobMsg::Finished(Err("Cancelled".to_string())));
            return;
        }
        let schema = run_blocking(hprompt::schema_markdown(
            &pool,
            connection_id,
            &database,
            &tables,
        ))
        .unwrap_or_default();
        let known = run_blocking(hprompt::known_tables(&pool, connection_id, &database))
            .unwrap_or_default();
        let conn_dir =
            hfile::connection_dir(&root, &target.connection_name, target.database.as_deref());
        let mut existing_fps: HashSet<String> = hfile::documented_fingerprints(&root);
        let mut existing: Vec<String> = Vec::new();
        for p in hfile::list_files(&conn_dir) {
            if let Ok(text) = std::fs::read_to_string(&p) {
                let f = hfile::parse(&text);
                existing_fps.extend(f.fingerprints());
                existing.extend(f.cases.iter().map(|c| c.label.clone()));
            }
        }
        let _ = tx.send(JobMsg::Progress {
            done: 1,
            total: 2,
            label: "Asking the AI for queries".to_string(),
        });
        let rx = crate::ai_assistant::request_text(
            &cfg,
            hprompt::recommend_system_prompt(source, hprompt::engine_label(&target.db_type), max),
            hprompt::recommend_user_prompt(
                &target.connection_name,
                target.database.as_deref(),
                &tables,
                &schema,
                &context,
                &existing,
            ),
        );
        let Some(reply) = wait_ai(&rx, &cancel) else {
            let _ = tx.send(JobMsg::Finished(Err("Cancelled".to_string())));
            return;
        };
        let cases = match reply
            .and_then(|text| hprompt::parse_recommend_reply(&text).map_err(|e| e.to_string()))
        {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(JobMsg::Finished(Err(e)));
                return;
            }
        };
        let validated = hprompt::validate_recommendations(
            &cases,
            &target,
            &known,
            &existing_fps,
            source,
            &now_label(),
        );
        let count: usize = validated.files.iter().map(|f| f.cases.len()).sum();
        for file in validated.files {
            let _ = tx.send(JobMsg::File(GeneratedFile::new(file, None)));
        }
        if !validated.rejected.is_empty() {
            let _ = tx.send(JobMsg::Rejected(validated.rejected));
        }
        let _ = tx.send(JobMsg::Finished(if count == 0 {
            Err("The AI proposed no usable query.".to_string())
        } else {
            Ok(format!("{count} queries recommended"))
        }));
    });
}

fn poll_job(t: &mut Tabular) {
    let Some(s) = t.history_harness.as_mut() else {
        return;
    };
    let Some(job) = s.job.as_mut() else { return };
    if job.result.is_some() {
        return;
    }
    loop {
        match job.rx.try_recv() {
            Ok(JobMsg::Progress { done, total, label }) => {
                job.progress = format!("{} of {total}: {label}", done + 1);
            }
            Ok(JobMsg::File(f)) => {
                s.results.push(f);
                if s.preview.is_none() {
                    s.preview = Some(0);
                }
            }
            Ok(JobMsg::Rejected(r)) => s.rejected = r,
            Ok(JobMsg::Finished(r)) => {
                job.result = Some(r);
                break;
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                job.result = Some(Err("the background job stopped unexpectedly".to_string()));
                break;
            }
        }
    }
}

// ─── Simpan ──────────────────────────────────────────────────────────────────

fn save_results(t: &mut Tabular) {
    let Some(s) = t.history_harness.as_mut() else {
        return;
    };
    let root = s.root.clone();
    let mut created = 0;
    let mut added = 0;
    let mut updated = 0;
    let mut errors: Vec<String> = Vec::new();
    let mut tables: Vec<String> = Vec::new();
    for r in s
        .results
        .iter_mut()
        .filter(|r| r.include && r.saved.is_none())
    {
        match hfile::save(&root, &r.file) {
            Ok(saved) => {
                if saved.created {
                    created += 1;
                }
                added += saved.stats.added;
                updated += saved.stats.updated;
                tables.push(r.file.primary_table().to_string());
                r.saved = Some(saved.path);
            }
            Err(e) => errors.push(format!("{}: {e}", r.file.primary_table())),
        }
    }
    let project = s.project_name.clone();
    if !tables.is_empty() {
        // Query yang baru disimpan sudah terdokumentasi: analisis ulang melewatinya.
        s.report = None;
        s.selected.clear();
        s.focus = None;
    }
    crate::sidebar_query::load_queries_from_directory(t);
    if !errors.is_empty() {
        log::error!("[HARNESS] gagal menyimpan file: {}", errors.join("; "));
        t.toasts
            .error(format!("Could not save: {}", errors.join("; ")));
    }
    if tables.is_empty() {
        if errors.is_empty() {
            t.toasts.info("Nothing to save.");
        }
        return;
    }
    log::info!("[HARNESS] disimpan: {created} file baru, {added} case baru, {updated} diperbarui");
    t.toasts.success(format!(
        "Saved to Queries > {}: {created} new files, {added} new queries, {updated} updated.",
        hfile::FOLDER_NAME
    ));
    crate::engram::record(
        crate::engram::ActivityKind::Memory,
        project.as_deref(),
        format!(
            "Harness History saved documented query files for tables: {}",
            tables.join(", ")
        ),
    );
}

fn open_saved(t: &mut Tabular, path: &std::path::Path) {
    if let Err(e) = crate::sidebar_query::open_query_file(t, &path.to_string_lossy()) {
        t.toasts
            .error(format!("Could not open {}: {e}", path.display()));
    }
}

// ─── Background Processes ────────────────────────────────────────────────────

/// Cerminkan job ke panel Background Processes. Mengembalikan `false` bila
/// jendela tidak perlu digambar.
fn sync_background_task(t: &mut Tabular) -> bool {
    let Some(s) = t.history_harness.as_mut() else {
        t.background_tasks
            .retain_owner(TaskOwner::HistoryHarness, &[]);
        return false;
    };
    let Some(job) = s.job.as_ref() else {
        t.background_tasks
            .retain_owner(TaskOwner::HistoryHarness, &[]);
        s.task_id = None;
        return s.open && !s.hidden;
    };
    let (started_at, result) = match &job.result {
        None => (Some(job.started), None),
        Some(r) => (None, Some(r.clone())),
    };
    let out = t.background_tasks.mirror(
        &mut s.task_id,
        Snapshot {
            owner: TaskOwner::HistoryHarness,
            title: job.title,
            subtitle: &job.progress,
            steps: &[],
            started_at,
            last_activity_at: None,
            hidden: s.hidden,
            result,
        },
    );
    let seen: Vec<u64> = s.task_id.into_iter().collect();
    t.background_tasks
        .retain_owner(TaskOwner::HistoryHarness, &seen);
    if out.cancel {
        job.cancel.store(true, Ordering::Relaxed);
    }
    if out.finished_hidden {
        match &job.result {
            Some(Err(e)) => t.toasts.error(format!("{} failed: {e}", job.title)),
            _ => t.toasts.success(format!(
                "{} is ready. Open it from Background Processes.",
                job.title
            )),
        }
    }
    if out.show {
        s.hidden = false;
        s.open = true;
    }
    if out.dismissed {
        s.job = None;
        s.task_id = None;
        if s.hidden {
            t.history_harness = None;
            return false;
        }
    }
    s.open && !s.hidden
}

// ─── Render ──────────────────────────────────────────────────────────────────

enum Action {
    Analyze,
    Generate(bool),
    Recommend,
    Cancel,
    Save,
    Open(PathBuf),
    OpenFolder,
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    if t.history_harness.is_none() {
        sync_background_task(t);
        return;
    }
    poll_analysis(t);
    poll_job(t);
    if t.history_harness.as_ref().is_some_and(|s| s.busy()) {
        ctx.request_repaint_after(Duration::from_millis(200));
    }
    if !sync_background_task(t) {
        return;
    }
    let backend = crate::gui_glue::ai::backend_label_for(t, t.effective_chat_target());
    let active_project_id = t
        .history_harness
        .as_ref()
        .and_then(|s| s.project_id.clone());
    let conn_names: Vec<(i64, String)> =
        super::project_ui::scoped_connections(t, active_project_id.as_deref())
            .into_iter()
            .filter(|c| crate::query_diagram::supports_database(&c.connection_type))
            .filter_map(|c| c.id.map(|id| (id, c.name.clone())))
            .collect();
    let Some(s) = t.history_harness.as_mut() else {
        return;
    };
    if let Some(cid) = s.connection_filter
        && !conn_names.iter().any(|(id, _)| *id == cid)
    {
        s.connection_filter = None;
    }
    if let Some(cid) = s.rec_connection
        && !conn_names.iter().any(|(id, _)| *id == cid)
    {
        s.rec_connection = conn_names.first().map(|(id, _)| *id);
    }

    let mut open = true;
    let mut actions: Vec<Action> = Vec::new();
    egui::Window::new("Harness History")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("history_harness_window"))
        .collapsible(false)
        .resizable(true)
        .default_width(1000.0)
        .default_height(640.0)
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                "Harness History",
                &mut header_close,
            );
            if header_close {
                open = false;
            }

            render_header(ui, s, &backend, &mut actions);
            ui.separator();
            match s.tab {
                HarnessTab::History => render_history_controls(ui, s, &conn_names, &mut actions),
                HarnessTab::Recommend => {
                    render_recommend_controls(ui, s, &conn_names, &mut actions)
                }
            }
            ui.separator();
            render_job_status(ui, s, &mut actions);
            egui::Panel::left("history_harness_list")
                .resizable(true)
                .default_size(380.0)
                .min_size(260.0)
                .show(ui, |ui| {
                    if s.tab == HarnessTab::History && s.results.is_empty() {
                        render_groups(ui, s);
                    } else {
                        render_results_list(ui, s, &mut actions);
                    }
                });
            egui::CentralPanel::default().show(ui, |ui| render_preview(ui, s));
        });
    if !open {
        if s.busy() {
            // Job tetap berjalan; jendela bisa dibuka lagi dari Background Processes.
            s.hidden = true;
        } else {
            t.history_harness = None;
        }
    }

    for action in actions {
        match action {
            Action::Analyze => start_analysis(t),
            Action::Generate(with_ai) => start_generate(t, with_ai),
            Action::Recommend => start_recommend(t),
            Action::Cancel => {
                if let Some(job) = t.history_harness.as_ref().and_then(|s| s.job.as_ref()) {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            }
            Action::Save => save_results(t),
            Action::Open(path) => open_saved(t, &path),
            Action::OpenFolder => {
                if let Some(root) = t.history_harness.as_ref().map(|s| s.root.clone()) {
                    if let Err(e) = std::fs::create_dir_all(&root) {
                        t.toasts
                            .error(format!("Cannot create {}: {e}", root.display()));
                    } else if let Err(e) = crate::url_opener::open_url(&root.to_string_lossy()) {
                        t.toasts
                            .error(format!("Cannot open {}: {e}", root.display()));
                    }
                }
            }
        }
    }
}

fn render_header(
    ui: &mut egui::Ui,
    s: &mut HistoryHarnessState,
    backend: &str,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut s.tab, HarnessTab::History, "Frequent Queries");
        ui.selectable_value(&mut s.tab, HarnessTab::Recommend, "Recommendations");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(format!("{} Open Folder", icons::ICON_FOLDER_OPEN.codepoint))
                .on_hover_text(s.root.display().to_string())
                .clicked()
            {
                actions.push(Action::OpenFolder);
            }
            let scope = match &s.project_name {
                Some(p) => format!("Project: {p}"),
                None => "No project: files go to the shared Queries folder".to_string(),
            };
            ui.weak(scope);
        });
    });
    ui.weak(format!(
        "AI: {backend}. Query text is sent with string values masked and passwords removed."
    ));
}

fn connection_combo(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut Option<i64>,
    conns: &[(i64, String)],
    all_label: Option<&str>,
) {
    let label = value
        .and_then(|v| {
            conns
                .iter()
                .find(|(cid, _)| *cid == v)
                .map(|(_, n)| n.clone())
        })
        .unwrap_or_else(|| all_label.unwrap_or("Pick a connection").to_string());
    egui::ComboBox::from_id_salt(id)
        .selected_text(label)
        .width(200.0)
        .show_ui(ui, |ui| {
            if let Some(all_text) = all_label {
                ui.selectable_value(value, None, all_text);
            }
            for (cid, name) in conns {
                ui.selectable_value(value, Some(*cid), name);
            }
        });
}

fn render_history_controls(
    ui: &mut egui::Ui,
    s: &mut HistoryHarnessState,
    conns: &[(i64, String)],
    actions: &mut Vec<Action>,
) {
    let busy = s.busy();
    let all_label = if s.project_id.is_some() {
        "All project connections"
    } else {
        "All connections"
    };
    ui.horizontal_wrapped(|ui| {
        ui.label("Connection");
        connection_combo(
            ui,
            "harness_conn",
            &mut s.connection_filter,
            conns,
            Some(all_label),
        );
        ui.label("Last");
        ui.add(
            egui::DragValue::new(&mut s.days)
                .range(1..=365)
                .suffix(" days"),
        );
        ui.label("Run at least");
        ui.add(
            egui::DragValue::new(&mut s.min_runs)
                .range(1..=100)
                .suffix(" times"),
        );
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(format!("{} Analyze", icons::ICON_INSIGHTS.codepoint)),
            )
            .on_hover_text(
                "Read query history and statistics, then group frequent queries by table",
            )
            .clicked()
        {
            actions.push(Action::Analyze);
        }
        ui.separator();
        let any = !s.selected.is_empty() && s.report.is_some();
        if ui
            .add_enabled(
                !busy && any,
                egui::Button::new(format!(
                    "{} Generate with AI",
                    icons::ICON_AUTO_AWESOME.codepoint
                )),
            )
            .on_hover_text("Ask the active AI for a label, purpose and use case of every query")
            .clicked()
        {
            actions.push(Action::Generate(true));
        }
        if ui
            .add_enabled(!busy && any, egui::Button::new("Create without AI"))
            .on_hover_text("Create the files with automatic labels; document them later")
            .clicked()
        {
            actions.push(Action::Generate(false));
        }
    });
    if s.analysis.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Analyzing query history…");
        });
    } else if let Some(r) = &s.report {
        ui.weak(format!(
            "{} distinct queries read, {} groups. Skipped: {} run too rarely, {} already documented, {} not SELECT/INSERT/UPDATE/DELETE.",
            r.total_queries,
            r.groups.len(),
            r.skipped_rare,
            r.skipped_documented,
            r.skipped_unparsed
        ));
    }
}

fn render_recommend_controls(
    ui: &mut egui::Ui,
    s: &mut HistoryHarnessState,
    conns: &[(i64, String)],
    actions: &mut Vec<Action>,
) {
    let busy = s.busy();
    ui.horizontal_wrapped(|ui| {
        ui.label("From");
        for src in RecommendSource::ALL {
            ui.selectable_value(&mut s.rec_source, src, src.label());
        }
        ui.separator();
        ui.label("Connection");
        connection_combo(ui, "harness_rec_conn", &mut s.rec_connection, conns, None);
        ui.label("Database");
        ui.add(
            egui::TextEdit::singleline(&mut s.rec_database)
                .hint_text("default")
                .desired_width(110.0),
        );
        ui.label("Tables");
        ui.add(
            egui::TextEdit::singleline(&mut s.rec_table)
                .hint_text("orders, customers (empty = most used)")
                .desired_width(220.0),
        );
        ui.label("Max");
        ui.add(egui::DragValue::new(&mut s.rec_count).range(1..=20));
        if ui
            .add_enabled(
                !busy && s.rec_connection.is_some(),
                egui::Button::new(format!("{} Recommend", icons::ICON_LIGHTBULB.codepoint)),
            )
            .clicked()
        {
            actions.push(Action::Recommend);
        }
    });
    ui.weak(match s.rec_source {
        RecommendSource::Table => {
            "Uses columns, foreign keys, indexes and your similar past queries of the tables."
        }
        RecommendSource::Project => {
            "Uses the project's team memory and saved query files, plus the tables above."
        }
        RecommendSource::Git => {
            "Uses the code that reads or writes these tables in the linked repository, and its latest commits."
        }
    });
}

fn render_job_status(ui: &mut egui::Ui, s: &mut HistoryHarnessState, actions: &mut Vec<Action>) {
    let Some(job) = &s.job else { return };
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| match &job.result {
        None => {
            ui.spinner();
            ui.label(format!(
                "{}… {} ({}s)",
                job.title,
                job.progress,
                job.started.elapsed().as_secs()
            ));
            if ui.button("Cancel").clicked() {
                actions.push(Action::Cancel);
            }
        }
        Some(Ok(msg)) => {
            ui.label(
                egui::RichText::new(format!("{} {msg}", icons::ICON_CHECK.codepoint))
                    .color(super::style::theme_success(&ctx)),
            );
        }
        Some(Err(e)) => {
            ui.label(egui::RichText::new(e).color(super::style::theme_danger(&ctx)));
        }
    });
    if !s.rejected.is_empty() {
        ui.collapsing(
            format!("{} suggestions were dropped", s.rejected.len()),
            |ui| {
                for r in &s.rejected {
                    ui.weak(r);
                }
            },
        );
    }
}

fn render_groups(ui: &mut egui::Ui, s: &mut HistoryHarnessState) {
    let Some(report) = &s.report else {
        if s.analysis.is_none() {
            ui.weak("Run Analyze to find the queries you run most often.");
        }
        return;
    };
    if report.groups.is_empty() {
        ui.add_space(8.0);
        ui.weak("No frequent queries found.");
        ui.weak(
            "Run more queries from the editor, lower \"Run at least\", or widen the date range.",
        );
        return;
    }
    ui.horizontal(|ui| {
        if ui.small_button("Select all").clicked() {
            s.selected = report.groups.iter().map(TableGroup::key).collect();
        }
        if ui.small_button("Select none").clicked() {
            s.selected.clear();
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("harness_groups")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, g) in report.groups.iter().enumerate() {
                let key = g.key();
                let mut checked = s.selected.contains(&key);
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut checked, "").changed() {
                        if checked {
                            s.selected.insert(key.clone());
                        } else {
                            s.selected.remove(&key);
                        }
                    }
                    let title = format!("{}.sql", g.primary_table);
                    if ui
                        .selectable_label(s.focus == Some(i), egui::RichText::new(title).strong())
                        .clicked()
                    {
                        s.focus = Some(i);
                    }
                });
                ui.indent(("harness_group", i), |ui| {
                    ui.weak(format!(
                        "{} · {} queries · {} runs",
                        g.connection_name,
                        g.queries.len(),
                        g.total_runs
                    ));
                    if g.tables.len() > 1 {
                        ui.weak(format!("Tables: {}", g.tables.join(", ")));
                    }
                });
                ui.add_space(4.0);
            }
        });
}

fn render_results_list(ui: &mut egui::Ui, s: &mut HistoryHarnessState, actions: &mut Vec<Action>) {
    if s.results.is_empty() {
        ui.weak(match s.tab {
            HarnessTab::Recommend => "Pick a source and press Recommend.",
            HarnessTab::History => "No files yet.",
        });
        return;
    }
    let busy = s.busy();
    let pending = s
        .results
        .iter()
        .filter(|r| r.include && r.saved.is_none())
        .count();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                pending > 0 && !busy,
                egui::Button::new(format!(
                    "{} Save {pending} files",
                    icons::ICON_SAVE.codepoint
                )),
            )
            .on_hover_text(
                "Existing files are merged: queries already there are kept, new ones are appended",
            )
            .clicked()
        {
            actions.push(Action::Save);
        }
        if s.tab == HarnessTab::History && !busy && ui.button("Back to groups").clicked() {
            s.results.clear();
            s.preview = None;
        }
    });
    let ctx = ui.ctx().clone();
    egui::ScrollArea::vertical()
        .id_salt("harness_results")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, r) in s.results.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_enabled(r.saved.is_none(), egui::Checkbox::new(&mut r.include, ""));
                    let title = format!("{}.sql", r.file.primary_table());
                    if ui
                        .selectable_label(s.preview == Some(i), egui::RichText::new(title).strong())
                        .clicked()
                    {
                        s.preview = Some(i);
                    }
                    if let Some(path) = &r.saved
                        && ui
                            .small_button(format!("{} Open", icons::ICON_OPEN_IN_NEW.codepoint))
                            .clicked()
                    {
                        actions.push(Action::Open(path.clone()));
                    }
                });
                ui.indent(("harness_result", i), |ui| {
                    ui.weak(format!(
                        "{} queries · {} documented{}",
                        r.file.cases.len(),
                        r.documented,
                        if r.saved.is_some() { " · saved" } else { "" }
                    ));
                    if let Some(w) = &r.warning {
                        ui.label(
                            egui::RichText::new(w)
                                .small()
                                .color(super::style::theme_warning(&ctx)),
                        );
                    }
                });
                ui.add_space(4.0);
            }
        });
}

fn render_preview(ui: &mut egui::Ui, s: &mut HistoryHarnessState) {
    let text = if !s.results.is_empty() {
        s.preview
            .and_then(|i| s.results.get(i))
            .map(|r| hfile::render(&r.file))
    } else if s.tab == HarnessTab::History {
        s.focus
            .and_then(|i| s.report.as_ref().and_then(|r| r.groups.get(i)))
            .map(|g| hfile::render(&hfile::file_from_group(g, &now_label())))
    } else {
        None
    };
    let Some(mut text) = text else {
        ui.centered_and_justified(|ui| {
            ui.weak("Select a file to preview it.");
        });
        return;
    };
    egui::ScrollArea::both()
        .id_salt("harness_preview")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .interactive(false),
            );
        });
}
