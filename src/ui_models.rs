//! State per tab GUI. `QueryTab` memegang state UI dari `window_egui` (Git, Compare,
//! Integration test, File Viewer, ...), jadi tinggal di sisi GUI; tipe data yang
//! dipakai kode headless tetap di `crate::models`.

use crate::models::{self, structs::*};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct QueryTab {
    /// Identitas tab yang stabil. Berbeda dengan index di `query_tabs`, id ini
    /// tidak berubah saat tab diurutkan ulang atau tab lain ditutup, sehingga
    /// hasil query async bisa dikembalikan ke tab yang menjalankannya.
    pub id: usize,
    pub title: String,
    pub content: String,
    pub file_path: Option<String>,
    pub is_saved: bool,
    pub is_modified: bool,
    pub connection_id: Option<i64>, // Each tab can have its own database connection
    pub database_name: Option<String>, // Each tab can have its own database selection
    pub schema_name: Option<String>, // Active schema / search_path
    pub has_executed_query: bool,   // Track if this tab has ever executed a query
    // NEW: per-tab result state so switching tabs restores its own data
    pub result_headers: Vec<String>,
    pub result_rows: Vec<Vec<String>>, // current page (or all rows if client side)
    pub result_all_rows: Vec<Vec<String>>, // full dataset for client pagination
    pub result_table_name: String,     // caption/status e.g. Table: ... or Query Results
    pub result_column_metadata: Option<Vec<ColumnMetadata>>, // Metadata for result columns

    // MULTI-RESULT SUPPORT
    pub results: Vec<QueryResult>,
    pub active_result_index: usize,
    /// True bila grid menampilkan `results[active_result_index]`. False berarti
    /// grid menampilkan live view (server pagination / table browse, yang
    /// tidak pernah masuk `results`) atau kosong.
    pub result_shown: bool,
    /// Live view ditandai pin: dibekukan menjadi result pinned saat akan
    /// digantikan (`result_tabs::begin_run` / `replace_live_view`).
    pub live_pinned: bool,
    /// Live view yang diparkir selama user melihat result lain di strip.
    pub live_stash: Option<Box<LiveViewStash>>,
    /// Run baru sudah dimulai tetapi hasil pertamanya belum tiba; isi grid
    /// saat ini adalah sisa run lama, bukan live view.
    pub awaiting_first_result: bool,

    pub is_table_browse_mode: bool, // was this produced by table browse
    pub current_page: usize,
    pub page_size: usize,
    pub total_rows: usize,
    pub base_query: String, // Store the base query (without LIMIT/OFFSET) for pagination
    // DBA quick view special post-processing mode (Replication Status, Master Status, etc.)
    pub dba_special_mode: Option<models::enums::DBASpecialMode>,
    pub object_ddl: Option<String>, // Optional DDL (e.g., ALTER VIEW) for browsed objects
    pub explain_plan_json: Option<String>, // Parsed/raw EXPLAIN plan output JSON
    // Query execution message (similar to TablePlus message tab)
    pub query_message: String,        // Message text (success/error)
    pub query_message_is_error: bool, // Whether the message is an error or success

    // Diagram state for "Diagrams" tab
    pub diagram_state: Option<DiagramState>,
    pub should_run_on_open: bool,

    // HTTP client state (Some(_) means this tab is an HTTP client)
    pub http_client_state: Option<HttpClientState>,
    pub redis_browser_state: Option<RedisBrowserState>,
    // DBA Process & Lock monitor state
    pub dba_monitor_state: Option<DbaMonitorState>,
    // User & Privileges Manager state
    pub user_manager_state: Option<crate::user_manager::UserManagerState>,
    /// Tab Git (diff file, detail commit, merge request).
    pub git_state: Option<crate::window_egui::git_jobs::GitTabState>,
    /// Tab Multi-source Comparison.
    pub compare_state: Option<crate::window_egui::multi_compare_ui::MultiCompareTabState>,
    /// Tab Schema Compare (dua database, skrip maju dan rollback).
    pub schema_compare_state: Option<crate::window_egui::schema_compare_ui::SchemaCompareTabState>,
    /// Tab Integration Testing (suite langkah HTTP berurutan).
    pub integration_test_state:
        Option<crate::window_egui::integration_test_ui::IntegrationTestTabState>,
    /// Tab File Viewer (gambar, SVG, Markdown, CSV/XLSX, PDF, source code).
    pub file_viewer_state: Option<crate::window_egui::file_viewer_ui::FileViewerTabState>,
    /// Tab Security Audit satu project.
    pub security_audit_state: Option<crate::window_egui::security_audit_ui::SecurityAuditTabState>,
    /// Tab Project Home satu project.
    pub project_home_state: Option<crate::window_egui::project_home_ui::ProjectHomeTabState>,
    /// Tab Migrations satu project.
    pub migrations_state: Option<crate::window_egui::migrations_ui::MigrationsTabState>,
    /// Tab Dev Toolbox (alat offline; input tidak pernah disimpan ke sesi).
    pub dev_toolbox_state: Option<crate::window_egui::dev_toolbox_ui::DevToolboxTabState>,
    /// Tab Mock Server satu collection HTTP (server tidak pernah ke sesi).
    pub mock_server_state: Option<crate::window_egui::mock_server_ui::MockServerTabState>,
    /// Tab log viewer (tail file / stream; berhenti saat tab ditutup).
    pub log_viewer_state: Option<crate::window_egui::log_viewer_ui::LogViewerTabState>,
    /// Tab Environments Matrix satu project (nilai secret tidak pernah ke sesi).
    pub env_matrix_state: Option<crate::window_egui::env_matrix_ui::EnvMatrixTabState>,
    /// Tab Redis Pub/Sub Monitor (koneksi langganan di `Tabular::redis_pubsub`,
    /// tidak pernah ke sesi).
    pub redis_pubsub_state: Option<crate::window_egui::redis_pubsub_ui::RedisPubSubState>,
    /// Lipatan editor tab ini. Untuk tab aktif, salinan yang dipakai ada di
    /// `Tabular::editor_folds` (ditukar saat pindah tab).
    pub folds: crate::editor_folding::FoldState,
    /// Bookmark baris (0-based). Untuk tab aktif ada di `Tabular::editor_bookmarks`.
    pub bookmarks: std::collections::BTreeSet<usize>,
    /// Tab Welcome (tidak pernah disimpan ke sesi).
    pub welcome_state: Option<crate::window_egui::welcome_ui::WelcomeTabState>,

    // Manual-commit (transaction) mode — see connection/session.rs
    pub tx_mode: bool,
    pub tx_active: bool,
    pub session: Option<crate::connection::session::SessionHandle>,
    pub pinned_columns: HashSet<String>,
    pub is_pinned: bool,
    pub last_executed_sql: String,
    pub last_statement_type: StatementType,
    pub last_affected_rows: Option<usize>,
    /// Filter WHERE milik tab ini; di-swap dengan state global saat pindah tab
    /// agar filter tabel lain tidak ikut terbawa.
    pub sql_filter_text: String,
    pub visual_filter: VisualFilterState,
    /// Sumber hasil find MongoDB yang tampil (database, koleksi, teks find,
    /// `_id` tiap baris), dari job yang sama; dipakai editor dokumen. `None`
    /// untuk hasil lain, dan dikosongkan saat query baru dimulai atau gagal.
    pub mongo_find: Option<crate::data_transfer::mongo_source::MongoFindSource>,
}

/// State tampilan live view yang diparkir (lihat `QueryTab::live_stash`).
/// Berisi semua yang ditimpa `result_tabs::show_result`, supaya kembali ke
/// live view memulihkan paginasi server, mode browse dan urutan apa adanya.
#[derive(Clone, Debug, Default)]
pub struct LiveViewStash {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub all_rows: Vec<Vec<String>>,
    pub table_name: String,
    pub column_metadata: Option<Vec<ColumnMetadata>>,
    /// `Tabular::current_base_query`.
    pub base_query: String,
    /// `QueryTab::base_query` (dibaca terpisah oleh tombol halaman).
    pub tab_base_query: String,
    pub use_server_pagination: bool,
    pub actual_total_rows: Option<usize>,
    pub current_page: usize,
    pub page_size: usize,
    pub total_rows: usize,
    pub tab_total_rows: usize,
    pub is_table_browse_mode: bool,
    pub sort_column: Option<usize>,
    pub sort_ascending: bool,
    pub query_message: String,
    pub query_message_is_error: bool,
    pub last_executed_sql: String,
    pub last_statement_type: StatementType,
    pub last_affected_rows: Option<usize>,
    pub last_execution_duration_ms: u128,
}

impl QueryTab {
    /// Tab table browse, termasuk saat grid sementara menampilkan result
    /// pinned (mode browse-nya ikut diparkir bersama live view).
    pub fn is_browse_tab(&self) -> bool {
        self.is_table_browse_mode
            || self
                .live_stash
                .as_ref()
                .is_some_and(|s| s.is_table_browse_mode)
    }

    /// Result yang sedang tampil di grid; `None` saat grid menampilkan live
    /// view. Jangan membaca `results[active_result_index]` langsung: indeks
    /// itu tidak berarti apa-apa selama live view tampil.
    pub fn shown_result(&self) -> Option<&QueryResult> {
        if self.result_shown {
            self.results.get(self.active_result_index)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_query_tab_pinning() {
        let mut tab = QueryTab {
            mongo_find: None,
            id: 1,
            title: "Test Tab".to_string(),
            content: "SELECT 1;".to_string(),
            file_path: None,
            is_saved: false,
            is_modified: false,
            connection_id: None,
            database_name: None,
            schema_name: None,
            has_executed_query: false,
            result_headers: Vec::new(),
            result_rows: Vec::new(),
            result_all_rows: Vec::new(),
            result_table_name: String::new(),
            result_column_metadata: None,
            results: Vec::new(),
            active_result_index: 0,
            result_shown: false,
            live_pinned: false,
            live_stash: None,
            awaiting_first_result: false,
            is_table_browse_mode: false,
            current_page: 0,
            page_size: 100,
            total_rows: 0,
            base_query: String::new(),
            dba_special_mode: None,
            object_ddl: None,
            explain_plan_json: None,
            query_message: String::new(),
            query_message_is_error: false,
            diagram_state: None,
            should_run_on_open: false,
            http_client_state: None,
            redis_browser_state: None,
            dba_monitor_state: None,
            user_manager_state: None,
            git_state: None,
            compare_state: None,
            schema_compare_state: None,
            integration_test_state: None,
            file_viewer_state: None,
            security_audit_state: None,
            project_home_state: None,
            migrations_state: None,
            dev_toolbox_state: None,
            mock_server_state: None,
            log_viewer_state: None,
            env_matrix_state: None,
            redis_pubsub_state: None,
            folds: Default::default(),
            bookmarks: Default::default(),
            welcome_state: None,
            tx_mode: false,
            tx_active: false,
            session: None,
            pinned_columns: HashSet::new(),
            is_pinned: false,
            last_executed_sql: String::new(),
            last_statement_type: StatementType::Select,
            last_affected_rows: None,
            sql_filter_text: String::new(),
            visual_filter: VisualFilterState::default(),
        };

        assert!(!tab.is_pinned);
        tab.is_pinned = true;
        assert!(tab.is_pinned);
    }
}
