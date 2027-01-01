//! Penyimpanan dan pemulihan sesi editor ("hot exit").
//!
//! Tab query (termasuk draft yang belum disimpan) dan ukuran window disimpan
//! berkala ke `<data_dir>/session.json`, lalu dipulihkan saat aplikasi dibuka
//! lagi. Modul ini juga menangani konfirmasi saat menutup tab yang punya
//! perubahan belum disimpan dan saat keluar aplikasi.

use crate::window_egui::style::WindowFit as _;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::{editor, window_egui::Tabular};

/// Versi format file sesi; naikkan jika struktur berubah tidak kompatibel.
/// Versi 2 menambah `SessionTab::kind`; file versi 1 tetap dibaca.
/// `SessionSnapshot::split` ditambahkan tanpa menaikkan versi: field opsional
/// itu diabaikan rilis lama, sedangkan versi 3 membuat rilis lama membuang
/// seluruh sesi (`parse_session` hanya menerima `1..=SESSION_VERSION`).
const SESSION_VERSION: u32 = 2;
/// Jeda minimum antar pengecekan perubahan sesi.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);
/// Batas ukuran konten per tab yang disimpan (draft raksasa dilewati).
const MAX_TAB_CONTENT_BYTES: usize = 5 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SessionTab {
    pub title: String,
    pub content: String,
    pub file_path: Option<String>,
    pub connection_id: Option<i64>,
    pub database_name: Option<String>,
    pub is_pinned: bool,
    pub is_modified: bool,
    /// Tab File Viewer: dibuka ulang dari `file_path`, isinya tidak disimpan.
    #[serde(default)]
    pub viewer: bool,
    /// Jenis tab khusus. `None` = tab query (atau File Viewer bila `viewer`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SessionTabKind>,
    /// Baris awal region yang terlipat (tab query saja).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folded_lines: Vec<usize>,
    /// Bookmark baris editor (0-based, tab query saja).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<usize>,
}

/// Cukup data untuk membuka ulang tab khusus lewat pembuka yang sudah ada.
/// Tidak pernah memuat `ConnectionConfig` atau kredensial.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionTabKind {
    /// Tab HTTP milik koneksi API; state-nya sudah disimpan `save_http_state`.
    HttpConnection {
        connection_id: i64,
    },
    /// Tab HTTP lepas: state tanpa kredensial dan tanpa response (JSON
    /// `HttpClientState`, disimpan sebagai `Value` agar perubahan struct
    /// tidak membuat file sesi lama gagal dibaca).
    HttpDraft {
        state: serde_json::Value,
        had_secrets: bool,
        /// Tautan ke request koleksi asal. Field ini `serde(skip)` di
        /// `HttpClientState`, jadi disimpan terpisah.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saved_request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saved_workspace_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saved_folder_id: Option<String>,
    },
    Redis {
        connection_id: i64,
    },
    Diagram {
        connection_id: i64,
        database: String,
        focus_table: Option<String>,
    },
    DbaMonitor {
        connection_id: i64,
        tab: crate::models::enums::DbaMonitorTab,
    },
    UserManager {
        connection_id: i64,
        tab: crate::user_manager::UserManagerTab,
    },
    GitGraph {
        repo_key: String,
    },
    Compare {
        saved_id: i64,
    },
    IntegrationTest {
        suite_id: String,
    },
    SecurityAudit {
        project_id: String,
    },
    ProjectHome {
        project_id: String,
    },
    /// Tab Migrations: project dan koneksi terpilih, tanpa status.
    Migrations {
        project_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        connection_id: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        database: Option<String>,
    },
    /// Tab Schema Compare: kedua sisi (id koneksi + nama) dan opsinya, tanpa hasil.
    SchemaCompare {
        source: crate::window_egui::schema_compare_ui::CompareSide,
        target: crate::window_egui::schema_compare_ui::CompareSide,
        #[serde(default)]
        options: crate::schema_compare::SchemaCompareOptions,
        #[serde(default)]
        script_opts: crate::schema_compare::ScriptOptions,
    },
    /// Tab Dev Toolbox: hanya alat yang terbuka, tidak pernah inputnya
    /// (token, kunci HMAC, password).
    DevToolbox {
        tool: String,
    },
    /// Tab Mock Server: hanya collection-nya. Dibuka ulang dalam keadaan
    /// berhenti; port, akses jaringan, dan log tidak disimpan.
    MockServer {
        workspace_id: String,
    },
    /// Tab log viewer untuk file: hanya path; stream (log container) tidak
    /// disimpan.
    LogViewer {
        path: String,
    },
    /// Tab Environments Matrix: hanya project-nya; tidak ada nilai.
    EnvMatrix {
        project_id: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct WindowGeometry {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SessionSnapshot {
    pub version: u32,
    pub active_index: usize,
    pub tabs: Vec<SessionTab>,
    pub window: Option<WindowGeometry>,
    /// Split view: tab panel kanan dirujuk lewat index di `tabs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<SessionSplit>,
}

/// Tata letak split yang disimpan di sesi.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SessionSplit {
    pub secondary_index: usize,
    #[serde(default)]
    pub focus_secondary: bool,
    #[serde(default = "default_split_ratio")]
    pub ratio: f32,
}

fn default_split_ratio() -> f32 {
    crate::window_egui::split_view::DEFAULT_RATIO
}

/// Id tab panel kanan yang masih valid (lihat `split_view::resolve_secondary`).
fn live_secondary_id(tabular: &Tabular) -> Option<usize> {
    let split = tabular.split.as_ref()?;
    crate::window_egui::split_view::resolve_secondary(
        &tabular.query_tabs,
        tabular.active_tab_index,
        split,
    )
    .map(|_| split.secondary_tab_id)
}

/// Aksi tutup tab yang menunggu konfirmasi user. Tab dirujuk lewat
/// `QueryTab::id` agar tetap valid walaupun urutan tab berubah.
#[derive(Clone, Debug)]
pub enum PendingTabClose {
    Single { tab_id: usize },
    Others { keep_tab_id: usize },
    ToTheRight { from_tab_id: usize },
}

fn session_path() -> PathBuf {
    crate::config::get_data_dir().join("session.json")
}

/// Tab editor SQL biasa (bukan tab khusus dan bukan hasil browse tabel).
pub(crate) fn is_plain_query_tab(tab: &crate::ui_models::QueryTab) -> bool {
    tab.http_client_state.is_none()
        && tab.dba_monitor_state.is_none()
        && tab.user_manager_state.is_none()
        && tab.redis_browser_state.is_none()
        && tab.diagram_state.is_none()
        && tab.git_state.is_none()
        && tab.compare_state.is_none()
        && tab.schema_compare_state.is_none()
        && tab.integration_test_state.is_none()
        && tab.file_viewer_state.is_none()
        && tab.security_audit_state.is_none()
        && tab.project_home_state.is_none()
        && tab.migrations_state.is_none()
        && tab.dev_toolbox_state.is_none()
        && tab.mock_server_state.is_none()
        && tab.log_viewer_state.is_none()
        && tab.env_matrix_state.is_none()
        && tab.redis_pubsub_state.is_none()
        && tab.welcome_state.is_none()
        && !tab.is_table_browse_mode
}

/// Konten terbaru sebuah tab. Untuk tab aktif, teks editor adalah sumber
/// kebenaran karena `tab.content` baru disinkronkan saat pindah tab.
fn current_content(tabular: &Tabular, index: usize) -> &str {
    if index == tabular.active_tab_index {
        &tabular.editor.text
    } else {
        &tabular.query_tabs[index].content
    }
}

/// Lipatan terbaru sebuah tab (tab aktif memakai salinan di `Tabular`).
fn tab_folds(tabular: &Tabular, index: usize) -> &crate::editor_folding::FoldState {
    if index == tabular.active_tab_index {
        &tabular.editor_folds
    } else {
        &tabular.query_tabs[index].folds
    }
}

/// Bookmark terbaru sebuah tab (tab aktif memakai salinan di `Tabular`).
fn tab_bookmarks(tabular: &Tabular, index: usize) -> &std::collections::BTreeSet<usize> {
    if index == tabular.active_tab_index {
        &tabular.editor_bookmarks
    } else {
        &tabular.query_tabs[index].bookmarks
    }
}

/// True jika tab punya perubahan yang akan hilang bila ditutup.
pub fn tab_has_unsaved_changes(tabular: &Tabular, index: usize) -> bool {
    let Some(tab) = tabular.query_tabs.get(index) else {
        return false;
    };
    // Pilihan editor konflik yang belum disimpan hilang saat tab ditutup.
    if crate::window_egui::git_jobs::conflict_tab_dirty(tab) {
        return true;
    }
    if let Some(viewer) = &tab.file_viewer_state {
        return viewer.is_modified();
    }
    if !is_plain_query_tab(tab) || current_content(tabular, index).trim().is_empty() {
        return false;
    }
    let editor_diverged = index == tabular.active_tab_index
        && strip_tabular_headers(&tab.content) != strip_tabular_headers(&tabular.editor.text);
    tab.is_modified || editor_diverged
}

/// Isi query tanpa baris metadata `-- tabular:`. Saat save, header itu
/// disisipkan ke `tab.content` tetapi tidak ke teks editor, jadi keduanya
/// harus dibandingkan tanpa header agar tab yang sudah disimpan tidak
/// dianggap berubah.
fn strip_tabular_headers(content: &str) -> String {
    content
        .lines()
        .filter(|l| !l.trim_start().starts_with("-- tabular:"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_start_matches('\n')
        .to_string()
}

/// Salinan state HTTP tanpa kredensial dan tanpa response, untuk sesi.
/// Nilai kedua `true` bila ada kredensial yang dibuang.
pub(crate) fn redact_http_state(
    state: &crate::models::structs::HttpClientState,
) -> (crate::models::structs::HttpClientState, bool) {
    let mut out = state.clone();
    let mut had_secrets = false;
    for field in [
        &mut out.bearer_token,
        &mut out.basic_pass,
        &mut out.api_key_value,
    ] {
        had_secrets |= !field.is_empty();
        field.clear();
    }
    for (_, value) in out.auth.secret_fields_mut() {
        had_secrets |= !value.is_empty();
        value.clear();
    }
    out.response_status = None;
    out.response_status_text.clear();
    out.response_body.clear();
    out.response_headers.clear();
    out.response_time_ms = None;
    out.response_size_bytes = None;
    out.response_error = None;
    out.is_loading = false;
    // Koneksi dan log stream tidak ikut sesi.
    out.stream = Default::default();
    (out, had_secrets)
}

/// Jenis tab khusus untuk sesi. `Err(())` = tab khusus yang tidak dipulihkan
/// (browse tabel, diff/commit/MR Git, compare yang belum disimpan).
fn tab_kind(tab: &crate::ui_models::QueryTab) -> Result<Option<SessionTabKind>, ()> {
    use crate::window_egui::git_jobs::GitView;
    // Tab Welcome dibuka ulang oleh aturan startup, bukan dari sesi.
    if tab.welcome_state.is_some() {
        return Err(());
    }
    // Pub/Sub Monitor tidak dipulihkan: langganan tidak pernah dibuka otomatis.
    if tab.redis_pubsub_state.is_some() {
        return Err(());
    }
    if let Some(state) = &tab.http_client_state {
        return Ok(Some(match tab.connection_id {
            Some(connection_id) => SessionTabKind::HttpConnection { connection_id },
            None => {
                let (redacted, had_secrets) = redact_http_state(state);
                SessionTabKind::HttpDraft {
                    state: serde_json::to_value(&redacted).map_err(|_| ())?,
                    had_secrets,
                    saved_request_id: state.saved_request_id.clone(),
                    saved_workspace_id: state.saved_workspace_id.clone(),
                    saved_folder_id: state.saved_folder_id.clone(),
                }
            }
        }));
    }
    let conn = tab.connection_id;
    if tab.redis_browser_state.is_some() {
        return conn
            .map(|connection_id| Some(SessionTabKind::Redis { connection_id }))
            .ok_or(());
    }
    if let Some(diagram) = &tab.diagram_state {
        // Tab subset "<tabel> + related" dikenali dari `focus_origin`; subset
        // lain (group, endpoint) tidak dipulihkan. `focus_table` hanya mode
        // sorot sementara di diagram penuh.
        let focus_table = match (&diagram.scoped_to, &diagram.focus_origin) {
            (None, _) => None,
            (Some(_), Some(origin)) => Some(origin.clone()),
            (Some(_), None) => return Err(()),
        };
        return match (conn, &tab.database_name) {
            (Some(connection_id), Some(database)) => Ok(Some(SessionTabKind::Diagram {
                connection_id,
                database: database.clone(),
                focus_table,
            })),
            _ => Err(()),
        };
    }
    if let Some(monitor) = &tab.dba_monitor_state {
        return conn
            .map(|connection_id| {
                Some(SessionTabKind::DbaMonitor {
                    connection_id,
                    tab: monitor.selected_tab,
                })
            })
            .ok_or(());
    }
    if let Some(users) = &tab.user_manager_state {
        return conn
            .map(|connection_id| {
                Some(SessionTabKind::UserManager {
                    connection_id,
                    tab: users.selected_tab,
                })
            })
            .ok_or(());
    }
    if let Some(git) = &tab.git_state {
        return match &git.view {
            GitView::Graph { key, .. } => Ok(Some(SessionTabKind::GitGraph {
                repo_key: key.clone(),
            })),
            _ => Err(()),
        };
    }
    if let Some(compare) = &tab.compare_state {
        return compare
            .saved_id
            .map(|saved_id| Some(SessionTabKind::Compare { saved_id }))
            .ok_or(());
    }
    if let Some(sc) = &tab.schema_compare_state {
        return Ok(Some(SessionTabKind::SchemaCompare {
            source: sc.source.clone(),
            target: sc.target.clone(),
            options: sc.options.clone(),
            script_opts: sc.script_opts.clone(),
        }));
    }
    if let Some(test) = &tab.integration_test_state {
        return Ok(Some(SessionTabKind::IntegrationTest {
            suite_id: test.suite_id().to_string(),
        }));
    }
    if let Some(audit) = &tab.security_audit_state {
        return Ok(Some(SessionTabKind::SecurityAudit {
            project_id: audit.project_id.clone(),
        }));
    }
    if let Some(home) = &tab.project_home_state {
        return Ok(Some(SessionTabKind::ProjectHome {
            project_id: home.project_id.clone(),
        }));
    }
    if let Some(m) = &tab.migrations_state {
        return Ok(Some(SessionTabKind::Migrations {
            project_id: m.project_id.clone(),
            connection_id: m.connection_id,
            database: m.database.clone(),
        }));
    }
    // Hanya alat yang terbuka; input (token, kunci) tidak pernah ke sesi.
    if let Some(toolbox) = &tab.dev_toolbox_state {
        return Ok(Some(SessionTabKind::DevToolbox {
            tool: toolbox.tool.key().to_string(),
        }));
    }
    if let Some(mock) = &tab.mock_server_state {
        return Ok(Some(SessionTabKind::MockServer {
            workspace_id: mock.workspace_id.clone(),
        }));
    }
    if let Some(m) = &tab.env_matrix_state {
        return Ok(Some(SessionTabKind::EnvMatrix {
            project_id: m.project_id.clone(),
        }));
    }
    if let Some(logs) = &tab.log_viewer_state {
        return match logs.file_path() {
            Some(p) => Ok(Some(SessionTabKind::LogViewer {
                path: p.to_string_lossy().to_string(),
            })),
            None => Err(()),
        };
    }
    if tab.is_table_browse_mode {
        return Err(());
    }
    Ok(None)
}

/// Deskripsi satu tab untuk sesi; sumber tunggal untuk `snapshot` dan
/// `live_fingerprint`. `with_content = false` membiarkan `content` kosong
/// agar sidik tidak menyalin draft besar (kontennya di-hash terpisah).
fn session_tab(tabular: &Tabular, index: usize, with_content: bool) -> Option<SessionTab> {
    let tab = tabular.query_tabs.get(index)?;
    if let Some(viewer) = &tab.file_viewer_state {
        return Some(SessionTab {
            title: tab.title.clone(),
            content: String::new(),
            file_path: Some(viewer.path.to_string_lossy().to_string()),
            connection_id: None,
            database_name: None,
            is_pinned: tab.is_pinned,
            is_modified: false,
            viewer: true,
            kind: None,
            folded_lines: Vec::new(),
            bookmarks: Vec::new(),
        });
    }
    let kind = tab_kind(tab).ok()?;
    if kind.is_some() {
        return Some(SessionTab {
            title: tab.title.clone(),
            content: String::new(),
            file_path: None,
            connection_id: tab.connection_id,
            database_name: tab.database_name.clone(),
            is_pinned: tab.is_pinned,
            is_modified: false,
            viewer: false,
            kind,
            folded_lines: Vec::new(),
            bookmarks: Vec::new(),
        });
    }
    let content = current_content(tabular, index);
    if content.len() > MAX_TAB_CONTENT_BYTES {
        return None;
    }
    Some(SessionTab {
        title: tab.title.clone(),
        content: if with_content {
            content.to_string()
        } else {
            String::new()
        },
        file_path: tab.file_path.clone(),
        connection_id: tab.connection_id,
        database_name: tab.database_name.clone(),
        is_pinned: tab.is_pinned,
        is_modified: tab_has_unsaved_changes(tabular, index),
        viewer: false,
        kind: None,
        folded_lines: tab_folds(tabular, index).folded_lines(),
        bookmarks: tab_bookmarks(tabular, index).iter().copied().collect(),
    })
}

fn snapshot(tabular: &Tabular, window: Option<WindowGeometry>) -> SessionSnapshot {
    let mut tabs = Vec::new();
    let mut active_index = 0;
    let secondary_id = live_secondary_id(tabular);
    let mut split = None;
    for index in 0..tabular.query_tabs.len() {
        let Some(tab) = session_tab(tabular, index, true) else {
            continue;
        };
        if index == tabular.active_tab_index {
            active_index = tabs.len();
        }
        if Some(tabular.query_tabs[index].id) == secondary_id
            && let Some(view) = tabular.split.as_ref()
        {
            split = Some(SessionSplit {
                secondary_index: tabs.len(),
                focus_secondary: view.focus == crate::window_egui::split_view::SplitPane::Secondary,
                ratio: view.ratio,
            });
        }
        tabs.push(tab);
    }
    SessionSnapshot {
        version: SESSION_VERSION,
        active_index,
        tabs,
        window,
        split,
    }
}

/// Sidik sesi langsung dari state. Isi query di-hash lewat referensi, jadi
/// salinan snapshot (bisa puluhan MB untuk banyak tab besar) hanya dibuat
/// bila ada perubahan.
fn live_fingerprint(tabular: &Tabular, window: Option<WindowGeometry>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut active_index = 0usize;
    let mut count = 0usize;
    let secondary_id = live_secondary_id(tabular);
    let mut split_key = None;
    for index in 0..tabular.query_tabs.len() {
        let Some(tab) = session_tab(tabular, index, false) else {
            continue;
        };
        if index == tabular.active_tab_index {
            active_index = count;
        }
        if Some(tabular.query_tabs[index].id) == secondary_id
            && let Some(view) = tabular.split.as_ref()
        {
            split_key = Some((
                count,
                view.focus == crate::window_egui::split_view::SplitPane::Secondary,
                (view.ratio * 100.0) as i32,
            ));
        }
        count += 1;
        serde_json::to_string(&tab)
            .unwrap_or_default()
            .hash(&mut hasher);
        if !tab.viewer && tab.kind.is_none() {
            current_content(tabular, index).hash(&mut hasher);
        }
    }
    active_index.hash(&mut hasher);
    split_key.hash(&mut hasher);
    if let Some(w) = window {
        (w.width as i32, w.height as i32, w.maximized).hash(&mut hasher);
    }
    hasher.finish()
}

/// Sidik dari snapshot yang sudah jadi (dipakai test serialisasi).
#[cfg(test)]
fn fingerprint(snapshot: &SessionSnapshot) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(snapshot)
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}

fn write_atomically(path: &std::path::Path, json: &str) -> std::io::Result<()> {
    crate::directory::write_file_atomically(path, json.as_bytes())
}

/// Thread penulis tunggal: menerima JSON terbaru dan hanya menulis versi
/// paling akhir, sehingga penulisan tidak pernah terjadi di thread UI dan
/// urutan tulis selalu benar.
fn writer() -> &'static std::sync::mpsc::Sender<String> {
    static WRITER: OnceLock<std::sync::mpsc::Sender<String>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::Builder::new()
            .name("session-writer".into())
            .spawn(move || {
                while let Ok(mut json) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        json = newer;
                    }
                    if let Err(e) = write_atomically(&session_path(), &json) {
                        log::warn!("Failed to save session: {}", e);
                    }
                }
            })
            .ok();
        tx
    })
}

fn window_geometry(ctx: &egui::Context) -> Option<WindowGeometry> {
    ctx.input(|i| {
        let viewport = i.viewport();
        let rect = viewport.inner_rect?;
        Some(WindowGeometry {
            width: rect.width(),
            height: rect.height(),
            maximized: viewport.maximized.unwrap_or(false),
        })
    })
}

/// Dipanggil setiap frame. Menyimpan sesi (di thread latar) jika ada
/// perubahan sejak penyimpanan terakhir.
pub fn tick(tabular: &mut Tabular, ctx: &egui::Context) {
    if !tabular.restore_session || !tabular.session_restore_done {
        return;
    }
    // iPadOS boleh mematikan aplikasi kapan saja di latar belakang: simpan sekarang dan
    // tunggu sampai tertulis.
    #[cfg(target_os = "ios")]
    if crate::platform_ios::take_flush_request() {
        save_now(tabular, Some(ctx));
        crate::platform_ios::flush_finished();
        tabular.session_last_check = None;
        return;
    }
    let now = Instant::now();
    if let Some(wait) = tabular
        .session_last_check
        .and_then(|last| SAVE_INTERVAL.checked_sub(now.duration_since(last)))
        .filter(|wait| !wait.is_zero())
    {
        // Ketikan terakhir sebelum diam juga harus tersimpan; tanpa input tidak ada
        // frame berikutnya yang memeriksanya.
        if ctx.input(|i| !i.events.is_empty()) {
            ctx.request_repaint_after(wait);
        }
        return;
    }
    tabular.session_last_check = Some(now);
    let window = window_geometry(ctx);
    let fp = live_fingerprint(tabular, window);
    if tabular.session_last_fingerprint == Some(fp) {
        return;
    }
    let snap = snapshot(tabular, window);
    if let Ok(json) = serde_json::to_string(&snap) {
        let _ = writer().send(json);
        tabular.session_last_fingerprint = Some(fp);
    }
}

/// Simpan sesi secara sinkron (dipakai saat aplikasi akan ditutup).
pub fn save_now(tabular: &Tabular, ctx: Option<&egui::Context>) {
    if !tabular.restore_session {
        let _ = std::fs::remove_file(session_path());
        return;
    }
    // Tanpa context (mis. dari on_exit) pertahankan ukuran window yang tersimpan.
    let window = ctx
        .and_then(window_geometry)
        .or_else(|| load().and_then(|s| s.window));
    let snap = snapshot(tabular, window);
    match serde_json::to_string(&snap) {
        Ok(json) => {
            if let Err(e) = write_atomically(&session_path(), &json) {
                log::warn!("Failed to save session on exit: {}", e);
            }
        }
        Err(e) => log::warn!("Failed to serialize session: {}", e),
    }
}

fn load() -> Option<SessionSnapshot> {
    let content = std::fs::read_to_string(session_path()).ok()?;
    parse_session(&content)
}

/// Bagian murni `load`: versi 1 dan 2 diterima, versi lain diabaikan.
fn parse_session(content: &str) -> Option<SessionSnapshot> {
    match serde_json::from_str::<SessionSnapshot>(content) {
        Ok(snap) if (1..=SESSION_VERSION).contains(&snap.version) => Some(snap),
        Ok(_) => None,
        Err(e) => {
            log::warn!("Ignoring unreadable session file: {}", e);
            None
        }
    }
}

/// Ukuran window dari sesi sebelumnya, untuk `NativeOptions` saat startup.
/// Hanya ukuran yang dipulihkan (bukan posisi) agar window tidak muncul di
/// luar layar ketika konfigurasi monitor berubah.
pub fn saved_window_geometry() -> Option<WindowGeometry> {
    load()?.window.filter(|w| {
        w.width.is_finite() && w.height.is_finite() && w.width >= 400.0 && w.height >= 300.0
    })
}

/// Pulihkan tab dari sesi sebelumnya. Hanya dijalankan sekali, dan hanya jika
/// user belum mulai bekerja di tab awal yang kosong.
pub fn restore_on_startup(tabular: &mut Tabular, ctx: &egui::Context) {
    if tabular.session_restore_done {
        return;
    }
    // Tunggu koneksi dan koleksi HTTP selesai dimuat di latar; tanpa itu
    // semua tab koneksi dianggap hilang dan sesi tertimpa tanpa tab tersebut.
    if tabular.db_init_receiver.is_some() || tabular.workspaces_load_receiver.is_some() {
        return;
    }
    tabular.session_restore_done = true;
    if !tabular.restore_session {
        return;
    }
    let Some(snap) = load() else {
        return;
    };
    if snap.tabs.is_empty() {
        return;
    }
    if !is_untouched_start(tabular) {
        return;
    }
    tabular.query_tabs.clear();
    tabular.active_tab_index = 0;
    restore_tabs(tabular, ctx, &snap);
}

/// Pasang split hasil sesi hanya bila tab kanannya masih valid.
fn restore_split(tabular: &mut Tabular, saved: Option<&SessionSplit>, target: Option<usize>) {
    use crate::window_egui::split_view::{self, SplitPane, SplitView};
    let Some(saved) = saved else {
        return;
    };
    let view = target.map(|secondary_tab_id| SplitView {
        secondary_tab_id,
        focus: if saved.focus_secondary {
            SplitPane::Secondary
        } else {
            SplitPane::Primary
        },
        ratio: split_view::clamp_ratio(saved.ratio),
    });
    match view {
        Some(view)
            if split_view::resolve_secondary(
                &tabular.query_tabs,
                tabular.active_tab_index,
                &view,
            )
            .is_some() =>
        {
            tabular.split = Some(view);
        }
        _ => log::debug!("[SESSION] split target not restored"),
    }
}

/// Hanya ada satu tab query kosong bawaan startup (belum disentuh pengguna).
pub(crate) fn is_untouched_start(tabular: &Tabular) -> bool {
    tabular.query_tabs.len() == 1
        && tabular.editor.text.trim().is_empty()
        && is_plain_query_tab(&tabular.query_tabs[0])
        && tabular.query_tabs[0].file_path.is_none()
}

/// Buka ulang semua tab `snap` (dipanggil dengan daftar tab kosong).
fn restore_tabs(tabular: &mut Tabular, ctx: &egui::Context, snap: &SessionSnapshot) {
    let mut restored_drafts = 0;
    let mut skipped: Vec<String> = Vec::new();
    let mut lost_credentials = false;
    // Index tab sesi -> index tab yang benar-benar dibuat, untuk tab aktif.
    let mut active_target = None;
    // Id tab panel kanan bila tab sesi `split.secondary_index` berhasil dibuka.
    let mut secondary_target = None;
    for (i, saved) in snap.tabs.iter().enumerate() {
        let before = tabular.query_tabs.len();
        let opened = match &saved.kind {
            Some(_) => {
                if !restore_tab(tabular, ctx, saved, &mut skipped) {
                    continue;
                }
                if let Some(SessionTabKind::HttpDraft {
                    had_secrets: true, ..
                }) = &saved.kind
                    && let Some(state) = tabular
                        .query_tabs
                        .get(tabular.active_tab_index)
                        .and_then(|t| t.http_client_state.as_ref())
                    && !redact_http_state(state).1
                {
                    lost_credentials = true;
                }
                true
            }
            None if saved.viewer => {
                // File yang sudah tidak ada dilewati diam-diam.
                if let Some(path) = saved.file_path.as_deref().map(std::path::Path::new)
                    && path.is_file()
                {
                    crate::window_egui::file_viewer_ui::open_path(tabular, path);
                }
                tabular.query_tabs.len() > before
            }
            None => {
                if restore_query_tab(tabular, saved) {
                    restored_drafts += 1;
                }
                true
            }
        };
        if opened {
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                tab.is_pinned = saved.is_pinned;
            }
            if i == snap.active_index {
                active_target = Some(tabular.active_tab_index);
            }
            if snap.split.as_ref().is_some_and(|s| s.secondary_index == i) {
                secondary_target = tabular
                    .query_tabs
                    .get(tabular.active_tab_index)
                    .map(|t| t.id);
            }
        }
    }
    if tabular.query_tabs.is_empty() {
        editor::create_new_tab(tabular, "Untitled Query".to_string(), String::new());
    } else {
        let target = active_target
            .unwrap_or(tabular.active_tab_index)
            .min(tabular.query_tabs.len() - 1);
        if target != tabular.active_tab_index {
            // Teks editor identik dengan konten tab aktif, jadi switch_to_tab
            // tidak mengubah status modified yang dipulihkan dari sesi.
            editor::switch_to_tab(tabular, target);
        }
    }
    restore_split(tabular, snap.split.as_ref(), secondary_target);
    tabular.current_connection_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id);
    if restored_drafts > 0 {
        tabular.toasts.info(format!(
            "Restored {} tab(s) from your last session, including {} unsaved draft(s).",
            tabular.query_tabs.len(),
            restored_drafts
        ));
    }
    if !skipped.is_empty() {
        let mut names: Vec<String> = skipped.iter().take(5).cloned().collect();
        if skipped.len() > 5 {
            names.push("…".to_string());
        }
        tabular.toasts.warning(format!(
            "Could not reopen {} tab(s) from your last session: {}",
            skipped.len(),
            names.join(", ")
        ));
    }
    if lost_credentials {
        tabular.toasts.info(
            "Credentials in restored HTTP drafts were not saved; enter them again.".to_string(),
        );
    }
}

/// Buka ulang tab query/draft. `true` bila yang dipulihkan adalah draft
/// yang belum disimpan.
fn restore_query_tab(tabular: &mut Tabular, saved: &SessionTab) -> bool {
    // File yang tidak diubah dibaca ulang dari disk supaya perubahan dari
    // luar aplikasi ikut terlihat; jika file hilang, konten sesi dipakai.
    let (content, is_modified) = match (&saved.file_path, saved.is_modified) {
        (Some(path), false) => match std::fs::read_to_string(path) {
            Ok(disk) => (disk, false),
            Err(_) => (saved.content.clone(), true),
        },
        _ => (saved.content.clone(), saved.is_modified),
    };
    editor::create_new_tab_with_connection_and_database(
        tabular,
        saved.title.clone(),
        content,
        saved.connection_id,
        saved.database_name.clone(),
    );
    if let Some(tab) = tabular.query_tabs.last_mut() {
        tab.file_path = saved.file_path.clone();
        tab.is_saved = saved.file_path.is_some() && !is_modified;
        tab.is_modified = is_modified;
    }
    apply_saved_editor_marks(tabular, saved);
    is_modified
}

/// Pulihkan lipatan dan bookmark ke tab yang baru dibuat. Tab yang aktif
/// memakai salinan di `Tabular`, tab lain menyimpannya di `QueryTab`.
/// Lipatan yang tidak cocok lagi dengan teks dipangkas saat render.
fn apply_saved_editor_marks(tabular: &mut Tabular, saved: &SessionTab) {
    let Some(index) = tabular.query_tabs.len().checked_sub(1) else {
        return;
    };
    let folds = crate::editor_folding::FoldState::restore(&saved.folded_lines);
    let bookmarks: std::collections::BTreeSet<usize> = saved.bookmarks.iter().copied().collect();
    if index == tabular.active_tab_index {
        tabular.editor_folds = folds;
        tabular.editor_bookmarks = bookmarks;
    } else {
        let tab = &mut tabular.query_tabs[index];
        tab.folds = folds;
        tab.bookmarks = bookmarks;
    }
}

/// Salin kredensial dari request koleksi asal draft ke kolom kredensial
/// `state` yang masih kosong (sesi tidak pernah menyimpan kredensial).
fn restore_saved_credentials(
    state: &mut crate::models::structs::HttpClientState,
    workspaces: &[crate::http_collection::HttpWorkspace],
) {
    let Some(req) = state
        .saved_request_id
        .as_deref()
        .and_then(|id| crate::http_collection::find_request(workspaces, id))
    else {
        return;
    };
    let fill = |dst: &mut String, src: &str| {
        if dst.is_empty() {
            *dst = src.to_string();
        }
    };
    fill(&mut state.bearer_token, &req.bearer_token);
    fill(&mut state.basic_pass, &req.basic_pass);
    fill(&mut state.api_key_value, &req.api_key_value);
    let mut source = req.auth.clone();
    let sources: Vec<String> = source
        .secret_fields_mut()
        .into_iter()
        .map(|(_, v)| v.clone())
        .collect();
    for ((_, dst), src) in state.auth.secret_fields_mut().into_iter().zip(sources) {
        fill(dst, &src);
    }
}

/// `true` bila pembuka menambah tab, atau tab aktif sekarang berjenis sama
/// dengan `kind` (pembuka memakai ulang tab kosong awal atau tab yang sudah
/// terbuka).
fn opened_as(t: &Tabular, before: usize, kind: &SessionTabKind) -> bool {
    if t.query_tabs.len() > before {
        return true;
    }
    t.query_tabs
        .get(t.active_tab_index)
        .and_then(|tab| tab_kind(tab).ok().flatten())
        .is_some_and(|active| std::mem::discriminant(&active) == std::mem::discriminant(kind))
}

/// Buka ulang satu tab khusus lewat pembukanya. `false` (dan judul masuk
/// `skipped`) bila targetnya sudah tidak ada.
fn restore_tab(
    t: &mut Tabular,
    ctx: &egui::Context,
    saved: &SessionTab,
    skipped: &mut Vec<String>,
) -> bool {
    use crate::window_egui::{
        git_graph_jobs, git_jobs, integration_test_ui, multi_compare_ui, security_audit_ui,
    };
    let Some(kind) = &saved.kind else {
        return false;
    };
    let has_conn = |t: &Tabular, id: i64| t.connections.iter().any(|c| c.id == Some(id));
    let before = t.query_tabs.len();
    let opened = match kind {
        SessionTabKind::HttpConnection { connection_id }
        | SessionTabKind::Redis { connection_id } => {
            if has_conn(t, *connection_id) {
                t.open_connection_tab(*connection_id);
            }
            opened_as(t, before, kind)
        }
        SessionTabKind::HttpDraft {
            state,
            saved_request_id,
            saved_workspace_id,
            saved_folder_id,
            ..
        } => {
            match serde_json::from_value::<crate::models::structs::HttpClientState>(state.clone()) {
                Ok(mut state) => {
                    state.saved_request_id = saved_request_id.clone();
                    state.saved_workspace_id = saved_workspace_id.clone();
                    state.saved_folder_id = saved_folder_id.clone();
                    restore_saved_credentials(&mut state, &t.yaak_workspaces);
                    editor::create_new_http_tab(t, saved.title.clone(), None);
                    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
                        tab.http_client_state = Some(state);
                    }
                    true
                }
                Err(e) => {
                    log::warn!("[SESSION] unreadable HTTP draft '{}': {}", saved.title, e);
                    false
                }
            }
        }
        SessionTabKind::Diagram {
            connection_id,
            database,
            focus_table,
        } => {
            if has_conn(t, *connection_id) {
                match focus_table {
                    Some(table) => {
                        t.open_table_focus_diagram(*connection_id, database.clone(), table.clone())
                    }
                    None => t.show_database_diagram(*connection_id, database.clone()),
                }
            }
            opened_as(t, before, kind)
        }
        SessionTabKind::DbaMonitor { connection_id, tab } => {
            if has_conn(t, *connection_id) {
                editor::open_dba_monitor_tab(t, *connection_id, *tab);
            }
            opened_as(t, before, kind)
        }
        SessionTabKind::UserManager { connection_id, tab } => {
            if has_conn(t, *connection_id) {
                editor::open_user_manager_tab(t, *connection_id, *tab);
            }
            opened_as(t, before, kind)
        }
        SessionTabKind::GitGraph { repo_key } => {
            if t.git.repos.is_empty() {
                git_jobs::reload_repos(t);
            }
            if t.git.path_of(repo_key).is_some() {
                git_graph_jobs::open_graph(t, repo_key);
            }
            opened_as(t, before, kind)
        }
        SessionTabKind::Compare { saved_id } => {
            if !t.multi_compare.saved_loaded {
                crate::window_egui::multi_compare_jobs::reload_saved(t);
            }
            if t.multi_compare.saved.iter().any(|s| s.id == *saved_id) {
                multi_compare_ui::open_saved(t, *saved_id);
            }
            opened_as(t, before, kind)
        }
        SessionTabKind::IntegrationTest { suite_id } => {
            if crate::http_tests::load_suite(suite_id).is_some() {
                integration_test_ui::open_suite(t, suite_id);
            }
            opened_as(t, before, kind)
        }
        SessionTabKind::SecurityAudit { project_id } => {
            security_audit_ui::open_for_project(t, ctx, project_id) && opened_as(t, before, kind)
        }
        SessionTabKind::ProjectHome { project_id } => {
            crate::window_egui::project_home_ui::open_for_project(t, project_id)
                && opened_as(t, before, kind)
        }
        SessionTabKind::Migrations {
            project_id,
            connection_id,
            database,
        } => {
            crate::window_egui::migrations_ui::open_for(
                t,
                project_id,
                *connection_id,
                database.clone(),
                false,
            ) && opened_as(t, before, kind)
        }
        SessionTabKind::SchemaCompare {
            source,
            target,
            options,
            script_opts,
        } => {
            use crate::window_egui::schema_compare_ui::{
                CompareSide, SchemaCompareTabState, open_with_state,
            };
            // Koneksi yang sudah dihapus dikosongkan; pemilihnya minta pilih ulang.
            let keep = |t: &Tabular, side: &CompareSide| match side.connection_id {
                Some(id) if has_conn(t, id) => side.clone(),
                _ => CompareSide::default(),
            };
            let mut state = SchemaCompareTabState::new(keep(t, source), keep(t, target));
            state.options = options.clone();
            state.script_opts = script_opts.clone();
            open_with_state(t, state);
            opened_as(t, before, kind)
        }
        SessionTabKind::DevToolbox { tool } => {
            crate::window_egui::dev_toolbox_ui::open(
                t,
                crate::window_egui::dev_toolbox_ui::Tool::from_key(tool),
            );
            opened_as(t, before, kind)
        }
        SessionTabKind::MockServer { workspace_id } => {
            // Collection yang sudah dihapus dilewati tanpa toast; server
            // tidak pernah mulai otomatis.
            t.yaak_workspaces.iter().any(|w| &w.id == workspace_id)
                && crate::window_egui::mock_server_ui::open_for_workspace(t, workspace_id)
        }
        SessionTabKind::EnvMatrix { project_id } => {
            crate::window_egui::env_matrix_ui::open_for_project(t, project_id)
                && opened_as(t, before, kind)
        }
        SessionTabKind::LogViewer { path } => {
            // File yang sudah dihapus tidak dibuka ulang (masuk `skipped`).
            let path = std::path::Path::new(path);
            if path.is_file() {
                crate::window_egui::log_viewer_ui::open_file(t, path);
                opened_as(t, before, kind)
            } else {
                false
            }
        }
    };
    if !opened {
        skipped.push(saved.title.clone());
    }
    opened
}

/// Minta penutupan satu tab; tampilkan konfirmasi jika ada perubahan.
pub fn request_close_tab(tabular: &mut Tabular, index: usize) {
    if tab_has_unsaved_changes(tabular, index) {
        tabular.pending_tab_close = Some(PendingTabClose::Single {
            tab_id: tabular.query_tabs[index].id,
        });
    } else {
        editor::close_tab(tabular, index);
    }
}

/// Minta penutupan semua tab lain (kecuali yang di-pin).
pub fn request_close_other_tabs(tabular: &mut Tabular, keep_index: usize) {
    let Some(keep) = tabular.query_tabs.get(keep_index) else {
        return;
    };
    let keep_tab_id = keep.id;
    let affected = (0..tabular.query_tabs.len())
        .filter(|&i| i != keep_index && !tabular.query_tabs[i].is_pinned)
        .any(|i| tab_has_unsaved_changes(tabular, i));
    if affected {
        tabular.pending_tab_close = Some(PendingTabClose::Others { keep_tab_id });
    } else {
        editor::close_other_tabs(tabular, keep_index);
    }
}

/// Minta penutupan tab di sebelah kanan `index` (kecuali yang di-pin).
pub fn request_close_tabs_to_the_right(tabular: &mut Tabular, index: usize) {
    let Some(from) = tabular.query_tabs.get(index) else {
        return;
    };
    let from_tab_id = from.id;
    let affected = (index + 1..tabular.query_tabs.len())
        .filter(|&i| !tabular.query_tabs[i].is_pinned)
        .any(|i| tab_has_unsaved_changes(tabular, i));
    if affected {
        tabular.pending_tab_close = Some(PendingTabClose::ToTheRight { from_tab_id });
    } else {
        editor::close_tabs_to_the_right(tabular, index);
    }
}

fn index_of(tabular: &Tabular, tab_id: usize) -> Option<usize> {
    tabular.query_tabs.iter().position(|t| t.id == tab_id)
}

/// Judul tab yang akan kehilangan perubahan jika aksi dilanjutkan.
fn unsaved_titles(tabular: &Tabular, pending: &PendingTabClose) -> Vec<String> {
    let indices: Vec<usize> = match pending {
        PendingTabClose::Single { tab_id } => index_of(tabular, *tab_id).into_iter().collect(),
        PendingTabClose::Others { keep_tab_id } => {
            let keep = index_of(tabular, *keep_tab_id);
            (0..tabular.query_tabs.len())
                .filter(|&i| Some(i) != keep && !tabular.query_tabs[i].is_pinned)
                .collect()
        }
        PendingTabClose::ToTheRight { from_tab_id } => match index_of(tabular, *from_tab_id) {
            Some(from) => (from + 1..tabular.query_tabs.len())
                .filter(|&i| !tabular.query_tabs[i].is_pinned)
                .collect(),
            None => Vec::new(),
        },
    };
    indices
        .into_iter()
        .filter(|&i| tab_has_unsaved_changes(tabular, i))
        .map(|i| tabular.query_tabs[i].title.clone())
        .collect()
}

/// Dialog konfirmasi untuk `pending_tab_close`.
pub fn render_close_tab_dialog(tabular: &mut Tabular, ctx: &egui::Context) {
    let Some(pending) = tabular.pending_tab_close.clone() else {
        return;
    };
    let titles = unsaved_titles(tabular, &pending);
    // "Save…" menyimpan tab query/file; tab konflik disimpan dari tab itu sendiri.
    let can_save = match pending {
        PendingTabClose::Single { tab_id } => index_of(tabular, tab_id).is_some_and(|i| {
            !crate::window_egui::git_jobs::is_conflict_tab(&tabular.query_tabs[i])
        }),
        _ => false,
    };
    if titles.is_empty() {
        // Perubahan sudah tersimpan atau tab sudah hilang: lanjutkan tanpa bertanya.
        tabular.pending_tab_close = None;
        perform_close(tabular, &pending);
        return;
    }

    enum Choice {
        Discard,
        Save,
        Cancel,
    }
    let mut choice = None;
    let mut close = false;
    crate::window_egui::style::render_modal_backdrop(ctx, "close_tab_confirm", true);
    egui::Window::new("Unsaved Changes")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(380.0)
        .show_fit(ctx, |ui| {
            crate::window_egui::style::render_modal_header(ui, "Unsaved Changes", &mut close);
            ui.add_space(8.0);

            crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                if titles.len() == 1 {
                    ui.label(format!(
                        "“{}” has changes that have not been saved.",
                        titles[0]
                    ));
                } else {
                    ui.label(format!(
                        "{} tabs have changes that have not been saved:",
                        titles.len()
                    ));
                    for title in titles.iter().take(8) {
                        ui.label(egui::RichText::new(format!("• {}", title)).monospace());
                    }
                    if titles.len() > 8 {
                        ui.label(format!("…and {} more", titles.len() - 8));
                    }
                }
            });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let discard = egui::Button::new(
                        egui::RichText::new("Close Without Saving")
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(crate::window_egui::style::theme_danger(ctx));
                    if ui.add(discard).clicked() {
                        choice = Some(Choice::Discard);
                    }
                    if can_save && ui.button("Save…").clicked() {
                        choice = Some(Choice::Save);
                    }
                });
            });
        });

    if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        choice = Some(Choice::Cancel);
    }

    match choice {
        Some(Choice::Discard) => {
            tabular.pending_tab_close = None;
            perform_close(tabular, &pending);
        }
        Some(Choice::Save) => {
            tabular.pending_tab_close = None;
            if let PendingTabClose::Single { tab_id } = pending {
                save_then_close(tabular, tab_id);
            }
        }
        Some(Choice::Cancel) => tabular.pending_tab_close = None,
        None => {}
    }
}

/// "Save…" pada dialog tutup tab: simpan, lalu tutup tabnya. Tab yang belum
/// punya file menunggu dialog Save (`close_tab_after_save`); bila simpan gagal
/// tab tetap terbuka.
fn save_then_close(tabular: &mut Tabular, tab_id: usize) {
    let Some(index) = index_of(tabular, tab_id) else {
        return;
    };
    if index != tabular.active_tab_index {
        editor::switch_to_tab(tabular, index);
    }
    if let Err(e) = editor::save_current_tab(tabular) {
        tabular.toasts.error(format!("Save failed: {}", e));
        return;
    }
    if tabular.show_save_dialog {
        tabular.close_tab_after_save = Some(tab_id);
    } else if !tab_has_unsaved_changes(tabular, index) {
        perform_close(tabular, &PendingTabClose::Single { tab_id });
    }
}

/// Dipanggil setelah dialog Save berhasil: tutup tab yang memintanya.
pub(crate) fn close_tab_after_save(tabular: &mut Tabular) {
    if let Some(tab_id) = tabular.close_tab_after_save.take()
        && let Some(index) = index_of(tabular, tab_id)
        && !tab_has_unsaved_changes(tabular, index)
    {
        perform_close(tabular, &PendingTabClose::Single { tab_id });
    }
}

fn perform_close(tabular: &mut Tabular, pending: &PendingTabClose) {
    match *pending {
        PendingTabClose::Single { tab_id } => {
            if let Some(index) = index_of(tabular, tab_id) {
                // Sudah dikonfirmasi di dialog ini: jangan tanya lagi lewat
                // hook tab konflik di `close_tab`.
                tabular.git.confirmed_close_conflict = Some(tab_id);
                editor::close_tab(tabular, index);
                tabular.git.confirmed_close_conflict = None;
            }
        }
        PendingTabClose::Others { keep_tab_id } => {
            if let Some(index) = index_of(tabular, keep_tab_id) {
                editor::close_other_tabs(tabular, index);
            }
        }
        PendingTabClose::ToTheRight { from_tab_id } => {
            if let Some(index) = index_of(tabular, from_tab_id) {
                editor::close_tabs_to_the_right(tabular, index);
            }
        }
    }
}

/// Tangani permintaan tutup window: batalkan penutupan dan tampilkan
/// konfirmasi jika ada transaksi terbuka atau draft yang akan hilang; jika
/// tidak, simpan sesi dan biarkan aplikasi tertutup.
pub fn handle_close_request(tabular: &mut Tabular, ctx: &egui::Context) {
    if !ctx.input(|i| i.viewport().close_requested()) {
        return;
    }
    if tabular.quit_confirmed {
        save_now(tabular, Some(ctx));
        return;
    }
    let open_transactions = tabular.query_tabs.iter().any(|t| t.tx_active);
    let unsaved_without_restore = !tabular.restore_session
        && (0..tabular.query_tabs.len()).any(|i| tab_has_unsaved_changes(tabular, i));
    // Pilihan konflik tidak ikut dipulihkan sesi: selalu tanya.
    let unsaved_conflicts =
        !crate::window_egui::git_jobs::unsaved_conflict_titles(tabular).is_empty();
    // Query atau simpan grid yang masih berjalan dibatalkan saat keluar.
    let running_jobs = !tabular.jobs.active.is_empty();
    if open_transactions || unsaved_without_restore || unsaved_conflicts || running_jobs {
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        tabular.show_quit_confirm = true;
    } else {
        save_now(tabular, Some(ctx));
    }
}

/// Dialog konfirmasi keluar aplikasi.
pub fn render_quit_dialog(tabular: &mut Tabular, ctx: &egui::Context) {
    if !tabular.show_quit_confirm {
        return;
    }
    let open_transactions: Vec<String> = tabular
        .query_tabs
        .iter()
        .filter(|t| t.tx_active)
        .map(|t| t.title.clone())
        .collect();
    let unsaved = !tabular.restore_session
        && (0..tabular.query_tabs.len()).any(|i| tab_has_unsaved_changes(tabular, i));
    let conflicts = crate::window_egui::git_jobs::unsaved_conflict_titles(tabular);
    let running: Vec<String> = tabular
        .jobs
        .active
        .values()
        .map(|job| job.query_preview.clone())
        .collect();

    let mut quit = false;
    let mut cancel = false;
    crate::window_egui::style::render_modal_backdrop(ctx, "quit_confirm", true);
    egui::Window::new("Quit Tabular?")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(400.0)
        .show_fit(ctx, |ui| {
            crate::window_egui::style::render_modal_header(ui, "Quit Tabular?", &mut cancel);
            ui.add_space(8.0);

            crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                if !open_transactions.is_empty() {
                    ui.label(
                        egui::RichText::new("Uncommitted transactions will be rolled back:")
                            .strong()
                            .color(crate::window_egui::style::theme_danger(ctx)),
                    );
                    for title in &open_transactions {
                        ui.label(egui::RichText::new(format!("• {}", title)).monospace());
                    }
                    ui.add_space(6.0);
                }
                if !running.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "These are still running and will be cancelled (a grid save in progress is rolled back):",
                        )
                        .strong(),
                    );
                    for preview in running.iter().take(5) {
                        ui.label(egui::RichText::new(format!("• {preview}")).monospace());
                    }
                    ui.add_space(6.0);
                }
                if !conflicts.is_empty() {
                    ui.label(
                        egui::RichText::new("Conflict choices that are not saved will be lost:")
                            .strong(),
                    );
                    for title in conflicts.iter().take(5) {
                        ui.label(egui::RichText::new(format!("• {title}")).monospace());
                    }
                    ui.add_space(6.0);
                }
                if unsaved {
                    ui.label("Some tabs have unsaved changes and session restore is turned off, so they will be lost.");
                }
            });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let quit_btn = egui::Button::new(
                        egui::RichText::new("Quit Anyway").color(egui::Color32::WHITE).strong(),
                    )
                    .fill(crate::window_egui::style::theme_danger(ctx));
                    if ui.add(quit_btn).clicked() {
                        quit = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        });

    if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel = true;
    }

    if quit {
        tabular.show_quit_confirm = false;
        tabular.quit_confirmed = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    } else if cancel {
        tabular.show_quit_confirm = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_tab_is_not_a_session_or_plain_tab() {
        let mut t = Tabular::new();
        let tab = &mut t.query_tabs[0];
        tab.welcome_state = Some(crate::window_egui::welcome_ui::WelcomeTabState);
        assert!(tab_kind(tab).is_err());
        assert!(!is_plain_query_tab(tab));
    }

    fn draft(content: &str) -> SessionTab {
        SessionTab {
            title: "Untitled Query".into(),
            content: content.into(),
            file_path: None,
            connection_id: Some(4),
            database_name: Some("app".into()),
            is_pinned: false,
            is_modified: true,
            viewer: false,
            kind: None,
            folded_lines: Vec::new(),
            bookmarks: Vec::new(),
        }
    }

    #[test]
    fn version_2_session_without_folds_parses() {
        let json = r#"{"version":2,"active_index":0,"window":null,"tabs":[
            {"title":"a.sql","content":"select 1","file_path":null,"connection_id":null,
             "database_name":null,"is_pinned":false,"is_modified":true}]}"#;
        let snap = parse_session(json).expect("v2 tanpa lipatan terbaca");
        assert!(snap.tabs[0].folded_lines.is_empty());
        assert!(snap.tabs[0].bookmarks.is_empty());
    }

    #[test]
    fn folds_survive_snapshot_and_restore() {
        let text = "begin\n  select 1;\nend;\nselect\n  2;";
        let mut t = Tabular::new();
        crate::editor::create_new_tab(&mut t, "q".into(), text.into());
        let idx = t.query_tabs.len() - 1;
        t.active_tab_index = idx;
        t.editor.text = text.into();
        t.editor_folds.refresh(text, t.editor.revision, false);
        assert!(t.editor_folds.toggle(0));
        t.editor_bookmarks.insert(3);
        let tab = session_tab(&t, idx, true).expect("tab query");
        assert_eq!(tab.folded_lines, vec![0]);
        assert_eq!(tab.bookmarks, vec![3]);
        let back: SessionTab = serde_json::from_str(&serde_json::to_string(&tab).unwrap()).unwrap();
        assert_eq!(back, tab);

        let mut fresh = Tabular::new();
        restore_query_tab(&mut fresh, &back);
        let i = fresh.query_tabs.len() - 1;
        let (folds, marks) = if i == fresh.active_tab_index {
            (&fresh.editor_folds, &fresh.editor_bookmarks)
        } else {
            (&fresh.query_tabs[i].folds, &fresh.query_tabs[i].bookmarks)
        };
        assert_eq!(folds.folded_lines(), vec![0]);
        assert!(marks.contains(&3));
    }

    #[test]
    fn version_1_session_still_restores_query_and_viewer_tabs() {
        let json = r#"{"version":1,"active_index":0,"window":null,"tabs":[
            {"title":"a.sql","content":"select 1","file_path":null,"connection_id":4,
             "database_name":"app","is_pinned":false,"is_modified":true},
            {"title":"img.png","content":"","file_path":"/tmp/img.png","connection_id":null,
             "database_name":null,"is_pinned":true,"is_modified":false,"viewer":true}]}"#;
        let snap = parse_session(json).expect("v1 masih terbaca");
        assert_eq!(snap.tabs.len(), 2);
        assert!(snap.tabs.iter().all(|t| t.kind.is_none()));
        assert!(snap.tabs[1].viewer);
    }

    #[test]
    fn http_draft_never_writes_credentials() {
        let state = crate::models::structs::HttpClientState {
            bearer_token: "tok-123".into(),
            basic_pass: "pw-9".into(),
            api_key_value: "key-7".into(),
            response_body: "secret-body".into(),
            ..Default::default()
        };
        let (redacted, had_secrets) = redact_http_state(&state);
        assert!(had_secrets);
        let tab = SessionTab {
            kind: Some(SessionTabKind::HttpDraft {
                state: serde_json::to_value(&redacted).unwrap(),
                had_secrets,
                saved_request_id: None,
                saved_workspace_id: None,
                saved_folder_id: None,
            }),
            ..draft("")
        };
        let json = serde_json::to_string(&tab).unwrap();
        for secret in ["tok-123", "pw-9", "key-7", "secret-body"] {
            assert!(!json.contains(secret), "{secret} bocor ke session.json");
        }
    }

    #[test]
    fn every_special_tab_kind_roundtrips() {
        use crate::models::enums::DbaMonitorTab;
        let kinds = vec![
            SessionTabKind::HttpConnection { connection_id: 1 },
            SessionTabKind::HttpDraft {
                state: serde_json::json!({"url": "https://x.test"}),
                had_secrets: false,
                saved_request_id: None,
                saved_workspace_id: None,
                saved_folder_id: None,
            },
            SessionTabKind::Redis { connection_id: 2 },
            SessionTabKind::Diagram {
                connection_id: 3,
                database: "shop".into(),
                focus_table: Some("orders".into()),
            },
            SessionTabKind::DbaMonitor {
                connection_id: 4,
                tab: DbaMonitorTab::LockTree,
            },
            SessionTabKind::UserManager {
                connection_id: 5,
                tab: crate::user_manager::UserManagerTab::ObjectGrants,
            },
            SessionTabKind::GitGraph {
                repo_key: "github.com/a/b".into(),
            },
            SessionTabKind::Compare { saved_id: 9 },
            SessionTabKind::IntegrationTest {
                suite_id: "s-1".into(),
            },
            SessionTabKind::SecurityAudit {
                project_id: "p-1".into(),
            },
            SessionTabKind::ProjectHome {
                project_id: "p-1".into(),
            },
            SessionTabKind::Migrations {
                project_id: "p-1".into(),
                connection_id: Some(3),
                database: Some("shop".into()),
            },
            SessionTabKind::SchemaCompare {
                source: crate::window_egui::schema_compare_ui::CompareSide {
                    connection_id: Some(1),
                    database: Some("shop".into()),
                    schema: Some("public".into()),
                },
                target: Default::default(),
                options: Default::default(),
                script_opts: Default::default(),
            },
            SessionTabKind::DevToolbox {
                tool: "cron".into(),
            },
            SessionTabKind::MockServer {
                workspace_id: "ws_1".into(),
            },
            SessionTabKind::LogViewer {
                path: "/var/log/app.log".into(),
            },
            SessionTabKind::EnvMatrix {
                project_id: "p-1".into(),
            },
        ];
        for kind in kinds {
            let tab = SessionTab {
                kind: Some(kind),
                ..draft("")
            };
            let back: SessionTab =
                serde_json::from_str(&serde_json::to_string(&tab).unwrap()).unwrap();
            assert_eq!(back, tab);
        }
    }

    #[test]
    fn toolbox_session_kind_has_no_inputs() {
        use crate::window_egui::dev_toolbox_ui;
        let mut t = Tabular::new();
        dev_toolbox_ui::open(&mut t, None);
        let idx = t.active_tab_index;
        let state = t.query_tabs[idx]
            .dev_toolbox_state
            .as_mut()
            .expect("toolbox tab");
        state.jwt_token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c".into();
        state.jwt_secret = "hmac-secret-42".into();
        let json = serde_json::to_string(&snapshot(&t, None)).unwrap();
        assert!(!json.contains("eyJ"), "token leaked: {json}");
        assert!(!json.contains("hmac-secret-42"), "secret leaked: {json}");
        assert!(json.contains(r#""type":"dev_toolbox""#), "{json}");
        assert!(json.contains(r#""tool":"jwt""#), "{json}");

        // Dibuka ulang dari sesi dengan alat yang sama, tanpa input.
        let snap = snapshot(&t, None);
        let mut fresh = Tabular::new();
        fresh.query_tabs.clear();
        restore_tabs(&mut fresh, &egui::Context::default(), &snap);
        let restored = fresh
            .query_tabs
            .iter()
            .find_map(|q| q.dev_toolbox_state.as_ref())
            .expect("toolbox restored");
        assert_eq!(restored.tool, dev_toolbox_ui::Tool::Jwt);
        assert!(restored.jwt_token.is_empty());
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn restored_tab_is_stopped() {
        use crate::window_egui::mock_server_ui;
        let mut t = Tabular::new();
        t.mock_servers.clear();
        t.yaak_workspaces = vec![crate::http_collection::HttpWorkspace {
            id: "ws_mock".into(),
            name: "Shop".into(),
            ..Default::default()
        }];
        assert!(mock_server_ui::open_for_workspace(&mut t, "ws_mock"));
        let idx = t.active_tab_index;
        let state = t.query_tabs[idx].mock_server_state.as_mut().expect("tab");
        state.port = 0;
        state.lan = true;
        assert!(mock_server_ui::start_server(&mut t, idx));
        let json = serde_json::to_string(&snapshot(&t, None)).unwrap();
        assert!(json.contains(r#""type":"mock_server""#), "{json}");
        assert!(!json.contains(r#""lan":"#), "{json}");

        let snap = snapshot(&t, None);
        let mut fresh = Tabular::new();
        fresh.mock_servers.clear();
        fresh.yaak_workspaces = t.yaak_workspaces.clone();
        fresh.query_tabs.clear();
        restore_tabs(&mut fresh, &egui::Context::default(), &snap);
        let restored = fresh
            .query_tabs
            .iter()
            .find_map(|q| q.mock_server_state.as_ref())
            .expect("mock tab restored");
        assert_eq!(restored.workspace_id, "ws_mock");
        assert!(!restored.lan, "network access is never remembered");
        assert!(fresh.mock_servers.is_empty(), "restored tab must not start");
        t.mock_servers.clear();
    }

    #[test]
    fn snapshot_and_fingerprint_follow_the_same_tabs() {
        let mut t = Tabular::new();
        editor::create_new_tab_with_connection_and_database(
            &mut t,
            "Diagram: shop".into(),
            String::new(),
            Some(7),
            Some("shop".into()),
        );
        let idx = t.query_tabs.len() - 1;
        t.query_tabs[idx].diagram_state = Some(Default::default());
        let snap = snapshot(&t, None);
        assert!(snap.tabs.iter().any(|tab| matches!(
            &tab.kind,
            Some(SessionTabKind::Diagram { connection_id: 7, database, .. }) if database == "shop"
        )));
        let before = live_fingerprint(&t, None);
        t.query_tabs[idx].database_name = Some("shop2".into());
        assert_ne!(before, live_fingerprint(&t, None));
    }

    fn special(title: &str, kind: SessionTabKind) -> SessionTab {
        SessionTab {
            title: title.into(),
            connection_id: None,
            database_name: None,
            is_modified: false,
            kind: Some(kind),
            ..draft("")
        }
    }

    #[test]
    fn restore_skips_missing_targets_and_names_them() {
        let mut t = Tabular::new();
        let ctx = egui::Context::default();
        t.query_tabs.clear();
        let snap = SessionSnapshot {
            version: SESSION_VERSION,
            tabs: vec![
                special(
                    "Monitor: gone",
                    SessionTabKind::DbaMonitor {
                        connection_id: 999_999,
                        tab: crate::models::enums::DbaMonitorTab::Processlist,
                    },
                ),
                special(
                    "Home: gone",
                    SessionTabKind::ProjectHome {
                        project_id: "no-such-project".into(),
                    },
                ),
                draft("SELECT 1"),
            ],
            ..Default::default()
        };
        restore_tabs(&mut t, &ctx, &snap);
        assert_eq!(t.query_tabs.len(), 1);
        assert!(t.query_tabs[0].dba_monitor_state.is_none());
        assert!(t.query_tabs[0].project_home_state.is_none());
        assert!(
            t.toasts
                .messages()
                .iter()
                .any(|m| m.contains("Could not reopen 2 tab(s)")
                    && m.contains("Monitor: gone")
                    && m.contains("Home: gone")),
            "{:?}",
            t.toasts.messages()
        );
    }

    #[test]
    fn restored_draft_takes_credentials_from_its_saved_request() {
        let req = crate::http_collection::SavedRequest {
            id: "req-1".into(),
            bearer_token: "tok-1".into(),
            basic_pass: "pw-1".into(),
            ..Default::default()
        };
        let req_id = req.id.clone();
        let ws = crate::http_collection::HttpWorkspace {
            id: "ws-1".into(),
            requests: vec![req],
            ..Default::default()
        };
        let mut state = crate::models::structs::HttpClientState {
            saved_request_id: Some(req_id),
            basic_pass: "typed-by-user".into(),
            ..Default::default()
        };
        restore_saved_credentials(&mut state, &[ws]);
        assert_eq!(state.bearer_token, "tok-1");
        // Isian yang sudah ada tidak ditimpa.
        assert_eq!(state.basic_pass, "typed-by-user");
    }

    #[test]
    fn http_draft_restores_url_and_body() {
        let mut t = Tabular::new();
        let ctx = egui::Context::default();
        let state = crate::models::structs::HttpClientState {
            url: "https://x.test/a".into(),
            body_text: "{\"a\":1}".into(),
            ..Default::default()
        };
        let saved = special(
            "Draft",
            SessionTabKind::HttpDraft {
                state: serde_json::to_value(&state).unwrap(),
                had_secrets: false,
                saved_request_id: None,
                saved_workspace_id: None,
                saved_folder_id: None,
            },
        );
        let mut skipped = Vec::new();
        restore_tab(&mut t, &ctx, &saved, &mut skipped);
        assert!(skipped.is_empty());
        let http = t
            .query_tabs
            .iter()
            .find_map(|tab| tab.http_client_state.as_ref())
            .expect("tab HTTP dibuat");
        assert_eq!(http.url, "https://x.test/a");
        assert_eq!(http.body_text, "{\"a\":1}");
    }

    #[test]
    fn restore_waits_until_connections_and_collections_are_loaded() {
        let mut t = Tabular::new();
        t.restore_session = true;
        t.session_restore_done = false;
        let (_tx, rx) = std::sync::mpsc::channel();
        t.db_init_receiver = Some(rx);
        restore_on_startup(&mut t, &egui::Context::default());
        assert!(
            !t.session_restore_done,
            "restore tidak boleh jalan sebelum koneksi dimuat"
        );
        t.db_init_receiver = None;
        let (_tx2, rx2) = std::sync::mpsc::channel();
        t.workspaces_load_receiver = Some(rx2);
        restore_on_startup(&mut t, &egui::Context::default());
        assert!(!t.session_restore_done);
    }

    #[test]
    fn collection_draft_roundtrip_keeps_request_link_and_credentials() {
        let mut t = Tabular::new();
        t.yaak_workspaces = vec![crate::http_collection::HttpWorkspace {
            id: "ws-1".into(),
            requests: vec![crate::http_collection::SavedRequest {
                id: "req-1".into(),
                bearer_token: "tok-1".into(),
                ..Default::default()
            }],
            ..Default::default()
        }];
        editor::create_new_http_tab(&mut t, "Get".into(), None);
        let idx = t.active_tab_index;
        if let Some(state) = t.query_tabs[idx].http_client_state.as_mut() {
            state.saved_request_id = Some("req-1".into());
            state.saved_workspace_id = Some("ws-1".into());
            state.bearer_token = "tok-1".into();
        }
        let saved = session_tab(&t, idx, true).expect("tab HTTP disimpan");
        let json = serde_json::to_string(&saved).unwrap();
        assert!(!json.contains("tok-1"));
        let saved: SessionTab = serde_json::from_str(&json).unwrap();
        let mut fresh = Tabular::new();
        fresh.yaak_workspaces = t.yaak_workspaces.clone();
        let mut skipped = Vec::new();
        assert!(restore_tab(
            &mut fresh,
            &egui::Context::default(),
            &saved,
            &mut skipped
        ));
        let state = fresh.query_tabs[fresh.active_tab_index]
            .http_client_state
            .as_ref()
            .unwrap();
        assert_eq!(state.saved_request_id.as_deref(), Some("req-1"));
        assert_eq!(state.saved_workspace_id.as_deref(), Some("ws-1"));
        assert_eq!(state.bearer_token, "tok-1");
    }

    #[test]
    fn diagram_subset_tabs_are_saved_by_origin_and_full_diagrams_without_focus() {
        let mut t = Tabular::new();
        let add = |t: &mut Tabular, state: crate::models::structs::DiagramState| {
            editor::create_new_tab_with_connection_and_database(
                t,
                "Diagram".into(),
                String::new(),
                Some(7),
                Some("shop".into()),
            );
            let idx = t.active_tab_index;
            t.query_tabs[idx].diagram_state = Some(state);
            idx
        };
        // Diagram penuh dengan tabel yang sedang di-highlight.
        let full = add(
            &mut t,
            crate::models::structs::DiagramState {
                focus_table: Some("orders".into()),
                ..Default::default()
            },
        );
        // Subset "orders + related".
        let subset = add(
            &mut t,
            crate::models::structs::DiagramState {
                scoped_to: Some("orders".into()),
                focus_origin: Some("orders".into()),
                ..Default::default()
            },
        );
        // Subset group (bukan tabel): tidak dipulihkan.
        let group = add(
            &mut t,
            crate::models::structs::DiagramState {
                scoped_to: Some("group:billing".into()),
                ..Default::default()
            },
        );
        let kind = |i| session_tab(&t, i, false).and_then(|s| s.kind);
        assert!(matches!(
            kind(full),
            Some(SessionTabKind::Diagram {
                focus_table: None,
                ..
            })
        ));
        assert!(matches!(
            kind(subset),
            Some(SessionTabKind::Diagram { focus_table: Some(ref f), .. }) if f == "orders"
        ));
        assert!(session_tab(&t, group, false).is_none());
    }

    #[test]
    fn special_tab_reusing_the_blank_start_tab_counts_as_reopened() {
        let mut t = Tabular::new();
        // Satu tab kosong awal; pembuka tab HTTP-draft tidak memakai ulang,
        // jadi uji lewat kind yang dibuka ke tab kosong: hasil harus "opened"
        // bila tab aktif sekarang berjenis sama walau jumlah tab tidak naik.
        let before = t.query_tabs.len();
        let idx = t.active_tab_index;
        t.query_tabs[idx].http_client_state = Some(Default::default());
        t.query_tabs[idx].connection_id = Some(42);
        let kind = SessionTabKind::HttpConnection { connection_id: 42 };
        assert_eq!(t.query_tabs.len(), before);
        assert!(opened_as(&t, before, &kind));
    }

    #[test]
    fn old_session_without_viewer_field_loads_as_query_tab() {
        let json = r#"{"title":"a.sql","content":"select 1","file_path":null,
            "connection_id":null,"database_name":null,"is_pinned":false,"is_modified":true}"#;
        let tab: SessionTab = serde_json::from_str(json).unwrap();
        assert!(!tab.viewer);
    }

    #[test]
    fn saved_content_with_headers_matches_editor_text() {
        let saved = "-- tabular: connection_id=4\n-- tabular: database=app\n\nSELECT 1;";
        assert_eq!(
            strip_tabular_headers(saved),
            strip_tabular_headers("SELECT 1;")
        );
        assert_ne!(
            strip_tabular_headers(saved),
            strip_tabular_headers("SELECT 2;")
        );
    }

    #[test]
    fn snapshot_json_roundtrip_keeps_drafts() {
        let snap = SessionSnapshot {
            version: SESSION_VERSION,
            active_index: 1,
            tabs: vec![
                draft("SELECT 1; -- draft"),
                SessionTab {
                    title: "report.sql".into(),
                    content: "SELECT * FROM orders".into(),
                    file_path: Some("/tmp/report.sql".into()),
                    connection_id: None,
                    database_name: None,
                    is_pinned: true,
                    is_modified: false,
                    viewer: false,
                    kind: None,
                    folded_lines: Vec::new(),
                    bookmarks: Vec::new(),
                },
            ],
            window: Some(WindowGeometry {
                width: 1280.0,
                height: 800.0,
                maximized: false,
            }),
            split: None,
        };
        let json = serde_json::to_string(&snap).unwrap();
        let back: SessionSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tabs, snap.tabs);
        assert_eq!(back.window, snap.window);
        assert_eq!(fingerprint(&back), fingerprint(&snap));
    }

    #[test]
    fn version_2_session_without_split_parses() {
        let json = r#"{"version":2,"active_index":0,"window":null,"tabs":[
            {"title":"q","content":"SELECT 1","file_path":null,"connection_id":null,
             "database_name":null,"is_pinned":false,"is_modified":true}]}"#;
        let snap = parse_session(json).expect("sesi v2 terbaca");
        assert_eq!(snap.split, None);
        assert_eq!(snap.tabs.len(), 1);
    }

    #[test]
    fn split_survives_snapshot_and_restore() {
        use crate::window_egui::split_view::{SplitPane, SplitView, tests as sv};
        let mut t = sv::fresh();
        let sql = sv::add(&mut t, sv::Kind::Sql);
        let http = sv::add(&mut t, sv::Kind::Http);
        editor::switch_to_tab(&mut t, sql);
        t.split = Some(SplitView {
            secondary_tab_id: t.query_tabs[http].id,
            focus: SplitPane::Secondary,
            ratio: 0.6,
        });
        let before = live_fingerprint(&t, None);
        let json = serde_json::to_string(&snapshot(&t, None)).unwrap();
        let snap = parse_session(&json).expect("sesi terbaca");
        assert_eq!(snap.split.as_ref().map(|s| s.secondary_index), Some(1));
        if let Some(split) = t.split.as_mut() {
            split.ratio = 0.4;
        }
        assert_ne!(before, live_fingerprint(&t, None), "rasio ikut sidik");

        let mut r = sv::fresh();
        restore_tabs(&mut r, &egui::Context::default(), &snap);
        assert_eq!(r.query_tabs.len(), 2);
        assert_eq!(r.active_tab_index, 0);
        let split = r.split.clone().expect("split dipulihkan");
        assert_eq!(split.secondary_tab_id, r.query_tabs[1].id);
        assert!(r.query_tabs[1].http_client_state.is_some());
        assert_eq!(split.focus, SplitPane::Secondary);
        assert!((split.ratio - 0.6).abs() < 1e-6);
    }

    #[test]
    fn split_to_skipped_tab_is_dropped() {
        let mut t = Tabular::new();
        t.query_tabs.clear();
        let snap = SessionSnapshot {
            version: SESSION_VERSION,
            tabs: vec![
                draft("SELECT 1"),
                special(
                    "Audit: gone",
                    SessionTabKind::SecurityAudit {
                        project_id: "no-such-project".into(),
                    },
                ),
            ],
            split: Some(SessionSplit {
                secondary_index: 1,
                focus_secondary: true,
                ratio: 0.5,
            }),
            ..Default::default()
        };
        restore_tabs(&mut t, &egui::Context::default(), &snap);
        assert_eq!(t.query_tabs.len(), 1);
        assert_eq!(t.split, None);
    }

    #[test]
    fn fingerprint_changes_when_draft_changes() {
        let mut snap = SessionSnapshot {
            version: SESSION_VERSION,
            tabs: vec![draft("SELECT 1")],
            ..Default::default()
        };
        let before = fingerprint(&snap);
        snap.tabs[0].content.push('0');
        assert_ne!(before, fingerprint(&snap));
    }

    /// Tab konflik dengan satu blok yang sudah dipilih (belum disimpan).
    fn open_dirty_conflict_tab(t: &mut Tabular) -> usize {
        use crate::git::conflict::{ConflictContent, ConflictDoc, Resolution};
        use crate::window_egui::git_jobs::{ConflictEditor, GitTabState, GitView};
        let doc = ConflictDoc::parse("<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n").expect("parse");
        let mut st = GitTabState::new(GitView::Conflict {
            key: "k".into(),
            repo: std::env::temp_dir(),
            path: "f.txt".into(),
        });
        let mut ed = ConflictEditor::new(ConflictContent::Text { doc, hash: 1 }, None);
        ed.choices[0] = Resolution::Theirs;
        st.conflict = Some(ed);
        crate::window_egui::git_jobs::open_tab(t, None, "f.txt (Conflict)".into(), st)
    }

    /// Folder sementara unik per tes, dihapus saat selesai.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("tabular-save-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Tab query dengan koneksi/database (header `-- tabular:` ikut ditulis)
    /// yang aktif dan sudah diubah, ditambah satu tab lain.
    fn edited_tab(file_path: Option<String>) -> (Tabular, usize) {
        let mut t = Tabular::new();
        crate::editor::create_new_tab(&mut t, "other".into(), "select 0".into());
        crate::editor::create_new_tab(&mut t, "Query - a/b".into(), "select 1".into());
        let index = t.active_tab_index;
        t.query_tabs[index].database_name = Some("app".into());
        t.query_tabs[index].file_path = file_path;
        t.editor.set_text("select 2".into());
        t.query_tabs[index].is_modified = true;
        let id = t.query_tabs[index].id;
        (t, id)
    }

    #[test]
    fn saved_tab_stays_clean_and_keeps_editor_text() {
        let dir = TempDir::new("clean");
        let path = dir.0.join("q.sql");
        let (mut t, id) = edited_tab(Some(path.to_string_lossy().into_owned()));
        crate::editor::save_current_tab(&mut t).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(written, "-- tabular: database=app\n\nselect 2");
        // Loop utama menandai tab berubah bila isi tab beda dari teks editor.
        let index = index_of(&t, id).unwrap();
        assert_eq!(t.query_tabs[index].content, t.editor.text);
        editor::switch_to_tab(&mut t, 0);
        assert!(!tab_has_unsaved_changes(&t, index));
    }

    #[test]
    fn close_then_save_writes_the_file_and_closes_the_tab() {
        let dir = TempDir::new("close");
        let path = dir.0.join("q.sql");
        let (mut t, id) = edited_tab(Some(path.to_string_lossy().into_owned()));
        save_then_close(&mut t, id);
        assert!(path.is_file());
        assert!(index_of(&t, id).is_none());
    }

    #[test]
    fn close_then_save_of_a_new_query_closes_after_the_save_dialog() {
        let dir = TempDir::new("dialog");
        let (mut t, id) = edited_tab(None);
        save_then_close(&mut t, id);
        assert!(t.show_save_dialog);
        assert!(index_of(&t, id).is_some(), "menunggu nama file");
        assert_eq!(t.save_filename, "Query - a_b.sql");
        t.save_directory = dir.0.to_string_lossy().into_owned();
        let name = t.save_filename.clone();
        editor::save_current_tab_with_name(&mut t, name).unwrap();
        close_tab_after_save(&mut t);
        assert!(dir.0.join("Query - a_b.sql").is_file());
        assert!(index_of(&t, id).is_none());
    }

    #[test]
    fn failed_save_keeps_the_tab_open() {
        let dir = TempDir::new("failed");
        let path = dir.0.join("missing").join("q.sql");
        let (mut t, id) = edited_tab(Some(path.to_string_lossy().into_owned()));
        save_then_close(&mut t, id);
        let index = index_of(&t, id).expect("tab tetap terbuka");
        assert!(tab_has_unsaved_changes(&t, index));
    }

    #[test]
    fn dirty_conflict_tab_counts_as_unsaved() {
        let mut t = Tabular::new();
        editor::create_new_tab(&mut t, "Query".into(), String::new());
        let keep = t.query_tabs.len() - 1;
        let conflict_id = open_dirty_conflict_tab(&mut t);
        let ci = index_of(&t, conflict_id).expect("tab");
        assert!(tab_has_unsaved_changes(&t, ci));
        assert_eq!(
            crate::window_egui::git_jobs::unsaved_conflict_titles(&t),
            vec!["f.txt (Conflict)".to_string()]
        );
        // Tutup tab lain / di kanan: tanya dulu, jangan langsung buang.
        request_close_other_tabs(&mut t, keep);
        assert!(matches!(
            t.pending_tab_close,
            Some(PendingTabClose::Others { .. })
        ));
        assert!(index_of(&t, conflict_id).is_some());
        t.pending_tab_close = None;
        request_close_tabs_to_the_right(&mut t, keep);
        assert!(matches!(
            t.pending_tab_close,
            Some(PendingTabClose::ToTheRight { .. })
        ));
        t.pending_tab_close = None;
        // Setelah dikonfirmasi di dialog, tutup tanpa dialog kedua.
        perform_close(
            &mut t,
            &PendingTabClose::Single {
                tab_id: conflict_id,
            },
        );
        assert!(index_of(&t, conflict_id).is_none());
        assert!(t.git.confirm.is_none());
        assert!(t.git.confirmed_close_conflict.is_none());
    }
}
