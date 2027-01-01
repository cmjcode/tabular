use eframe::egui;
// Removed egui_code_editor; using simple TextEdit + lapce-core buffer backend
use crate::editor_buffer::EditorBuffer;
use sqlx::SqlitePool;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

use crate::{connection, models, query_tools};

mod account_button;
mod activity_bar;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod agent_access_ui;
mod ai_cli_settings;
pub mod ai_context_jobs;
pub mod ai_fix;
pub mod ai_history_ui;
pub mod ai_mcp_ui;
pub mod api_docs_ui;
pub mod app_impl;
pub(crate) mod app_menu;
pub mod background_dock;
pub mod background_tasks;
pub mod blame_view;
pub mod connection_mgr;
pub(crate) mod connection_selector;
pub mod data_health_ui;
pub mod db_context_bar;
pub mod db_jobs;
pub(crate) mod dev_commands;
pub mod dev_toolbox_ui;
pub mod device_profile;
pub mod diagnostics_jobs;
pub mod diagnostics_ui;
pub mod diagram;
pub(crate) mod diagram_command_route;
pub mod diagram_db_sync;
pub(crate) mod diagram_file_jobs;
pub mod diagram_flow_jobs;
pub(crate) mod diagram_merge_dialog;
pub(crate) mod editor_folds_ui;
pub mod editor_info_card;
mod engram_hooks;
mod engram_settings;
pub mod env_matrix_ui;
pub mod file_viewer_jobs;
pub mod file_viewer_ui;
mod folder_fetch_jobs;
pub mod git_askpass_dialog;
pub mod git_avatar;
pub mod git_comment_editor;
pub mod git_conflict_view;
pub mod git_diff_view;
pub mod git_extras_ui;
pub(crate) mod git_graph_dialogs;
pub mod git_graph_jobs;
pub(crate) mod git_graph_menus;
pub mod git_graph_paint;
pub mod git_graph_text;
pub mod git_graph_view;
pub mod git_image_diff;
pub mod git_jobs;
pub(crate) mod git_prefs;
pub mod git_rebase_view;
pub mod git_repair_host;
pub mod git_review_bulk;
pub mod git_review_create;
pub mod git_review_insights;
pub mod git_review_layout;
pub mod git_review_repair;
pub mod git_review_view;
pub mod git_sidebar;
pub mod git_view;
pub(crate) mod graphql_ui;
pub mod history_harness_ui;
pub mod history_panel;
pub(crate) mod http_client_prefs;
pub(crate) mod http_cookies_ui;
pub(crate) mod http_diff_ui;
pub(crate) mod http_history_jobs;
pub(crate) mod http_import_ui;
pub(crate) mod http_oauth_jobs;
pub(crate) mod http_preview_ui;
pub(crate) mod http_rules_ui;
pub(crate) mod http_stream_ui;
pub mod init;
pub mod integration_test_extras;
pub mod integration_test_jobs;
pub mod integration_test_quick;
pub mod integration_test_ui;
pub(crate) mod labs_ui;
pub mod log_viewer_ui;
pub mod migrations_ui;
pub mod mock_server_ui;
pub(crate) mod mongo_document_editor;
mod mongo_sample_jobs;
pub mod multi_compare_jobs;
pub mod multi_compare_ui;
mod notification_center;
pub mod notifications;
pub mod pagination;
pub(crate) mod perf_overlay;
mod persist_notices;
pub(crate) mod phone_sim;
pub mod platform_ui;
pub(crate) mod plugin_connection_form;
pub(crate) mod plugin_tree;
pub(crate) mod preferences;
pub mod profiles_ui;
pub mod project_home_ui;
pub mod project_ui;
pub mod query_insight;
pub mod query_jobs;
pub mod query_stats_ui;
mod redis_edit_jobs;
mod redis_preview_jobs;
pub(crate) mod redis_pubsub_ui;
pub mod render_dialogs;
pub mod repo_setup_jobs;
pub(crate) mod result_tabs;
pub(crate) mod result_windows;
pub mod schema_actions;
pub mod schema_compare_jobs;
pub mod schema_compare_ui;
pub mod schema_menus;
pub mod search;
pub mod searchable_picker;
pub mod security_audit_active_ui;
pub(crate) mod security_audit_schedule;
pub mod security_audit_ui;
pub mod settings;
pub(crate) mod settings_index;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod sftp_ui;
pub(crate) mod shell_command_ui;
pub mod sidebar_tree;
pub(crate) mod split_view;
pub(crate) mod sql_file_watch;
pub(crate) mod ssh_tunnel_ui;
pub mod ssh_ui;
mod status_bar;
pub mod style;
pub mod sync_tick;
pub(crate) mod tab_windows;
pub mod table_group_dialog;
pub mod table_wizard;
pub mod terminal_ui;
pub mod test_data_ui;
pub(crate) mod touch_keys;
pub mod trail_ui;
pub(crate) mod transfer_compare_ui;
pub(crate) mod transfer_dialogs;
pub mod transfer_ui;
pub mod tree_loader;
pub(crate) mod ui_scale;
pub(crate) mod ui_tasks;
pub mod update;
pub(crate) mod user_theme_ui;
pub(crate) mod welcome_art;
pub(crate) mod welcome_ui;

/// Callback untuk job query yang hasilnya ditangani sendiri oleh pemanggil
/// (bukan lewat panel hasil tab). Dipanggil tepat sekali, sukses maupun gagal.
pub type QueryCallback = Box<dyn FnOnce(&mut Tabular, &connection::QueryResultMessage)>;

/// Query ber-callback yang menunggu pool koneksi siap.
pub struct DeferredCallbackQuery {
    pub connection_id: i64,
    pub sql: String,
    pub callback: QueryCallback,
    pub queued_at: std::time::Instant,
}

/// State job query latar belakang yang sebelumnya tersebar sebagai sembilan
/// field terpisah di `Tabular`.
#[derive(Default)]
pub struct QueryJobsState {
    /// Job yang sedang berjalan, per job id.
    pub active: std::collections::HashMap<u64, connection::QueryJobStatus>,
    pub handles: std::collections::HashMap<u64, tokio::task::JoinHandle<()>>,
    /// Backend pid per job yang sedang berjalan, untuk cancel di sisi server.
    pub backend_pids: crate::connection::types::BackendPidRegistry,
    /// Job yang dibatalkan beserta waktunya; hasil yang datang terlambat diabaikan.
    pub cancelled: std::collections::HashMap<u64, std::time::Instant>,
    /// Batch statement berurutan: id anggota + satu abort handle untuk seluruh
    /// batch (membatalkan satu anggota membatalkan seluruh batch).
    pub batches: Vec<(Vec<u64>, tokio::task::AbortHandle)>,
    /// Job yang hasilnya adalah satu halaman server pagination.
    pub paginated: std::collections::HashSet<u64>,
    /// Job yang hasilnya diteruskan ke callback pemanggil (structure editor,
    /// simpan spreadsheet, wizard, drop table, …).
    pub callbacks: std::collections::HashMap<u64, QueryCallback>,
    /// Query ber-callback yang menunggu pool koneksi dibuat.
    pub deferred_callbacks: Vec<DeferredCallbackQuery>,
    /// Tab asal (`QueryTab::id`) tiap job aktif; dipakai untuk membatalkan
    /// query milik tab yang ditutup. Diisi oleh `Tabular::sync_job_tabs`.
    pub tab_of: std::collections::HashMap<u64, usize>,
    /// `StopFlag` tiap job yang berjalan (tombol Stop: simpan baris yang sudah ada).
    pub stop_flags: std::collections::HashMap<u64, crate::connection::types::StopFlag>,
    /// SQL ber-placeholder yang dijalankan → teks riwayat (`:nama` + `-- params:`),
    /// supaya riwayat tidak memuat `$1` maupun nilai parameter.
    pub history_text: std::collections::HashMap<String, String>,
    /// Simpan grid yang dikirim ke sesi manual-commit: job → (tab id, jumlah perubahan).
    pub grid_batches: std::collections::HashMap<u64, (usize, usize)>,
    /// Perubahan grid yang sudah tertulis di transaksi terbuka per tab (id
    /// tab), sampai Commit/Rollback.
    pub tx_grid_pending: std::collections::HashMap<usize, usize>,
    last_id: u64,
}

impl QueryJobsState {
    /// Ambil id job baru yang unik.
    pub fn allocate_id(&mut self) -> u64 {
        self.last_id = self.last_id.wrapping_add(1);
        self.last_id
    }
}

/// Results from non-blocking background metadata warming tasks for autocomplete
#[derive(Debug)]
pub enum AutocompleteWarmResult {
    ForeignKeys {
        connection_id: i64,
        database_name: String,
        keys: Vec<models::structs::ForeignKey>,
    },
    Columns {
        connection_id: i64,
        database_name: String,
        table_name: String, // lowercase
        columns: Vec<String>,
        types: Vec<(String, String)>, // (column_name, data_type)
    },
    Tables {
        connection_id: i64,
        database_name: String,
        tables: Vec<String>,
    },
    /// Tabel yang mirip secara isi (embedding lokal) untuk prefix popup
    /// `(prefix, prefix_start)`; fallback Ctrl+Space tanpa kecocokan leksikal.
    RelatedTables {
        prefix: String,
        prefix_start: usize,
        tables: Vec<(String, f32)>,
    },
    /// Index per tabel (key: nama tabel lowercase) dari `index_cache`.
    Indexes {
        connection_id: i64,
        database_name: String,
        indexes: std::collections::HashMap<String, Vec<crate::autocomplete::IndexDef>>,
    },
    /// Statistik pemakaian hasil belajar dari `query_history` koneksi ini.
    Usage {
        connection_id: i64,
        stats: crate::autocomplete::UsageStats,
    },
}

/// Hasil drop collection MongoDB yang dijalankan di runtime latar.
#[derive(Debug)]
pub struct DropCollectionOutcome {
    pub connection_id: i64,
    pub database: String,
    pub collection: String,
    pub result: Result<(), String>,
}

pub struct Tabular {
    pub editor: EditorBuffer,
    // Transitional multi-selection model (will move to lapce-core selection)
    pub multi_selection: crate::editor_selection::MultiSelection,
    pub selected_menu: String,
    // Sub-tab within the "Database" menu: "Connections" | "Queries" | "Comparisons"
    pub selected_database_sub_menu: String,
    // Sub-tab within the "Collaborations" menu: "Teams" | "Collaboration"
    pub selected_collab_sub_menu: String,
    pub items_tree: Vec<models::structs::TreeNode>,
    /// Pengambilan isi folder sidebar yang berjalan di latar.
    pub(crate) folder_fetch_state: folder_fetch_jobs::FolderFetchState,
    /// Hasil kerja latar yang menunggu diterapkan di thread UI.
    pub(crate) ui_tasks: ui_tasks::UiTasks,
    /// Pencarian key Redis di latar (sidebar search).
    pub(crate) redis_key_search: search::RedisKeySearch,
    pub queries_tree: Vec<models::structs::TreeNode>,
    pub history_tree: Vec<models::structs::TreeNode>,
    pub history_items: Vec<models::structs::HistoryItem>, // Actual history data
    pub connections: Vec<models::structs::ConnectionConfig>,
    pub show_add_connection: bool,
    pub new_connection: models::structs::ConnectionConfig,
    pub db_pool: Option<Arc<SqlitePool>>,
    pub shared_db_pool: Arc<std::sync::RwLock<Option<Arc<SqlitePool>>>>,
    // Global async runtime for all database operations
    pub runtime: Option<Arc<tokio::runtime::Runtime>>,
    // Connection cache untuk menghindari membuat koneksi berulang
    pub connection_pools: HashMap<i64, models::enums::DatabasePool>,
    // Track connection pools currently being created to avoid duplicate work
    pub pending_connection_pools: std::collections::HashSet<i64>,
    // Shared connection pools for background tasks
    pub shared_connection_pools: Arc<std::sync::Mutex<HashMap<i64, models::enums::DatabasePool>>>,
    // Rate-limit log spam for pending pool creation messages
    pub pending_pool_log_last: HashMap<i64, std::time::Instant>,
    // When each pending pool creation was first observed, so the watchdog can
    // release attempts that never report back. Filled in lazily by
    // `cleanup_stuck_pending_connections`.
    pub pending_started_at: HashMap<i64, std::time::Instant>,
    // Prefetch progress tracking
    pub prefetch_progress: HashMap<i64, (usize, usize)>, // connection_id -> (completed, total)
    pub prefetch_in_progress: std::collections::HashSet<i64>, // connections currently prefetching
    // Context menu and edit connection fields
    pub show_edit_connection: bool,
    pub edit_connection: models::structs::ConnectionConfig,
    // UI refresh flag
    pub needs_refresh: bool,
    // Table data display
    pub current_table_data: Vec<Vec<String>>,
    pub current_table_headers: Vec<String>,
    pub current_table_name: String,
    pub current_column_metadata: Option<Vec<models::structs::ColumnMetadata>>, // Metadata for current table columns
    pub current_object_ddl: Option<String>,
    pub current_connection_id: Option<i64>,
    // Pagination
    pub current_page: usize,
    pub page_size: usize,
    pub total_rows: usize,
    pub all_table_data: Vec<Vec<String>>, // Store all data for pagination
    // Server-side pagination
    pub use_server_pagination: bool,
    pub actual_total_rows: Option<usize>, // Real total from COUNT query
    pub current_base_query: String,       // Original query without LIMIT/OFFSET
    // Splitter position for resizable table view (0.0 to 1.0)
    pub table_split_ratio: f32,
    // Table sorting state
    pub sort_column: Option<usize>,
    pub sort_ascending: bool,
    // Test connection status
    pub test_connection_status: Option<(bool, String)>, // (success, message)
    pub test_connection_in_progress: bool,
    // Background processing channels
    pub background_sender: Option<Sender<models::enums::BackgroundTask>>,
    pub background_receiver: Option<Receiver<models::enums::BackgroundResult>>,
    /// Context egui, disimpan pada frame pertama, supaya task latar bisa
    /// meminta repaint ketika hasilnya tiba (lihat `result_wake_hook`).
    pub egui_ctx: Option<egui::Context>,
    pub query_result_sender: Sender<connection::QueryResultMessage>,
    pub query_result_receiver: Receiver<connection::QueryResultMessage>,
    pub dba_result_sender: Sender<(usize, Result<crate::dba_monitor::DbaSnapshot, String>)>,
    pub dba_result_receiver: Receiver<(usize, Result<crate::dba_monitor::DbaSnapshot, String>)>,
    pub user_manager_result_sender: Sender<(usize, crate::user_manager::UserManagerResult)>,
    pub user_manager_result_receiver: Receiver<(usize, crate::user_manager::UserManagerResult)>,
    /// Hasil metrik server untuk dashboard DBA monitor (kunci: indeks tab).
    pub server_metrics_sender: Sender<(usize, crate::server_metrics::MetricsResult)>,
    pub server_metrics_receiver: Receiver<(usize, crate::server_metrics::MetricsResult)>,
    /// Registry shortcut keyboard (bisa diubah user, lihat keymap.rs).
    pub keymap: crate::keymap::Keymap,
    pub show_shortcuts_window: bool,
    pub shortcuts_filter: String,
    /// Lokasi error query terakhir: (id tab, lokasi). Dipakai tombol "Go to error".
    pub last_error_location: Option<(usize, crate::connection::types::ErrorLocation)>,
    /// Pesan error eksekusi terakhir (pasangan `last_error_location`), untuk
    /// penanda di editor.
    pub last_error_message: Option<String>,
    /// Diagnostik live Query Editor (lihat `diagnostics_jobs`).
    pub diagnostics: diagnostics_jobs::DiagnosticsState,
    /// Preferensi: tandai kesalahan query saat mengetik.
    pub live_diagnostics: bool,
    /// Preferensi: kapan statement divalidasi di server saat mengetik.
    pub diagnostics_server_mode: diagnostics_jobs::ServerValidationMode,
    /// Preferensi: tampilkan saran gaya/performa saat mengetik.
    pub live_lints: bool,
    /// Preferensi: id aturan diagnostik yang disembunyikan (uppercase).
    pub diagnostics_disabled_codes: std::collections::HashSet<String>,
    /// State semua job query yang sedang berjalan (lihat QueryJobsState).
    pub jobs: QueryJobsState,
    // Background refresh status tracking
    pub refreshing_connections: std::collections::HashSet<i64>,
    // Track connection errors (connection_id -> error_message)
    pub connection_errors: std::collections::HashMap<i64, String>,
    // Track Redis key fetches in progress (connection_id, database_name)
    pub fetching_redis_keys: std::collections::HashSet<(i64, String)>,
    // Track Redis browser loads in progress per connection
    pub fetching_redis_browser: std::collections::HashSet<i64>,
    // Pending expansion state restore after refresh
    pub pending_expansion_restore:
        std::collections::HashMap<i64, std::collections::HashMap<String, bool>>,
    // Connections that need their expanded nodes loaded after state restore
    pub pending_auto_load: std::collections::HashSet<i64>,
    // Connections already auto-synced (schema cache) this session, so we don't re-sync on every open
    pub auto_synced_connections: std::collections::HashSet<i64>,
    // Last user interaction time for idle sync detection (> 3 min)
    pub last_user_interaction: std::time::Instant,
    // Last time idle auto-sync was checked
    pub last_idle_sync_check: std::time::Instant,
    // Last sync timestamp per connection
    pub connection_last_synced: std::collections::HashMap<i64, chrono::DateTime<chrono::Utc>>,
    // Koneksi yang auto-sync-nya dimatikan karena refresh terakhir gagal;
    // aktif lagi setelah refresh (manual) berhasil
    pub auto_sync_disabled: std::collections::HashSet<i64>,
    // Query tab system
    pub query_tabs: Vec<crate::ui_models::QueryTab>,
    pub active_tab_index: usize,
    pub next_tab_id: usize,
    /// Tab query yang baru ditutup (terbaru di akhir), untuk "Reopen Closed Tab".
    pub closed_tabs: Vec<crate::editor::ClosedTab>,
    /// Id tab yang aktif sebelum tab sekarang, untuk Ctrl+Tab.
    pub previous_tab_id: Option<usize>,
    /// Split view (tab kedua di panel kanan), lihat `split_view`.
    pub(crate) split: Option<split_view::SplitView>,
    /// Lebar panel kanan frame ini (0 bila tidak split); overlay pojok kanan bawah menggeser diri.
    pub(crate) split_inset: f32,
    pub scroll_to_active_tab: bool,
    pub last_active_tab_index: Option<usize>,
    pub dragged_tab_index: Option<usize>,
    pub query_drop_target_folder: Option<String>,
    // Save dialog
    pub show_save_dialog: bool,
    /// Id tab yang ditutup setelah dialog Save berhasil (Close > Save…).
    pub close_tab_after_save: Option<usize>,
    pub save_filename: String,
    pub save_directory: String,
    pub save_directory_picker_result: Option<std::sync::mpsc::Receiver<String>>,
    // Connection selection dialog
    pub show_connection_selector: bool,
    pub pending_query: String, // Store query to execute after connection is selected
    pub auto_execute_after_connection: bool, // Flag to auto-execute after connection selected
    pub query_execution_in_progress: bool,
    pub query_icon_hold_until: Option<std::time::Instant>,
    // Parameter Dialog state
    pub show_parameter_dialog: bool,
    pub parameter_dialog_query: String,
    pub parameter_inputs: Vec<crate::query_params::ParamValue>,
    /// Pesan validasi dialog parameter (nilai kosong, bukan angka, dll.).
    pub parameter_error: Option<String>,
    // Unsafe DML Warning Dialog state
    pub show_unsafe_dml_dialog: bool,
    pub unsafe_dml_query: String,
    pub unsafe_dml_type: String,
    /// Kalimat penjelasan untuk dialog konfirmasi (dari `connection_safety::assess`).
    pub unsafe_dml_reason: String,
    /// Statement ber-parameter yang menunggu konfirmasi (statement, teks riwayat).
    pub unsafe_dml_bound: Option<(Vec<crate::query_params::BoundStatement>, Vec<String>)>,
    /// Id tab yang ditutup saat transaksi manualnya masih terbuka; menunggu konfirmasi.
    pub pending_close_tx_tab: Option<usize>,
    /// Id tab yang sudah dikonfirmasi untuk ditutup (rollback) oleh dialog di atas.
    pub confirmed_close_tx_tab: Option<usize>,
    /// DDL view yang sedang diambil di latar: (id tab, hasil).
    pub pending_view_ddl: Option<(usize, std::sync::mpsc::Receiver<String>)>,
    // Error message display
    pub error_message: String,
    pub show_error_message: bool,
    // Advanced Editor Configuration
    pub advanced_editor: models::structs::AdvancedEditor,
    // Selected text for executing only selected queries
    pub selected_text: String,
    pub clipboard_multi_segments: Option<Vec<String>>,
    pub clipboard_multi_regions: Option<Vec<crate::editor_selection::SelRegion>>,
    pub clipboard_multi_version: Option<u64>,
    // Cursor position for query extraction
    pub cursor_position: usize,
    // Selection range indices (start inclusive, end exclusive) for advanced editing (indent/outdent)
    pub selection_start: usize,
    pub selection_end: usize,
    // Command Palette & Universal Quick Open
    pub show_command_palette: bool,
    pub command_palette_input: String,
    pub show_theme_selector: bool,
    pub command_palette_items: Vec<String>,
    pub command_palette_selected_index: usize,
    pub quick_open_state: crate::quick_open::QuickOpenState,
    pub theme_selector_selected_index: usize,
    // Flag to request theme selector on next frame
    pub request_theme_selector: bool,
    pub app_theme: crate::config::AppTheme,
    pub ui_mode: crate::config::UiModePreference,
    pub link_editor_theme: bool, // when true editor theme follows app theme
    // Settings window visibility
    pub show_settings_window: bool,
    // Database search functionality
    pub database_search_text: String,
    pub filtered_items_tree: Vec<models::structs::TreeNode>,
    // Cache miss confirmation state
    pub cache_miss_request: Option<(i64, String, String)>, // (connection_id, database_name, table_name)
    pub show_search_results: bool,
    // History search functionality
    pub history_search_text: String,
    pub filtered_history_tree: Vec<models::structs::TreeNode>,
    pub show_clear_history_confirm: bool,
    // Queries search functionality
    pub filtered_queries_tree: Vec<models::structs::TreeNode>,
    // Query folder management
    pub show_create_folder_dialog: bool,
    pub new_folder_name: String,
    pub selected_query_for_move: Option<String>,
    pub show_move_to_folder_dialog: bool,
    pub target_folder_name: String,
    pub parent_folder_for_creation: Option<String>,
    pub selected_folder_for_removal: Option<String>,
    pub folder_removal_map: std::collections::HashMap<i64, String>, // Map hash to folder path
    // Create Table wizard state
    pub show_create_table_dialog: bool,
    pub create_table_wizard: Option<models::structs::CreateTableWizardState>,
    pub create_table_error: Option<String>,
    // Connection pool cleanup tracking
    pub last_cleanup_time: std::time::Instant,
    // Table selection tracking
    pub selected_row: Option<usize>,
    pub selected_cell: Option<(usize, usize)>, // (row_index, column_index)
    // Multi-selection (per page)
    pub selected_rows: BTreeSet<usize>,
    pub selected_columns: BTreeSet<usize>,
    pub last_clicked_row: Option<usize>,
    pub last_clicked_column: Option<usize>,
    // Track if table was recently clicked for focus management
    pub table_recently_clicked: bool,
    // Anchor cell for multi-cell selection in Data table (with shift-click/arrow or drag)
    pub table_sel_anchor: Option<(usize, usize)>,
    // True while user is dragging to select a multi-cell rectangle in Data table
    pub table_dragging: bool,
    // Scroll to selected cell flag
    pub scroll_to_selected_cell: bool,
    // Column width management for resizable columns
    pub column_widths: Vec<f32>, // Store individual column widths
    pub min_column_width: f32,
    // One-frame suppression flag to prevent editor autocomplete reacting to arrow keys consumed by table navigation
    /// One-frame flag set by table arrow navigation to suppress editor autocomplete
    /// reacting to the same left/right arrow key event.
    pub suppress_editor_arrow_once: bool,
    // Gear menu and about / account dialogs
    pub show_about_dialog: bool,
    pub show_account_dialog: bool,
    pub account_dialog_tab: AccountDialogTab,
    // Plugin Extensibility & Wasm Automation
    pub plugin_manager: crate::plugin_runtime::PluginManager,
    pub plugin_modal_state: crate::plugin_runtime::PluginModalState,
    // Avatar texture for profile / top bar
    pub avatar_texture: Option<egui::TextureHandle>,
    pub avatar_texture_url: Option<String>,
    pub avatar_image_receiver:
        Option<std::sync::mpsc::Receiver<Result<(String, egui::ColorImage), String>>>,
    // Preferences persistence
    pub config_store: Option<crate::config::ConfigStore>,
    pub last_saved_prefs: Option<crate::config::AppPreferences>,
    pub prefs_dirty: bool,
    /// Simpan preferensi tertunda (debounce): diisi saat nilai berubah terus
    /// menerus (mis. menyeret lebar panel AI) supaya tidak menulis tiap frame.
    pub prefs_save_due: Option<std::time::Instant>,
    pub prefs_save_feedback: Option<String>,
    pub prefs_last_saved_at: Option<std::time::Instant>,
    pub prefs_loaded: bool,
    // Data directory setting
    pub data_directory: String,
    pub temp_data_directory: String,
    pub show_directory_picker: bool,
    pub directory_picker_result: Option<std::sync::mpsc::Receiver<String>>,
    pub sqlite_path_picker_result: Option<std::sync::mpsc::Receiver<String>>,
    pub temp_sqlite_path: Option<String>,
    // Logo texture
    pub logo_texture: Option<egui::TextureHandle>,
    // Pre-loaded PNG icons for each DB type (key = DatabaseType::icon_key())
    pub db_icon_textures: HashMap<String, egui::TextureHandle>,
    // Database cache for performance
    pub database_cache: std::collections::HashMap<i64, Vec<String>>, // connection_id -> databases
    pub database_cache_time: std::collections::HashMap<i64, std::time::Instant>, // connection_id -> cache time
    // Autocomplete state
    pub show_autocomplete: bool,
    pub autocomplete_suggestions: Vec<String>,
    pub autocomplete_kinds: Vec<models::enums::AutocompleteKind>,
    pub autocomplete_notes: Vec<Option<String>>, // optional description per suggestion
    pub autocomplete_payloads: Vec<Option<String>>, // optional payload such as snippet expansion text
    pub selected_autocomplete_index: usize,
    pub autocomplete_prefix: String,
    /// Offset byte awal prefix saat popup dihitung; beda posisi = popup basi.
    pub autocomplete_prefix_start: usize,
    /// Popup hanya berisi baris "Loading columns…" (tidak bisa dipilih).
    pub autocomplete_loading: bool,
    pub pending_cursor_set: Option<usize>,
    // Keep editor focused for a few frames after actions like autocomplete accept
    pub editor_focus_boost_frames: u8,
    // Enforce caret after autocomplete for a few frames
    pub autocomplete_expected_cursor: Option<usize>,
    pub autocomplete_protection_frames: u8,
    // Tracks whether user has navigated autocomplete popup (ArrowUp/Down or similar)
    pub autocomplete_navigated: bool,
    // Connections whose foreign-key cache has been warmed this session (lazy,
    // one-shot) so SQL-editor JOIN-ON autocomplete works without an open ERD.
    pub fk_cache_warmed: std::collections::HashSet<i64>,
    // (connection_id, database, table_lowercase) whose columns have been lazily
    // fetched+cached this session for autocomplete, so we fetch each at most once.
    pub autocomplete_cols_warmed: std::collections::HashSet<(i64, String, String)>,
    /// Kolom yang sedang di-warm di background (untuk baris "Loading columns…").
    pub autocomplete_cols_pending: std::collections::HashSet<(i64, String, String)>,
    // In-memory column list per (connection_id, table_lowercase). Once resolved
    // (from cache or a live warm-fetch) columns are served from here, so they
    // never "disappear" due to a later SQLite cache-read miss or db-scope
    // mismatch, and we avoid repeated blocking lookups on the UI thread.
    // Key menyertakan database: tabel bernama sama di database lain tidak tertukar.
    pub autocomplete_cols_mem: std::collections::HashMap<(i64, String, String), Vec<String>>,
    // In-memory foreign keys per (connection_id, database_name) for autocomplete.
    // Avoids repeated blocking SQLite queries during query editor rendering.
    pub autocomplete_fks_mem:
        std::collections::HashMap<(i64, String), Vec<models::structs::ForeignKey>>,
    // In-memory table list per (connection_id, database_name) for autocomplete.
    pub autocomplete_tables_mem: std::collections::HashMap<(i64, String), Vec<String>>,
    // In-memory column types per (connection_id, database, table_lowercase, column_lowercase).
    pub autocomplete_col_types_mem:
        std::collections::HashMap<(i64, String, String, String), String>,
    /// Frekuensi pemilihan saran per label (sesi ini) untuk ranking autocomplete.
    pub autocomplete_usage: std::collections::HashMap<String, u32>,
    /// Statistik tabel/kolom/join dari riwayat query, per koneksi.
    pub autocomplete_usage_stats:
        std::collections::HashMap<i64, std::sync::Arc<crate::autocomplete::UsageStats>>,
    /// Koneksi yang statistik riwayatnya sudah diminta (sekali per sesi).
    pub autocomplete_usage_requested: std::collections::HashSet<i64>,
    /// Index per (connection_id, database) → tabel lowercase → daftar index.
    pub autocomplete_indexes_mem: std::collections::HashMap<
        (i64, String),
        std::sync::Arc<std::collections::HashMap<String, Vec<crate::autocomplete::IndexDef>>>,
    >,
    pub autocomplete_indexes_requested: std::collections::HashSet<(i64, String)>,
    /// Panel Index Check (status index statement di kursor, muncul otomatis).
    pub index_check: crate::index_check::IndexCheckState,
    /// Rekomendasi performa untuk statement di kursor, tampil di kaki popup.
    pub autocomplete_hint: Option<crate::autocomplete::IndexAdvice>,
    // Background receiver and sender for non-blocking autocomplete warm tasks
    pub autocomplete_warm_receiver: Option<Receiver<AutocompleteWarmResult>>,
    pub autocomplete_warm_sender: Sender<AutocompleteWarmResult>,
    // Ensure selection is cleared on the next frame after a destructive action (e.g., Delete)
    pub selection_force_clear: bool,
    // Multi-cursor support: additional caret positions (primary caret tracked separately)
    pub extra_cursors: Vec<usize>,
    pub last_editor_text: String, // For detecting text changes in multi-cursor mode (deprecated; will derive from editor.text)
    // Syntax highlighting cache (text_hash -> LayoutJob)
    pub highlight_cache: crate::syntax_ts::HighlightCache,
    pub last_highlight_hash: Option<u64>,
    // New per-line highlight cache was used by the removed custom editor; no longer needed
    // Index dialog
    pub show_index_dialog: bool,
    pub index_dialog: Option<models::structs::IndexDialogState>,
    // Bottom panel view mode (Data / Structure)
    pub table_bottom_view: models::structs::TableBottomView,
    // State Map view (peta walkers + cache layer geometry)
    pub geo_map_state: crate::geo_map::MapViewState,
    // Cache riwayat plan EXPLAIN untuk view Compare
    pub explain_history: crate::query_profiler::history::ExplainHistoryCache,
    // Cached structure info for current table
    pub structure_columns: Vec<models::structs::ColumnStructInfo>,
    pub structure_indexes: Vec<models::structs::IndexStructInfo>,
    // Selection for Structure views (independent from Data grid selection)
    pub structure_selected_row: Option<usize>,
    pub structure_selected_cell: Option<(usize, usize)>,
    // Anchor cell for multi-cell selection in Structure views (with shift-click or drag)
    pub structure_sel_anchor: Option<(usize, usize)>,
    // True while user is dragging mouse to select a multi-cell rectangle in Structure
    pub structure_dragging: bool,
    // Pending drop index confirmation
    pub pending_drop_index_name: Option<String>,
    pub pending_drop_index_stmt: Option<String>,
    // Pending drop column confirmation
    pub pending_drop_column_name: Option<String>,
    pub pending_drop_column_stmt: Option<String>,
    // Pending drop Mongo collection confirmation
    pub pending_drop_collection: Option<(i64, String, String)>, // (connection_id, db, collection)
    /// Memo kolom primary key hasil query live, per (koneksi, database,
    /// tabel): (waktu ambil, masa berlaku, kolom).
    pub pk_columns_memo:
        HashMap<(i64, String, String), (std::time::Instant, std::time::Duration, Vec<String>)>,
    /// Hasil drop collection MongoDB yang dijalankan di runtime latar.
    pub drop_collection_channel: (
        Sender<DropCollectionOutcome>,
        Receiver<DropCollectionOutcome>,
    ),
    // Pending drop table confirmation
    pub pending_drop_table: Option<(i64, String, String, String)>, // (connection_id, database, table, stmt)
    /// Dialog dan fetch latar belakang untuk aksi objek skema (lihat `schema_actions`).
    pub schema_ui: schema_actions::SchemaUiState,
    /// Dialog import/ekspor/transfer (Data Files, Transfer To, Data Compare, …).
    pub transfer_ui: transfer_ui::TransferUiState,
    // Pending drop database confirmation
    pub pending_drop_database: Option<models::structs::PendingDropDatabase>,
    // Pending delete connection confirmation
    pub pending_delete_connection: Option<(i64, String)>, // (connection_id, connection_name)
    pub pending_delete_http_request: Option<(String, String)>, // (request_id, request_name)
    pub pending_rename_http_request: Option<(String, String, String)>, // (request_id, current_name, edit_name)
    pub pending_delete_http_folder: Option<(String, String, String)>, // (workspace_id, folder_id, folder_name)
    /// Dialog Edit Auth… folder atau collection HTTP.
    pub pending_edit_http_auth: Option<crate::http_collection::ParentAuthEdit>,
    /// Sign-in OAuth 2.0 dari dialog Edit Auth: (workspace, folder, job).
    pub(crate) folder_oauth_flow: Option<(
        String,
        Option<String>,
        crate::window_egui::http_oauth_jobs::OAuthFlowJob,
    )>,
    pub pending_rename_http_folder: Option<(String, String, String, String)>, // (workspace_id, folder_id, current_name, edit_name)
    pub pending_create_http_folder: Option<(String, Option<String>, String, String)>, // (workspace_id, parent_folder_id, parent_display_name, input_folder_name)
    pub pending_create_http_workspace: Option<String>, // input_workspace_name
    pub pending_delete_http_workspace: Option<(String, String)>, // (workspace_id, workspace_name)
    pub pending_rename_http_workspace: Option<(String, String, String)>, // (workspace_id, current_name, edit_name)
    pub pending_rename_connection_folder: Option<(String, String, String)>, // (folder_path, current_name, edit_name)
    pub pending_rename_query_folder: Option<(String, String, String)>, // (relative_path, current_name, edit_name)
    // Drag and drop tracking for HTTP Connections in sidebar
    pub dragged_http_conn_id: Option<i64>,
    // Structure view column widths (separate from data grid)
    pub structure_col_widths: Vec<f32>,     // for columns table
    pub structure_idx_col_widths: Vec<f32>, // for indexes table
    pub structure_sub_view: models::structs::StructureSubView,
    // Track last loaded structure target to avoid redundant reloads on tab toggles
    pub last_structure_target: Option<(i64, String, String)>, // (connection_id, database, table)
    // Flag to force next structure load even if target unchanged (used by manual refresh)
    pub request_structure_refresh: bool,
    pub is_refreshing_structure: bool,
    // Inline add/edit column state for Structure -> Columns
    pub adding_column: bool,
    pub new_column_name: String,
    pub new_column_type: String,
    pub new_column_nullable: bool,
    pub new_column_default: String,
    pub new_column_comment: String,
    pub editing_column: bool,
    pub edit_column_original_name: String,
    pub edit_column_name: String,
    pub edit_column_type: String,
    pub edit_column_nullable: bool,
    pub edit_column_default: String,
    pub edit_column_comment: String,
    // Inline add-index state for Structure -> Indexes
    pub adding_index: bool,
    pub new_index_name: String,
    pub new_index_method: String,
    pub new_index_unique: bool,
    pub new_index_columns: String,
    // SQL filter/where clause for data table
    pub sql_filter_text: String,
    // Flag to indicate if current data is from table browse (true) or manual query (false)
    pub is_table_browse_mode: bool,
    // Store original query for manual queries (to apply filters)
    // Self-update functionality
    pub update_info: Option<crate::self_update::UpdateInfo>,
    pub show_update_dialog: bool,
    pub update_check_in_progress: bool,
    pub update_check_error: Option<String>,
    pub last_update_check: Option<std::time::Instant>,
    pub update_download_in_progress: bool,
    pub auto_check_updates: bool,
    pub manual_update_check: bool, // Track if update check was manually triggered
    // Lightweight notification (toast) instead of full dialog for auto updates
    pub show_update_notification: bool,
    pub update_download_started: bool,
    pub update_installed: bool,
    pub update_install_receiver: Option<std::sync::mpsc::Receiver<bool>>, // receive success flag
    pub update_stage: crate::auto_updater::UpdateStage,
    pub update_stage_receiver: Option<std::sync::mpsc::Receiver<crate::auto_updater::UpdateStage>>,
    /// State perintah `tabular` di PATH (Settings > Command Line).
    pub(crate) shell_command_ui: shell_command_ui::ShellCommandUi,
    /// macOS only: path to the staged update helper shell script.
    /// Populated when `UpdateStage::Completed(Some(path))` is received;
    /// passed to `restart_app()` on "Restart Now".
    pub staged_update_script: Option<std::path::PathBuf>,
    pub enable_debug_logging: bool, // New field for debug logging
    /// Timeout query per statement dalam detik (0 = tanpa batas).
    pub query_timeout_secs: u32,
    /// Jumlah baris maksimum yang disimpan dari satu result set tanpa paginasi.
    pub max_result_rows: u32,
    /// Batas baris sekali pakai untuk run berikutnya ("Run Without Row
    /// Limit"); dikembalikan ke `None` setelah job dikirim.
    pub next_run_max_rows: Option<u32>,
    /// Pemeriksa file `.sql` tab yang berubah di luar Tabular.
    pub(crate) sql_file_watch: sql_file_watch::SqlFileWatch,
    /// Notifikasi OS saat query panjang selesai dan jendela tidak fokus (I4).
    pub notify_long_queries: bool,
    /// Ambang durasi (detik) untuk notifikasi OS.
    pub notify_threshold_secs: u32,
    /// Jendela aplikasi sedang fokus; diperbarui tiap frame.
    pub window_focused: bool,
    /// Rincian waktu eksekusi terakhir per tab (kunci: `QueryTab::id`).
    pub query_timings_by_tab:
        std::collections::HashMap<usize, crate::connection::timing::QueryTiming>,
    /// Jendela Query Insights dan popup riwayat load tabel (I1, I2).
    pub query_stats_view: query_stats_ui::InsightsState,
    /// Akses agent MCP per koneksi, klien, log aktivitas, dan dialog persetujuan (K1, K2, K4).
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub agent_access: agent_access_ui::AgentAccessState,
    /// Buka kembali tab dari sesi sebelumnya saat startup.
    pub restore_session: bool,
    /// Tampilkan database/schema sistem di sidebar (lihat `schema_objects::show_system_objects`).
    pub show_system_objects: bool,
    /// Aksi tutup tab yang menunggu konfirmasi (ada perubahan belum disimpan).
    pub pending_tab_close: Option<crate::session_restore::PendingTabClose>,
    /// Dialog konfirmasi keluar aplikasi sedang tampil.
    pub show_quit_confirm: bool,
    /// User sudah mengonfirmasi keluar; permintaan close berikutnya diteruskan.
    pub quit_confirmed: bool,
    /// Pemulihan sesi sudah dijalankan (sekali per proses).
    pub session_restore_done: bool,
    /// Halaman startup (Welcome / What's New) sudah diputuskan untuk sesi ini.
    pub startup_page_done: bool,
    /// `sync_system_theme` sudah membaca tampilan OS langsung sejak mulai mengikuti.
    pub theme_follow_primed: bool,
    pub session_last_check: Option<std::time::Instant>,
    pub session_last_fingerprint: Option<u64>,
    // Auto updater instance
    pub auto_updater: Option<crate::auto_updater::AutoUpdater>,
    // Preferences window active tab
    pub settings_active_pref_tab: PrefTab,
    /// Kueri pencarian Preferences (kosong = navigasi tab biasa).
    pub settings_search: String,
    /// Baris yang dituju hasil pencarian, disorot sebentar.
    pub(crate) settings_search_target: Option<settings_index::SettingTarget>,
    /// Fokuskan kolom pencarian pada frame berikutnya.
    pub settings_search_focus: bool,
    // Lightweight settings context menu (gear popup)
    pub show_settings_menu: bool,
    // Query execution wait when pool is being created
    pub pool_wait_in_progress: bool,
    pub pool_wait_connection_id: Option<i64>,
    pub pool_wait_query: String,
    pub pool_wait_started_at: Option<std::time::Instant>,
    // Spreadsheet editing state
    pub spreadsheet_state: crate::models::structs::SpreadsheetState,
    // Lapce buffer integration for editor (replaces egui_code_editor)
    // Deprecated standalone lapce buffer (now integrated in EditorBuffer)
    // pub lapce_buffer: Option<Buffer>,
    // Track newly created/duplicated rows for highlighting
    pub newly_created_rows: std::collections::HashSet<usize>,
    // --- Query AST Debug Panel (feature gated at runtime; safe if feature off) ---
    pub show_query_ast_debug: bool,
    pub last_compiled_sql: Option<String>,
    pub last_compiled_headers: Vec<String>,
    pub last_debug_plan: Option<String>,
    pub last_cache_hits: u64,
    pub last_cache_misses: u64,
    pub last_plan_hash: Option<u64>,
    pub last_plan_cache_key: Option<String>,
    pub last_ctes: Option<Vec<String>>, // names of remaining CTEs after rewrites
    pub sql_semantic_snapshot: Option<Arc<crate::syntax_ts::SqlSemanticSnapshot>>,
    pub lint_messages: Vec<query_tools::LintMessage>,
    pub show_lint_panel: bool,
    // Lint panel auto-hide timer
    pub lint_panel_shown_at: Option<std::time::Instant>,
    pub lint_panel_auto_hide_ms: u64,
    pub lint_panel_pinned: bool,
    pub auto_format_on_execute: bool,
    // Auto-refresh execute from history
    pub auto_refresh_active: bool,
    pub auto_refresh_interval_seconds: u32,
    pub auto_refresh_last_run: Option<std::time::Instant>,
    pub auto_refresh_query: Option<String>,
    pub auto_refresh_connection_id: Option<i64>,
    pub show_auto_refresh_dialog: bool,
    pub auto_refresh_interval_input: String,
    pub redis_browser_auto_refresh_default_seconds: u32,
    // Query execution message panel (similar to TablePlus message tab)
    pub query_message: String,
    pub query_message_is_error: bool,
    pub show_message_panel: bool,
    pub message_shown_at: Option<std::time::Instant>,
    pub message_panel_height: f32, // Height of message panel in pixels
    pub query_message_display_buffer: String, // Buffer for TextEdit to maintain selection state
    pub last_executed_sql: String,
    pub last_statement_type: crate::models::structs::StatementType,
    pub last_affected_rows: Option<usize>,
    pub last_execution_duration_ms: u128,
    // Custom Views state
    pub show_add_view_dialog: bool,
    pub new_view_name: String,
    pub new_view_query: String,
    pub new_view_connection_id: Option<i64>,
    pub edit_view_original_name: Option<String>,
    // Result of the background custom-view save (Ok = persisted, Err = message)
    pub custom_view_save_receiver: Option<std::sync::mpsc::Receiver<Result<(), String>>>,

    pub global_backspace_pressed: bool,
    pub sidebar_visible: bool,
    pub auto_hide_menu_bar: bool,
    /// Status bar di bawah window (pref).
    pub show_status_bar: bool,
    /// Tema mengikuti tampilan terang/gelap sistem operasi.
    pub follow_system_theme: bool,
    /// Tema terang yang dipakai saat sistem dalam mode terang.
    pub system_light_theme: crate::config::AppTheme,
    /// Skala antarmuka yang disimpan (zoom egui).
    pub ui_scale: f32,
    /// Zoom terakhir yang diminta ke egui (bukan preferensi; lihat `ui_scale::tick`).
    pub ui_scale_applied: Option<f32>,
    /// Permintaan zoom terakhir belum terlihat di `ctx.zoom_factor()`.
    pub ui_scale_settling: bool,
    /// Tampilkan tab Welcome saat tidak ada sesi yang dipulihkan.
    pub show_welcome_on_startup: bool,
    /// Versi terakhir yang What's New-nya sudah ditampilkan.
    pub last_seen_version: String,
    /// Select mode grid hasil: ketukan dan seretan menyeleksi tanpa Cmd/Shift. Tidak disimpan.
    pub grid_select_mode: bool,
    /// Baris tombol bantu di atas keyboard layar (lihat `touch_keys`).
    pub touch_key_row: bool,
    /// Preferensi Liquid Glass (lihat `window_chrome::glass`).
    pub liquid_glass: bool,
    /// Id tema buatan user yang dipilih (kosong = tema bawaan); lihat `user_theme_ui`.
    pub custom_theme: String,
    pub(crate) user_themes: user_theme_ui::UserThemeState,
    /// Item activity bar yang disembunyikan (lihat `activity_bar::is_hidden`).
    pub hidden_activity_items: String,
    /// Statistik waktu frame UI (lihat `perf_overlay`).
    pub(crate) frame_stats: crate::frame_stats::FrameStats,
    /// View > Performance Overlay (preferensi `perf_overlay`, atau dipaksa
    /// `TABULAR_PERF_OVERLAY=1`).
    pub(crate) show_perf_overlay: bool,
    /// Preferensi mode Vim di editor SQL.
    pub vim_mode: bool,
    /// Keadaan Vim (mode, operator tertunda, register); tidak disimpan.
    pub(crate) vim: crate::editor::vim::Vim,
    /// Hasil yang dibuka di jendela sendiri (`result_windows`); tidak disimpan.
    pub(crate) result_windows: Vec<result_windows::ResultWindow>,
    /// Tab pane-capable di jendela sendiri (`tab_windows`); tidak disimpan.
    pub(crate) tab_windows: Vec<tab_windows::TabWindow>,
    pub(crate) next_result_window_id: u64,
    /// Jendela Notifications (riwayat toast) terbuka.
    pub show_notification_center: bool,
    /// Jendela Background Tasks dari status bar terbuka.
    pub show_tasks_popup: bool,
    pub menu_bar_revealed: bool,

    // Replication dialog state
    pub show_add_replication_dialog: bool,
    pub replication_dialog: Option<crate::models::structs::ReplicationDialogState>,
    pub replication_setup_receiver: Option<std::sync::mpsc::Receiver<Result<String, String>>>,

    // Background fetch tracking
    pub fetching_databases: std::collections::HashSet<i64>,

    // Subfolder creation dialog
    pub show_create_subfolder_dialog: bool,
    pub new_subfolder_name: String,
    pub subfolder_parent_path: String,
    // Standalone (empty) connection folder paths
    pub connection_folders: Vec<String>,
    /// Project (root folder Connections/Queries/HTTP + environment + memory agent).
    pub projects: project_ui::ProjectsState,

    // --- AI Assistant ---
    pub show_ai_panel: bool,
    /// Panel geser "Query History" di sisi kanan editor (lihat `history_panel`).
    pub show_history_panel: bool,
    pub ai_panel_width: f32,
    /// Panel "Query Diagram" per tab (kunci: `QueryTab::id`).
    pub query_insights: std::collections::HashMap<usize, query_insight::QueryInsight>,
    /// Lebar panel "Query Diagram" di kanan editor.
    pub query_insight_width: f32,
    /// Jendela "Fix with AI" untuk query yang gagal (lihat `ai_fix`).
    pub ai_fix: Option<ai_fix::AiFixState>,
    /// Jendela "Harness History": query sering dijalankan jadi file terdokumentasi.
    pub history_harness: Option<history_harness_ui::HistoryHarnessState>,
    pub ai_input: String,
    pub ai_is_loading: bool,
    pub ai_error: Option<String>,
    // Transkrip chat + giliran yang sedang berjalan (lihat editor::render_ai_panel)
    pub ai_chat: Vec<models::structs::AiChatMessage>,
    pub ai_stream_receiver: Option<std::sync::mpsc::Receiver<crate::agent::harness::AgentEvent>>,
    pub ai_cancel: Option<crate::agent::harness::CancelHandle>,
    /// Perakitan konteks (API, git, history) yang berjalan di thread latar
    /// sebelum giliran chat dikirim; lihat `ai_context_jobs`.
    pub ai_context_job: Option<ai_context_jobs::AiContextJob>,
    /// Sertakan endpoint API / proses bisnis / integration test di prompt.
    pub ai_context_api: bool,
    /// Sertakan pemakaian tabel di kode repository dan commit git terbaru.
    pub ai_context_git: bool,
    /// Sertakan query history yang mirip.
    pub ai_context_history: bool,
    /// Tab lain yang dilampirkan sebagai konteks (QueryTab::id); tab aktif selalu ikut
    pub ai_attached_tab_ids: Vec<usize>,
    pub ai_live_edit_parser: Option<crate::agent::live_edit::LiveEditParser>,
    pub ai_live_edit_active: Option<models::structs::ActiveLiveEdit>,
    pub ai_markdown_cache: egui_commonmark::CommonMarkCache,
    /// Badge "N tables" di header panel AI (lihat editor::ai_schema_badge)
    pub ai_schema_badge: Option<models::structs::AiSchemaBadge>,
    /// Konfirmasi "New chat": klik kedua sebelum waktu ini menghapus percakapan
    pub ai_confirm_clear_until: Option<std::time::Instant>,
    // Persisted AI settings (mirrored from prefs for fast read during rendering)
    pub ai_api_key: String,
    pub ai_model: String,
    pub ai_provider: crate::config::AiProvider,
    pub ai_base_url: String,
    /// Profil semua CLI agent, keyed by kind (selalu 4 entri).
    pub ai_cli_profiles:
        std::collections::BTreeMap<crate::config::CliAgentKind, crate::config::CliAgentProfile>,
    /// Target untuk fitur non-chat; juga fallback picker.
    pub ai_default_target: crate::config::ChatTarget,
    /// Pilihan picker di panel chat (dipersist sebagai `ai_chat_target`).
    pub ai_chat_target: crate::config::ChatTarget,
    /// Target yang dipakai giliran yang sedang berjalan; menentukan `kind` saat
    /// `AgentEvent::Session` diterima.
    pub ai_turn_target: Option<crate::config::ChatTarget>,
    /// Sesi CLI aktif; hanya dipakai bila `kind` sama dengan target giliran berikutnya.
    pub ai_session: Option<models::structs::AgentSession>,
    /// MCP server luar untuk chat HTTP API (K5); lihat `ai_mcp_ui`.
    pub ai_mcp: ai_mcp_ui::AiMcpUiState,
    /// Riwayat sesi AI Assistant (K6); lihat `ai_history_ui`.
    pub ai_history: ai_history_ui::AiHistoryState,
    /// Tab agent yang sedang diedit di Settings (tidak dipersist).
    pub ai_settings_cli_tab: crate::config::CliAgentKind,
    /// Status registrasi MCP global per agent (agy, gemini).
    pub ai_cli_mcp:
        std::collections::HashMap<crate::config::CliAgentKind, models::structs::McpStatus>,
    /// Daftar model per agent yang diambil langsung dari CLI (agy).
    pub ai_cli_models:
        std::collections::HashMap<crate::config::CliAgentKind, models::structs::CliModelsStatus>,
    pub ai_cli_auto_apply_edits: bool,
    // Temp buffers for settings UI
    pub ai_settings_api_key_input: String,
    pub ai_settings_model_input: String,
    pub ai_settings_base_url_input: String,
    // Hasil "Test" dan pemeriksaan registrasi MCP di settings (dijalankan di thread)
    pub ai_cli_test_receiver: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pub ai_cli_test_result: Option<Result<String, String>>,
    // Vault Obsidian sebagai memory AI (lihat `crate::obsidian`)
    pub ai_obsidian_vault_path: String,
    pub ai_obsidian_enabled: bool,
    pub ai_obsidian_allow_write: bool,
    /// Hasil sinkronisasi indeks terakhir; `None` sebelum pernah diindeks.
    pub ai_obsidian_index: Option<Result<crate::vector_index::NoteSyncStats, String>>,
    pub ai_obsidian_index_receiver:
        Option<std::sync::mpsc::Receiver<Result<crate::vector_index::NoteSyncStats, String>>>,
    /// Pesan hasil "Save to vault" terakhir dari panel chat.
    pub ai_obsidian_save_message: Option<Result<String, String>>,
    /// Preferensi: saran AI inline (ghost text) di editor SQL.
    pub ai_inline_suggestions: bool,
    /// State ghost text editor (request berjalan, saran aktif, debounce).
    pub ghost: crate::editor_ghost::GhostState,
    // Inline --AI ... -- block processing
    pub ai_inline_processed: std::collections::HashSet<u64>,
    // (block_hash, placeholder_start, placeholder_end, rx)
    #[allow(clippy::type_complexity)]
    pub ai_inline_receiver: Option<(
        u64,
        usize,
        usize,
        std::sync::mpsc::Receiver<Result<String, String>>,
    )>,
    // Centralized, non-blocking toast/notification surface (see notifications.rs)
    pub toasts: notifications::ToastManager,
    /// Proses yang berjalan di background (panel bawah sidebar).
    pub background_tasks: background_tasks::BackgroundTasks,
    /// Job database dari worker latar (refresh, daftar database, pool, …);
    /// dicerminkan ke `background_tasks` oleh `db_jobs::sync_db_jobs`.
    pub db_jobs: db_jobs::DbJobs,
    /// State tab Git (repository, status, job latar, Merge Review).
    pub git: git_jobs::GitUiState,
    /// Draf halaman Preferences › HTTP Client.
    pub http_client_prefs: http_client_prefs::HttpClientPrefsState,
    /// Jendela Cookie Jar (None = tertutup).
    pub cookies_window: Option<http_cookies_ui::CookiesWindow>,
    /// Jendela perbandingan dua respons HTTP (None = tertutup).
    pub(crate) http_diff: Option<http_diff_ui::DiffWindow>,
    /// Import/ekspor collection HTTP: picker, dialog URL/ekspor, re-sync.
    pub(crate) http_import: http_import_ui::ImportUi,
    /// Repository setup otomatis (koneksi, API, diagram dari folder git) dan
    /// watcher perubahannya.
    pub repo_setup: repo_setup_jobs::RepoSetupState,
    /// Multi-source Comparison: daftar tersimpan, job background, hasil terakhir.
    pub multi_compare: multi_compare_jobs::MultiCompareUi,
    /// Integration Testing: run suite, generate AI, hasil terakhir per suite.
    pub integration_tests: integration_test_jobs::IntegrationTestUi,
    /// Ringkasan Project Home per project id.
    pub project_home: project_home_ui::HomeCache,
    /// Panel terminal tersemat: shell lokal (desktop) dan sesi SSH.
    pub terminal: terminal_ui::TerminalUi,
    /// Mock server yang berjalan, per id collection HTTP (desktop saja).
    /// Drop handle = listener berhenti.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub mock_servers: std::collections::HashMap<String, crate::mock_server::MockServerHandle>,
    /// Langganan Redis Pub/Sub per id tab. Drop handle = task berhenti dan
    /// koneksi langganan lepas.
    pub redis_pubsub: std::collections::HashMap<usize, crate::redis_pubsub::PubSubHandle>,
    /// Lipatan editor milik tab aktif (ditukar dengan `QueryTab::folds`).
    pub editor_folds: crate::editor_folding::FoldState,
    /// Bookmark baris tab aktif (ditukar dengan `QueryTab::bookmarks`).
    pub editor_bookmarks: std::collections::BTreeSet<usize>,
    /// Popup daftar bookmark (Editor: Go to Bookmark…).
    pub show_bookmark_list: bool,
    /// Jendela jejak lintas alat (tabel/endpoint).
    pub trail: trail_ui::TrailState,
    /// Jendela "API Documentation" (Wave 7D).
    pub api_docs: api_docs_ui::ApiDocsUi,
    /// Profil SSH dan kredensial (daftar, jendela pengelola).
    pub profiles: profiles_ui::ProfilesUi,
    /// Jendela "Files" lewat SSH/SFTP per koneksi (Wave 7I, desktop saja).
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub sftp: sftp_ui::SftpUi,
    /// Jendela "Generate Test Data" (Wave 7G).
    pub test_data: test_data_ui::TestDataUi,
    /// State integrasi platform: deep link, Handoff, environment koneksi, Touch ID.
    pub platform_ui: platform_ui::PlatformUiState,
    // Visual data filter state for table browsing
    pub visual_filter: models::structs::VisualFilterState,
    // Dedicated Cell Value Inspector (JSON, Hex, Image, Raw Virtual Text)
    pub cell_inspector: crate::data_table::CellInspectorState,
    // Fitur data grid: review/undo/rewind, find, highlight, kolom (lihat data_table::grid_state)
    pub grid_ext: crate::data_table::GridExtState,
    /// Editor dokumen MongoDB yang terbuka (Edit/Duplicate/Insert).
    pub(crate) mongo_doc_editor: Option<mongo_document_editor::MongoDocEditor>,
    /// Hapus dokumen MongoDB yang menunggu konfirmasi.
    pub(crate) mongo_doc_delete: Option<mongo_document_editor::MongoDocDelete>,
    // Pinned columns for data table freeze
    pub pinned_columns: std::collections::HashSet<String>,
    // CSV Import wizard
    pub show_csv_import_dialog: bool,
    pub csv_import_state: Option<models::structs::CsvImportState>,
    // Rename symbol dialog (F2 in editor)
    pub rename_symbol_active: bool,
    pub rename_symbol_old: String,
    pub rename_symbol_new: String,
    // Scroll offsets synced between sticky header and data grid
    pub data_scroll_x: f32,
    pub data_scroll_y: f32,
    // Cached connection-type lookup rebuilt only when connections list changes
    pub cached_connection_types: std::collections::HashMap<i64, models::enums::DatabaseType>,
    // Pending clipboard text (written to egui clipboard on next frame)
    pub pending_clipboard_text: Option<String>,
    /// Pengambilan skema diagram ERD yang sedang berjalan di background.
    pub diagram_schema_jobs: Vec<diagram::DiagramSchemaJob>,
    /// Tab fokus diagram (dari Quick Open) yang menunggu skema database-nya.
    pub diagram_focus_requests: Vec<diagram::DiagramFocusRequest>,
    /// Pemindaian repository group diagram (saran tabel) yang sedang berjalan.
    pub diagram_repo_scan_jobs: Vec<diagram::DiagramRepoScanJob>,
    /// Penyimpanan diagram ke tabel `diagram_by_tabular` yang sedang berjalan.
    pub diagram_db_save_jobs: Vec<diagram_db_sync::DiagramDbSaveJob>,
    /// Generate alur bisnis flow card (AI) yang sedang berjalan, satu per diagram.
    pub diagram_flow_jobs: Vec<diagram_flow_jobs::DiagramFlowGenJob>,
    // Backup & Restore dialogs
    pub show_backup_dialog: bool,
    pub show_restore_dialog: bool,
    pub backup_state: Option<crate::dialog_backup_restore::BackupDialogState>,
    pub restore_state: Option<crate::dialog_backup_restore::RestoreDialogState>,
    // Copy Database dialog
    pub show_copy_database_dialog: bool,
    pub copy_database_state: Option<crate::dialog_copy_database::CopyDatabaseDialogState>,

    // ─── Sync & Collaboration ────────────────────────────────────────────────
    /// Logged-in Tabular cloud account (None = not signed in)
    pub sync_account: Option<crate::sync::TabularAccount>,
    /// URL of the tabular-server instance
    pub sync_server_url: String,
    /// Whether cloud sync is enabled by the user
    pub sync_enabled: bool,
    /// Current sync status (Offline / Syncing / Synced / Error)
    pub sync_status: crate::sync::SyncStatus,
    /// CRDT collaborative editor state (None = not in a room)
    pub crdt_state: Option<crate::sync::crdt_editor::CrdtEditorState>,
    /// Known collab rooms for the current user
    pub collab_rooms: Vec<crate::sync::CollabRoom>,
    /// Show the floating collab panel
    pub show_collab_panel: bool,
    /// Editable buffer for the Display Name field in Account / Profile dialog
    pub profile_display_name_input: String,
    /// Editable buffer for the Avatar URL field in Account / Profile dialog
    pub profile_avatar_url_input: String,
    /// Apakah popup menu "Upload / URL" untuk avatar sedang tampil
    pub show_avatar_change_menu: bool,
    /// Apakah inline URL input untuk avatar sedang tampil
    pub show_avatar_url_input: bool,
    /// Editable buffer for the Username field in Settings → Sync & Account
    pub profile_username_input: String,
    /// Editable buffer for the Phone field in Settings → Sync & Account
    pub profile_phone_input: String,
    /// Async receiver for the profile save result
    pub profile_update_receiver:
        Option<std::sync::mpsc::Receiver<Result<crate::sync::api_client::RemoteUser, String>>>,
    /// Whether the "Delete Account" confirmation modal is open.
    pub show_delete_account_dialog: bool,
    /// Buffer for the type-to-confirm field in that modal — deletion is only
    /// enabled once this matches the signed-in email exactly.
    pub delete_account_confirm_input: String,
    /// Async receiver for the account deletion result — `Ok(email)` on success.
    pub delete_account_receiver: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    /// Last account-deletion failure, shown inside the modal.
    pub delete_account_error: Option<String>,
    // ── Moderation: block & report (App Store Guideline 1.2) ────────────────
    /// Target of the open "Report" modal: `(user_id, display label)`.
    pub report_target: Option<(String, String)>,
    /// Selected reason key — 'abuse' | 'harassment' | 'spam' | 'illegal' | 'other'.
    pub report_reason: String,
    /// Free-text detail the reporter typed.
    pub report_details: String,
    /// Async receiver for the report submission.
    pub report_receiver: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    pub report_error: Option<String>,
    /// Target of the open "Block user" confirmation: `(user_id, display label)`.
    pub block_target: Option<(String, String)>,
    /// Async receiver for a block/unblock — `Ok(user_id)`.
    pub block_receiver: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    /// Everyone the signed-in account has blocked, for the unblock list.
    pub blocked_users: Vec<crate::sync::api_client::BlockedUser>,
    pub blocked_users_receiver: Option<
        std::sync::mpsc::Receiver<Result<Vec<crate::sync::api_client::BlockedUser>, String>>,
    >,
    /// Input for creating a new collab room
    pub new_collab_room_name: String,
    /// Async receiver for room list refresh
    pub collab_rooms_receiver:
        Option<std::sync::mpsc::Receiver<anyhow::Result<Vec<crate::sync::CollabRoom>>>>,
    /// Async receiver for room creation result
    pub collab_room_create_receiver:
        Option<std::sync::mpsc::Receiver<anyhow::Result<crate::sync::CollabRoom>>>,
    /// Async receiver for room deletion result
    pub collab_room_delete_receiver: Option<std::sync::mpsc::Receiver<anyhow::Result<String>>>,
    // Teams state
    pub teams: Vec<crate::sync::api_client::RemoteTeam>,
    pub new_team_name: String,
    pub new_team_desc: String,
    pub expanded_team_ids: std::collections::HashSet<String>,
    pub show_add_member_team_ids: std::collections::HashSet<String>,
    pub team_members:
        std::collections::HashMap<String, Vec<crate::sync::api_client::RemoteTeamMember>>,
    pub team_add_member_inputs: std::collections::HashMap<String, (String, usize, usize)>,
    pub show_add_member_dialog: bool,
    pub add_member_target_team_id: Option<String>,
    pub add_member_identifier: String,
    pub add_member_role_idx: usize,
    pub add_member_search_results: Vec<crate::sync::api_client::RemoteUser>,
    pub add_member_search_in_progress: bool,
    pub add_member_search_query: String,
    pub add_member_search_receiver:
        Option<std::sync::mpsc::Receiver<anyhow::Result<Vec<crate::sync::api_client::RemoteUser>>>>,
    pub teams_receiver:
        Option<std::sync::mpsc::Receiver<anyhow::Result<Vec<crate::sync::api_client::RemoteTeam>>>>,
    pub team_create_receiver:
        Option<std::sync::mpsc::Receiver<anyhow::Result<crate::sync::api_client::RemoteTeam>>>,
    pub team_delete_receiver: Option<std::sync::mpsc::Receiver<anyhow::Result<String>>>,
    pub team_to_delete: Option<(String, String)>,
    pub team_members_receiver: Option<
        std::sync::mpsc::Receiver<(
            String,
            anyhow::Result<Vec<crate::sync::api_client::RemoteTeamMember>>,
        )>,
    >,
    pub team_add_member_receiver: Option<std::sync::mpsc::Receiver<(String, anyhow::Result<()>)>>,
    // Share Folder state
    pub show_share_folder_dialog: bool,
    pub share_folder_target: Option<(String, String)>,
    pub share_folder_selected_team_id: Option<String>,
    pub share_folder_type_idx: usize,
    pub share_folder_path_input: String,
    pub share_folder_receiver: Option<std::sync::mpsc::Receiver<anyhow::Result<()>>>,
    pub shared_folders_cache: Vec<crate::sync::api_client::RemoteSharedFolder>,
    pub shared_folders_receiver: Option<
        std::sync::mpsc::Receiver<anyhow::Result<Vec<crate::sync::api_client::RemoteSharedFolder>>>,
    >,
    // Login dialog state
    pub sync_login_pending: bool,
    pub sync_token_input: String,
    pub sync_login_error: Option<String>,
    pub sync_auth_receiver:
        Option<std::sync::mpsc::Receiver<Result<crate::sync::api_client::TokenResponse, String>>>,
    pub sync_refresh_receiver:
        Option<std::sync::mpsc::Receiver<Result<crate::sync::TabularAccount, String>>>,
    /// Number of consecutive token refresh failures. Stops retrying after MAX_REFRESH_ATTEMPTS.
    pub sync_refresh_attempt_count: u32,
    /// True once we have shown the "session expired" toast, so it only fires once per exhaustion cycle.
    pub sync_session_expired_notified: bool,
    // Manual sync triggers (set by UI, consumed in update loop)
    pub sync_trigger_connections: bool,
    pub sync_trigger_history: bool,
    pub sync_trigger_queries: bool,
    pub sync_trigger_http: bool,
    pub sync_http_push_receiver: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,
    pub sync_http_pull_receiver: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,
    // Async receivers for sync operations
    pub sync_connections_receiver: Option<
        std::sync::mpsc::Receiver<Result<Vec<crate::sync::api_client::RemoteConnection>, String>>,
    >,
    pub sync_connections_push_receiver: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,
    pub sync_history_push_receiver: Option<std::sync::mpsc::Receiver<Result<u64, String>>>,
    pub sync_history_pull_receiver: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,
    pub sync_queries_push_receiver: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,
    pub sync_queries_pull_receiver: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,
    /// Last time history was synced (Unix timestamp), persisted to check incremental sync
    pub sync_history_last_ts: Option<String>,

    // ─── Vault (End-to-End Encryption) ──────────────────────────────────────
    /// Unlocked vault key material for this session (None until the user
    /// unlocks it with their Sync Passphrase). Never persisted in this form.
    pub vault: Option<crate::sync::vault_crypto::UnlockedVault>,
    /// Per-Team symmetric keys, unsealed with `vault`'s X25519 key.
    pub vault_team_keys: std::collections::HashMap<String, crate::sync::vault_crypto::SymKey>,
    /// Current step of the vault setup/unlock UI (Settings → Sync & Account).
    pub vault_stage: crate::sync::ui_vault_setup::VaultStage,
    /// Popup unlock vault yang dibuka langsung saat sebuah aksi sync butuh vault.
    pub show_vault_unlock_dialog: bool,
    /// Wrapped bundle fetched from the server — opaque without the passphrase.
    pub vault_remote_bundle: Option<crate::sync::api_client::RemoteVaultKeys>,
    pub vault_passphrase_input: String,
    pub vault_passphrase_confirm_input: String,
    pub vault_recovery_code_input: String,
    /// Recovery code shown once right after vault creation.
    pub vault_recovery_code_display: Option<String>,
    pub vault_recovery_code_saved_confirmed: bool,
    pub vault_error: Option<String>,
    pub vault_check_receiver: Option<
        std::sync::mpsc::Receiver<Result<Option<crate::sync::api_client::RemoteVaultKeys>, String>>,
    >,
    pub vault_upload_receiver: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    /// Result of unsealing Team vault keys we didn't have yet.
    pub vault_team_keys_receiver: Option<
        std::sync::mpsc::Receiver<
            std::collections::HashMap<String, crate::sync::vault_crypto::SymKey>,
        >,
    >,
    /// Result of minting/fetching + granting a Team's vault key right after sharing a folder.
    pub vault_team_bootstrap_receiver: Option<
        std::sync::mpsc::Receiver<(String, Result<crate::sync::vault_crypto::SymKey, String>)>,
    >,

    // ─── Database & Connection Initialization ───────────────────────────────
    /// Background receiver for initial asynchronous loading of connections.db & metadata
    pub db_init_receiver:
        Option<std::sync::mpsc::Receiver<crate::sidebar_database::DatabaseInitResult>>,

    // ─── HTTP Collections (Yaak import) ──────────────────────────────────────
    /// All imported/saved API collections (workspaces → folders → requests).
    pub yaak_workspaces: Vec<crate::http_collection::HttpWorkspace>,
    /// Variabel sesi REST client per collection (hasil script request).
    /// Hanya di memori; tidak disimpan ke sesi atau disk.
    pub http_runtime_vars: crate::http_script::RuntimeVars,
    /// Pengaturan klien HTTP aktif dan jar cookie per koleksi.
    pub http_net: crate::http_send::HttpNet,
    /// Background receiver for initial asynchronous loading of yaak_workspaces
    pub workspaces_load_receiver:
        Option<std::sync::mpsc::Receiver<Vec<crate::http_collection::HttpWorkspace>>>,
    /// Search filter text for the Collections sidebar tab.
    pub collection_search: String,
    /// Which folder ids are expanded in the sidebar tree.
    pub collection_expanded_folders: std::collections::HashSet<String>,
    /// Jendela repository folder HTTP API: generate endpoint dan integration test.
    pub http_repo: crate::http_repo::HttpRepoUi,
    /// Penyimpanan host environment API (Folder / Workspace / Global).
    pub http_env_store: crate::http_env::HttpEnvStore,
    /// Workspace id that was just saved, used to force-expand it in the sidebar.
    pub collection_just_saved_workspace: Option<String>,
    /// Flag: show the Yaak import file-picker dialog next frame.
    pub show_yaak_import_dialog: bool,
    /// Flag: show the Postman import file-picker dialog next frame.
    pub show_postman_import_dialog: bool,
    /// Flag: show the Flexurio NoCode import file/folder-picker dialog next frame.
    pub show_flexurio_import_dialog: bool,

    // ─── Export & Import All Data (ZIP) ──────────────────────────────────────
    pub show_export_all_dialog: bool,
    pub show_import_all_dialog: bool,
    pub export_all_state: Option<crate::dialog_export_import_all::ExportAllDialogState>,
    pub import_all_state: Option<crate::dialog_export_import_all::ImportAllDialogState>,
    pub table_group_dialog: crate::window_egui::table_group_dialog::TableGroupDialogState,

    // ─── Async Startup Loaders ───────────────────────────────────────────────
    /// Background receiver for loading saved queries from directory
    pub queries_load_receiver: Option<std::sync::mpsc::Receiver<Vec<models::structs::TreeNode>>>,
    /// Background receiver for decoding database icon textures
    pub db_icons_receiver: Option<std::sync::mpsc::Receiver<(String, egui::ColorImage)>>,
}

// Preference tabs enumeration
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum PrefTab {
    ApplicationTheme,
    EditorTheme,
    Performance,
    DataDirectory,
    Update,
    CommandLine,
    AiAssistant,
    Sync,
    Privacy,
    Git,
    HttpClient,
    Labs,
    Plugins,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub enum AccountDialogTab {
    #[default]
    Profile,
    Security,
}

impl Default for Tabular {
    fn default() -> Self {
        Self::new()
    }
}
