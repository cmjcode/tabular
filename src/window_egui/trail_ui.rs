//! Jendela jejak lintas alat: dari tabel ke endpoint, test, dan kode; dari
//! endpoint ke tabel, test, dan sumber route.
//!
//! Data dimuat di latar (`spawn_then_once`); hasil hanya diterapkan bila
//! nomor urutnya masih yang terbaru, sehingga jejak lama tidak menimpa jejak
//! yang dibuka belakangan.

use crate::window_egui::style::WindowFit as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use crate::agent::trail::{EndpointTrail, TableTrail, TrailRequest, TrailTest};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrailFocus {
    #[default]
    Endpoints,
    Tests,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrailSubject {
    Table {
        conn_id: i64,
        database: Option<String>,
        table: String,
    },
    Endpoint {
        request_id: String,
        label: String,
    },
}

#[derive(Clone, Debug)]
pub enum TrailView {
    Loading,
    Table(Box<TableTrail>),
    /// Jejak endpoint beserta folder repository lokal request-nya (bila ada).
    Endpoint(Box<EndpointTrail>, Option<PathBuf>),
    Failed(String),
}

#[derive(Default)]
pub struct TrailState {
    pub open: bool,
    pub subject: Option<TrailSubject>,
    pub focus: TrailFocus,
    pub view: Option<TrailView>,
    /// Nomor urut jejak yang terakhir dibuka.
    pub seq: u64,
    /// Bagian yang difokuskan perlu digulir ke tampilan sekali.
    scroll_pending: bool,
}

/// "Table: orders" pada tab browse → `Some("orders")`.
pub(crate) fn trail_target_from_tab(title: &str, is_table_browse_mode: bool) -> Option<String> {
    if !is_table_browse_mode {
        return None;
    }
    title
        .strip_prefix("Table: ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Mulai jejak baru: naikkan nomor urut dan tampilkan Loading.
fn begin(t: &mut Tabular, subject: TrailSubject, focus: TrailFocus) -> u64 {
    let st = &mut t.trail;
    st.seq += 1;
    st.open = true;
    st.subject = Some(subject);
    st.focus = focus;
    st.view = Some(TrailView::Loading);
    st.scroll_pending = true;
    st.seq
}

/// Terapkan hasil hanya bila masih jejak terbaru.
fn apply_result(t: &mut Tabular, seq: u64, view: TrailView) {
    if t.trail.seq == seq {
        t.trail.view = Some(view);
    }
}

/// Buka jejak satu tabel.
pub fn open_table(
    t: &mut Tabular,
    conn_id: i64,
    database: Option<String>,
    table: String,
    focus: TrailFocus,
) {
    let Some(pool) = t.db_pool.clone() else {
        t.toasts.error("The local cache is not ready yet");
        return;
    };
    let project_id = super::project_ui::active(t).map(|p| p.id.clone());
    let seq = begin(
        t,
        TrailSubject::Table {
            conn_id,
            database: database.clone(),
            table: table.clone(),
        },
        focus,
    );
    let req = TrailRequest {
        connection_id: conn_id,
        database,
        table,
        project_id,
        with_code: true,
    };
    t.spawn_then_once(
        format!("trail:{seq}"),
        async move {
            let session = crate::agent::core::HeadlessSession::new((*pool).clone())
                .with_app_dir(crate::config::get_data_dir());
            session.table_trail(&req).await.map_err(|e| e.to_string())
        },
        move |t: &mut Tabular, res: Result<TableTrail, String>| {
            let view = match res {
                Ok(trail) => TrailView::Table(Box::new(trail)),
                Err(e) => TrailView::Failed(e),
            };
            apply_result(t, seq, view);
        },
    );
}

/// Perintah "Project: Table Trail": jejak tabel yang dibuka di tab aktif.
pub fn open_for_active_tab(t: &mut Tabular) {
    let target = t.query_tabs.get(t.active_tab_index).and_then(|tab| {
        let table = trail_target_from_tab(&tab.title, tab.is_table_browse_mode)?;
        Some((tab.connection_id?, tab.database_name.clone(), table))
    });
    match target {
        Some((conn, db, table)) => open_table(t, conn, db, table, TrailFocus::Endpoints),
        None => t.toasts.info(
            "Open a table first (double-click it in the sidebar), or right-click a table > \
             Show Endpoints Using This Table",
        ),
    }
}

/// Buka jejak satu request HTTP tersimpan.
pub fn open_endpoint(t: &mut Tabular, request_id: String, label: String) {
    let Some(req) = crate::http_collection::find_request(&t.yaak_workspaces, &request_id).cloned()
    else {
        t.toasts.error("This request no longer exists");
        return;
    };
    let folder_id = crate::http_collection::all_folders(&t.yaak_workspaces)
        .into_iter()
        .find(|(_, f)| f.requests.iter().any(|r| r.id == request_id))
        .map(|(_, f)| f.id.clone());
    // Tab diagram terbuka lebih dulu, lalu file (urutan sama dengan http_repo).
    let open: Vec<(i64, String, crate::models::structs::DiagramState)> = t
        .query_tabs
        .iter()
        .filter_map(|tab| {
            let state = tab
                .diagram_state
                .as_ref()
                .filter(|s| s.scoped_to.is_none())?;
            Some((
                tab.connection_id?,
                tab.database_name.clone()?,
                state.clone(),
            ))
        })
        .collect();
    let dir = crate::http_repo::diagrams_dir(t);
    let project_id = super::project_ui::active(t).map(|p| p.id.clone());
    let seq = begin(
        t,
        TrailSubject::Endpoint { request_id, label },
        TrailFocus::Endpoints,
    );
    t.spawn_then_once(
        format!("trail:{seq}"),
        async move {
            tokio::task::spawn_blocking(move || {
                let mut diagrams = open;
                if let Some(dir) = dir {
                    for (conn, db, _, state) in crate::repo_links::load_diagram_files(&dir) {
                        if !diagrams.iter().any(|(c, d, _)| *c == conn && *d == db) {
                            diagrams.push((conn, db, state));
                        }
                    }
                }
                let suites = crate::agent::trail::trail_suites(
                    project_id.as_deref(),
                    crate::http_tests::load_project_suites,
                    crate::http_tests::load_suites,
                );
                let repo = folder_id
                    .and_then(|id| crate::diagram_repo_paths::http_folder_repo_path(&id))
                    .map(|p| crate::repo_scan::expand_home(&p));
                (
                    crate::agent::trail::endpoint_trail(&req, &diagrams, &suites),
                    repo,
                )
            })
            .await
            .map_err(|e| e.to_string())
        },
        move |t: &mut Tabular, res: Result<(EndpointTrail, Option<PathBuf>), String>| {
            let view = match res {
                Ok((trail, repo)) => TrailView::Endpoint(Box::new(trail), repo),
                Err(e) => TrailView::Failed(e),
            };
            apply_result(t, seq, view);
        },
    );
}

// ─── Render ─────────────────────────────────────────────────────────────────

enum TrailAction {
    OpenRequest(String, String),
    NoRequest(String),
    OpenSuite(String),
    OpenFile(PathBuf),
    OpenTable(i64, String, String),
}

/// Gabungkan test dari endpoint dan step database per suite.
fn merged_tests(trail: &TableTrail) -> Vec<TrailTest> {
    let mut by_id: BTreeMap<String, TrailTest> = BTreeMap::new();
    for t in trail
        .endpoints
        .iter()
        .flat_map(|e| e.tests.iter())
        .chain(trail.db_tests.iter())
    {
        by_id
            .entry(t.suite_id.clone())
            .and_modify(|x| x.steps += t.steps)
            .or_insert_with(|| t.clone());
    }
    let mut out: Vec<TrailTest> = by_id.into_values().collect();
    out.sort_by(|a, b| a.suite_name.cmp(&b.suite_name));
    out
}

/// `path/file.rs:12` → `path/file.rs`.
fn source_file(source: &str) -> &str {
    match source.rsplit_once(':') {
        Some((file, line)) if line.chars().all(|c| c.is_ascii_digit()) => file,
        _ => source,
    }
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    if !t.trail.open {
        return;
    }
    let title = match &t.trail.subject {
        Some(TrailSubject::Table { table, .. }) => format!("Trail: {table}"),
        Some(TrailSubject::Endpoint { label, .. }) => format!("Trail: {label}"),
        None => return,
    };
    let mut open = true;
    let mut acts = Vec::new();
    let focus = t.trail.focus;
    let view = t.trail.view.clone();
    // Dipakai sekali saat hasil tabel pertama kali tampil, bukan saat Loading.
    let mut scroll =
        matches!(view, Some(TrailView::Table(_))) && std::mem::take(&mut t.trail.scroll_pending);
    let win_title = title.to_string();
    egui::Window::new(win_title.as_str())
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("trail_window"))
        .resizable(true)
        .default_size([520.0, 420.0])
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                win_title.as_str(),
                &mut header_close,
            );
            if header_close {
                open = false;
            }

            egui::ScrollArea::vertical().show(ui, |ui| match &view {
                None | Some(TrailView::Loading) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Collecting the trail…");
                    });
                }
                Some(TrailView::Failed(msg)) => {
                    ui.colored_label(ui.visuals().error_fg_color, msg);
                }
                Some(TrailView::Table(trail)) => {
                    table_view(ui, trail, focus, &mut scroll, &mut acts)
                }
                Some(TrailView::Endpoint(trail, repo)) => {
                    endpoint_view(ui, trail, repo.as_deref(), &mut acts)
                }
            });
        });
    if !open {
        t.trail.open = false;
    }
    for act in acts {
        match act {
            TrailAction::OpenRequest(request_id, label) => crate::http_repo::perform(
                t,
                crate::http_repo::RepoAction::OpenRequest { request_id, label },
            ),
            TrailAction::NoRequest(label) => t.toasts.info(format!(
                "{label} has no saved request. Generate endpoints from the repository of the \
                 linked HTTP API folder."
            )),
            TrailAction::OpenSuite(id) => super::integration_test_ui::open_suite(t, &id),
            TrailAction::OpenFile(path) => {
                if path.is_file() {
                    super::file_viewer_ui::open_path(t, &path);
                } else {
                    t.toasts
                        .error(format!("The file no longer exists: {}", path.display()));
                }
            }
            TrailAction::OpenTable(conn, db, table) => t.open_table_focus_diagram(conn, db, table),
        }
    }
}

/// Pada frame pertama jejak baru: paksa bagian terfokus terbuka dan yang lain
/// tertutup. Selain itu biarkan egui memakai keadaan yang disimpan.
fn forced_open(focused: bool, fresh: bool) -> Option<bool> {
    fresh.then_some(focused)
}

fn section(
    ui: &mut egui::Ui,
    icon: &egui_icons::MaterialIcon,
    title: &str,
    count: usize,
    open: bool,
    scroll: &mut bool,
    fresh: bool,
    body: impl FnOnce(&mut egui::Ui),
) {
    let resp = egui::CollapsingHeader::new(format!("{} {title} ({count})", icon.codepoint))
        .id_salt(title)
        .default_open(open)
        .open(forced_open(open, fresh))
        .show(ui, body);
    if open && *scroll {
        resp.header_response.scroll_to_me(Some(egui::Align::TOP));
        *scroll = false;
    }
}

fn mono(text: &str) -> egui::RichText {
    egui::RichText::new(text).family(egui::FontFamily::Monospace)
}

fn table_view(
    ui: &mut egui::Ui,
    trail: &TableTrail,
    focus: TrailFocus,
    scroll: &mut bool,
    acts: &mut Vec<TrailAction>,
) {
    let fresh = *scroll;
    for hint in &trail.hints {
        ui.small(hint);
    }
    section(
        ui,
        &icons::ICON_API,
        "Endpoints",
        trail.endpoints.len(),
        focus == TrailFocus::Endpoints,
        scroll,
        fresh,
        |ui| {
            if trail.endpoints.is_empty() {
                ui.weak("No endpoint is linked to this table");
            }
            for e in &trail.endpoints {
                let label = format!("{} {}", e.method, e.path);
                ui.horizontal(|ui| {
                    if ui.link(mono(&label)).clicked() {
                        let mut ids: Vec<&String> = e.request_ids.iter().collect();
                        ids.sort();
                        acts.push(match ids.first() {
                            Some(id) => TrailAction::OpenRequest((*id).clone(), label.clone()),
                            None => TrailAction::NoRequest(label.clone()),
                        });
                    }
                    if !e.summary.trim().is_empty() {
                        ui.weak(e.summary.trim());
                    }
                    let steps: usize = e.tests.iter().map(|t| t.steps).sum();
                    if steps == 0 {
                        ui.colored_label(ui.visuals().warn_fg_color, "no test");
                    } else {
                        ui.weak(format!("{steps} test steps"));
                    }
                });
            }
        },
    );
    let tests = merged_tests(trail);
    section(
        ui,
        &icons::ICON_TEST_TUBE,
        "Tests",
        tests.len(),
        focus == TrailFocus::Tests,
        scroll,
        fresh,
        |ui| {
            if tests.is_empty() {
                ui.weak("No test suite calls these endpoints or reads this table");
            }
            for s in &tests {
                ui.horizontal(|ui| {
                    if ui.link(&s.suite_name).clicked() {
                        acts.push(TrailAction::OpenSuite(s.suite_id.clone()));
                    }
                    ui.weak(format!("{} steps", s.steps));
                });
            }
        },
    );
    section(
        ui,
        &icons::ICON_FILE_CODE,
        "Code",
        trail.code.len(),
        focus == TrailFocus::Code,
        scroll,
        fresh,
        |ui| {
            if trail.code.is_empty() {
                ui.weak("No code mentions this table in the linked repositories");
            }
            for c in &trail.code {
                if ui
                    .link(mono(&format!("{}:{}", c.path, c.line)))
                    .on_hover_text(c.root.display().to_string())
                    .clicked()
                {
                    acts.push(TrailAction::OpenFile(c.root.join(&c.path)));
                }
                ui.label(mono(&c.snippet).weak());
            }
        },
    );
}

fn endpoint_view(
    ui: &mut egui::Ui,
    trail: &EndpointTrail,
    repo: Option<&Path>,
    acts: &mut Vec<TrailAction>,
) {
    let mut scroll = false;
    section(
        ui,
        &icons::ICON_TABLE,
        "Tables",
        trail.tables.len(),
        true,
        &mut scroll,
        false,
        |ui| {
            if trail.tables.is_empty() {
                ui.weak("No diagram links this endpoint to a table");
            }
            for tb in &trail.tables {
                let label = format!("{} · {} · {}", tb.connection_id, tb.database, tb.table);
                if ui.link(label).clicked() {
                    acts.push(TrailAction::OpenTable(
                        tb.connection_id,
                        tb.database.clone(),
                        tb.table.clone(),
                    ));
                }
            }
        },
    );
    section(
        ui,
        &icons::ICON_TEST_TUBE,
        "Tests",
        trail.tests.len(),
        true,
        &mut scroll,
        false,
        |ui| {
            if trail.tests.is_empty() {
                ui.weak("No test suite calls this endpoint");
            }
            for s in &trail.tests {
                ui.horizontal(|ui| {
                    if ui.link(&s.suite_name).clicked() {
                        acts.push(TrailAction::OpenSuite(s.suite_id.clone()));
                    }
                    ui.weak(format!("{} steps", s.steps));
                });
            }
        },
    );
    ui.horizontal(|ui| {
        ui.label(format!("{} Source", icons::ICON_CODE_BRACES.codepoint));
        match (&trail.source, repo) {
            (Some(src), Some(root)) => {
                if ui.link(mono(src)).clicked() {
                    acts.push(TrailAction::OpenFile(root.join(source_file(src))));
                }
            }
            (Some(src), None) => {
                ui.label(mono(src));
            }
            (None, _) => {
                ui.weak("Unknown");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trail_target_from_tab_reads_browse_titles() {
        assert_eq!(
            trail_target_from_tab("Table: orders", true),
            Some("orders".to_string())
        );
        assert_eq!(trail_target_from_tab("Table: orders", false), None);
        assert_eq!(trail_target_from_tab("Untitled Query", true), None);
    }

    #[test]
    fn stale_trail_result_is_dropped() {
        let mut t = Tabular::new();
        let subject = |table: &str| TrailSubject::Table {
            conn_id: 1,
            database: Some("main".into()),
            table: table.into(),
        };
        let first = begin(&mut t, subject("orders"), TrailFocus::Endpoints);
        let second = begin(&mut t, subject("users"), TrailFocus::Code);
        let old = TableTrail {
            table: "orders".into(),
            ..Default::default()
        };
        apply_result(&mut t, first, TrailView::Table(Box::new(old)));
        assert!(matches!(t.trail.view, Some(TrailView::Loading)));
        assert_eq!(t.trail.subject, Some(subject("users")));
        let new = TableTrail {
            table: "users".into(),
            ..Default::default()
        };
        apply_result(&mut t, second, TrailView::Table(Box::new(new)));
        assert!(matches!(&t.trail.view, Some(TrailView::Table(tr)) if tr.table == "users"));
    }

    /// Jejak baru membuka bagian yang difokuskan dan menutup yang lain, meski
    /// egui sudah menyimpan keadaan buka/tutup dari jejak sebelumnya.
    #[test]
    fn new_trail_forces_the_focused_section_open() {
        assert_eq!(forced_open(true, true), Some(true));
        assert_eq!(forced_open(false, true), Some(false));
        assert_eq!(forced_open(true, false), None);
        assert_eq!(forced_open(false, false), None);
    }

    #[test]
    fn source_file_strips_line_number() {
        assert_eq!(source_file("src/routes/users.ts:42"), "src/routes/users.ts");
        assert_eq!(source_file("src/routes/users.ts"), "src/routes/users.ts");
    }
}
