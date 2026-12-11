//! Jendela "Security Audit" per project: memilih scope (database, REST API,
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

use super::{Tabular, style};
use crate::security_audit::code::{CodeFacts, RepoTarget};
use crate::security_audit::model::{
    AiStatus, AuditRun, AuditSettings, Finding, FindingSource, RunDiff, Scope, Severity, Skipped,
    diff,
};
use crate::security_audit::run::{AuditRequest, Stage};
use crate::security_audit::{code, report, run, store};

type Slot<T> = Arc<Mutex<Option<T>>>;

/// Hasil pemuatan awal dari disk.
#[derive(Clone, Default)]
struct Loaded {
    settings: AuditSettings,
    latest: Option<AuditRun>,
    previous: Option<AuditRun>,
    repos: Vec<RepoTarget>,
    repo_skips: Vec<Skipped>,
}

#[derive(Clone)]
struct State {
    open: bool,
    project_id: Option<String>,
    load_job: Option<Slot<Loaded>>,
    loaded: bool,
    data: Loaded,
    env: Option<String>,
    db: bool,
    api: bool,
    code: bool,
    run_job: Option<Slot<Result<AuditRun, String>>>,
    stage: Arc<Mutex<Option<Stage>>>,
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
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            project_id: None,
            load_job: None,
            loaded: false,
            data: Loaded::default(),
            env: None,
            db: true,
            api: true,
            code: true,
            run_job: None,
            stage: Arc::new(Mutex::new(None)),
            cancel: Arc::new(AtomicBool::new(false)),
            confirm_production: false,
            filter_scope: None,
            min_severity: Severity::Info,
            search: String::new(),
            expanded: HashSet::new(),
            accepting: None,
            export_job: None,
            last_export: None,
        }
    }
}

fn state_id() -> egui::Id {
    egui::Id::new("security_audit_state")
}

fn load(ctx: &egui::Context) -> State {
    ctx.data_mut(|d| d.get_temp::<State>(state_id()).unwrap_or_default())
}

fn store_state(ctx: &egui::Context, st: State) {
    ctx.data_mut(|d| d.insert_temp(state_id(), st));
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

fn stage_label(stage: &Stage) -> &'static str {
    match stage {
        Stage::Databases => "Reading databases…",
        Stage::Api => "Probing API…",
        Stage::Code => "Scanning source code…",
        Stage::Ai => "AI review…",
        Stage::CodeAi => "AI is reading the code…",
        Stage::Done => "Finishing…",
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

/// Buka jendela untuk project aktif (menu bar / command palette).
pub fn open_for_active_project(t: &mut Tabular, ctx: &egui::Context) {
    super::project_ui::ensure_loaded(t);
    let Some(p) = super::project_ui::active(t).cloned() else {
        t.toasts
            .error("Select a project first: a Security Audit belongs to a project.".to_string());
        return;
    };
    let mut st = load(ctx);
    if st.project_id.as_deref() != Some(p.id.as_str()) {
        st = State {
            project_id: Some(p.id.clone()),
            env: p.active_environment().map(|e| e.name.clone()),
            ..Default::default()
        };
    }
    st.open = true;
    if st.run_job.is_none() {
        st.loaded = false;
        let workspaces = t.yaak_workspaces.clone();
        let project = p.clone();
        st.load_job = Some(spawn(move || {
            let dir = store::audit_dir();
            let settings = store::load_settings_in(&dir, &project.id);
            let mut runs = store::load_runs_in(&dir, &project.id, 2).into_iter();
            let setups = crate::repo_setup::store::RepoSetupStore::default().setups;
            let (repos, repo_skips) = code::project_repos(&project, &workspaces, &setups);
            Loaded {
                settings,
                latest: runs.next(),
                previous: runs.next(),
                repos,
                repo_skips,
            }
        }));
    }
    store_state(ctx, st);
}

// ─── Render ─────────────────────────────────────────────────────────────────

enum Action {
    Run,
    Cancel,
    ProductionAnswer(bool),
    SetUseAi(bool),
    Accept(String, String),
    Reopen(String),
    Export,
    OpenExport,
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

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    let mut st = load(ctx);
    if !st.open {
        return;
    }
    if let Some(data) = take(&st.load_job) {
        st.load_job = None;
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
                st.data.latest = Some(run);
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
    if st.run_job.is_some() || st.load_job.is_some() || st.export_job.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let project = st
        .project_id
        .as_deref()
        .and_then(|id| t.projects.list.iter().find(|p| p.id == id))
        .cloned();
    let Some(project) = project else {
        st.open = false;
        store_state(ctx, st);
        return;
    };

    let ai = ai_availability(t);
    let mut actions: Vec<Action> = Vec::new();

    if st.confirm_production {
        match style::confirm_dialog(
            ctx,
            "security_audit_production",
            "Probe a Production API?",
            "Security Audit will send the saved GET requests of this project to the Production servers, each once with and once without credentials. Nothing is written.",
            "Probe Production",
        ) {
            style::ConfirmChoice::Pending => {}
            style::ConfirmChoice::Confirmed => actions.push(Action::ProductionAnswer(true)),
            style::ConfirmChoice::Cancelled => actions.push(Action::ProductionAnswer(false)),
        }
    }

    let mut open = st.open;
    egui::Window::new(format!("Security Audit: {}", project.name))
        .id(egui::Id::new("security_audit_window"))
        .open(&mut open)
        .default_size([860.0, 600.0])
        .resizable(true)
        .show(ctx, |ui| {
            if !st.loaded {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading…");
                });
                return;
            }
            top_bar(ui, &mut st, &project, &ai, &mut actions);
            ui.separator();
            let Some(run) = st.data.latest.clone() else {
                ui.label("No audit has run for this project yet. Choose what to check and press Run audit.");
                return;
            };
            let changes = diff(st.data.previous.as_ref(), &run);
            result_header(ui, &st, &run, &changes, &mut actions);
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    findings_list(ui, &mut st, &run, &changes, &mut actions);
                    lower_sections(ui, &mut st, &run, &mut actions);
                });
        });
    st.open = open;
    for a in actions {
        apply(t, &mut st, &project, a);
    }
    store_state(ctx, st);
}

fn top_bar(
    ui: &mut egui::Ui,
    st: &mut State,
    project: &crate::project::Project,
    ai: &Result<String, String>,
    actions: &mut Vec<Action>,
) {
    let running = st.run_job.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.label("Environment");
        egui::ComboBox::from_id_salt("security_audit_env")
            .selected_text(st.env.clone().unwrap_or_else(|| "All".to_string()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.env, None, "All");
                for e in &project.environments {
                    ui.selectable_value(&mut st.env, Some(e.name.clone()), &e.name);
                }
            });
        ui.add_space(8.0);
        ui.add_enabled_ui(!running, |ui| {
            ui.checkbox(&mut st.db, "Databases");
            ui.checkbox(&mut st.api, "REST API");
            let has_repos = !st.data.repos.is_empty();
            ui.add_enabled_ui(has_repos, |ui| {
                ui.checkbox(&mut st.code, "Source code");
            });
            if has_repos {
                let names: Vec<&str> = st.data.repos.iter().map(|r| r.label.as_str()).collect();
                ui.weak(names.join(", "));
            } else {
                ui.weak("No local repository folder in this project");
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        let mut use_ai = st.data.settings.use_ai;
        match ai {
            Ok(label) => {
                if ui
                    .add_enabled(!running, egui::Checkbox::new(&mut use_ai, "AI review"))
                    .changed()
                {
                    actions.push(Action::SetUseAi(use_ai));
                }
                ui.weak(label);
            }
            Err(reason) => {
                let mut off = false;
                ui.add_enabled(false, egui::Checkbox::new(&mut off, "AI review"));
                ui.weak(reason);
            }
        }
        ui.add_space(12.0);
        if running {
            if ui.button("Cancel").clicked() {
                actions.push(Action::Cancel);
            }
            ui.spinner();
            let stage = st.stage.lock().ok().and_then(|g| *g);
            ui.label(stage.as_ref().map(stage_label).unwrap_or("Starting…"));
        } else {
            let any = st.db || st.api || (st.code && !st.data.repos.is_empty());
            if ui
                .add_enabled(any, egui::Button::new("Run audit"))
                .clicked()
            {
                actions.push(Action::Run);
            }
        }
    });
    if let Ok(label) = ai
        && st.code
        && st.data.settings.use_ai
        && !st.data.repos.is_empty()
    {
        let names: Vec<&str> = st.data.repos.iter().map(|r| r.label.as_str()).collect();
        ui.weak(format!(
            "The AI ({label}) will read a private copy of the last commit of: {}.",
            names.join(", ")
        ));
    }
}

fn result_header(
    ui: &mut egui::Ui,
    st: &State,
    run: &AuditRun,
    changes: &RunDiff,
    actions: &mut Vec<Action>,
) {
    let settings = &st.data.settings;
    let verdict = run.verdict(settings);
    let color = match verdict {
        "At risk" => severity_color(Severity::High),
        "Attention" | "Incomplete" => severity_color(Severity::Medium),
        _ => egui::Color32::from_rgb(46, 140, 87),
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(verdict)
                .strong()
                .size(18.0)
                .color(color),
        );
        ui.label(summary_line(run, settings));
    });
    ui.horizontal_wrapped(|ui| {
        if st.data.previous.is_some() {
            let new = run
                .open_findings(settings)
                .iter()
                .filter(|f| changes.new.contains(&f.fingerprint))
                .count();
            ui.label(format!(
                "{new} new, {} fixed since the previous run",
                changes.fixed.len()
            ));
        } else {
            ui.label("First audit of this project");
        }
        ui.weak(format!("Run {} at {}", run.run_id, run.finished_at));
    });
    let mut lines = Vec::new();
    if run.scopes.contains(&Scope::Database) || run.scopes.contains(&Scope::Api) {
        lines.push(ai_status_line("Databases and API", &run.ai));
    }
    if run.scopes.contains(&Scope::Code) {
        lines.push(ai_status_line("Source code", &run.ai_code));
    }
    for l in lines {
        ui.weak(l);
    }
    ui.horizontal(|ui| {
        #[cfg(not(target_os = "ios"))]
        if ui
            .add_enabled(st.export_job.is_none(), egui::Button::new("Export report…"))
            .clicked()
        {
            actions.push(Action::Export);
        }
        if let Some(p) = &st.last_export {
            if ui.button("Open report").clicked() {
                actions.push(Action::OpenExport);
            }
            ui.weak(p.display().to_string());
        }
    });
}

fn finding_body(ui: &mut egui::Ui, f: &Finding) {
    egui::Grid::new(("sa_finding_grid", &f.fingerprint))
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (k, v) in [
                ("Category", f.category.label().to_string()),
                ("Target", f.target.clone()),
                ("Evidence", f.evidence.clone()),
                ("Recommendation", f.advice.clone()),
                ("Reference", f.reference.clone()),
            ] {
                ui.strong(k);
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            }
        });
    if let Some(note) = &f.ai {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.strong(format!("AI review ({})", note.verdict.label()));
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
                ui.weak(format!("AI proposed severity: {}", s.label()));
            }
        });
    }
}

fn severity_tag(ui: &mut egui::Ui, s: Severity) {
    ui.label(
        egui::RichText::new(format!(" {} ", s.label()))
            .color(egui::Color32::WHITE)
            .background_color(severity_color(s))
            .strong(),
    );
}

fn findings_list(
    ui: &mut egui::Ui,
    st: &mut State,
    run: &AuditRun,
    changes: &RunDiff,
    actions: &mut Vec<Action>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Scope");
        egui::ComboBox::from_id_salt("security_audit_scope")
            .selected_text(st.filter_scope.map(|s| s.label()).unwrap_or("All"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.filter_scope, None, "All");
                for s in [Scope::Database, Scope::Api, Scope::Code] {
                    ui.selectable_value(&mut st.filter_scope, Some(s), s.label());
                }
            });
        ui.label("Minimum severity");
        egui::ComboBox::from_id_salt("security_audit_min")
            .selected_text(st.min_severity.label())
            .show_ui(ui, |ui| {
                for s in Severity::ALL.iter().rev() {
                    ui.selectable_value(&mut st.min_severity, *s, s.label());
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut st.search)
                .hint_text("Search")
                .desired_width(180.0),
        );
    });
    let open = run.open_findings(&st.data.settings);
    let shown: Vec<&&Finding> = open
        .iter()
        .filter(|f| matches_filter(f, st.filter_scope, st.min_severity, &st.search))
        .collect();
    ui.strong(format!("Findings ({})", shown.len()));
    if shown.is_empty() {
        ui.weak("None.");
    }
    for f in shown {
        let fp = f.fingerprint.clone();
        let mut expanded = st.expanded.contains(&fp);
        ui.horizontal_wrapped(|ui| {
            severity_tag(ui, f.severity);
            ui.label(mono(&f.check));
            if ui
                .selectable_label(expanded, egui::RichText::new(&f.title).strong())
                .clicked()
            {
                expanded = !expanded;
            }
            ui.weak(&f.target);
            if st.data.previous.is_some() && changes.new.contains(&fp) {
                ui.label(egui::RichText::new("New").color(severity_color(Severity::Low)));
            }
            if ui.small_button("Accept…").clicked() {
                st.accepting = Some((fp.clone(), String::new()));
            }
        });
        if expanded {
            st.expanded.insert(fp.clone());
            ui.indent(("sa_detail", &fp), |ui| finding_body(ui, f));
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
                        ui.weak("at least 10 characters");
                    }
                });
            });
        }
        ui.add_space(2.0);
    }
}

fn lower_sections(ui: &mut egui::Ui, st: &mut State, run: &AuditRun, actions: &mut Vec<Action>) {
    let suggestions: Vec<&Finding> = run
        .findings
        .iter()
        .filter(|f| f.source == FindingSource::Ai)
        .collect();
    egui::CollapsingHeader::new(format!(
        "AI suggestions (verify before acting) ({})",
        suggestions.len()
    ))
    .default_open(!suggestions.is_empty())
    .show(ui, |ui| {
        if suggestions.is_empty() {
            ui.weak("None.");
        }
        for f in suggestions {
            ui.horizontal_wrapped(|ui| {
                severity_tag(ui, f.severity);
                ui.strong(&f.title);
                ui.weak(&f.target);
            });
            ui.indent(("sa_sugg", &f.fingerprint), |ui| finding_body(ui, f));
        }
    });
    let accepted: Vec<&Finding> = run
        .findings
        .iter()
        .filter(|f| f.source == FindingSource::Rule && st.data.settings.is_accepted(&f.fingerprint))
        .collect();
    egui::CollapsingHeader::new(format!("Accepted ({})", accepted.len())).show(ui, |ui| {
        if accepted.is_empty() {
            ui.weak("None.");
        }
        for f in accepted {
            let entry = st.data.settings.accepted_entry(&f.fingerprint).cloned();
            ui.horizontal_wrapped(|ui| {
                severity_tag(ui, f.severity);
                ui.label(mono(&f.check));
                ui.label(&f.title);
                ui.weak(&f.target);
                if ui.small_button("Reopen").clicked() {
                    actions.push(Action::Reopen(f.fingerprint.clone()));
                }
            });
            if let Some(e) = entry {
                ui.indent(("sa_acc", &f.fingerprint), |ui| {
                    ui.weak(format!("{} ({})", e.reason, e.at));
                });
            }
        }
    });
    egui::CollapsingHeader::new(format!("Not checked ({})", run.skipped.len())).show(ui, |ui| {
        if run.skipped.is_empty() {
            ui.weak("None.");
        }
        egui::Grid::new("sa_skipped").striped(true).show(ui, |ui| {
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

fn save_settings(t: &mut Tabular, st: &mut State, next: AuditSettings) {
    match store::save_settings_in(&store::audit_dir(), &next) {
        Ok(()) => st.data.settings = next,
        Err(e) => t
            .toasts
            .error(format!("Security Audit settings were not saved: {e}")),
    }
}

fn apply(t: &mut Tabular, st: &mut State, project: &crate::project::Project, a: Action) {
    match a {
        Action::Run => {
            let production = crate::http_test_cli::environment(Some(project), st.env.as_deref())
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
        Action::Accept(fp, reason) => {
            if fp.is_empty() {
                st.accepting = None;
                return;
            }
            let mut next = st.data.settings.clone();
            next.project_id = project.id.clone();
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            match next.accept(&fp, &reason, &today) {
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
        .save_file()
    else {
        return;
    };
    let _ = t;
    let settings = st.data.settings.clone();
    let previous = st.data.previous.clone();
    st.export_job = Some(spawn(move || {
        let doc = report::build(&run, &settings, previous.as_ref());
        let bytes = report::render_for_path(&path.to_string_lossy(), &doc);
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        Ok(path)
    }));
}

#[cfg(target_os = "ios")]
fn export(_t: &mut Tabular, _st: &mut State, _project: &crate::project::Project) {}

fn start_run(t: &mut Tabular, st: &mut State, project: &crate::project::Project, allow: bool) {
    let (environment, vars, production) =
        match crate::http_test_cli::environment(Some(project), st.env.as_deref()) {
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
    };
    st.cancel = Arc::new(AtomicBool::new(false));
    st.stage = Arc::new(Mutex::new(None));
    let cancel = st.cancel.clone();
    let stage = st.stage.clone();
    st.run_job = Some(spawn(move || {
        let mut progress = |s: Stage| {
            if let Ok(mut g) = stage.lock() {
                *g = Some(s);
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
    fn stage_labels() {
        assert_eq!(stage_label(&Stage::Databases), "Reading databases…");
        assert_eq!(stage_label(&Stage::Api), "Probing API…");
        assert_eq!(stage_label(&Stage::Code), "Scanning source code…");
        assert_eq!(stage_label(&Stage::Ai), "AI review…");
        assert_eq!(stage_label(&Stage::CodeAi), "AI is reading the code…");
    }
}
