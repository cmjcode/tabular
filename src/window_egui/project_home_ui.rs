//! Tab Project Home: ringkasan satu project (koneksi, repository, suite test,
//! audit keamanan, data health, endpoint tanpa test, aktivitas terbaru).
//!
//! Data dimuat di latar lewat `spawn_then_once` dan disimpan per project id
//! di [`HomeCache`]; render hanya membaca field `Tabular`.

use std::collections::HashMap;

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use crate::http_collection::SavedRequest;
use crate::project::Project;
use crate::project_home::{self, ActivityTarget, ProjectHome};

/// Lebar minimum agar kartu tampil dua kolom.
const TWO_COLUMN_WIDTH: f32 = 720.0;
/// Jumlah endpoint tanpa test yang ditampilkan.
const UNTESTED_SHOWN: usize = 15;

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

struct ConnRow {
    id: Option<i64>,
    name: String,
    kind: String,
    database: String,
    env: Option<&'static str>,
}

struct RepoRow {
    key: String,
    name: String,
    cloned: bool,
    /// Branch dan selisih, atau keadaan status (memuat, detached, gagal).
    status: String,
}

/// Teks status repo untuk kartu Repositories.
fn repo_status_text(
    loading: bool,
    error: Option<&str>,
    status: Option<&crate::git::status::RepoStatus>,
) -> String {
    match (status, error) {
        (Some(st), _) => match &st.branch {
            Some(b) if st.ahead > 0 || st.behind > 0 => {
                format!("{b} · {} ahead, {} behind", st.ahead, st.behind)
            }
            Some(b) => b.clone(),
            None => "Detached HEAD".to_string(),
        },
        (None, _) if loading => "Loading status…".to_string(),
        (None, Some(e)) => e.to_string(),
        (None, None) => "Status not loaded".to_string(),
    }
}

/// Salinan kecil data yang dirender, supaya render tidak meminjam `Tabular`.
struct Snapshot {
    project_id: String,
    name: String,
    env: Option<String>,
    connections: Vec<ConnRow>,
    diagram: Option<(i64, String)>,
    repos: Vec<RepoRow>,
    has_workspace: bool,
    view: Option<HomeView>,
}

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
            env: c
                .id
                .and_then(|id| marks.iter().find(|(m, _)| *m == id))
                .map(|(_, e)| e.label()),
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
                status: repo_status_text(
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
        env: p.active_environment().map(|e| e.name.clone()),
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
            ui.add_space(8.0);
            header(ui, &snap, &mut acts);
            ui.add_space(8.0);
            let cards: [fn(&mut egui::Ui, &Snapshot, &mut Vec<HomeAction>); 8] = [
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
                ui.columns(2, |cols| {
                    for (i, card) in cards.iter().enumerate() {
                        card(&mut cols[i % 2], &snap, &mut acts);
                    }
                });
            } else {
                for card in cards {
                    card(ui, &snap, &mut acts);
                }
            }
        });
    let ctx = ui.ctx().clone();
    for act in acts {
        apply(t, &ctx, &snap.project_id, act);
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

fn header(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(icons::ICON_HOME_OUTLINE.codepoint).size(20.0));
        ui.heading(&snap.name);
        if let Some(env) = &snap.env {
            ui.weak(format!("Environment: {env}"));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let loading = matches!(snap.view, Some(HomeView::Loading));
            if ui
                .add_enabled(
                    !loading,
                    egui::Button::new(icon_text(ui, &icons::ICON_REFRESH, "Refresh")),
                )
                .clicked()
            {
                acts.push(HomeAction::Refresh);
            }
        });
    });
}

fn icon_text(ui: &egui::Ui, icon: &egui_icons::MaterialIcon, text: &str) -> egui::text::LayoutJob {
    let color = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob::default();
    let style = egui::TextFormat {
        font_id: egui::FontId::proportional(14.0),
        color,
        ..Default::default()
    };
    job.append(icon.codepoint, 0.0, style);
    job.append(
        text,
        6.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(13.0),
            color,
            ..Default::default()
        },
    );
    job
}

fn card(
    ui: &mut egui::Ui,
    icon: &egui_icons::MaterialIcon,
    title: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(icon_text(ui, icon, title));
            ui.add_space(4.0);
            body(ui);
        });
    ui.add_space(8.0);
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
            ui.colored_label(ui.visuals().error_fg_color, msg);
            if ui.button("Retry").clicked() {
                acts.push(HomeAction::Refresh);
            }
        }
        Some(HomeView::Loading) | None => {
            ui.spinner();
        }
    }
}

fn connections_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_DATABASE, "Connections", |ui| {
        if snap.connections.is_empty() {
            ui.weak("No connections in this project");
        }
        for c in &snap.connections {
            ui.horizontal(|ui| {
                let label = match c.env {
                    Some(env) => format!("{} · {} · {env}", c.name, c.kind),
                    None => format!("{} · {}", c.name, c.kind),
                };
                if let Some(id) = c.id
                    && ui.link(label).clicked()
                {
                    acts.push(HomeAction::OpenConnection(
                        id,
                        c.name.clone(),
                        c.database.clone(),
                    ));
                }
            });
        }
        if let Some((id, db)) = &snap.diagram
            && ui
                .link(icon_text(
                    ui,
                    &icons::ICON_LINK_VARIANT,
                    "Open database diagram",
                ))
                .clicked()
        {
            acts.push(HomeAction::OpenDiagram(*id, db.clone()));
        }
    });
}

fn repos_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_SOURCE_BRANCH, "Repositories", |ui| {
        if snap.repos.is_empty() {
            ui.weak("No repositories linked to this project");
        }
        for r in &snap.repos {
            ui.horizontal(|ui| {
                if !r.cloned {
                    ui.label(&r.name);
                    ui.weak("Not cloned");
                    return;
                }
                if ui.link(&r.name).clicked() {
                    acts.push(HomeAction::OpenRepo(r.key.clone()));
                }
                ui.weak(&r.status);
            });
        }
    });
}

fn suites_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_TEST_TUBE, "Test suites", |ui| {
        with_home(ui, snap, acts, |ui, home, acts| {
            if home.suites.is_empty() {
                ui.weak("No test suites yet");
            }
            for s in &home.suites {
                ui.horizontal(|ui| {
                    if ui.link(s.name.trim()).clicked() {
                        acts.push(HomeAction::OpenSuite(s.id.clone()));
                    }
                    ui.weak(format!("{} steps", s.steps));
                    match &s.last {
                        Some(r) => ui.weak(format!("{} · {:.0}% passed", r.verdict, r.pass_rate)),
                        None => ui.weak("Never run"),
                    };
                });
            }
        });
    });
}

fn audit_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_SHIELD_CHECK, "Security audit", |ui| {
        with_home(ui, snap, acts, |ui, home, acts| {
            let text = match &home.audit {
                Some(a) => match a.worst {
                    Some(w) => format!("{} · {} open · worst {w}", a.verdict, a.open),
                    None => format!("{} · {} open", a.verdict, a.open),
                },
                None => "Never run".to_string(),
            };
            if ui.link(text).clicked() {
                acts.push(HomeAction::OpenAudit);
            }
        });
    });
}

fn checks_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_HEART_PULSE, "Data health", |ui| {
        with_home(ui, snap, acts, |ui, home, acts| {
            let text = match (&home.checks, home.checks_defined) {
                (_, 0) => "No checks yet".to_string(),
                (None, n) => format!("{n} checks, never run"),
                (Some(c), _) => format!("{} · {} failing", c.verdict, c.failing.len()),
            };
            if ui.link(text).clicked() {
                acts.push(HomeAction::OpenDataHealth);
            }
            if let Some(c) = &home.checks {
                for name in &c.failing {
                    ui.horizontal(|ui| {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            icons::ICON_ALERT_CIRCLE.codepoint,
                        );
                        ui.label(name);
                    });
                }
            }
        });
    });
}

fn migrations_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_DATABASE_ARROW_UP, "Migrations", |ui| {
        with_home(ui, snap, acts, |ui, home, acts| {
            match home.migration_card() {
                project_home::MigrationCard::Error(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    if ui.link("Open Migrations").clicked() {
                        acts.push(HomeAction::OpenMigrations(None));
                    }
                }
                project_home::MigrationCard::Empty => {
                    if ui.link("No migrations yet").clicked() {
                        acts.push(HomeAction::OpenMigrations(None));
                    }
                }
                project_home::MigrationCard::NotConnected(n) => {
                    let text = format!(
                        "{n} migration files; connect to a project connection to see what is pending"
                    );
                    if ui.link(text).clicked() {
                        acts.push(HomeAction::OpenMigrations(None));
                    }
                }
                project_home::MigrationCard::Lines(lines) => {
                    for line in &lines {
                        if ui.link(line.text()).clicked() {
                            acts.push(HomeAction::OpenMigrations(Some(line.connection_id)));
                        }
                    }
                }
            }
        });
    });
}

fn untested_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_API, "Endpoints without tests", |ui| {
        if !snap.has_workspace {
            ui.weak("This project has no HTTP workspace");
            return;
        }
        with_home(ui, snap, acts, |ui, home, acts| {
            ui.label(format!(
                "{} of {} endpoints have no test",
                home.untested.len(),
                home.catalog_size
            ));
            for e in home.untested.iter().take(UNTESTED_SHOWN) {
                ui.monospace(e);
            }
            if home.untested.len() > UNTESTED_SHOWN {
                ui.weak(format!("and {} more", home.untested.len() - UNTESTED_SHOWN));
            }
            if !home.untested.is_empty() && ui.button("Generate tests…").clicked() {
                acts.push(HomeAction::GenerateTests);
            }
        });
    });
}

fn activity_card(ui: &mut egui::Ui, snap: &Snapshot, acts: &mut Vec<HomeAction>) {
    card(ui, &icons::ICON_HISTORY, "Recent activity", |ui| {
        with_home(ui, snap, acts, |ui, home, acts| {
            if home.activity.is_empty() {
                ui.weak("Nothing has run yet");
            }
            for row in &home.activity {
                ui.horizontal(|ui| {
                    if ui.link(&row.title).clicked() {
                        acts.push(match &row.target {
                            ActivityTarget::Suite(id) => HomeAction::OpenSuite(id.clone()),
                            ActivityTarget::SecurityAudit => HomeAction::OpenAudit,
                            ActivityTarget::DataHealth => HomeAction::OpenDataHealth,
                        });
                    }
                    ui.weak(&row.detail);
                    ui.weak(&row.at);
                });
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
    fn repo_status_text_covers_detached_and_errors() {
        use crate::git::status::RepoStatus;
        assert_eq!(repo_status_text(true, None, None), "Loading status…");
        assert_eq!(repo_status_text(false, None, None), "Status not loaded");
        assert_eq!(
            repo_status_text(false, Some("not a git repository"), None),
            "not a git repository"
        );
        let detached = RepoStatus::default();
        assert_eq!(
            repo_status_text(false, None, Some(&detached)),
            "Detached HEAD"
        );
        let main = RepoStatus {
            branch: Some("main".into()),
            ahead: 2,
            behind: 1,
            ..Default::default()
        };
        assert_eq!(
            repo_status_text(false, None, Some(&main)),
            "main · 2 ahead, 1 behind"
        );
        let clean = RepoStatus {
            branch: Some("dev".into()),
            ..Default::default()
        };
        assert_eq!(repo_status_text(false, None, Some(&clean)), "dev");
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
