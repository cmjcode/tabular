//! Tab Mock Server: sajikan collection HTTP sebagai mock lokal dari contoh
//! respons tersimpan (Wave 7C).
//!
//! Server tidak pernah mulai otomatis (tab hasil restore sesi selalu
//! berhenti). Default hanya 127.0.0.1; akses jaringan harus dipilih user dan
//! tidak diingat. Tabel route dikompilasi ulang dari collection di memori
//! paling sering sekali per detik (CPU saja, tanpa I/O). Listener ada di
//! `Tabular::mock_servers` (desktop); tutup tab dan keluar aplikasi
//! menghentikannya.

// Di mobile hanya state dan pesan "desktop only" yang dipakai.
#![cfg_attr(
    any(target_os = "ios", target_os = "android"),
    allow(dead_code, unused_imports)
)]

use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::style::{self, Tone, tokens};
use crate::mock_server::{MockOptions, MockRoutes, compile};

use crate::mock_server::DEFAULT_PORT;
/// Jarak minimum antar pemeriksaan perubahan collection.
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);

/// State tab Mock Server. Hanya `workspace_id` yang masuk sesi.
#[derive(Clone, Debug)]
pub struct MockServerTabState {
    pub workspace_id: String,
    pub port: u16,
    /// Dengarkan di 0.0.0.0 (perangkat lain di jaringan). Tidak disimpan.
    pub lan: bool,
    pub cors: bool,
    pub delay_ms: u64,
    pub(crate) routes_hash: u64,
    pub(crate) last_check: Option<Instant>,
    /// Route hasil compile terakhir (untuk tabel).
    pub(crate) routes: MockRoutes,
    /// Error start terakhir (port dipakai dll.).
    pub(crate) error: Option<String>,
}

impl MockServerTabState {
    pub fn new(workspace_id: &str) -> Self {
        Self {
            workspace_id: workspace_id.to_string(),
            port: DEFAULT_PORT,
            lan: false,
            cors: true,
            delay_ms: 0,
            routes_hash: 0,
            last_check: None,
            routes: MockRoutes::default(),
            error: None,
        }
    }

    fn options(&self) -> MockOptions {
        MockOptions {
            cors: self.cors,
            delay_ms: self.delay_ms,
            // Host/Origin di luar loopback hanya diterima di mode LAN.
            allow_remote: self.lan,
        }
    }
}

fn tab_title(name: &str) -> String {
    format!("{} Mock: {}", icons::ICON_DNS.codepoint, name)
}

/// Buka tab Mock Server untuk collection `workspace_id` (satu tab per
/// collection). `false` bila collection tidak ada.
pub fn open_for_workspace(t: &mut Tabular, workspace_id: &str) -> bool {
    let Some(name) = t
        .yaak_workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .map(|w| w.name.clone())
    else {
        t.toasts.error("The API collection was not found");
        return false;
    };
    if let Some(idx) = t.query_tabs.iter().position(|tab| {
        tab.mock_server_state
            .as_ref()
            .is_some_and(|s| s.workspace_id == workspace_id)
    }) {
        crate::editor::switch_to_tab(t, idx);
        return true;
    }
    crate::editor::create_new_tab(t, tab_title(&name), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.mock_server_state = Some(MockServerTabState::new(workspace_id));
    }
    true
}

/// Perintah "HTTP: Mock Server": collection project aktif; tanpa project,
/// satu-satunya collection bila hanya ada satu.
pub fn open_for_active_project(t: &mut Tabular) {
    let project_ws = super::project_ui::active(t).map(|p| p.http_workspace_id.clone());
    let ws_id = match project_ws {
        Some(Some(id)) if t.yaak_workspaces.iter().any(|w| w.id == id) => Some(id),
        Some(_) => {
            t.toasts.error(
                "The active project has no API collection. Import or generate one in the APIs sidebar first.",
            );
            return;
        }
        None if t.yaak_workspaces.len() == 1 => Some(t.yaak_workspaces[0].id.clone()),
        None => None,
    };
    match ws_id {
        Some(id) => {
            open_for_workspace(t, &id);
        }
        None => t.toasts.error(
            "Open a project first, or right-click a collection in the APIs sidebar and choose Mock Server",
        ),
    }
}

/// Hash isi collection di memori (deteksi perubahan untuk reload route).
fn workspace_hash(ws: &crate::http_collection::HttpWorkspace) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_vec(ws).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// Compile ulang route bila collection berubah (paling sering sekali per detik).
fn refresh_routes(t: &mut Tabular, idx: usize, force: bool) {
    let Some(state) = t
        .query_tabs
        .get_mut(idx)
        .and_then(|tab| tab.mock_server_state.as_mut())
    else {
        return;
    };
    if !force
        && state
            .last_check
            .is_some_and(|at| at.elapsed() < RELOAD_INTERVAL)
    {
        return;
    }
    state.last_check = Some(Instant::now());
    let Some(ws) = t
        .yaak_workspaces
        .iter()
        .find(|w| w.id == state.workspace_id)
    else {
        return;
    };
    let hash = workspace_hash(ws);
    if hash == state.routes_hash && !force {
        return;
    }
    state.routes_hash = hash;
    state.routes = compile(ws);
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Some(handle) = t.mock_servers.get(&state.workspace_id) {
        handle.update_routes(state.routes.clone());
    }
}

/// Mulai server tab `idx`. Error (port dipakai dll.) ditampilkan di tab.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) fn start_server(t: &mut Tabular, idx: usize) -> bool {
    refresh_routes(t, idx, true);
    let Some(state) = t
        .query_tabs
        .get_mut(idx)
        .and_then(|tab| tab.mock_server_state.as_mut())
    else {
        return false;
    };
    let bind = if state.lan {
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
    } else {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    };
    match crate::mock_server::start(bind, state.port, state.routes.clone(), state.options()) {
        Ok(handle) => {
            state.error = None;
            // Port 0 (tes) diganti port yang benar-benar dipakai.
            state.port = handle.addr.port();
            t.mock_servers.insert(state.workspace_id.clone(), handle);
            true
        }
        Err(e) => {
            state.error = Some(e.to_string());
            false
        }
    }
}

/// Hentikan server collection ini (drop handle menutup listener).
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) fn stop_server(t: &mut Tabular, workspace_id: &str) {
    if let Some(mut handle) = t.mock_servers.remove(workspace_id) {
        handle.stop();
    }
}

/// Dipanggil saat tab ditutup.
pub(crate) fn on_tab_closed(t: &mut Tabular, state: Option<&MockServerTabState>) {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Some(s) = state {
        stop_server(t, &s.workspace_id);
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let _ = (t, state);
}

/// Jaring pengaman: hentikan server yang tab-nya sudah tidak ada (jalur
/// penutupan tab yang tidak lewat `on_tab_closed`). Murah: map biasanya kosong.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) fn reap_orphans(t: &mut Tabular) {
    if t.mock_servers.is_empty() {
        return;
    }
    let open: std::collections::HashSet<String> = t
        .query_tabs
        .iter()
        .filter_map(|q| q.mock_server_state.as_ref().map(|s| s.workspace_id.clone()))
        .collect();
    t.mock_servers.retain(|ws_id, _| open.contains(ws_id));
}

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let idx = t.active_tab_index;
    render_tab(t, ui, idx);
}

/// Aksi dari UI yang diproses setelah render (butuh `&mut Tabular` penuh).
enum Action {
    Start,
    Stop,
    UpdateOptions,
    SetDefault(String, String),
    DeleteExample(String, String),
    ClearLog,
}

pub fn render_tab(t: &mut Tabular, ui: &mut egui::Ui, idx: usize) {
    refresh_routes(t, idx, false);
    let Some(state) = t
        .query_tabs
        .get(idx)
        .and_then(|tab| tab.mock_server_state.as_ref())
    else {
        return;
    };
    let ws_name = t
        .yaak_workspaces
        .iter()
        .find(|w| w.id == state.workspace_id)
        .map(|w| w.name.clone());
    let ws_id = state.workspace_id.clone();

    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = (ws_name, ws_id);
        style::empty_state(
            ui,
            icons::ICON_DNS.codepoint,
            "Mock Server",
            "The mock server is available in the desktop app",
        );
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let Some(ws_name) = ws_name else {
            stop_server(t, &ws_id);
            style::empty_state(
                ui,
                icons::ICON_DNS.codepoint,
                "Collection not found",
                "The API collection of this mock was deleted. Close this tab.",
            );
            return;
        };
        let (running_addr, log) = match t.mock_servers.get(&ws_id) {
            Some(h) => (Some(h.addr), h.log_snapshot()),
            None => (None, Vec::new()),
        };
        if running_addr.is_some() {
            // Log diperbarui dari task server; cukup repaint berkala.
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        let Some(state) = t
            .query_tabs
            .get_mut(idx)
            .and_then(|tab| tab.mock_server_state.as_mut())
        else {
            return;
        };
        let mut actions: Vec<Action> = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt(("mock_server_tab", idx))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(12, 4))
                    .show(ui, |ui| {
                        render_header(ui, state, &ws_name, running_addr, &mut actions);
                        render_routes(ui, state, &mut actions);
                        render_log(ui, &log, running_addr.is_some(), &mut actions);
                    });
            });
        for action in actions {
            apply_action(t, idx, &ws_id, action);
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn render_header(
    ui: &mut egui::Ui,
    state: &mut MockServerTabState,
    ws_name: &str,
    running: Option<std::net::SocketAddr>,
    actions: &mut Vec<Action>,
) {
    let hint = format!("Serves the \"{ws_name}\" collection from its saved examples");
    style::section_header(ui, icons::ICON_DNS.codepoint, "Mock Server", Some(&hint));
    ui.add_space(tokens::SPACE_SM);
    let before = (state.cors, state.delay_ms);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_MD;
        ui.add_enabled_ui(running.is_none(), |ui| {
            ui.label("Port");
            ui.add(egui::DragValue::new(&mut state.port).range(1024..=65535));
            ui.checkbox(&mut state.lan, "Allow other devices on the network")
                .on_hover_text("Listen on all network interfaces instead of 127.0.0.1 only");
        });
        ui.checkbox(&mut state.cors, "CORS")
            .on_hover_text("Answer browser preflight requests and add Access-Control headers");
        ui.label("Delay (ms)");
        ui.add(
            egui::DragValue::new(&mut state.delay_ms)
                .range(0..=60_000)
                .speed(10),
        );
        let (icon, label) = if running.is_some() {
            (icons::ICON_STOP.codepoint, "Stop")
        } else {
            (icons::ICON_PLAY_ARROW.codepoint, "Start")
        };
        if ui.button(format!("{icon}  {label}")).clicked() {
            actions.push(if running.is_some() {
                Action::Stop
            } else {
                Action::Start
            });
        }
    });
    if running.is_some() && before != (state.cors, state.delay_ms) {
        actions.push(Action::UpdateOptions);
    }
    if state.lan {
        ui.label(
            egui::RichText::new(format!(
                "{}  Anyone on your network can read these responses",
                icons::ICON_WARNING.codepoint
            ))
            .color(style::tone_color(ui.ctx(), Tone::Warning)),
        );
    }
    if let Some(err) = &state.error {
        ui.label(egui::RichText::new(err).color(style::tone_color(ui.ctx(), Tone::Danger)));
    }
    if let Some(addr) = running {
        let url = format!("http://127.0.0.1:{}", addr.port());
        ui.horizontal(|ui| {
            style::pill(
                ui,
                Some(icons::ICON_DNS.codepoint),
                &format!("Listening on {}", addr),
                style::tone_color(ui.ctx(), Tone::Success),
            );
            ui.monospace(&url);
            if style::ai_icon_button(ui, icons::ICON_CONTENT_COPY.codepoint, "Copy base URL")
                .clicked()
            {
                ui.ctx().copy_text(url.clone());
            }
        });
    }
    ui.label(
        egui::RichText::new(
            "Pick an example with the X-Mock-Example header or ?__example=<name>; \
             X-Mock-Status: <code> picks the first example with that status.",
        )
        .size(tokens::TEXT_SMALL)
        .color(style::tone_color(ui.ctx(), Tone::Muted)),
    );
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn render_routes(ui: &mut egui::Ui, state: &MockServerTabState, actions: &mut Vec<Action>) {
    let total = state.routes.routes.len();
    let without = state
        .routes
        .routes
        .iter()
        .filter(|r| r.examples.is_empty())
        .count();
    let hint = format!("{total} routes, {without} without examples");
    style::section_header(ui, icons::ICON_HUB.codepoint, "Routes", Some(&hint));
    if total == 0 {
        style::empty_state(
            ui,
            icons::ICON_HUB.codepoint,
            "No requests in this collection",
            "Add requests in the APIs sidebar or import an OpenAPI spec",
        );
        return;
    }
    let muted = style::tone_color(ui.ctx(), Tone::Muted);
    egui::Grid::new(("mock_routes", &state.workspace_id))
        .striped(true)
        .num_columns(4)
        .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
        .show(ui, |ui| {
            for r in &state.routes.routes {
                let color = style::http_method_color(ui.ctx(), &r.method);
                ui.label(
                    egui::RichText::new(r.method.label())
                        .monospace()
                        .strong()
                        .color(color),
                );
                ui.monospace(&r.template);
                ui.label(&r.request_name);
                if r.examples.is_empty() {
                    ui.label(
                        egui::RichText::new("No example: answers 501")
                            .color(style::tone_color(ui.ctx(), Tone::Warning)),
                    );
                } else {
                    let default = r
                        .examples
                        .iter()
                        .find(|e| e.is_default)
                        .or_else(|| r.examples.first());
                    let summary = format!(
                        "{} example{} · default: {}",
                        r.examples.len(),
                        if r.examples.len() == 1 { "" } else { "s" },
                        default.map(|e| e.name.as_str()).unwrap_or("")
                    );
                    ui.menu_button(summary, |ui| {
                        for e in &r.examples {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(e.status.to_string()).monospace().color(
                                        crate::http_client_widgets::status_color(
                                            ui.ctx(),
                                            e.status,
                                        ),
                                    ),
                                );
                                ui.label(&e.name);
                                if e.is_default {
                                    ui.label(egui::RichText::new("default").color(muted));
                                } else if ui.small_button("Make default").clicked() {
                                    actions.push(Action::SetDefault(
                                        r.request_id.clone(),
                                        e.id.clone(),
                                    ));
                                    ui.close();
                                }
                                if style::ai_icon_button(
                                    ui,
                                    icons::ICON_DELETE.codepoint,
                                    "Delete example",
                                )
                                .clicked()
                                {
                                    actions.push(Action::DeleteExample(
                                        r.request_id.clone(),
                                        e.id.clone(),
                                    ));
                                    ui.close();
                                }
                            });
                        }
                    });
                }
                ui.end_row();
            }
        });
    if !state.routes.skipped.is_empty() {
        egui::CollapsingHeader::new(format!(
            "{} requests not served",
            state.routes.skipped.len()
        ))
        .id_salt(("mock_skipped", &state.workspace_id))
        .show(ui, |ui| {
            for s in &state.routes.skipped {
                ui.label(egui::RichText::new(s).color(muted));
            }
        });
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn render_log(
    ui: &mut egui::Ui,
    log: &[crate::mock_server::MockHit],
    running: bool,
    actions: &mut Vec<Action>,
) {
    let hint = format!(
        "{} requests (last {})",
        log.len(),
        crate::mock_server::server::LOG_CAPACITY
    );
    ui.horizontal(|ui| {
        style::section_header(ui, icons::ICON_TIMER.codepoint, "Request log", Some(&hint));
    });
    if log.is_empty() {
        style::empty_state(
            ui,
            icons::ICON_TIMER.codepoint,
            "No requests yet",
            if running {
                "Point your app or curl at the base URL above"
            } else {
                "Start the server to serve the collection"
            },
        );
        return;
    }
    if ui
        .button(format!("{}  Clear log", icons::ICON_DELETE_SWEEP.codepoint))
        .clicked()
    {
        actions.push(Action::ClearLog);
    }
    let muted = style::tone_color(ui.ctx(), Tone::Muted);
    egui::Grid::new("mock_log")
        .striped(true)
        .num_columns(6)
        .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
        .show(ui, |ui| {
            for hit in log.iter().rev() {
                ui.label(egui::RichText::new(hit.at.format("%H:%M:%S").to_string()).color(muted));
                ui.monospace(format!("{} {}", hit.method, hit.path));
                style::pill(
                    ui,
                    None,
                    &hit.status.to_string(),
                    crate::http_client_widgets::status_color(ui.ctx(), hit.status),
                );
                ui.label(hit.matched.as_deref().unwrap_or("no route"));
                ui.label(hit.example.as_deref().unwrap_or(""));
                ui.label(egui::RichText::new(format!("{} ms", hit.millis)).color(muted));
                ui.end_row();
            }
        });
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn apply_action(t: &mut Tabular, idx: usize, ws_id: &str, action: Action) {
    match action {
        Action::Start => {
            start_server(t, idx);
        }
        Action::Stop => stop_server(t, ws_id),
        Action::UpdateOptions => {
            // CORS/jeda diterapkan langsung tanpa memutus listener.
            if let (Some(handle), Some(state)) = (
                t.mock_servers.get(ws_id),
                t.query_tabs
                    .get(idx)
                    .and_then(|tab| tab.mock_server_state.as_ref()),
            ) {
                handle.update_options(state.options());
            }
        }
        Action::ClearLog => {
            if let Some(h) = t.mock_servers.get(ws_id) {
                h.clear_log();
            }
        }
        Action::SetDefault(req_id, ex_id) => edit_examples(t, ws_id, &req_id, |examples| {
            for e in examples.iter_mut() {
                e.is_default = e.id == ex_id;
            }
        }),
        Action::DeleteExample(req_id, ex_id) => edit_examples(t, ws_id, &req_id, |examples| {
            examples.retain(|e| e.id != ex_id);
        }),
    }
}

/// Ubah contoh satu request lalu simpan collection. Gagal simpan: collection
/// di memori dimuat ulang dari disk supaya tidak tampak tersimpan.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn edit_examples(
    t: &mut Tabular,
    ws_id: &str,
    req_id: &str,
    edit: impl FnOnce(&mut Vec<crate::http_collection::SavedExample>),
) {
    let Some(ws) = t.yaak_workspaces.iter_mut().find(|w| w.id == ws_id) else {
        return;
    };
    let Some(req) = find_request_mut(ws, req_id) else {
        t.toasts.error("Request not found");
        return;
    };
    edit(&mut req.examples);
    let ws = ws.clone();
    match crate::http_collection::save_workspaces(std::slice::from_ref(&ws)) {
        Ok(()) => {
            if t.sync_account.is_some() {
                t.sync_trigger_http = true;
            }
        }
        Err(e) => {
            t.toasts.error(e);
            t.yaak_workspaces = crate::http_collection::load_workspaces();
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn find_request_mut<'a>(
    ws: &'a mut crate::http_collection::HttpWorkspace,
    req_id: &str,
) -> Option<&'a mut crate::http_collection::SavedRequest> {
    fn in_folders<'a>(
        folders: &'a mut [crate::http_collection::HttpFolder],
        id: &str,
    ) -> Option<&'a mut crate::http_collection::SavedRequest> {
        for f in folders.iter_mut() {
            if let Some(r) = f.requests.iter_mut().find(|r| r.id == id) {
                return Some(r);
            }
            if let Some(r) = in_folders(&mut f.children, id) {
                return Some(r);
            }
        }
        None
    }
    if let Some(i) = ws.requests.iter().position(|r| r.id == req_id) {
        return ws.requests.get_mut(i);
    }
    in_folders(&mut ws.folders, req_id)
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;
    use crate::http_collection::{HttpWorkspace, SavedRequest};

    fn app_with_workspace() -> Tabular {
        let mut t = Tabular::new();
        t.mock_servers.clear();
        t.yaak_workspaces = vec![HttpWorkspace {
            id: "ws_mock".into(),
            name: "Shop".into(),
            requests: vec![SavedRequest {
                id: "r1".into(),
                url: "{{base_url}}/users".into(),
                ..Default::default()
            }],
            ..Default::default()
        }];
        t
    }

    fn mock_tabs(t: &Tabular) -> usize {
        t.query_tabs
            .iter()
            .filter(|q| q.mock_server_state.is_some())
            .count()
    }

    #[test]
    fn opening_twice_reuses_the_tab() {
        let mut t = app_with_workspace();
        assert!(open_for_workspace(&mut t, "ws_mock"));
        let first = t.active_tab_index;
        crate::editor::create_new_tab(&mut t, "Other".into(), String::new());
        assert!(open_for_workspace(&mut t, "ws_mock"));
        assert_eq!(t.active_tab_index, first);
        assert_eq!(mock_tabs(&t), 1);
        assert!(!open_for_workspace(&mut t, "missing"));
        // Tidak pernah mulai otomatis.
        assert!(t.mock_servers.is_empty());
    }

    #[test]
    fn closing_the_tab_stops_the_server() {
        let mut t = app_with_workspace();
        crate::editor::create_new_tab(&mut t, "Keep".into(), String::new());
        assert!(open_for_workspace(&mut t, "ws_mock"));
        let idx = t.active_tab_index;
        t.query_tabs[idx]
            .mock_server_state
            .as_mut()
            .expect("state")
            .port = 0;
        assert!(start_server(&mut t, idx));
        let addr = t.mock_servers.get("ws_mock").expect("running").addr;
        assert!(std::net::TcpStream::connect(addr).is_ok());
        crate::editor::close_tab(&mut t, idx);
        assert!(t.mock_servers.is_empty());
        assert_eq!(mock_tabs(&t), 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::net::TcpListener::bind(addr).is_err() {
            assert!(Instant::now() < deadline, "port still taken after close");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn port_in_use_is_shown_in_the_tab() {
        let mut t = app_with_workspace();
        let busy = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = busy.local_addr().expect("addr").port();
        assert!(open_for_workspace(&mut t, "ws_mock"));
        let idx = t.active_tab_index;
        t.query_tabs[idx]
            .mock_server_state
            .as_mut()
            .expect("state")
            .port = port;
        assert!(!start_server(&mut t, idx));
        let state = t.query_tabs[idx].mock_server_state.as_ref().expect("state");
        assert_eq!(
            state.error.as_deref(),
            Some(format!("Port {port} is in use. Pick another port.").as_str())
        );
        assert!(t.mock_servers.is_empty());
    }
}
