//! Tab Project Home: ringkasan satu project (koneksi, repository, suite test,
//! audit keamanan, data health, endpoint tanpa test, aktivitas terbaru).
//!
//! Data dimuat di latar lewat `spawn_then_once` dan disimpan per project id
//! di [`HomeCache`]; render hanya membaca field `Tabular`.

use std::collections::HashMap;

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::style::{self, tokens};
use crate::connection_env::Environment;
use crate::gui_glue::icons::DatabaseTypeIcon;
use crate::http_collection::SavedRequest;
use crate::models::structs::HttpMethod;
use crate::project::Project;
use crate::project_home::{self, ActivityTarget, HomeLevel, ProjectHome};

/// Lebar minimum agar kartu tampil dua kolom.
const TWO_COLUMN_WIDTH: f32 = 720.0;
/// Jumlah endpoint tanpa test yang ditampilkan.
const UNTESTED_SHOWN: usize = 8;

#[derive(Clone, Debug)]
pub struct ProjectHomeTabState {
    pub project_id: String,
}

#[derive(Clone, Debug)]
pub enum HomeView {
    Loading,
    Ready(Box<ProjectHome>),
    Failed(String),
}

/// Hasil ringkasan per project id (bukan per indeks tab).
#[derive(Default)]
pub struct HomeCache {
    pub views: HashMap<String, HomeView>,
}

fn job_key(project_id: &str) -> String {
    format!("project_home:{project_id}")
}

/// Buka Project Home untuk project aktif. Tanpa project aktif: satu toast
/// error, tanpa tab dan tanpa ringkasan "All projects".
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

/// Buka (atau aktifkan) Project Home `project_id`; `false` bila project tidak ada.
pub fn open_for_project(t: &mut Tabular, project_id: &str) -> bool {
    super::project_ui::ensure_loaded(t);
    let Some(name) = t
        .projects
        .list
        .iter()
        .find(|p| p.id == project_id)
        .map(|p| p.name.clone())
    else {
        return false;
    };
    if let Some(idx) = t.query_tabs.iter().position(|tab| {
        tab.project_home_state
            .as_ref()
            .is_some_and(|s| s.project_id == project_id)
    }) {
        crate::editor::switch_to_tab(t, idx);
        return true;
    }
    crate::editor::create_new_tab(t, format!("Home: {name}"), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.project_home_state = Some(ProjectHomeTabState {
            project_id: project_id.to_string(),
        });
    }
    reload(t, project_id);
    true
}

/// Request workspace HTTP milik project (termasuk folder bertingkat); kosong
/// bila project tidak punya workspace.
fn project_catalog(t: &Tabular, p: &Project) -> Vec<SavedRequest> {
    let Some(ws) = p
        .http_workspace_id
        .as_ref()
        .and_then(|id| t.yaak_workspaces.iter().find(|w| &w.id == id))
    else {
        return Vec::new();
    };
    let mut out = ws.requests.clone();
    for folder in &ws.folders {
        out.extend(folder.all_requests().into_iter().cloned());
    }
    out
}

/// Mulai job ringkasan project (sekali per project selama masih berjalan).
pub fn reload(t: &mut Tabular, project_id: &str) {
    let Some(p) = t.projects.list.iter().find(|p| p.id == project_id).cloned() else {
        return;
    };
    let catalog = project_catalog(t, &p);
    let id = p.id.clone();
    let migration_dir = crate::migrations::migrations_root(
        &crate::directory::get_query_dir(),
        Some(&p.query_folder),
    );
    // Hanya koneksi yang sudah tersambung: Project Home tidak membuka
    // koneksi baru (mis. ke Production) hanya untuk menghitung migrasi.
    let endpoints: Vec<(i64, String, crate::data_transfer::catalog::Endpoint)> = p
        .member_connections(&t.connections)
        .into_iter()
        .filter(|c| crate::data_transfer::catalog::supports_sql(&c.connection_type))
        .filter_map(|c| c.id.map(|id| (id, c.name.clone(), c.database.clone())))
        .filter(|(id, _, _)| t.connection_pools.contains_key(id))
        .filter_map(|(id, name, db)| {
            let db = crate::migrations::run::effective_database(None, &db).unwrap_or_default();
            t.transfer_endpoint(id, &db).map(|ep| (id, name, ep))
        })
        .collect();
    let started = t.spawn_then_once(
        job_key(&id),
        {
            let id = id.clone();
            async move {
                let dir = migration_dir.clone();
                let (mut home, files) = tokio::task::spawn_blocking(move || {
                    let home = project_home::summarize(&project_home::load_inputs(&id, catalog));
                    let files = crate::migrations::files::list(&dir).map(|f| f.len());
                    (home, files)
                })
                .await
                .map_err(|e| e.to_string())?;
                home.migration_files = files.as_ref().ok().copied();
                home.migration_error = files.as_ref().err().map(|e| e.to_string());
                if files.is_ok_and(|n| n > 0) {
                    for (connection_id, connection, ep) in endpoints {
                        let status = tokio::time::timeout(
                            std::time::Duration::from_secs(10),
                            crate::migrations::run::load_status(&ep, &migration_dir),
                        )
                        .await;
                        match status {
                            Ok(Ok(report)) => home.migrations.push(project_home::MigrationLine {
                                connection_id,
                                connection,
                                pending: report.pending_count(),
                                blocked: report.blocking.is_some(),
                            }),
                            Ok(Err(e)) => {
                                log::debug!("[PROJECT_HOME] migration status of {connection}: {e}")
                            }
                            Err(_) => log::debug!(
                                "[PROJECT_HOME] migration status of {connection} timed out"
                            ),
                        }
                    }
                }
                Ok::<_, String>(home)
            }
        },
        {
            let id = id.clone();
            move |t: &mut Tabular, res: Result<ProjectHome, String>| {
                let view = match res {
                    Ok(home) => HomeView::Ready(Box::new(home)),
                    Err(e) => HomeView::Failed(e),
                };
                t.project_home.views.insert(id, view);
            }
        },
    );
    if started {
        t.project_home.views.insert(id, HomeView::Loading);
    }
    // Status branch repo project dimuat oleh job Git yang sudah ada.
    if !t.git.repos_loaded {
        super::git_jobs::reload_repos(t);
    }
    let keys: Vec<String> = t
        .git
        .repos
        .iter()
        .filter(|r| r.path.is_some() && r.in_project(&p.id))
        .map(|r| r.key.clone())
        .collect();
    for key in keys {
        super::git_jobs::refresh_status_of(t, &key);
    }
}

// ─── Render ─────────────────────────────────────────────────────────────────

/// Lebar maksimum isi; di jendela yang lebih lebar isi dipusatkan.
const CONTENT_MAX_WIDTH: f32 = 1180.0;
/// Lebar minimum satu tile ringkasan.
const TILE_MIN_WIDTH: f32 = 168.0;
/// Ukuran teks nama project di header (satu tingkat di atas `TEXT_HEADING`).
const PAGE_TITLE_SIZE: f32 = 20.0;
/// Ukuran angka pada tile ringkasan.
const STAT_VALUE_SIZE: f32 = 18.0;
/// Tinggi minimum isi satu baris daftar (setinggi sebuah pill).
const ROW_HEIGHT: f32 = 24.0;
/// Cakupan endpoint mulai dari sini dianggap baik.
const GOOD_COVERAGE: f32 = 0.8;

struct ConnRow {
    id: Option<i64>,
    name: String,
    kind: String,
    database: String,
    icon: &'static str,
    env: Option<Environment>,
}

struct RepoRow {
    key: String,
    name: String,
    cloned: bool,
    state: RepoState,
}

/// Keadaan status git satu repo di kartu Repositories.
#[derive(Debug, Clone, PartialEq)]
enum RepoState {
    Branch {
        name: String,
        ahead: u32,
        behind: u32,
    },
    Detached,
    Loading,
    Error(String),
    Unknown,
}

impl RepoState {
    /// Satu baris teks, dipakai sebagai tooltip baris repo.
    fn text(&self) -> String {
        match self {
            RepoState::Branch {
                name,
                ahead,
                behind,
            } if *ahead > 0 || *behind > 0 => {
                format!("{name} · {ahead} ahead, {behind} behind")
            }
            RepoState::Branch { name, .. } => name.clone(),
            RepoState::Detached => "Detached HEAD".to_string(),
            RepoState::Loading => "Loading status…".to_string(),
            RepoState::Error(e) => e.clone(),
            RepoState::Unknown => "Status not loaded".to_string(),
        }
    }
}

/// Keadaan repo dari state git sidebar: status yang ada menang atas error lama.
fn repo_state(
    loading: bool,
    error: Option<&str>,
    status: Option<&crate::git::status::RepoStatus>,
) -> RepoState {
    match (status, error) {
        (Some(st), _) => match &st.branch {
            Some(b) => RepoState::Branch {
                name: b.clone(),
                ahead: st.ahead,
                behind: st.behind,
            },
            None => RepoState::Detached,
        },
        (None, _) if loading => RepoState::Loading,
        (None, Some(e)) => RepoState::Error(e.to_string()),
        (None, None) => RepoState::Unknown,
    }
}

/// Salinan kecil data yang dirender, supaya render tidak meminjam `Tabular`.
struct Snapshot {
    project_id: String,
    name: String,
    /// Nama environment aktif dan jenisnya bila dikenali.
    env: Option<(String, Option<Environment>)>,
    connections: Vec<ConnRow>,
    diagram: Option<(i64, String)>,
    repos: Vec<RepoRow>,
    has_workspace: bool,
    view: Option<HomeView>,
}

impl Snapshot {
    fn home(&self) -> Option<&ProjectHome> {
        match &self.view {
            Some(HomeView::Ready(home)) => Some(home),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum HomeAction {
    Refresh,
    OpenConnection(i64, String, String),
    OpenDiagram(i64, String),
    OpenRepo(String),
    OpenSuite(String),
    OpenAudit,
    OpenDataHealth,
    GenerateTests,
    OpenMigrations(Option<i64>),
}

fn snapshot(t: &Tabular, project_id: &str) -> Option<Snapshot> {
    let p = t.projects.list.iter().find(|p| p.id == project_id)?;
    let marks = p.environment_marks(&t.connections);
    let connections = p
        .member_connections(&t.connections)
        .into_iter()
        .map(|c| ConnRow {
            id: c.id,
            name: c.name.clone(),
            kind: c.connection_type.display_name(),
            database: c.database.trim().to_string(),
            icon: c.connection_type.icon(),
            env: c
                .id
                .and_then(|id| marks.iter().find(|(m, _)| *m == id))
                .map(|(_, e)| *e),
        })
        .collect();
    let repos = t
        .git
        .repos
        .iter()
        .filter(|r| r.in_project(&p.id))
        .map(|r| {
            let ui = t.git.ui(&r.key);
            RepoRow {
                key: r.key.clone(),
                name: r.name.clone(),
                cloned: r.path.is_some(),
                state: repo_state(
                    ui.is_some_and(|u| u.status_loading),
                    ui.and_then(|u| u.status_error.as_deref()),
                    ui.and_then(|u| u.status.as_ref()),
                ),
            }
        })
        .collect();
    Some(Snapshot {
        project_id: p.id.clone(),
        name: p.name.clone(),
        env: p
            .active_environment()
            .map(|e| (e.name.clone(), e.environment())),
        connections,
        diagram: p.default_diagram_target(&t.connections),
        repos,
        has_workspace: p
            .http_workspace_id
            .as_ref()
            .is_some_and(|id| t.yaak_workspaces.iter().any(|w| &w.id == id)),
        view: t.project_home.views.get(&p.id).cloned(),
    })
}

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let Some(project_id) = t
        .query_tabs
        .get(t.active_tab_index)
        .and_then(|tab| tab.project_home_state.as_ref())
        .map(|s| s.project_id.clone())
    else {
        return;
    };
    let Some(snap) = snapshot(t, &project_id) else {
        ui.centered_and_justified(|ui| {
            ui.label("This project no longer exists");
        });
        return;
    };
    let mut acts = Vec::new();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Isi dibatasi lebarnya dan dipusatkan supaya baris tidak
            // merentang sepanjang jendela lebar.
            let avail = ui.available_width();
            let width = (avail - 2.0 * tokens::SPACE_2XL).clamp(0.0, CONTENT_MAX_WIDTH);
            let side = ((avail - width) / 2.0 - ui.spacing().item_spacing.x).max(0.0);
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.add_space(tokens::SPACE_XL);
                    header(ui, &snap, &mut acts);
                    ui.add_space(tokens::SPACE_XL);
                    stat_tiles(ui, &snap, &mut acts);
                    ui.add_space(tokens::SPACE_XS);
                    cards(ui, &snap, &mut acts);
                    ui.add_space(tokens::SPACE_2XL);
                });
            });
        });
    let ctx = ui.ctx().clone();
    for act in acts {
        apply(t, &ctx, &snap.project_id, act);
    }
}

type CardFn = fn(&mut egui::Ui, &Snapshot, &mut Vec<HomeAction>);

/// Kolom tetap: daftar panjang di kiri, status di kanan. Satu kolom bila sempit.
fn cards(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    const LEFT: [CardFn; 2] = [connections_card, untested_card];
    const RIGHT: [CardFn; 6] = [
        repos_card,
        suites_card,
        audit_card,
        checks_card,
        migrations_card,
        activity_card,
    ];
    const SINGLE: [CardFn; 8] = [
        connections_card,
        repos_card,
        suites_card,
        audit_card,
        checks_card,
        migrations_card,
        untested_card,
        activity_card,
    ];
    if ui.available_width() >= TWO_COLUMN_WIDTH {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_LG;
        ui.columns(2, |cols| {
            for card in LEFT {
                card(&mut cols[0], snap, acts);
            }
            for card in RIGHT {
                card(&mut cols[1], snap, acts);
            }
        });
    } else {
        for card in SINGLE {
            card(ui, snap, acts);
        }
    }
}

fn apply(t: &mut Tabular, ctx: &egui::Context, project_id: &str, act: HomeAction) {
    match act {
        HomeAction::Refresh => reload(t, project_id),
        HomeAction::OpenConnection(id, name, db) => {
            let db = (!db.is_empty()).then_some(db);
            crate::editor::create_new_tab_with_connection_and_database(
                t,
                name,
                String::new(),
                Some(id),
                db,
            );
        }
        HomeAction::OpenDiagram(id, db) => t.open_database_diagram(id, db),
        HomeAction::OpenRepo(key) => super::git_graph_jobs::open_graph(t, &key),
        HomeAction::OpenSuite(id) => super::integration_test_ui::open_suite(t, &id),
        HomeAction::OpenAudit => {
            if !super::security_audit_ui::open_for_project(t, ctx, project_id) {
                t.toasts.error("The project no longer exists");
            }
        }
        HomeAction::OpenDataHealth => super::data_health_ui::open_for_project(t, ctx, project_id),
        HomeAction::GenerateTests => {
            super::integration_test_ui::open_for_project(t, Some(project_id.to_string()))
        }
        HomeAction::OpenMigrations(conn) => {
            if !super::migrations_ui::open_for(t, project_id, conn, None, true) {
                t.toasts.error("The project no longer exists");
            }
        }
    }
}

// ─── Teks dan warna ─────────────────────────────────────────────────────────

fn muted(ui: &egui::Ui) -> egui::Color32 {
    style::theme_muted_text(ui.ctx())
}

/// Teks utama sebuah baris.
fn primary(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(tokens::TEXT_BODY)
}

/// Teks pendamping yang redup.
fn secondary(ui: &egui::Ui, text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .size(tokens::TEXT_SMALL)
        .color(muted(ui))
}

fn mono(text: &str) -> egui::RichText {
    // `.monospace()` tidak berefek bila ada override font; pakai family.
    egui::RichText::new(text)
        .family(egui::FontFamily::Monospace)
        .size(tokens::TEXT_SMALL)
}

/// "1 connection", "3 connections".
fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

fn level_tone(level: HomeLevel) -> style::Tone {
    match level {
        HomeLevel::Good => style::Tone::Success,
        HomeLevel::Warn => style::Tone::Warning,
        HomeLevel::Bad => style::Tone::Danger,
        HomeLevel::Neutral => style::Tone::Muted,
    }
}

fn level_pill(ui: &mut egui::Ui, text: &str, level: HomeLevel) {
    let color = style::tone_color(ui.ctx(), level_tone(level));
    style::pill(ui, None, text, color);
}

/// Waktu run dalam zona lokal; teks asli bila tidak terbaca.
fn short_time(at: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(at) {
        Ok(t) => t
            .with_timezone(&chrono::Local)
            .format("%b %-d, %H:%M")
            .to_string(),
        Err(_) => at.to_string(),
    }
}

/// Pecah `METHOD /path` dari daftar endpoint tanpa test.
fn split_endpoint(entry: &str) -> (Option<HttpMethod>, &str) {
    let Some((method, path)) = entry.split_once(' ') else {
        return (None, entry);
    };
    let found = [
        HttpMethod::GET,
        HttpMethod::POST,
        HttpMethod::PUT,
        HttpMethod::DELETE,
        HttpMethod::PATCH,
        HttpMethod::HEAD,
        HttpMethod::OPTIONS,
    ]
    .into_iter()
    .find(|m| m.label() == method);
    match found {
        Some(m) => (Some(m), path),
        None => (None, entry),
    }
}

// ─── Header ─────────────────────────────────────────────────────────────────

fn header(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(icons::ICON_HOME_OUTLINE.codepoint)
                .size(PAGE_TITLE_SIZE)
                .color(muted(ui)),
        );
        ui.label(
            egui::RichText::new(&snap.name)
                .size(PAGE_TITLE_SIZE)
                .strong()
                .color(ui.visuals().strong_text_color()),
        );
        if let Some((name, kind)) = &snap.env {
            let color = kind
                .map(|k| k.color())
                .unwrap_or_else(|| style::theme_info(&ctx));
            style::pill(ui, None, name, color).on_hover_text("Active environment");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let loading = matches!(snap.view, Some(HomeView::Loading));
            let button = egui::Button::new(icon_text(ui, &icons::ICON_REFRESH, "Refresh"))
                .corner_radius(style::button_radius());
            if ui.add_enabled(!loading, button).clicked() {
                acts.push(HomeAction::Refresh);
            }
            if loading {
                ui.spinner();
            }
        });
    });
    let mut parts = vec![
        counted(snap.connections.len(), "connection"),
        if snap.repos.len() == 1 {
            "1 repository".to_string()
        } else {
            format!("{} repositories", snap.repos.len())
        },
    ];
    if let Some(home) = snap.home()
        && snap.has_workspace
    {
        parts.push(counted(home.catalog_size, "endpoint"));
    }
    ui.label(secondary(ui, &parts.join(" · ")));
}

fn icon_text(ui: &egui::Ui, icon: &egui_icons::MaterialIcon, text: &str) -> egui::text::LayoutJob {
    let color = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob::default();
    let style = egui::TextFormat {
        font_id: egui::FontId::proportional(tokens::ICON_INLINE),
        color,
        ..Default::default()
    };
    job.append(icon.codepoint, 0.0, style);
    job.append(
        text,
        tokens::SPACE_SM,
        egui::TextFormat {
            font_id: egui::FontId::proportional(tokens::TEXT_BODY),
            color,
            ..Default::default()
        },
    );
    job
}

// ─── Tile ringkasan ─────────────────────────────────────────────────────────

/// Satu tile di baris ringkasan. `tone` `None` = warna teks biasa.
#[derive(Debug, Clone, PartialEq)]
struct Tile {
    label: &'static str,
    value: String,
    sub: String,
    tone: Option<style::Tone>,
    action: Option<HomeAction>,
}

/// Isi baris ringkasan. Murni terhadap snapshot supaya bisa diuji.
fn tiles(snap: &Snapshot) -> Vec<Tile> {
    // Tile yang menunggu ringkasan latar: memuat atau gagal.
    let waiting = |label: &'static str, action: Option<HomeAction>| {
        let (value, sub) = match &snap.view {
            Some(HomeView::Failed(_)) => ("n/a", "Could not load"),
            _ => ("…", "Loading"),
        };
        Tile {
            label,
            value: value.to_string(),
            sub: sub.to_string(),
            tone: Some(style::Tone::Muted),
            action,
        }
    };
    let home = snap.home();

    let mut kinds: Vec<&str> = snap.connections.iter().map(|c| c.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let connections = Tile {
        label: "Connections",
        value: snap.connections.len().to_string(),
        sub: if kinds.is_empty() {
            "None in this project".to_string()
        } else {
            kinds.join(", ")
        },
        tone: None,
        action: None,
    };

    let cloned = snap.repos.iter().filter(|r| r.cloned).count();
    let repos = Tile {
        label: "Repositories",
        value: if snap.repos.is_empty() {
            "0".to_string()
        } else {
            format!("{cloned} / {}", snap.repos.len())
        },
        sub: if snap.repos.is_empty() {
            "None linked".to_string()
        } else {
            "cloned".to_string()
        },
        tone: None,
        action: None,
    };

    let tests = match home {
        None => waiting("Test suites", Some(HomeAction::GenerateTests)),
        Some(h) => {
            let with_level = |level| {
                h.suites
                    .iter()
                    .filter(|s| s.last.as_ref().is_some_and(|r| r.level == level))
                    .count()
            };
            let never = h.suites.iter().filter(|s| s.last.is_none()).count();
            let (bad, warn) = (with_level(HomeLevel::Bad), with_level(HomeLevel::Warn));
            let (sub, tone) = if h.suites.is_empty() {
                ("No suites yet".to_string(), Some(style::Tone::Muted))
            } else if bad > 0 {
                (format!("{bad} failing"), Some(style::Tone::Danger))
            } else if warn > 0 {
                (
                    format!("{warn} with deviations"),
                    Some(style::Tone::Warning),
                )
            } else if never > 0 {
                (format!("{never} never run"), None)
            } else {
                ("All passing".to_string(), Some(style::Tone::Success))
            };
            Tile {
                label: "Test suites",
                value: h.suites.len().to_string(),
                sub,
                tone,
                action: Some(HomeAction::GenerateTests),
            }
        }
    };

    let audit = match home {
        None => waiting("Security audit", Some(HomeAction::OpenAudit)),
        Some(h) => match &h.audit {
            None => Tile {
                label: "Security audit",
                value: "Never run".to_string(),
                sub: "No audit yet".to_string(),
                tone: Some(style::Tone::Muted),
                action: Some(HomeAction::OpenAudit),
            },
            Some(a) => Tile {
                label: "Security audit",
                value: a.verdict.to_string(),
                sub: format!("{} open", counted(a.open, "finding")),
                tone: Some(level_tone(a.level)),
                action: Some(HomeAction::OpenAudit),
            },
        },
    };

    let health = match home {
        None => waiting("Data health", Some(HomeAction::OpenDataHealth)),
        Some(h) => {
            let (value, sub, tone) = match (&h.checks, h.checks_defined) {
                (_, 0) => (
                    "No checks".to_string(),
                    "Nothing defined yet".to_string(),
                    Some(style::Tone::Muted),
                ),
                (None, n) => (n.to_string(), "defined, never run".to_string(), None),
                (Some(c), n) => (
                    c.verdict.to_string(),
                    format!("{} of {n} failing", c.failing.len()),
                    Some(level_tone(c.level)),
                ),
            };
            Tile {
                label: "Data health",
                value,
                sub,
                tone,
                action: Some(HomeAction::OpenDataHealth),
            }
        }
    };

    let coverage = if !snap.has_workspace {
        Tile {
            label: "API test coverage",
            value: "n/a".to_string(),
            sub: "No HTTP workspace".to_string(),
            tone: Some(style::Tone::Muted),
            action: None,
        }
    } else {
        match home {
            None => waiting("API test coverage", None),
            Some(h) => match h.coverage() {
                None => Tile {
                    label: "API test coverage",
                    value: "n/a".to_string(),
                    sub: "No endpoints yet".to_string(),
                    tone: Some(style::Tone::Muted),
                    action: None,
                },
                Some(share) => Tile {
                    label: "API test coverage",
                    value: format!("{:.0}%", share * 100.0),
                    sub: format!(
                        "{} of {} tested",
                        h.catalog_size.saturating_sub(h.untested.len()),
                        counted(h.catalog_size, "endpoint")
                    ),
                    tone: Some(if share >= GOOD_COVERAGE {
                        style::Tone::Success
                    } else {
                        style::Tone::Warning
                    }),
                    action: (!h.untested.is_empty()).then_some(HomeAction::GenerateTests),
                },
            },
        }
    };

    vec![connections, repos, tests, audit, health, coverage]
}

fn card_radius() -> u8 {
    if style::glass_on() {
        tokens::RADIUS_GLASS
    } else {
        tokens::RADIUS_LG
    }
}

/// Gambar satu tile; `true` bila diklik.
fn stat_tile(ui: &mut egui::Ui, index: usize, tile: &Tile) -> bool {
    let ctx = ui.ctx().clone();
    let value_color = match tile.tone {
        Some(tone) => style::tone_color(&ctx, tone),
        None => ui.visuals().strong_text_color(),
    };
    let inner = style::theme_card_frame(&ctx)
        .inner_margin(egui::Margin::same(tokens::SPACE_LG as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.style_mut().interaction.selectable_labels = false;
            ui.spacing_mut().item_spacing.y = tokens::SPACE_2XS;
            ui.add(egui::Label::new(secondary(ui, tile.label)).truncate());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&tile.value)
                        .size(STAT_VALUE_SIZE)
                        .strong()
                        .color(value_color),
                )
                .truncate(),
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&tile.sub)
                        .size(tokens::TEXT_CAPTION)
                        .color(muted(ui)),
                )
                .truncate(),
            );
        });
    if tile.action.is_none() {
        return false;
    }
    let rect = inner.response.rect;
    let resp = ui.interact(
        rect,
        ui.id().with(("project_home_tile", index)),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_stroke(
            rect,
            card_radius(),
            egui::Stroke::new(1.0, value_color),
            egui::StrokeKind::Inside,
        );
    }
    resp.clicked()
}

fn stat_tiles(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let tiles = tiles(snap);
    let gap = tokens::SPACE_MD;
    let fit = ((ui.available_width() + gap) / (TILE_MIN_WIDTH + gap)).floor() as usize;
    // 6, 3 atau 2 per baris supaya baris selalu penuh.
    let per_row = match fit {
        n if n >= tiles.len() => tiles.len(),
        n if n >= 3 => 3,
        _ => 2,
    };
    for (r, chunk) in tiles.chunks(per_row).enumerate() {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.columns(per_row, |cols| {
                for (i, tile) in chunk.iter().enumerate() {
                    if stat_tile(&mut cols[i], r * per_row + i, tile)
                        && let Some(act) = &tile.action
                    {
                        acts.push(act.clone());
                    }
                }
            });
        });
        ui.add_space(gap);
    }
}

// ─── Kartu dan baris ────────────────────────────────────────────────────────

struct CardHead<'a> {
    icon: &'a egui_icons::MaterialIcon,
    title: &'a str,
    /// Jumlah di samping judul.
    badge: Option<String>,
    /// Tombol di kanan header.
    action: Option<(&'a str, HomeAction)>,
}

impl<'a> CardHead<'a> {
    fn new(icon: &'a egui_icons::MaterialIcon, title: &'a str) -> Self {
        Self {
            icon,
            title,
            badge: None,
            action: None,
        }
    }

    fn badge(mut self, text: impl Into<String>) -> Self {
        self.badge = Some(text.into());
        self
    }

    fn action(mut self, action: Option<(&'a str, HomeAction)>) -> Self {
        self.action = action;
        self
    }
}

fn card(
    ui: &mut egui::Ui,
    acts: &mut Vec<HomeAction>,
    head: CardHead,
    body: impl FnOnce(&mut egui::Ui, &mut Vec<HomeAction>),
) {
    let ctx = ui.ctx().clone();
    style::theme_card_frame(&ctx)
        .inner_margin(egui::Margin::same(tokens::SPACE_LG as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(ui.spacing().interact_size.y);
                ui.label(
                    egui::RichText::new(head.icon.codepoint)
                        .size(tokens::ICON_INLINE)
                        .color(muted(ui)),
                );
                ui.label(
                    egui::RichText::new(head.title)
                        .size(tokens::TEXT_TITLE)
                        .strong()
                        .color(ui.visuals().strong_text_color()),
                );
                if let Some(badge) = &head.badge {
                    style::render_badge(ui, badge, style::nav_track(&ctx), muted(ui));
                }
                if let Some((label, act)) = head.action {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(style::btn_secondary(label)).clicked() {
                            acts.push(act);
                        }
                    });
                }
            });
            ui.add_space(tokens::SPACE_SM);
            ui.spacing_mut().item_spacing.y = tokens::SPACE_2XS;
            body(ui, acts);
        });
    ui.add_space(tokens::SPACE_LG);
}

fn row_margin() -> egui::Margin {
    egui::Margin::symmetric(tokens::SPACE_MD as i8, tokens::SPACE_XS as i8)
}

/// Satu baris daftar selebar kartu: isi kiri, status rata kanan. Baris yang
/// `clickable` disorot saat hover dan seluruh lebarnya bisa diklik.
fn row(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    clickable: bool,
    left: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    // Tempat untuk sorot hover, diisi setelah ukuran baris diketahui.
    let highlight = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::new()
        .inner_margin(row_margin())
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Label yang bisa diseleksi akan menelan klik baris.
            ui.style_mut().interaction.selectable_labels = false;
            ui.horizontal(|ui| {
                // Baris dengan dan tanpa pill sama tinggi.
                ui.set_min_height(ROW_HEIGHT);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    right(ui);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), left);
                });
            });
        });
    if !clickable {
        return inner.response;
    }
    let rect = inner.response.rect;
    let resp = ui.interact(
        rect,
        ui.id().with(("project_home_row", salt)),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().set(
            highlight,
            egui::Shape::rect_filled(
                rect,
                tokens::RADIUS_MD,
                ui.visuals().widgets.hovered.weak_bg_fill,
            ),
        );
    }
    resp
}

/// Baris kosong sebuah kartu: keterangan redup dan satu tombol aksi.
fn empty_line(ui: &mut egui::Ui, text: &str, button: &str) -> bool {
    let mut clicked = false;
    egui::Frame::new()
        .inner_margin(row_margin())
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(secondary(ui, text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clicked = ui.add(style::btn_secondary(button)).clicked();
                });
            });
        });
    clicked
}

/// Keterangan redup tanpa aksi, sejajar dengan isi baris.
fn note(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .inner_margin(row_margin())
        .show(ui, |ui| {
            ui.label(secondary(ui, text));
        });
}

/// Isi kartu yang bergantung pada ringkasan: spinner, pesan gagal, atau isi.
fn with_home(
    ui: &mut egui::Ui,
    snap: &Snapshot,
    acts: &mut Vec<HomeAction>,
    f: impl FnOnce(&mut egui::Ui, &ProjectHome, &mut Vec<HomeAction>),
) {
    match &snap.view {
        Some(HomeView::Ready(home)) => f(ui, home, acts),
        Some(HomeView::Failed(msg)) => {
            egui::Frame::new()
                .inner_margin(row_margin())
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(style::btn_secondary("Retry")).clicked() {
                                acts.push(HomeAction::Refresh);
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let text = egui::RichText::new(msg)
                                        .size(tokens::TEXT_SMALL)
                                        .color(style::theme_danger(ui.ctx()));
                                    ui.add(egui::Label::new(text).truncate()).on_hover_text(msg);
                                },
                            );
                        });
                    });
                });
        }
        Some(HomeView::Loading) | None => {
            egui::Frame::new()
                .inner_margin(row_margin())
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(secondary(ui, "Loading…"));
                    });
                });
        }
    }
}

// ─── Kartu ──────────────────────────────────────────────────────────────────

fn connections_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let head = CardHead::new(&icons::ICON_DATABASE, "Connections")
        .badge(snap.connections.len().to_string())
        .action(
            snap.diagram
                .as_ref()
                .map(|(id, db)| ("Open diagram", HomeAction::OpenDiagram(*id, db.clone()))),
        );
    card(ui, acts, head, |ui, acts| {
        if snap.connections.is_empty() {
            note(ui, "No connections in this project");
        }
        for (i, c) in snap.connections.iter().enumerate() {
            let resp = row(
                ui,
                ("connection", i),
                c.id.is_some(),
                |ui| {
                    ui.label(
                        egui::RichText::new(c.icon)
                            .size(tokens::ICON_INLINE)
                            .color(muted(ui)),
                    );
                    ui.add(egui::Label::new(primary(&c.name)).truncate());
                    ui.label(secondary(ui, &c.kind));
                },
                |ui| {
                    if let Some(env) = c.env {
                        style::pill(ui, None, env.label(), env.color());
                    }
                },
            );
            if let Some(id) = c.id
                && resp.clicked()
            {
                acts.push(HomeAction::OpenConnection(
                    id,
                    c.name.clone(),
                    c.database.clone(),
                ));
            }
        }
    });
}

/// Chip nama branch, monospace.
fn branch_chip(ui: &mut egui::Ui, name: &str) {
    egui::Frame::new()
        .fill(style::nav_track(ui.ctx()))
        .corner_radius(tokens::RADIUS_SM)
        .inner_margin(egui::Margin::symmetric(tokens::SPACE_SM as i8, 1))
        .show(ui, |ui| {
            ui.add(egui::Label::new(mono(name).color(muted(ui))).truncate());
        });
}

fn repos_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let head = CardHead::new(&icons::ICON_SOURCE_BRANCH, "Repositories")
        .badge(snap.repos.len().to_string());
    card(ui, acts, head, |ui, acts| {
        if snap.repos.is_empty() {
            note(ui, "No repositories linked to this project");
        }
        for (i, r) in snap.repos.iter().enumerate() {
            let resp = row(
                ui,
                ("repo", i),
                r.cloned,
                |ui| {
                    let name = if r.cloned {
                        primary(&r.name)
                    } else {
                        primary(&r.name).color(muted(ui))
                    };
                    ui.add(egui::Label::new(name).truncate());
                },
                |ui| {
                    if !r.cloned {
                        ui.label(secondary(ui, "Not cloned"));
                        return;
                    }
                    match &r.state {
                        RepoState::Branch {
                            name,
                            ahead,
                            behind,
                        } => {
                            // Kanan ke kiri: selisih di ujung, chip sebelum itu.
                            if *behind > 0 {
                                let text = format!("{} {behind}", icons::ICON_ARROW_DOWN.codepoint);
                                ui.label(secondary(ui, &text));
                            }
                            if *ahead > 0 {
                                let text = format!("{} {ahead}", icons::ICON_ARROW_UP.codepoint);
                                ui.label(secondary(ui, &text));
                            }
                            branch_chip(ui, name);
                        }
                        RepoState::Loading => {
                            ui.spinner();
                        }
                        RepoState::Error(_) => {
                            let color = style::theme_danger(ui.ctx());
                            ui.label(
                                egui::RichText::new("Status failed")
                                    .size(tokens::TEXT_SMALL)
                                    .color(color),
                            );
                        }
                        RepoState::Detached | RepoState::Unknown => {
                            ui.label(secondary(ui, &r.state.text()));
                        }
                    }
                },
            );
            if !r.cloned {
                continue;
            }
            if resp.on_hover_text(r.state.text()).clicked() {
                acts.push(HomeAction::OpenRepo(r.key.clone()));
            }
        }
    });
}

fn suites_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let mut head = CardHead::new(&icons::ICON_TEST_TUBE, "Test suites");
    if let Some(home) = snap.home() {
        head = head.badge(home.suites.len().to_string());
    }
    card(ui, acts, head, |ui, acts| {
        with_home(ui, snap, acts, |ui, home, acts| {
            if home.suites.is_empty() && empty_line(ui, "No test suites yet", "Create tests…") {
                acts.push(HomeAction::GenerateTests);
            }
            for (i, s) in home.suites.iter().enumerate() {
                let resp = row(
                    ui,
                    ("suite", i),
                    true,
                    |ui| {
                        ui.add(egui::Label::new(primary(s.name.trim())).truncate());
                        ui.label(secondary(ui, &counted(s.steps, "step")));
                    },
                    |ui| match &s.last {
                        Some(r) => {
                            let text = format!("{} · {:.0}%", r.verdict, r.pass_rate);
                            level_pill(ui, &text, r.level);
                        }
                        None => {
                            ui.label(secondary(ui, "Never run"));
                        }
                    },
                );
                if resp.clicked() {
                    acts.push(HomeAction::OpenSuite(s.id.clone()));
                }
            }
        });
    });
}

fn audit_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let head = CardHead::new(&icons::ICON_SHIELD_CHECK, "Security audit");
    card(ui, acts, head, |ui, acts| {
        with_home(ui, snap, acts, |ui, home, acts| {
            let Some(a) = &home.audit else {
                if empty_line(ui, "Never run", "Open Security Audit") {
                    acts.push(HomeAction::OpenAudit);
                }
                return;
            };
            let resp = row(
                ui,
                "audit",
                true,
                |ui| {
                    let open = format!("{} open", counted(a.open, "finding"));
                    ui.label(primary(&open));
                    if let Some(worst) = a.worst {
                        ui.label(secondary(ui, &format!("worst {worst}")));
                    }
                },
                |ui| {
                    level_pill(ui, a.verdict, a.level);
                    ui.label(secondary(ui, &short_time(&a.finished_at)));
                },
            );
            if resp.clicked() {
                acts.push(HomeAction::OpenAudit);
            }
        });
    });
}

fn checks_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let mut head = CardHead::new(&icons::ICON_HEART_PULSE, "Data health");
    if let Some(home) = snap.home()
        && home.checks_defined > 0
    {
        head = head.badge(home.checks_defined.to_string());
    }
    card(ui, acts, head, |ui, acts| {
        with_home(ui, snap, acts, |ui, home, acts| {
            if home.checks_defined == 0 {
                if empty_line(ui, "No checks yet", "Open Data Health") {
                    acts.push(HomeAction::OpenDataHealth);
                }
                return;
            }
            let resp = row(
                ui,
                "checks",
                true,
                |ui| match &home.checks {
                    Some(c) => {
                        let text = format!(
                            "{} of {} failing",
                            c.failing.len(),
                            counted(home.checks_defined, "check")
                        );
                        ui.label(primary(&text));
                    }
                    None => {
                        ui.label(primary(&counted(home.checks_defined, "check")));
                    }
                },
                |ui| match &home.checks {
                    Some(c) => {
                        level_pill(ui, c.verdict, c.level);
                        ui.label(secondary(ui, &short_time(&c.finished_at)));
                    }
                    None => {
                        ui.label(secondary(ui, "Never run"));
                    }
                },
            );
            if resp.clicked() {
                acts.push(HomeAction::OpenDataHealth);
            }
            if let Some(c) = &home.checks {
                for name in &c.failing {
                    row(
                        ui,
                        ("failing", name),
                        false,
                        |ui| {
                            ui.label(
                                egui::RichText::new(icons::ICON_ALERT_CIRCLE.codepoint)
                                    .size(tokens::ICON_INLINE)
                                    .color(style::theme_danger(ui.ctx())),
                            );
                            ui.add(egui::Label::new(primary(name)).truncate());
                        },
                        |_| {},
                    );
                }
            }
        });
    });
}

fn migrations_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let head = CardHead::new(&icons::ICON_DATABASE_ARROW_UP, "Migrations");
    card(ui, acts, head, |ui, acts| {
        with_home(ui, snap, acts, |ui, home, acts| {
            match home.migration_card() {
                project_home::MigrationCard::Error(e) => {
                    egui::Frame::new()
                        .inner_margin(row_margin())
                        .show(ui, |ui| {
                            ui.colored_label(style::theme_danger(ui.ctx()), e);
                        });
                    if empty_line(
                        ui,
                        "The migrations folder could not be read",
                        "Open Migrations",
                    ) {
                        acts.push(HomeAction::OpenMigrations(None));
                    }
                }
                project_home::MigrationCard::Empty => {
                    if empty_line(ui, "No migrations yet", "Open Migrations") {
                        acts.push(HomeAction::OpenMigrations(None));
                    }
                }
                project_home::MigrationCard::NotConnected(n) => {
                    let resp = row(
                        ui,
                        "migrations",
                        true,
                        |ui| {
                            ui.label(primary(&counted(n, "migration file")));
                        },
                        |ui| {
                            ui.label(secondary(ui, "Not connected"));
                        },
                    );
                    if resp
                        .on_hover_text("Connect to a project connection to see what is pending")
                        .clicked()
                    {
                        acts.push(HomeAction::OpenMigrations(None));
                    }
                }
                project_home::MigrationCard::Lines(lines) => {
                    for (i, line) in lines.iter().enumerate() {
                        let resp = row(
                            ui,
                            ("migration", i),
                            true,
                            |ui| {
                                ui.add(egui::Label::new(primary(&line.connection)).truncate());
                            },
                            |ui| {
                                if line.blocked {
                                    level_pill(ui, "Blocked", HomeLevel::Bad);
                                }
                                if line.pending > 0 {
                                    let text = format!("{} pending", line.pending);
                                    level_pill(ui, &text, HomeLevel::Warn);
                                } else if !line.blocked {
                                    level_pill(ui, "Up to date", HomeLevel::Good);
                                }
                            },
                        );
                        if resp.on_hover_text(line.text()).clicked() {
                            acts.push(HomeAction::OpenMigrations(Some(line.connection_id)));
                        }
                    }
                }
            }
        });
    });
}

fn untested_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let mut head = CardHead::new(&icons::ICON_API, "Endpoints without tests");
    if snap.has_workspace
        && let Some(home) = snap.home()
    {
        head = head
            .badge(format!("{} / {}", home.untested.len(), home.catalog_size))
            .action(
                (!home.untested.is_empty())
                    .then_some(("Generate tests…", HomeAction::GenerateTests)),
            );
    }
    card(ui, acts, head, |ui, acts| {
        if !snap.has_workspace {
            note(ui, "This project has no HTTP workspace");
            return;
        }
        with_home(ui, snap, acts, |ui, home, _acts| {
            let Some(share) = home.coverage() else {
                note(ui, "No endpoints in the HTTP workspace yet");
                return;
            };
            let ctx = ui.ctx().clone();
            egui::Frame::new()
                .inner_margin(row_margin())
                .show(ui, |ui| {
                    let tone = if share >= GOOD_COVERAGE {
                        style::Tone::Success
                    } else {
                        style::Tone::Warning
                    };
                    ui.add(
                        egui::ProgressBar::new(share)
                            .desired_height(tokens::SPACE_XS)
                            .desired_width(ui.available_width())
                            .fill(style::tone_color(&ctx, tone)),
                    );
                    ui.add_space(tokens::SPACE_XS);
                    let text = format!(
                        "{} of {} tested · {:.0}% coverage",
                        home.catalog_size.saturating_sub(home.untested.len()),
                        counted(home.catalog_size, "endpoint"),
                        share * 100.0
                    );
                    ui.label(secondary(ui, &text));
                });
            for (i, entry) in home.untested.iter().take(UNTESTED_SHOWN).enumerate() {
                let (method, path) = split_endpoint(entry);
                row(
                    ui,
                    ("endpoint", i),
                    false,
                    |ui| {
                        if let Some(m) = &method {
                            // Lebar tetap supaya path sejajar antarbaris.
                            let text = format!("{:<7}", m.label());
                            let color = style::http_method_color(&ctx, m);
                            ui.label(mono(&text).strong().color(color));
                        }
                        ui.add(egui::Label::new(mono(path)).truncate());
                    },
                    |_| {},
                );
            }
            if home.untested.len() > UNTESTED_SHOWN {
                let more = format!("and {} more", home.untested.len() - UNTESTED_SHOWN);
                note(ui, &more);
            }
        });
    });
}

fn activity_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    let head = CardHead::new(&icons::ICON_HISTORY, "Recent activity");
    card(ui, acts, head, |ui, acts| {
        with_home(ui, snap, acts, |ui, home, acts| {
            if home.activity.is_empty() {
                note(ui, "Nothing has run yet");
            }
            for (i, item) in home.activity.iter().enumerate() {
                let resp = row(
                    ui,
                    ("activity", i),
                    true,
                    |ui| {
                        ui.add(egui::Label::new(primary(&item.title)).truncate());
                        ui.label(secondary(ui, &item.detail));
                    },
                    |ui| {
                        ui.label(secondary(ui, &short_time(&item.at)));
                    },
                );
                if resp.clicked() {
                    acts.push(match &item.target {
                        ActivityTarget::Suite(id) => HomeAction::OpenSuite(id.clone()),
                        ActivityTarget::SecurityAudit => HomeAction::OpenAudit,
                        ActivityTarget::DataHealth => HomeAction::OpenDataHealth,
                    });
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::{HttpFolder, HttpWorkspace};
    use std::time::{Duration, Instant};

    fn isolated() -> Tabular {
        let mut t = Tabular::new();
        t.projects.loaded = true;
        t.projects.list.clear();
        t.projects.ui.active_id = None;
        t.git.repos.clear();
        t.git.repos_loaded = true;
        t
    }

    fn with_project(t: &mut Tabular, id: &str) {
        let mut p = Project::new("Shop");
        p.id = id.into();
        t.projects.list.push(p);
        t.projects.ui.active_id = Some(id.into());
    }

    fn home_tabs(t: &Tabular) -> usize {
        t.query_tabs
            .iter()
            .filter(|tab| tab.project_home_state.is_some())
            .count()
    }

    #[test]
    fn home_needs_an_active_project() {
        let mut t = isolated();
        let tabs = t.query_tabs.len();
        let toasts = t.toasts.history().count();
        open_for_active_project(&mut t);
        assert_eq!(t.query_tabs.len(), tabs);
        assert_eq!(t.toasts.history().count(), toasts + 1);
        assert_eq!(home_tabs(&t), 0);
    }

    /// Memilih project di switcher langsung membuka Home-nya; "All projects" tidak.
    #[test]
    fn selecting_a_project_opens_its_home() {
        let mut t = isolated();
        with_project(&mut t, "p-pick-a");
        with_project(&mut t, "p-pick-b");
        crate::window_egui::project_ui::select_project(&mut t, Some("p-pick-a".into()));
        assert_eq!(t.projects.ui.active_id.as_deref(), Some("p-pick-a"));
        let home_of = |t: &Tabular| {
            t.query_tabs
                .get(t.active_tab_index)
                .and_then(|tab| tab.project_home_state.as_ref())
                .map(|s| s.project_id.clone())
        };
        assert_eq!(home_of(&t).as_deref(), Some("p-pick-a"));
        // Memilih ulang tidak menggandakan tab.
        crate::window_egui::project_ui::select_project(&mut t, Some("p-pick-a".into()));
        assert_eq!(home_tabs(&t), 1);
        crate::window_egui::project_ui::select_project(&mut t, None);
        assert_eq!(t.projects.ui.active_id, None);
        assert_eq!(home_tabs(&t), 1);
    }

    #[test]
    fn opening_home_twice_reuses_the_tab() {
        let mut t = isolated();
        with_project(&mut t, "p-home-1");
        open_for_active_project(&mut t);
        open_for_active_project(&mut t);
        assert_eq!(home_tabs(&t), 1);
    }

    #[test]
    fn home_result_lands_by_project_id() {
        let mut t = isolated();
        with_project(&mut t, "p-home-2");
        assert!(open_for_project(&mut t, "p-home-2"));
        t.query_tabs.clear();
        let deadline = Instant::now() + Duration::from_secs(10);
        while t.ui_task_running(&job_key("p-home-2")) && Instant::now() < deadline {
            t.poll_ui_tasks();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(
            t.project_home.views.get("p-home-2"),
            Some(HomeView::Ready(_) | HomeView::Failed(_))
        ));
    }

    /// Kartu Project Home membuka alat milik project tab itu, bukan project
    /// yang sedang aktif.
    #[test]
    fn home_cards_open_the_tab_project_not_the_active_one() {
        let mut t = isolated();
        with_project(&mut t, "p-a");
        with_project(&mut t, "p-b"); // p-b aktif
        let ctx = egui::Context::default();
        for pid in ["p-a", "p-b"] {
            let suite = crate::http_tests::HttpTestSuite {
                id: format!("suite-{pid}"),
                project_id: Some(pid.to_string()),
                ..Default::default()
            };
            super::super::integration_test_ui::open_test_tab_for(&mut t, suite);
        }
        apply(&mut t, &ctx, "p-a", HomeAction::GenerateTests);
        let active = t.query_tabs[t.active_tab_index]
            .integration_test_state
            .as_ref()
            .map(|s| s.suite_id().to_string());
        assert_eq!(active.as_deref(), Some("suite-p-a"));

        apply(&mut t, &ctx, "p-a", HomeAction::OpenDataHealth);
        assert_eq!(
            super::super::data_health_ui::shown_project(&ctx).as_deref(),
            Some("p-a")
        );
    }

    /// Status repo: detached HEAD dan gagal baca tidak tampil "Loading" selamanya.
    #[test]
    fn repo_state_text_covers_detached_and_errors() {
        use crate::git::status::RepoStatus;
        assert_eq!(repo_state(true, None, None).text(), "Loading status…");
        assert_eq!(repo_state(false, None, None).text(), "Status not loaded");
        assert_eq!(
            repo_state(false, Some("not a git repository"), None).text(),
            "not a git repository"
        );
        let detached = RepoStatus::default();
        assert_eq!(
            repo_state(false, None, Some(&detached)).text(),
            "Detached HEAD"
        );
        let main = RepoStatus {
            branch: Some("main".into()),
            ahead: 2,
            behind: 1,
            ..Default::default()
        };
        assert_eq!(
            repo_state(false, None, Some(&main)).text(),
            "main · 2 ahead, 1 behind"
        );
        let clean = RepoStatus {
            branch: Some("dev".into()),
            ..Default::default()
        };
        assert_eq!(repo_state(false, None, Some(&clean)).text(), "dev");
    }

    fn snap_with(view: Option<HomeView>, has_workspace: bool) -> Snapshot {
        Snapshot {
            project_id: "p".into(),
            name: "Shop".into(),
            env: None,
            connections: Vec::new(),
            diagram: None,
            repos: Vec::new(),
            has_workspace,
            view,
        }
    }

    fn tile<'a>(tiles: &'a [Tile], label: &str) -> &'a Tile {
        tiles.iter().find(|t| t.label == label).expect(label)
    }

    /// Tile yang menunggu ringkasan tidak pernah menampilkan angka palsu.
    #[test]
    fn tiles_wait_for_the_summary() {
        let loading = tiles(&snap_with(Some(HomeView::Loading), true));
        assert_eq!(loading.len(), 6);
        assert_eq!(tile(&loading, "Test suites").sub, "Loading");
        assert_eq!(tile(&loading, "Connections").value, "0");
        let failed = tiles(&snap_with(Some(HomeView::Failed("x".into())), true));
        assert_eq!(tile(&failed, "Security audit").value, "n/a");
        assert_eq!(tile(&failed, "Security audit").sub, "Could not load");
        // Tanpa workspace HTTP, cakupan tidak menunggu ringkasan.
        let none = tiles(&snap_with(Some(HomeView::Loading), false));
        assert_eq!(tile(&none, "API test coverage").sub, "No HTTP workspace");
    }

    #[test]
    fn tiles_summarize_a_ready_home() {
        use crate::project_home::{AuditRow, RunRow, SuiteRow};
        let suite = |id: &str, level: Option<HomeLevel>| SuiteRow {
            id: id.into(),
            name: id.into(),
            steps: 1,
            last: level.map(|level| RunRow {
                verdict: "x",
                level,
                pass_rate: 0.0,
                finished_at: String::new(),
            }),
        };
        let home = ProjectHome {
            suites: vec![
                suite("a", Some(HomeLevel::Good)),
                suite("b", Some(HomeLevel::Bad)),
                suite("c", None),
            ],
            audit: Some(AuditRow {
                verdict: "Clean",
                level: HomeLevel::Good,
                open: 1,
                worst: None,
                finished_at: String::new(),
            }),
            catalog_size: 4,
            untested: vec!["GET /a".into()],
            ..Default::default()
        };
        let all = tiles(&snap_with(Some(HomeView::Ready(Box::new(home))), true));
        let tests = tile(&all, "Test suites");
        assert_eq!(
            (tests.value.as_str(), tests.sub.as_str()),
            ("3", "1 failing")
        );
        assert_eq!(tests.tone, Some(style::Tone::Danger));
        let audit = tile(&all, "Security audit");
        assert_eq!(audit.sub, "1 finding open");
        assert_eq!(audit.tone, Some(style::Tone::Success));
        assert_eq!(audit.action, Some(HomeAction::OpenAudit));
        let health = tile(&all, "Data health");
        assert_eq!(health.value, "No checks");
        let cov = tile(&all, "API test coverage");
        assert_eq!(cov.value, "75%");
        assert_eq!(cov.sub, "3 of 4 endpoints tested");
        assert_eq!(cov.tone, Some(style::Tone::Warning));
        assert_eq!(cov.action, Some(HomeAction::GenerateTests));
    }

    #[test]
    fn split_endpoint_reads_the_method() {
        assert_eq!(
            split_endpoint("DELETE /users/{}"),
            (Some(HttpMethod::DELETE), "/users/{}")
        );
        // Method tak dikenal: tampilkan apa adanya, jangan potong.
        assert_eq!(split_endpoint("TRACE /x"), (None, "TRACE /x"));
        assert_eq!(split_endpoint("nospace"), (None, "nospace"));
        assert_eq!(short_time("garbage"), "garbage");
    }

    #[test]
    fn project_catalog_is_scoped_to_the_project_workspace() {
        let mut t = isolated();
        let req = |name: &str| SavedRequest {
            name: name.into(),
            ..Default::default()
        };
        let mine = HttpWorkspace {
            id: "w-mine".into(),
            requests: vec![req("top")],
            folders: vec![HttpFolder {
                id: "f".into(),
                requests: vec![req("in folder")],
                children: vec![HttpFolder {
                    id: "f2".into(),
                    requests: vec![req("nested")],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let other = HttpWorkspace {
            id: "w-other".into(),
            requests: vec![req("other")],
            ..Default::default()
        };
        t.yaak_workspaces = vec![other, mine];
        let mut p = Project::new("Shop");
        p.http_workspace_id = Some("w-mine".into());
        let mut names: Vec<String> = project_catalog(&t, &p)
            .into_iter()
            .map(|r| r.name)
            .collect();
        names.sort();
        assert_eq!(names, vec!["in folder", "nested", "top"]);
        p.http_workspace_id = None;
        assert!(project_catalog(&t, &p).is_empty());
    }
}
