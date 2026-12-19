//! Tab Environments Matrix: kunci × environment untuk satu project
//! (environment project + file `.env*` repository), temuan, dan aksi
//! (salin kunci, tambah ke environment project, tandai secret).
//!
//! Nilai secret tidak pernah ada di state tab kecuali di-reveal per sel,
//! dan hilang lagi setelah [`REVEAL_SECONDS`]. Semua I/O (file, keychain,
//! git, simpan project) berjalan di thread latar.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::style::{self, Tone, tokens};
use crate::connection_env::Environment;
use crate::env_matrix::collect::{self, SourceKind};
use crate::env_matrix::matrix::{self, CellState, EnvFinding, EnvMatrix};
use crate::env_matrix::write::{self, AppSecrets, NewValue, SecretStore};
use crate::env_matrix::{Salt, committed, normalize_key};
use crate::project::Project;

/// Lama nilai yang di-reveal tetap terlihat.
pub const REVEAL_SECONDS: u64 = 30;
/// Lebar kolom nilai.
const CELL_WIDTH: f32 = 170.0;

struct Loaded {
    matrix: EnvMatrix,
    findings: Vec<EnvFinding>,
}

/// Aksi tulis dari matriks.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    /// Salin dari environment project `from` ke `to`.
    CopyProject {
        from: String,
        to: String,
        key: String,
    },
    /// Ambil nilai dari file `.env` ke environment project `to`.
    FromFile {
        path: PathBuf,
        to: String,
        key: String,
        secret: bool,
    },
    MarkSecret {
        env: String,
        key: String,
    },
}

impl Action {
    fn done_message(&self) -> String {
        match self {
            Action::CopyProject { to, key, .. } | Action::FromFile { to, key, .. } => {
                format!("{key} added to {to}")
            }
            Action::MarkSecret { key, .. } => format!("{key} is now stored in the keychain"),
        }
    }
}

/// Sel yang di-reveal: (kunci ternormalisasi, kolom).
type CellKey = (String, usize);

struct Revealed {
    value: String,
    until: Instant,
}

#[derive(Default)]
struct Inner {
    salt: Option<Salt>,
    load_rx: Option<Receiver<Result<Loaded, String>>>,
    matrix: Option<EnvMatrix>,
    findings: Vec<EnvFinding>,
    error: Option<String>,
    filter: String,
    problems_only: bool,
    revealed: HashMap<CellKey, Revealed>,
    reveal_rx: Vec<(CellKey, Receiver<Result<Option<String>, String>>)>,
    action_rx: Option<(Action, Receiver<Result<Project, String>>)>,
}

/// State tab Environments Matrix di `QueryTab`.
#[derive(Clone)]
pub struct EnvMatrixTabState {
    pub project_id: String,
    inner: Arc<Mutex<Inner>>,
}

/// Debug sengaja tidak mencetak isi (nilai yang di-reveal).
impl std::fmt::Debug for EnvMatrixTabState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvMatrixTabState")
            .field("project_id", &self.project_id)
            .finish_non_exhaustive()
    }
}

impl EnvMatrixTabState {
    fn new(project_id: &str) -> Self {
        Self {
            project_id: project_id.to_string(),
            inner: Arc::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Buang reveal yang sudah lewat waktunya; `true` bila masih ada.
fn expire_reveals(revealed: &mut HashMap<CellKey, Revealed>, now: Instant) -> bool {
    revealed.retain(|_, r| r.until > now);
    !revealed.is_empty()
}

/// Root repository project: repo git project + folder repo dari Repository
/// setup dan folder API (dibaca di thread latar).
fn git_roots(t: &mut Tabular, project_id: &str) -> Vec<PathBuf> {
    if !t.git.repos_loaded {
        super::git_jobs::reload_repos(t);
    }
    t.git
        .repos
        .iter()
        .filter(|r| r.in_project(project_id))
        .filter_map(|r| r.path.clone())
        .collect()
}

fn find_project(t: &Tabular, id: &str) -> Option<Project> {
    t.projects.list.iter().find(|p| p.id == id).cloned()
}

/// Mulai (ulang) memuat matriks di thread latar.
fn reload(t: &mut Tabular, st: &EnvMatrixTabState) {
    let Some(project) = find_project(t, &st.project_id) else {
        st.lock().error = Some("The project no longer exists".to_string());
        return;
    };
    let mut roots = git_roots(t, &st.project_id);
    let workspaces = t.yaak_workspaces.clone();
    let mut inner = st.lock();
    let salt = *inner.salt.get_or_insert_with(Salt::random);
    inner.revealed.clear();
    inner.error = None;
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new()
        .name("env-matrix".into())
        .spawn(move || {
            let setups = crate::repo_setup::store::RepoSetupStore::default().setups;
            let (repos, _) =
                crate::security_audit::code::project_repos(&project, &workspaces, &setups);
            for r in repos {
                if !roots.contains(&r.root) {
                    roots.push(r.root);
                }
            }
            roots.retain(|r| r.is_dir());
            let lookup = |name: &str| crate::secrets::get_secret(name);
            let sources = collect::collect(&roots, &project, &salt, &lookup);
            let mut per_repo: HashMap<PathBuf, Vec<String>> = HashMap::new();
            for s in &sources {
                if let SourceKind::File { repo, rel } = &s.kind {
                    per_repo.entry(repo.clone()).or_default().push(rel.clone());
                }
            }
            let per_repo: Vec<(PathBuf, Vec<String>)> = per_repo.into_iter().collect();
            let tracked = committed::tracked_in_repos(&per_repo);
            let m = matrix::build(sources);
            let findings = matrix::findings(&m, &tracked);
            let _ = tx.send(Ok(Loaded {
                matrix: m,
                findings,
            }));
        });
    match spawned {
        Ok(_) => inner.load_rx = Some(rx),
        Err(e) => inner.error = Some(format!("Cannot load the matrix: {e}")),
    }
}

/// Buka matriks project aktif.
pub fn open_for_active_project(t: &mut Tabular) {
    super::project_ui::ensure_loaded(t);
    let Some(id) = super::project_ui::active(t).map(|p| p.id.clone()) else {
        t.toasts
            .error("Choose a project first (the project switcher in the sidebar)");
        return;
    };
    if !open_for_project(t, &id) {
        t.toasts.error("The project no longer exists");
    }
}

/// Buka (atau aktifkan) matriks `project_id`; `false` bila project tidak ada.
pub fn open_for_project(t: &mut Tabular, project_id: &str) -> bool {
    super::project_ui::ensure_loaded(t);
    let Some(name) = find_project(t, project_id).map(|p| p.name) else {
        return false;
    };
    if let Some(idx) = t.query_tabs.iter().position(|tab| {
        tab.env_matrix_state
            .as_ref()
            .is_some_and(|s| s.project_id == project_id)
    }) {
        crate::editor::switch_to_tab(t, idx);
        return true;
    }
    let st = EnvMatrixTabState::new(project_id);
    reload(t, &st);
    crate::editor::create_new_tab(
        t,
        format!("{} Environments: {name}", icons::ICON_TUNE.codepoint),
        String::new(),
    );
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.env_matrix_state = Some(st);
    }
    true
}

/// Jalankan aksi tulis di thread latar: ubah project, simpan secret, simpan
/// file project.
fn start_action(t: &Tabular, inner: &mut Inner, project_id: &str, action: Action) {
    // Satu aksi sekaligus: aksi kedua akan mulai dari salinan project yang
    // belum memuat hasil aksi pertama dan menimpanya.
    if inner.action_rx.is_some() {
        return;
    }
    let Some(project) = find_project(t, project_id) else {
        return;
    };
    let (tx, rx) = channel();
    let job = action.clone();
    let spawned = std::thread::Builder::new()
        .name("env-matrix-write".into())
        .spawn(move || {
            let _ = tx.send(run_action(project, &job, &mut AppSecrets));
        });
    if spawned.is_ok() {
        inner.action_rx = Some((action, rx));
    }
}

fn run_action(
    mut project: Project,
    action: &Action,
    store: &mut dyn SecretStore,
) -> Result<Project, String> {
    match action {
        Action::CopyProject { from, to, key } => {
            write::copy_key(&mut project, from, to, key, store).map_err(|e| e.to_string())?
        }
        Action::FromFile {
            path,
            to,
            key,
            secret,
        } => {
            let value = collect::read_file_value(path, key)
                .map_err(|e| format!("Cannot read {}: {e}", path.display()))?
                .ok_or_else(|| format!("{key} is no longer in {}", path.display()))?;
            let value = if *secret {
                NewValue::Secret(value)
            } else {
                NewValue::Plain(value)
            };
            write::add_key(&mut project, to, key, value, store).map_err(|e| e.to_string())?
        }
        Action::MarkSecret { env, key } => {
            write::mark_secret(&mut project, env, key, store).map_err(|e| e.to_string())?
        }
    }
    crate::project::save(&crate::directory::get_app_data_dir(), &project)
        .map_err(|e| format!("Could not save project '{}': {e}", project.name))?;
    Ok(project)
}

/// Baca satu nilai untuk reveal (thread latar).
fn start_reveal(
    inner: &mut Inner,
    project: Option<Project>,
    m: &EnvMatrix,
    row: usize,
    col: usize,
) {
    let (Some(r), Some(c)) = (m.rows.get(row), m.columns.get(col)) else {
        return;
    };
    let key = r.key.clone();
    let source = c.source.clone();
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new()
        .name("env-matrix-reveal".into())
        .spawn(move || {
            let res = match &source {
                SourceKind::Project { env } => Ok(reveal_project_value(
                    project.as_ref(),
                    env,
                    &key,
                    &AppSecrets,
                )),
                SourceKind::File { .. } | SourceKind::Template { .. } => source
                    .file_path()
                    .map_or(Ok(None), |p| collect::read_file_value(&p, &key))
                    .map_err(|e| e.to_string()),
            };
            let _ = tx.send(res);
        });
    if spawned.is_ok() {
        inner.reveal_rx.push(((normalize_key(&r.key), col), rx));
    }
}

/// Nilai sel project untuk Reveal. Lewat `write::project_value`: kunci
/// dinormalisasi (ejaan baris bisa berbeda dari ejaan di environment ini),
/// nilai secret dibaca dari keychain, nilai biasa langsung dari project.
fn reveal_project_value(
    project: Option<&Project>,
    env: &str,
    key: &str,
    store: &dyn SecretStore,
) -> Option<String> {
    write::project_value(project?, env, key, store).map(|(value, _)| value)
}

/// Ambil hasil job; kembalikan (project tersimpan, pesan sukses, error).
fn poll(inner: &mut Inner) -> (Option<Project>, Option<String>, Option<String>) {
    let mut saved = None;
    let mut ok = None;
    let mut err = None;
    if let Some(rx) = &inner.load_rx {
        match rx.try_recv() {
            Ok(Ok(l)) => {
                inner.matrix = Some(l.matrix);
                inner.findings = l.findings;
                inner.load_rx = None;
            }
            Ok(Err(e)) => {
                inner.error = Some(e);
                inner.load_rx = None;
            }
            Err(TryRecvError::Disconnected) => inner.load_rx = None,
            Err(TryRecvError::Empty) => {}
        }
    }
    let now = Instant::now();
    let mut pending = Vec::new();
    for (cell, rx) in inner.reveal_rx.drain(..) {
        match rx.try_recv() {
            Ok(Ok(Some(value))) => {
                inner.revealed.insert(
                    cell,
                    Revealed {
                        value,
                        until: now + Duration::from_secs(REVEAL_SECONDS),
                    },
                );
            }
            Ok(Ok(None)) => err = Some("The value is not stored any more".to_string()),
            Ok(Err(e)) => err = Some(e),
            Err(TryRecvError::Empty) => pending.push((cell, rx)),
            Err(TryRecvError::Disconnected) => {}
        }
    }
    inner.reveal_rx = pending;
    if let Some((action, rx)) = &inner.action_rx {
        match rx.try_recv() {
            Ok(Ok(p)) => {
                ok = Some(action.done_message());
                saved = Some(p);
                inner.action_rx = None;
            }
            Ok(Err(e)) => {
                err = Some(e);
                inner.action_rx = None;
            }
            Err(TryRecvError::Disconnected) => inner.action_rx = None,
            Err(TryRecvError::Empty) => {}
        }
    }
    expire_reveals(&mut inner.revealed, now);
    (saved, ok, err)
}

fn env_tone(env: Option<Environment>) -> Tone {
    match env {
        Some(Environment::Production) => Tone::Danger,
        Some(Environment::Staging) => Tone::Warning,
        Some(Environment::Development | Environment::Local | Environment::Testing) => Tone::Info,
        None => Tone::Muted,
    }
}

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let Some(st) = t
        .query_tabs
        .get(t.active_tab_index)
        .and_then(|tab| tab.env_matrix_state.clone())
    else {
        return;
    };
    let ctx = ui.ctx().clone();
    let (saved, ok, err) = poll(&mut st.lock());
    if let Some(e) = err {
        t.toasts.error(e);
    }
    if let Some(p) = saved {
        super::project_ui::apply_saved(t, p);
        if let Some(msg) = ok {
            t.toasts.success(msg);
        }
        reload(t, &st);
    }
    let project = find_project(t, &st.project_id);
    let mut want_reload = false;
    let mut action: Option<Action> = None;
    let mut reveal: Option<(usize, usize)> = None;
    {
        let mut inner = st.lock();
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                let title = project
                    .as_ref()
                    .map_or("Environments".to_string(), |p| format!("Environments: {}", p.name));
                ui.horizontal(|ui| {
                    style::section_header(
                        ui,
                        icons::ICON_TUNE.codepoint,
                        &title,
                        Some("Keys of the project environments and the .env files in its repositories"),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if style::ai_icon_button(ui, icons::ICON_REFRESH.codepoint, "Reload")
                            .clicked()
                        {
                            want_reload = true;
                        }
                        if inner.load_rx.is_some() || inner.action_rx.is_some() {
                            ui.spinner();
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut inner.filter)
                            .hint_text("Filter keys")
                            .desired_width(220.0),
                    );
                    ui.checkbox(&mut inner.problems_only, "Only keys with findings");
                });
                ui.add_space(tokens::SPACE_XS);
                if let Some(e) = inner.error.clone() {
                    ui.colored_label(style::tone_color(&ctx, Tone::Danger), e);
                    return;
                }
                let Some(m) = inner.matrix.clone() else {
                    style::empty_state(
                        ui,
                        icons::ICON_TUNE.codepoint,
                        "Loading environments",
                        "Reading the project environments and .env files.",
                    );
                    return;
                };
                if m.columns.is_empty() {
                    style::empty_state(
                        ui,
                        icons::ICON_TUNE.codepoint,
                        "No environments",
                        "Add environments in the project settings or a .env file to a repository of the project.",
                    );
                    return;
                }
                let findings = inner.findings.clone();
                egui::Panel::bottom(egui::Id::new(("env_findings", &st.project_id)))
                    .resizable(true)
                    .default_size(150.0)
                    .show(ui, |ui| render_findings(ui, &m, &findings, &mut inner.filter));
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        render_grid(
                            ui,
                            &m,
                            &findings,
                            &mut inner,
                            project.as_ref(),
                            &mut action,
                            &mut reveal,
                        );
                    });
            });
        if let (Some((row, col)), Some(m)) = (reveal, inner.matrix.clone()) {
            start_reveal(&mut inner, project.clone(), &m, row, col);
        }
        if let Some(a) = action.take() {
            start_action(t, &mut inner, &st.project_id, a);
        }
        if !inner.revealed.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if inner.load_rx.is_some() || inner.action_rx.is_some() || !inner.reveal_rx.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
    if want_reload {
        reload(t, &st);
    }
}

fn render_findings(ui: &mut egui::Ui, m: &EnvMatrix, findings: &[EnvFinding], filter: &mut String) {
    let ctx = ui.ctx().clone();
    ui.add_space(tokens::SPACE_XS);
    ui.label(
        egui::RichText::new(format!("Findings ({})", findings.len()))
            .strong()
            .size(tokens::TEXT_BODY),
    );
    if findings.is_empty() {
        ui.label(
            egui::RichText::new("No missing keys, empty values or exposed secrets.")
                .size(tokens::TEXT_SMALL)
                .color(style::tone_color(&ctx, Tone::Success)),
        );
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("env_findings_list")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for f in findings {
                let (icon, tone) = match f {
                    EnvFinding::SecretInPlainFile { .. }
                    | EnvFinding::SameValueAcrossProdAndDev { .. } => {
                        (icons::ICON_SECURITY.codepoint, Tone::Danger)
                    }
                    EnvFinding::MissingIn { .. } => (icons::ICON_WARNING.codepoint, Tone::Warning),
                    EnvFinding::EmptyValue { .. } => (icons::ICON_INFO.codepoint, Tone::Muted),
                };
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(icon)
                            .size(tokens::ICON_INLINE)
                            .color(style::tone_color(&ctx, tone)),
                    );
                    if ui
                        .link(egui::RichText::new(f.describe(m)).size(tokens::TEXT_SMALL))
                        .on_hover_text("Show only this key")
                        .clicked()
                    {
                        *filter = f.key().to_string();
                    }
                });
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn render_grid(
    ui: &mut egui::Ui,
    m: &EnvMatrix,
    findings: &[EnvFinding],
    inner: &mut Inner,
    project: Option<&Project>,
    action: &mut Option<Action>,
    reveal: &mut Option<(usize, usize)>,
) {
    let ctx = ui.ctx().clone();
    let muted = style::theme_muted_text(&ctx);
    let filter = inner.filter.trim().to_ascii_uppercase();
    let read_only = project.is_none_or(|p| p.is_read_only());
    let project_envs: Vec<String> = project
        .map(|p| p.environments.iter().map(|e| e.name.clone()).collect())
        .unwrap_or_default();
    let has_finding = |key: &str| findings.iter().any(|f| f.key() == key);
    let missing_here = |key: &str, col: usize| {
        findings.iter().any(
            |f| matches!(f, EnvFinding::MissingIn { key: k, column } if k == key && *column == col),
        )
    };
    egui::ScrollArea::both()
        .id_salt("env_matrix_grid")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            egui::Grid::new("env_matrix_grid_inner")
                .striped(true)
                .spacing(egui::vec2(tokens::SPACE_LG, tokens::SPACE_SM))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Key").strong().size(tokens::TEXT_SMALL));
                    for col in &m.columns {
                        let icon = if col.is_project() {
                            icons::ICON_FOLDER.codepoint
                        } else {
                            icons::ICON_DESCRIPTION.codepoint
                        };
                        let tone = if col.is_template() {
                            Tone::Muted
                        } else {
                            env_tone(col.environment)
                        };
                        let tip = match &col.source {
                            SourceKind::Project { .. } => {
                                format!("Project environment {}", col.env_name)
                            }
                            SourceKind::File { .. } => {
                                format!("{} (read-only; {} environment)", col.label, col.env_name)
                            }
                            SourceKind::Template { .. } => {
                                format!("{} (expected keys)", col.label)
                            }
                        };
                        ui.label(
                            egui::RichText::new(format!("{icon} {}", col.label))
                                .strong()
                                .size(tokens::TEXT_SMALL)
                                .color(style::tone_color(&ctx, tone)),
                        )
                        .on_hover_text(tip);
                    }
                    ui.end_row();

                    for (ri, row) in m.rows.iter().enumerate() {
                        if !filter.is_empty() && !row.key.to_ascii_uppercase().contains(&filter) {
                            continue;
                        }
                        if inner.problems_only && !has_finding(&row.key) && !row.differs {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            let icon = if row.secret {
                                icons::ICON_LOCK.codepoint
                            } else {
                                icons::ICON_KEY.codepoint
                            };
                            ui.label(
                                egui::RichText::new(icon)
                                    .size(tokens::ICON_INLINE)
                                    .color(muted),
                            );
                            ui.label(
                                egui::RichText::new(&row.key)
                                    .family(egui::FontFamily::Monospace)
                                    .size(tokens::TEXT_SMALL),
                            );
                            if row.differs {
                                style::pill(
                                    ui,
                                    None,
                                    "differs",
                                    style::tone_color(&ctx, Tone::Warning),
                                )
                                .on_hover_text(
                                    "The value differs between sources of the same environment",
                                );
                            }
                        });
                        for (ci, (col, cell)) in m.columns.iter().zip(&row.cells).enumerate() {
                            let cell_key = (normalize_key(&row.key), ci);
                            let shown = inner.revealed.get(&cell_key).map(|r| r.value.clone());
                            let resp = ui
                                .allocate_ui(egui::vec2(CELL_WIDTH, 18.0), |ui| {
                                    render_cell(
                                        ui,
                                        cell,
                                        row.secret,
                                        shown.as_deref(),
                                        missing_here(&row.key, ci),
                                        col.is_template(),
                                        reveal,
                                        (ri, ci),
                                        &mut inner.revealed,
                                        &cell_key,
                                    );
                                })
                                .response
                                .interact(egui::Sense::click());
                            if read_only {
                                continue;
                            }
                            let saving = inner.action_rx.is_some();
                            resp.context_menu(|ui| {
                                if saving {
                                    ui.add_enabled(false, egui::Button::new("Saving…"))
                                        .on_disabled_hover_text(
                                            "Wait until the previous change is saved",
                                        );
                                } else {
                                    cell_menu(ui, m, ri, ci, &project_envs, action);
                                }
                            });
                        }
                        ui.end_row();
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn render_cell(
    ui: &mut egui::Ui,
    cell: &CellState,
    row_secret: bool,
    revealed: Option<&str>,
    missing_finding: bool,
    template: bool,
    reveal: &mut Option<(usize, usize)>,
    at: (usize, usize),
    revealed_map: &mut HashMap<CellKey, Revealed>,
    cell_key: &CellKey,
) {
    let ctx = ui.ctx().clone();
    let small = |s: &str, tone: Tone| {
        egui::RichText::new(s.to_string())
            .size(tokens::TEXT_SMALL)
            .color(style::tone_color(&ctx, tone))
    };
    match cell {
        CellState::Missing => {
            if missing_finding {
                ui.label(small("missing", Tone::Danger));
            } else {
                ui.label(small("-", Tone::Muted));
            }
        }
        CellState::Empty => {
            ui.label(small(
                if template { "expected" } else { "empty" },
                Tone::Muted,
            ));
        }
        // Sel secret, atau sel biasa di baris yang secret di sumber lain:
        // nilai hanya terlihat lewat Reveal.
        CellState::Present {
            secret, unreadable, ..
        } if *secret || row_secret => {
            let own_secret = *secret;
            ui.horizontal(|ui| {
                if *unreadable {
                    ui.label(small("not in keychain", Tone::Warning))
                        .on_hover_text("The secret value is not stored on this computer");
                    return;
                }
                match revealed {
                    Some(value) => {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(value)
                                    .family(egui::FontFamily::Monospace)
                                    .size(tokens::TEXT_SMALL),
                            )
                            .truncate(),
                        )
                        .on_hover_text(format!("Hidden again after {REVEAL_SECONDS} seconds"));
                        if style::ai_icon_button(ui, icons::ICON_VISIBILITY_OFF.codepoint, "Hide")
                            .clicked()
                        {
                            revealed_map.remove(cell_key);
                        }
                    }
                    None => {
                        ui.label(small(icons::ICON_LOCK.codepoint, Tone::Muted));
                        if own_secret {
                            ui.label(small("secret", Tone::Muted));
                        } else {
                            ui.label(small("hidden", Tone::Muted)).on_hover_text(
                                "Stored as plain text here; hidden because this key is a secret in another source",
                            );
                        }
                        if !template
                            && style::ai_icon_button(
                                ui,
                                icons::ICON_VISIBILITY.codepoint,
                                "Reveal this value for 30 seconds",
                            )
                            .clicked()
                        {
                            *reveal = Some(at);
                        }
                    }
                }
            });
        }
        CellState::Present { preview, .. } => {
            let text = preview.clone().unwrap_or_default();
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&text)
                        .family(egui::FontFamily::Monospace)
                        .size(tokens::TEXT_SMALL),
                )
                .truncate(),
            )
            .on_hover_text(text);
        }
    }
}

/// Menu aksi sel: salin ke environment project lain, tandai secret.
fn cell_menu(
    ui: &mut egui::Ui,
    m: &EnvMatrix,
    row: usize,
    col: usize,
    project_envs: &[String],
    action: &mut Option<Action>,
) {
    let (Some(r), Some(c)) = (m.rows.get(row), m.columns.get(col)) else {
        return;
    };
    let cell = &r.cells[col];
    if cell.is_missing() || c.is_template() {
        ui.label("No value to copy here");
        return;
    }
    let targets: Vec<&String> = project_envs
        .iter()
        .filter(|e| !matches!(&c.source, SourceKind::Project { env } if env == *e))
        .collect();
    if !targets.is_empty() {
        let verb = if c.is_project() {
            "Copy key to"
        } else {
            "Add to project environment"
        };
        ui.menu_button(
            format!("{}  {verb}", icons::ICON_CONTENT_COPY.codepoint),
            |ui| {
                for to in targets {
                    if ui.button(to).clicked() {
                        *action = Some(match &c.source {
                            SourceKind::Project { env } => Action::CopyProject {
                                from: env.clone(),
                                to: to.clone(),
                                key: r.key.clone(),
                            },
                            _ => Action::FromFile {
                                path: c.source.file_path().unwrap_or_default(),
                                to: to.clone(),
                                key: r.key.clone(),
                                secret: r.secret,
                            },
                        });
                        ui.close();
                    }
                }
            },
        );
    }
    if let SourceKind::Project { env } = &c.source
        && !cell.is_secret()
        && ui
            .button(format!("{}  Mark as secret", icons::ICON_LOCK.codepoint))
            .on_hover_text("Move the value to the keychain")
            .clicked()
    {
        *action = Some(Action::MarkSecret {
            env: env.clone(),
            key: r.key.clone(),
        });
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveals_expire() {
        let mut map: HashMap<CellKey, Revealed> = HashMap::new();
        let now = Instant::now();
        map.insert(
            ("A".into(), 0),
            Revealed {
                value: "v".into(),
                until: now + Duration::from_secs(REVEAL_SECONDS),
            },
        );
        assert!(expire_reveals(&mut map, now));
        assert!(!expire_reveals(
            &mut map,
            now + Duration::from_secs(REVEAL_SECONDS + 1)
        ));
        assert!(map.is_empty());
    }

    #[test]
    fn debug_never_prints_revealed_values() {
        let st = EnvMatrixTabState::new("p1");
        st.lock().revealed.insert(
            ("TOKEN".into(), 0),
            Revealed {
                value: "hunter2".into(),
                until: Instant::now() + Duration::from_secs(5),
            },
        );
        assert!(!format!("{st:?}").contains("hunter2"));
    }

    #[test]
    fn opening_twice_reuses_the_tab() {
        let mut t = Tabular::new();
        let mut p = Project::new("Env Matrix Test");
        p.id = "env-matrix-test".into();
        t.projects.loaded = true;
        t.projects.list.push(p);
        assert!(open_for_project(&mut t, "env-matrix-test"));
        assert!(open_for_project(&mut t, "env-matrix-test"));
        let n = t
            .query_tabs
            .iter()
            .filter(|q| q.env_matrix_state.is_some())
            .count();
        assert_eq!(n, 1);
        assert!(!open_for_project(&mut t, "missing"));
    }

    struct MapStore(HashMap<String, String>);
    impl SecretStore for MapStore {
        fn get(&self, name: &str) -> Option<String> {
            self.0.get(name).cloned()
        }
        fn set(&mut self, name: &str, value: &str) -> bool {
            self.0.insert(name.to_string(), value.to_string());
            true
        }
    }

    #[test]
    fn reveal_reads_plain_values_and_secrets_under_their_own_spelling() {
        let mut p = Project::new("X");
        p.id = "x".into();
        p.environments = vec![
            crate::project::ProjectEnv::new("Development", None),
            crate::project::ProjectEnv::new("Production", None),
        ];
        p.environments[0].variables.push(crate::project::EnvVar {
            key: "api_key".into(),
            value: "dev-plain".into(),
            ..Default::default()
        });
        p.environments[1].variables.push(crate::project::EnvVar {
            key: "API_KEY".into(),
            secret: true,
            ..Default::default()
        });
        let store = MapStore(HashMap::from([(
            crate::project::secret_name("x", "Production", "API_KEY"),
            "prod-secret".to_string(),
        )]));
        // Baris memakai ejaan pertama ("api_key"); keduanya tetap terbaca.
        assert_eq!(
            reveal_project_value(Some(&p), "Development", "api_key", &store).as_deref(),
            Some("dev-plain")
        );
        assert_eq!(
            reveal_project_value(Some(&p), "Production", "api_key", &store).as_deref(),
            Some("prod-secret")
        );
        assert_eq!(
            reveal_project_value(None, "Production", "api_key", &store),
            None
        );
    }

    #[test]
    fn second_action_waits_for_the_first() {
        let mut t = Tabular::new();
        let mut p = Project::new("Env Matrix Busy");
        p.id = "env-matrix-busy".into();
        t.projects.loaded = true;
        t.projects.list.push(p);
        let mut inner = Inner::default();
        let first = Action::MarkSecret {
            env: "Production".into(),
            key: "A".into(),
        };
        let (_tx, rx) = channel();
        inner.action_rx = Some((first.clone(), rx));
        start_action(
            &t,
            &mut inner,
            "env-matrix-busy",
            Action::MarkSecret {
                env: "Production".into(),
                key: "B".into(),
            },
        );
        assert_eq!(inner.action_rx.as_ref().map(|(a, _)| a), Some(&first));
    }

    #[test]
    fn failing_secret_store_reports_an_error() {
        struct Broken;
        impl SecretStore for Broken {
            fn get(&self, _: &str) -> Option<String> {
                None
            }
            fn set(&mut self, _: &str, _: &str) -> bool {
                false
            }
        }
        let mut p = Project::new("X");
        p.id = "x".into();
        p.environments = vec![crate::project::ProjectEnv::new("Production", None)];
        p.environments[0].variables.push(crate::project::EnvVar {
            key: "TOKEN".into(),
            value: "plain".into(),
            ..Default::default()
        });
        let err = run_action(
            p,
            &Action::MarkSecret {
                env: "Production".into(),
                key: "TOKEN".into(),
            },
            &mut Broken,
        )
        .expect_err("keychain unavailable");
        assert!(err.contains("keychain"), "{err}");
    }
}
