use super::PrefTab;
use crate::connection;
use crate::driver_redis;
use crate::editor_buffer::EditorBuffer;
use crate::models;
use crate::rfd;
use crate::{editor, sidebar_database, sidebar_query};
use eframe::egui;
use log::{debug, error};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

impl super::Tabular {
    pub fn add_cursor(&mut self, pos: usize) {
        let p = pos.min(self.editor.text.len());
        if !self.extra_cursors.contains(&p) {
            self.extra_cursors.push(p);
            self.extra_cursors.sort_unstable();
        }
        // Transitional mirror to structured selections
        if self.multi_selection.is_empty() {
            self.multi_selection
                .add_collapsed(self.cursor_position.min(self.editor.text.len()));
        }
        self.multi_selection.add_collapsed(p);
        log::debug!(
            "[multi] add_cursor pos={} extra_cursors={:?} regions={:?}",
            p,
            self.extra_cursors,
            self.multi_selection.ranges()
        );
    }
    pub fn clear_extra_cursors(&mut self) {
        self.extra_cursors.clear();
    }
    pub fn stop_auto_refresh(&mut self) {
        self.auto_refresh_active = false;
        self.auto_refresh_query = None; // Reset the query to None
        self.auto_refresh_connection_id = None;
        self.auto_refresh_last_run = None;
    }

    /// Satu-satunya jalur `AppPreferences` → state `Tabular`. Setiap field
    /// preferensi baru WAJIB disalin di sini: field yang terlewat akan tetap
    /// bernilai default lalu tertimpa ke storage saat `try_save_prefs`.
    /// Tidak menyentuh state global (data dir diterapkan oleh pemanggil).
    pub(crate) fn set_initial_prefs(&mut self, prefs: crate::config::AppPreferences) {
        self.app_theme = prefs.theme;
        self.ui_mode = prefs.ui_mode;
        self.link_editor_theme = prefs.link_editor_theme;
        self.advanced_editor.theme = match prefs.editor_theme.as_str() {
            "GITHUB_LIGHT" => crate::models::structs::EditorColorTheme::GithubLight,
            "GRUVBOX" => crate::models::structs::EditorColorTheme::Gruvbox,
            _ => crate::models::structs::EditorColorTheme::GithubDark,
        };
        self.advanced_editor.font_size = prefs.font_size;
        self.advanced_editor.font_path = prefs.editor_font_path.clone();
        self.advanced_editor.word_wrap = prefs.word_wrap;
        if let Some(dir) = prefs.data_directory.clone() {
            self.data_directory = dir;
        }
        self.auto_check_updates = prefs.auto_check_updates;
        self.use_server_pagination = prefs.use_server_pagination;
        self.enable_debug_logging = prefs.enable_debug_logging;
        crate::app_logging::set_verbose(prefs.enable_debug_logging);
        self.query_timeout_secs = prefs.query_timeout_secs;
        self.max_result_rows = prefs.max_result_rows.max(1);
        self.notify_long_queries = prefs.notify_long_queries;
        self.notify_threshold_secs = prefs.notify_threshold_secs;
        self.restore_session = prefs.restore_session;
        self.show_system_objects = prefs.show_system_objects;
        self.auto_hide_menu_bar = prefs.auto_hide_menu_bar;
        self.show_status_bar = prefs.show_status_bar;
        self.follow_system_theme = prefs.follow_system_theme;
        self.system_light_theme = prefs.system_light_theme.light_variant();
        self.ui_scale = crate::config::clamp_ui_scale(prefs.ui_scale);
        self.show_welcome_on_startup = prefs.show_welcome_on_startup;
        self.last_seen_version = prefs.last_seen_version.clone();
        self.touch_key_row = prefs.touch_key_row;
        self.liquid_glass = prefs.liquid_glass;
        self.custom_theme = prefs.custom_theme.clone();
        self.hidden_activity_items = prefs.hidden_activity_items.clone();
        self.vim_mode = prefs.vim_mode;
        self.show_perf_overlay = prefs.perf_overlay
            || std::env::var_os("TABULAR_PERF_OVERLAY").is_some_and(|v| v != "0");
        self.selected_menu = prefs.sidebar_menu.clone();
        self.sidebar_visible = prefs.sidebar_visible;
        crate::schema_objects::set_show_system_objects(prefs.show_system_objects);
        self.redis_browser_auto_refresh_default_seconds =
            prefs.redis_browser_auto_refresh_seconds.max(1);
        // Mirror AI settings
        self.ai_api_key = prefs.ai_api_key.clone();
        self.ai_model = prefs.ai_model.clone();
        self.ai_provider = prefs.ai_provider;
        self.ai_base_url = prefs.ai_base_url.clone();
        self.ai_inline_suggestions = prefs.ai_inline_suggestions;
        self.live_diagnostics = prefs.live_diagnostics;
        self.diagnostics_server_mode = super::diagnostics_jobs::ServerValidationMode::parse(
            &prefs.diagnostics_server_validation,
        );
        self.live_lints = prefs.live_lints;
        self.diagnostics_disabled_codes = prefs
            .disabled_diag_codes
            .split(',')
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        self.ai_settings_api_key_input = prefs.ai_api_key.clone();
        self.ai_settings_model_input = if prefs.ai_model.is_empty() {
            prefs.ai_provider.default_model().to_string()
        } else {
            prefs.ai_model.clone()
        };
        self.ai_settings_base_url_input = prefs.ai_base_url.clone();
        self.ai_cli_profiles = prefs
            .ai_cli_profiles
            .iter()
            .cloned()
            .map(|p| (p.kind, p))
            .collect();
        self.ai_default_target = prefs.ai_default_target;
        self.ai_chat_target = prefs.ai_chat_target.unwrap_or(prefs.ai_default_target);
        self.ai_cli_auto_apply_edits = prefs.ai_cli_auto_apply_edits;
        self.ai_obsidian_vault_path = prefs.ai_obsidian_vault_path.clone();
        self.ai_obsidian_enabled = prefs.ai_obsidian_enabled;
        self.ai_obsidian_allow_write = prefs.ai_obsidian_allow_write;
        self.ai_context_api = prefs.ai_context_api;
        self.ai_context_git = prefs.ai_context_git;
        self.ai_context_history = prefs.ai_context_history;
        // Kirim sisa outbox Engram dari sesi sebelumnya (idempoten, thread latar).
        crate::engram::start();
        if let Some(url) = prefs.sync_server_url.clone()
            && !url.trim().is_empty()
        {
            self.sync_server_url = url;
        }
        self.ai_panel_width = prefs.ai_panel_width.clamp(280.0, 800.0);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            self.terminal.height = prefs.terminal_height.clamp(120.0, 2000.0);
        }

        // Store as last saved
        self.last_saved_prefs = Some(prefs);
        self.prefs_loaded = true;
    }

    // Duplicate selected row for editing

    // Delete selected row

    // End: Spreadsheet helpers
    pub fn get_runtime(&mut self) -> Arc<tokio::runtime::Runtime> {
        if self.runtime.is_none() {
            // Runtime bersama proses (lihat `crate::runtime`).
            let rt = crate::runtime::shared().expect(
                "Tabular could not start its async runtime (the OS refused to create worker \
                     threads). Close other applications or raise the process/thread limit \
                     (ulimit -u) and start Tabular again",
            );
            self.runtime = Some(rt);
            debug!("🌐 Global runtime initialized");
        }
        self.runtime.as_ref().unwrap().clone()
    }

    /// Load DB-type PNG icons from `assets/db_icons/<key>.png` into GPU textures.
    /// Called once per each missing key; safe to call every frame (skips already loaded keys).
    pub fn load_db_icon_textures(&mut self, ctx: &egui::Context) {
        use models::enums::DatabaseType;
        let types = [
            DatabaseType::MySQL,
            DatabaseType::PostgreSQL,
            DatabaseType::SQLite,
            DatabaseType::Redis,
            DatabaseType::MsSQL,
            DatabaseType::MongoDB,
            DatabaseType::ApiHttp,
        ];
        for db_type in &types {
            let key = db_type.icon_key();
            if self.db_icon_textures.contains_key(key) {
                continue;
            }
            let path = format!("assets/db_icons/{}.png", key);
            if let Ok(bytes) = std::fs::read(&path)
                && let Ok(img) = image::load_from_memory(&bytes)
            {
                let rgba = img.to_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                let pixels = rgba.as_flat_samples();
                let color_image = egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_slice());
                let handle = ctx.load_texture(key, color_image, Default::default());
                self.db_icon_textures.insert(key.to_string(), handle);
            }
        }
    }

    pub fn triangle_toggle(ui: &mut egui::Ui, expanded: bool) -> egui::Response {
        let size = egui::vec2(16.0, 16.0);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());

        if ui.is_rect_visible(rect) {
            let painter = ui.painter_at(rect);
            let color = ui.visuals().text_color();
            let stroke = egui::Stroke { width: 1.0, color };
            if expanded {
                // Down triangle
                let p1 = egui::pos2(rect.center().x - 6.0, rect.top() + 5.0);
                let p2 = egui::pos2(rect.center().x + 6.0, rect.top() + 5.0);
                let p3 = egui::pos2(rect.center().x, rect.top() + 11.0);
                painter.add(egui::Shape::convex_polygon(vec![p1, p2, p3], color, stroke));
            } else {
                // Right triangle
                let p1 = egui::pos2(rect.left() + 5.0, rect.center().y - 6.0);
                let p2 = egui::pos2(rect.left() + 5.0, rect.center().y + 6.0);
                let p3 = egui::pos2(rect.left() + 11.0, rect.center().y);
                painter.add(egui::Shape::convex_polygon(vec![p1, p2, p3], color, stroke));
            }
        }

        response
    }
    pub fn new() -> Self {
        crate::log_startup_step("Tabular::new() entered");
        // Create background processing channels
        let (background_sender, background_receiver) =
            mpsc::channel::<models::enums::BackgroundTask>();
        let (result_sender, result_receiver) = mpsc::channel::<models::enums::BackgroundResult>();
        let (query_result_sender, query_result_receiver) =
            mpsc::channel::<connection::QueryResultMessage>();
        let (dba_result_sender, dba_result_receiver) =
            mpsc::channel::<(usize, Result<crate::dba_monitor::DbaSnapshot, String>)>();
        let (user_manager_result_sender, user_manager_result_receiver) =
            mpsc::channel::<(usize, crate::user_manager::UserManagerResult)>();
        let (server_metrics_sender, server_metrics_receiver) =
            mpsc::channel::<(usize, crate::server_metrics::MetricsResult)>();
        let (autocomplete_warm_sender, autocomplete_warm_receiver) =
            mpsc::channel::<crate::window_egui::AutocompleteWarmResult>();

        // Create shared runtime for all database operations
        crate::log_startup_step("creating shared Tokio runtime");
        // Satu runtime untuk seluruh proses (lihat `crate::runtime`).
        let runtime = crate::runtime::shared();

        let config_store = None;
        crate::log_startup_step("loading sync account from secrets");
        let loaded_account = crate::sync::api_client::load_account();
        crate::log_startup_step("sync account loaded -> constructing Tabular struct");
        let profile_display_name_input = loaded_account
            .as_ref()
            .and_then(|a| a.display_name.clone())
            .unwrap_or_default();
        let profile_avatar_url_input = loaded_account
            .as_ref()
            .and_then(|a| a.avatar_url.clone())
            .unwrap_or_default();
        let profile_username_input = loaded_account
            .as_ref()
            .and_then(|a| a.username.clone())
            .unwrap_or_default();
        let profile_phone_input = loaded_account
            .as_ref()
            .and_then(|a| a.phone.clone())
            .unwrap_or_default();

        let has_account = loaded_account.is_some();

        let fast_prefs = crate::config::load_fast_preferences();

        let mut app = Self {
            editor: EditorBuffer::new(""),
            multi_selection: crate::editor_selection::MultiSelection::new(),
            selected_menu: fast_prefs.sidebar_menu.clone(),
            selected_database_sub_menu: "Connections".to_string(),
            selected_collab_sub_menu: "Teams".to_string(),
            items_tree: Vec::new(),
            folder_fetch_state: Default::default(),
            ui_tasks: Default::default(),
            redis_key_search: Default::default(),
            queries_tree: Vec::new(),
            history_tree: Vec::new(),
            history_items: Vec::new(),
            connections: Vec::new(),
            show_add_connection: false,
            new_connection: models::structs::ConnectionConfig::default(),
            db_pool: None,
            shared_db_pool: Arc::new(std::sync::RwLock::new(None)),
            runtime,
            connection_pools: HashMap::new(), // Start with empty cache
            pending_connection_pools: std::collections::HashSet::new(), // Track pools being created
            shared_connection_pools: Arc::new(std::sync::Mutex::new(HashMap::new())), // Shared pools for background tasks
            pending_pool_log_last: HashMap::new(),
            pending_started_at: HashMap::new(),
            prefetch_progress: HashMap::new(),
            prefetch_in_progress: std::collections::HashSet::new(),
            show_edit_connection: false,
            edit_connection: models::structs::ConnectionConfig::default(),
            needs_refresh: false,
            current_table_data: Vec::new(),
            current_table_headers: Vec::new(),
            current_table_name: String::new(),
            current_column_metadata: None,
            current_object_ddl: None,
            current_connection_id: None,
            current_page: 0,
            page_size: 500, // Default 500 rows per page
            total_rows: 0,
            all_table_data: Vec::new(),
            // Server-side pagination
            use_server_pagination: true, // Enable by default for better performance
            actual_total_rows: None,
            current_base_query: String::new(),
            table_split_ratio: 0.6, // Default 60% for editor, 40% for table
            sort_column: None,
            sort_ascending: true,
            test_connection_status: None,
            test_connection_in_progress: false,
            background_sender: Some(background_sender),
            background_receiver: Some(result_receiver),
            egui_ctx: None,
            query_result_sender,
            query_result_receiver,
            dba_result_sender,
            dba_result_receiver,
            user_manager_result_sender,
            user_manager_result_receiver,
            server_metrics_sender,
            server_metrics_receiver,
            jobs: Default::default(),
            last_error_location: None,
            last_error_message: None,
            diagnostics: Default::default(),
            live_diagnostics: true,
            diagnostics_server_mode: Default::default(),
            live_lints: true,
            diagnostics_disabled_codes: Default::default(),
            keymap: crate::keymap::Keymap::load(),
            show_shortcuts_window: false,
            shortcuts_filter: String::new(),
            refreshing_connections: std::collections::HashSet::new(),
            connection_errors: std::collections::HashMap::new(),
            fetching_redis_keys: std::collections::HashSet::new(),
            fetching_redis_browser: std::collections::HashSet::new(),
            fetching_databases: std::collections::HashSet::new(),
            pending_expansion_restore: std::collections::HashMap::new(),
            pending_auto_load: std::collections::HashSet::new(),
            auto_synced_connections: std::collections::HashSet::new(),
            last_user_interaction: std::time::Instant::now(),
            last_idle_sync_check: std::time::Instant::now(),
            connection_last_synced: std::collections::HashMap::new(),
            auto_sync_disabled: std::collections::HashSet::new(),
            query_tabs: Vec::new(),
            active_tab_index: 0,
            next_tab_id: 1,
            closed_tabs: Vec::new(),
            previous_tab_id: None,
            split: None,
            split_inset: 0.0,
            scroll_to_active_tab: true,
            last_active_tab_index: None,
            dragged_tab_index: None,
            query_drop_target_folder: None,
            show_save_dialog: false,
            close_tab_after_save: None,
            save_filename: String::new(),
            save_directory: String::new(),
            save_directory_picker_result: None,
            show_connection_selector: false,
            pending_query: String::new(),
            auto_execute_after_connection: false,
            query_execution_in_progress: false,
            query_icon_hold_until: None,
            show_parameter_dialog: false,
            parameter_dialog_query: String::new(),
            parameter_inputs: Vec::new(),
            parameter_error: None,
            show_unsafe_dml_dialog: false,
            unsafe_dml_query: String::new(),
            unsafe_dml_type: String::new(),
            unsafe_dml_reason: String::new(),
            unsafe_dml_bound: None,
            pending_close_tx_tab: None,
            confirmed_close_tx_tab: None,
            pending_view_ddl: None,
            error_message: String::new(),
            show_error_message: false,
            advanced_editor: models::structs::AdvancedEditor::default(),
            selected_text: String::new(),
            clipboard_multi_segments: None,
            clipboard_multi_regions: None,
            clipboard_multi_version: None,
            cursor_position: 0,
            selection_start: 0,
            selection_end: 0,
            show_command_palette: false,
            command_palette_input: String::new(),
            show_theme_selector: false,
            command_palette_items: Vec::new(),
            command_palette_selected_index: 0,
            quick_open_state: crate::quick_open::QuickOpenState::default(),
            theme_selector_selected_index: 0,
            request_theme_selector: false,
            // App UI theme (loaded from saved preferences, default dark if none)
            app_theme: fast_prefs.theme,
            ui_mode: fast_prefs.ui_mode,
            link_editor_theme: fast_prefs.link_editor_theme,
            show_settings_window: false,
            platform_ui: Default::default(),
            // Database search functionality
            database_search_text: String::new(),
            filtered_items_tree: Vec::new(),
            cache_miss_request: None,
            show_search_results: false,
            history_search_text: String::new(),
            filtered_history_tree: Vec::new(),
            show_clear_history_confirm: false,
            filtered_queries_tree: Vec::new(),
            // Query folder management
            show_create_folder_dialog: false,
            new_folder_name: String::new(),
            selected_query_for_move: None,
            show_move_to_folder_dialog: false,
            target_folder_name: String::new(),
            parent_folder_for_creation: None,
            selected_folder_for_removal: None,
            folder_removal_map: std::collections::HashMap::new(),
            show_create_table_dialog: false,
            create_table_wizard: None,
            create_table_error: None,
            last_cleanup_time: std::time::Instant::now(),
            selected_row: None,
            selected_cell: None,
            selected_rows: BTreeSet::new(),
            selected_columns: BTreeSet::new(),
            last_clicked_row: None,
            last_clicked_column: None,
            table_recently_clicked: false,
            table_sel_anchor: None,
            table_dragging: false,
            scroll_to_selected_cell: false,
            // Column width management
            column_widths: Vec::new(),
            min_column_width: 50.0,
            // Gear menu and about / account dialogs
            show_about_dialog: false,
            show_account_dialog: false,
            account_dialog_tab: crate::window_egui::AccountDialogTab::Profile,
            // Plugin Extensibility
            plugin_manager: {
                // Driver engine plugin harus terdaftar sebelum koneksi dimuat.
                crate::driver_api::manifest::load_installed();
                crate::plugin_runtime::PluginManager::new()
            },
            plugin_modal_state: crate::plugin_runtime::PluginModalState::default(),
            avatar_texture: None,
            avatar_texture_url: None,
            avatar_image_receiver: None,
            // Logo texture
            logo_texture: None,
            db_icon_textures: HashMap::new(),
            // Database cache for performance
            database_cache: std::collections::HashMap::new(),
            database_cache_time: std::collections::HashMap::new(),
            // Autocomplete
            show_autocomplete: false,
            autocomplete_suggestions: Vec::new(),
            autocomplete_kinds: Vec::new(),
            autocomplete_notes: Vec::new(),
            autocomplete_payloads: Vec::new(),
            selected_autocomplete_index: 0,
            autocomplete_prefix: String::new(),
            autocomplete_prefix_start: 0,
            autocomplete_loading: false,
            pending_cursor_set: None,
            editor_focus_boost_frames: 0,
            autocomplete_expected_cursor: None,
            autocomplete_protection_frames: 0,
            autocomplete_navigated: false,
            fk_cache_warmed: std::collections::HashSet::new(),
            autocomplete_cols_warmed: std::collections::HashSet::new(),
            autocomplete_cols_pending: std::collections::HashSet::new(),
            autocomplete_cols_mem: std::collections::HashMap::new(),
            autocomplete_fks_mem: std::collections::HashMap::new(),
            autocomplete_tables_mem: std::collections::HashMap::new(),
            autocomplete_col_types_mem: std::collections::HashMap::new(),
            autocomplete_usage: std::collections::HashMap::new(),
            autocomplete_usage_stats: std::collections::HashMap::new(),
            autocomplete_usage_requested: std::collections::HashSet::new(),
            autocomplete_indexes_mem: std::collections::HashMap::new(),
            autocomplete_indexes_requested: std::collections::HashSet::new(),
            autocomplete_hint: None,
            index_check: Default::default(),
            autocomplete_warm_receiver: Some(autocomplete_warm_receiver),
            autocomplete_warm_sender,
            selection_force_clear: false,
            // Index dialog defaults
            show_index_dialog: false,
            index_dialog: None,
            table_bottom_view: models::structs::TableBottomView::default(),
            geo_map_state: crate::geo_map::MapViewState::default(),
            explain_history: Default::default(),
            structure_columns: Vec::new(),
            structure_indexes: Vec::new(),
            structure_selected_row: None,
            structure_selected_cell: None,
            structure_sel_anchor: None,
            structure_dragging: false,
            pending_drop_index_name: None,
            pending_drop_index_stmt: None,
            pending_drop_column_name: None,
            pending_drop_column_stmt: None,
            pending_drop_collection: None,
            pk_columns_memo: HashMap::new(),
            drop_collection_channel: std::sync::mpsc::channel(),
            pending_drop_table: None,
            schema_ui: Default::default(),
            transfer_ui: Default::default(),
            pending_drop_database: None,
            pending_delete_connection: None,
            pending_delete_http_request: None,
            pending_rename_http_request: None,
            pending_delete_http_folder: None,
            pending_rename_http_folder: None,
            pending_edit_http_auth: None,
            folder_oauth_flow: None,
            pending_create_http_folder: None,
            pending_create_http_workspace: None,
            pending_delete_http_workspace: None,
            pending_rename_http_workspace: None,
            pending_rename_connection_folder: None,
            pending_rename_query_folder: None,
            dragged_http_conn_id: None,

            structure_col_widths: Vec::new(),
            structure_idx_col_widths: Vec::new(),
            structure_sub_view: models::structs::StructureSubView::Columns,
            last_structure_target: None,
            request_structure_refresh: false,
            is_refreshing_structure: false,
            adding_column: false,
            new_column_name: String::new(),
            new_column_type: String::new(),
            new_column_nullable: true,
            new_column_default: String::new(),
            new_column_comment: String::new(),
            editing_column: false,
            edit_column_original_name: String::new(),
            edit_column_name: String::new(),
            edit_column_type: String::new(),
            edit_column_nullable: true,
            edit_column_default: String::new(),
            edit_column_comment: String::new(),
            adding_index: false,
            new_index_name: String::new(),
            new_index_method: String::new(),
            new_index_unique: false,
            new_index_columns: String::new(),
            sql_filter_text: String::new(),
            is_table_browse_mode: false,
            config_store,
            last_saved_prefs: None,
            prefs_dirty: false,
            prefs_save_due: None,
            prefs_save_feedback: None,
            prefs_last_saved_at: None,
            prefs_loaded: false,
            // Data directory settings
            data_directory: crate::config::get_data_dir().to_string_lossy().to_string(),
            temp_data_directory: String::new(),
            show_directory_picker: false,
            directory_picker_result: None,
            sqlite_path_picker_result: None,
            temp_sqlite_path: None,
            // Self-update settings
            update_info: None,
            show_update_dialog: false,
            update_check_in_progress: false,
            update_check_error: None,
            last_update_check: None,
            update_download_in_progress: false,
            auto_check_updates: true,
            manual_update_check: false,
            show_update_notification: false,
            update_download_started: false,
            update_installed: false,
            update_install_receiver: None,
            update_stage: crate::auto_updater::UpdateStage::Idle,
            update_stage_receiver: None,
            shell_command_ui: Default::default(),
            staged_update_script: None,
            enable_debug_logging: false, // Default to false
            query_timeout_secs: 0,
            max_result_rows: crate::config::DEFAULT_MAX_RESULT_ROWS,
            next_run_max_rows: None,
            sql_file_watch: Default::default(),
            notify_long_queries: true,
            notify_threshold_secs: crate::os_notify::DEFAULT_THRESHOLD_SECS,
            window_focused: true,
            query_timings_by_tab: std::collections::HashMap::new(),
            query_stats_view: Default::default(),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            agent_access: Default::default(),
            restore_session: true,
            show_system_objects: false,
            pending_tab_close: None,
            show_quit_confirm: false,
            quit_confirmed: false,
            session_restore_done: false,
            startup_page_done: false,
            theme_follow_primed: false,
            session_last_check: None,
            session_last_fingerprint: None,
            auto_updater: crate::auto_updater::AutoUpdater::new().ok(),
            settings_active_pref_tab: PrefTab::ApplicationTheme,
            settings_search: String::new(),
            settings_search_target: None,
            settings_search_focus: false,
            show_settings_menu: false,
            // Pool-wait defaults
            pool_wait_in_progress: false,
            pool_wait_connection_id: None,
            pool_wait_query: String::new(),
            pool_wait_started_at: None,
            // Spreadsheet editing state
            spreadsheet_state: crate::models::structs::SpreadsheetState::default(),
            extra_cursors: Vec::new(),
            last_editor_text: String::new(),
            highlight_cache: crate::syntax_ts::HighlightCache::default(),
            last_highlight_hash: None,
            suppress_editor_arrow_once: false,
            sql_semantic_snapshot: None,
            // Context menu for row operations
            newly_created_rows: std::collections::HashSet::new(),
            // Query AST debug defaults
            show_query_ast_debug: false,
            last_compiled_sql: None,
            last_compiled_headers: Vec::new(),
            last_debug_plan: None,
            last_cache_hits: 0,
            last_cache_misses: 0,
            last_plan_hash: None,
            last_plan_cache_key: None,
            last_ctes: None,
            lint_messages: Vec::new(),
            show_lint_panel: false,
            lint_panel_shown_at: None,
            lint_panel_auto_hide_ms: 2_000,
            lint_panel_pinned: false,
            auto_format_on_execute: false,
            auto_refresh_active: false,
            auto_refresh_interval_seconds: 1,
            auto_refresh_last_run: None,
            auto_refresh_query: None,
            auto_refresh_connection_id: None,
            show_auto_refresh_dialog: false,
            auto_refresh_interval_input: String::new(),
            redis_browser_auto_refresh_default_seconds: 5,
            // Query message panel
            query_message: String::new(),
            query_message_is_error: false,
            show_message_panel: false,
            message_shown_at: None,
            message_panel_height: 100.0,
            query_message_display_buffer: String::new(),
            last_executed_sql: String::new(),
            last_statement_type: models::structs::StatementType::Select,
            last_affected_rows: None,
            last_execution_duration_ms: 0,
            show_add_view_dialog: false,
            new_view_name: String::new(),
            new_view_query: String::new(),
            new_view_connection_id: None,
            edit_view_original_name: None,
            custom_view_save_receiver: None,
            global_backspace_pressed: false,
            sidebar_visible: fast_prefs.sidebar_visible,
            auto_hide_menu_bar: fast_prefs.auto_hide_menu_bar,
            show_status_bar: fast_prefs.show_status_bar,
            follow_system_theme: fast_prefs.follow_system_theme,
            system_light_theme: fast_prefs.system_light_theme.light_variant(),
            ui_scale: crate::config::clamp_ui_scale(fast_prefs.ui_scale),
            ui_scale_applied: None,
            ui_scale_settling: false,
            show_welcome_on_startup: fast_prefs.show_welcome_on_startup,
            last_seen_version: fast_prefs.last_seen_version.clone(),
            grid_select_mode: false,
            touch_key_row: fast_prefs.touch_key_row,
            liquid_glass: fast_prefs.liquid_glass,
            custom_theme: fast_prefs.custom_theme.clone(),
            user_themes: Default::default(),
            hidden_activity_items: fast_prefs.hidden_activity_items.clone(),
            frame_stats: Default::default(),
            vim_mode: fast_prefs.vim_mode,
            vim: Default::default(),
            result_windows: Vec::new(),
            tab_windows: Vec::new(),
            next_result_window_id: 0,
            // `TABULAR_PERF_OVERLAY=1`: mulai dengan overlay menyala (sesi profiling).
            show_perf_overlay: fast_prefs.perf_overlay
                || std::env::var_os("TABULAR_PERF_OVERLAY").is_some_and(|v| v != "0"),
            show_notification_center: false,
            show_tasks_popup: false,
            menu_bar_revealed: false,
            show_add_replication_dialog: false,
            replication_dialog: None,
            replication_setup_receiver: None,
            show_create_subfolder_dialog: false,
            new_subfolder_name: String::new(),
            subfolder_parent_path: String::new(),
            connection_folders: Vec::new(),
            projects: Default::default(),
            // AI Assistant
            show_ai_panel: false,
            show_history_panel: false,
            ai_panel_width: 350.0,
            ai_input: String::new(),
            ai_is_loading: false,
            ai_error: None,
            ai_chat: Vec::new(),
            ai_stream_receiver: None,
            ai_cancel: None,
            ai_attached_tab_ids: Vec::new(),
            ai_live_edit_parser: None,
            ai_live_edit_active: None,
            ai_markdown_cache: egui_commonmark::CommonMarkCache::default(),
            query_insights: std::collections::HashMap::new(),
            query_insight_width: super::query_insight::DEFAULT_PANEL_W,
            ai_fix: None,
            history_harness: None,
            ai_schema_badge: None,
            ai_confirm_clear_until: None,
            ai_api_key: String::new(),
            ai_model: String::new(),
            ai_provider: crate::config::AiProvider::OpenAI,
            ai_base_url: String::new(),
            ai_cli_profiles: crate::config::CliAgentProfile::defaults()
                .into_iter()
                .map(|p| (p.kind, p))
                .collect(),
            ai_default_target: crate::config::ChatTarget::Api,
            ai_chat_target: crate::config::ChatTarget::Api,
            ai_turn_target: None,
            ai_session: None,
            ai_mcp: Default::default(),
            ai_history: Default::default(),
            ai_settings_cli_tab: crate::config::CliAgentKind::Antigravity,
            ai_cli_mcp: std::collections::HashMap::new(),
            ai_cli_models: std::collections::HashMap::new(),
            ai_cli_auto_apply_edits: true,
            ai_settings_api_key_input: String::new(),
            ai_settings_model_input: String::new(),
            ai_settings_base_url_input: String::new(),
            ai_cli_test_receiver: None,
            ai_cli_test_result: None,
            ai_obsidian_vault_path: String::new(),
            ai_obsidian_enabled: false,
            ai_obsidian_allow_write: false,
            ai_context_job: None,
            ai_context_api: true,
            ai_context_git: true,
            ai_context_history: true,
            ai_obsidian_index: None,
            ai_obsidian_index_receiver: None,
            ai_obsidian_save_message: None,
            ai_inline_suggestions: false,
            ghost: Default::default(),
            ai_inline_processed: std::collections::HashSet::new(),
            ai_inline_receiver: None,
            toasts: crate::window_egui::notifications::ToastManager::default(),
            background_tasks: Default::default(),
            db_jobs: Default::default(),
            git: crate::window_egui::git_jobs::GitUiState::new(),
            http_client_prefs: Default::default(),
            cookies_window: None,
            http_diff: None,
            http_import: Default::default(),
            repo_setup: Default::default(),
            multi_compare: Default::default(),
            integration_tests: Default::default(),
            project_home: Default::default(),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            terminal: super::terminal_ui::TerminalUi::new(),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            mock_servers: Default::default(),
            redis_pubsub: Default::default(),
            editor_folds: Default::default(),
            editor_bookmarks: Default::default(),
            show_bookmark_list: false,
            trail: Default::default(),
            api_docs: Default::default(),
            profiles: Default::default(),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            sftp: Default::default(),
            test_data: Default::default(),
            visual_filter: crate::models::structs::VisualFilterState::default(),
            cell_inspector: crate::data_table::CellInspectorState::default(),
            grid_ext: crate::data_table::GridExtState::default(),
            mongo_doc_editor: None,
            mongo_doc_delete: None,
            pinned_columns: std::collections::HashSet::new(),
            show_csv_import_dialog: false,
            csv_import_state: None,
            rename_symbol_active: false,
            rename_symbol_old: String::new(),
            rename_symbol_new: String::new(),
            data_scroll_x: 0.0,
            data_scroll_y: 0.0,
            cached_connection_types: std::collections::HashMap::new(),
            pending_clipboard_text: None,
            diagram_schema_jobs: Vec::new(),
            diagram_focus_requests: Vec::new(),
            diagram_repo_scan_jobs: Vec::new(),
            diagram_db_save_jobs: Vec::new(),
            diagram_flow_jobs: Vec::new(),
            show_backup_dialog: false,
            show_restore_dialog: false,
            backup_state: None,
            restore_state: None,
            show_copy_database_dialog: false,
            copy_database_state: None,
            show_export_all_dialog: false,
            show_import_all_dialog: false,
            export_all_state: None,
            import_all_state: None,
            table_group_dialog: Default::default(),
            // ── Sync & Collaboration ─────────────────────────────────────────
            sync_account: loaded_account,
            sync_server_url: std::env::var("TABULAR_SERVER_URL")
                .unwrap_or_else(|_| "https://api.tabular.id".to_string()),
            sync_enabled: true,
            sync_status: crate::sync::SyncStatus::Offline,
            crdt_state: None,
            collab_rooms: Vec::new(),
            show_collab_panel: false,
            profile_display_name_input,
            profile_avatar_url_input,
            show_avatar_change_menu: false,
            show_avatar_url_input: false,
            profile_username_input,
            profile_phone_input,
            profile_update_receiver: None,
            show_delete_account_dialog: false,
            delete_account_confirm_input: String::new(),
            delete_account_receiver: None,
            delete_account_error: None,
            report_target: None,
            report_reason: "abuse".to_string(),
            report_details: String::new(),
            report_receiver: None,
            report_error: None,
            block_target: None,
            block_receiver: None,
            blocked_users: Vec::new(),
            blocked_users_receiver: None,
            new_collab_room_name: String::new(),
            collab_rooms_receiver: None,
            collab_room_create_receiver: None,
            collab_room_delete_receiver: None,
            teams: Vec::new(),
            new_team_name: String::new(),
            new_team_desc: String::new(),
            expanded_team_ids: std::collections::HashSet::new(),
            show_add_member_team_ids: std::collections::HashSet::new(),
            team_members: std::collections::HashMap::new(),
            team_add_member_inputs: std::collections::HashMap::new(),
            show_add_member_dialog: false,
            add_member_target_team_id: None,
            add_member_identifier: String::new(),
            add_member_role_idx: 0,
            add_member_search_results: Vec::new(),
            add_member_search_in_progress: false,
            add_member_search_query: String::new(),
            add_member_search_receiver: None,
            teams_receiver: None,
            team_create_receiver: None,
            team_delete_receiver: None,
            team_to_delete: None,
            team_members_receiver: None,
            team_add_member_receiver: None,
            show_share_folder_dialog: false,
            share_folder_target: None,
            share_folder_selected_team_id: None,
            share_folder_type_idx: 0,
            share_folder_path_input: String::new(),
            share_folder_receiver: None,
            shared_folders_cache: Vec::new(),
            shared_folders_receiver: None,
            sync_login_pending: false,
            sync_token_input: String::new(),
            sync_login_error: None,
            sync_auth_receiver: None,
            sync_refresh_receiver: None,
            sync_refresh_attempt_count: 0,
            sync_session_expired_notified: false,
            sync_trigger_connections: has_account,
            sync_trigger_history: has_account,
            sync_trigger_queries: has_account,
            sync_trigger_http: has_account,
            sync_http_push_receiver: None,
            sync_http_pull_receiver: None,
            sync_connections_receiver: None,
            sync_connections_push_receiver: None,
            sync_history_push_receiver: None,
            sync_history_pull_receiver: None,
            sync_queries_push_receiver: None,
            sync_queries_pull_receiver: None,
            sync_history_last_ts: None,
            vault: None,
            vault_team_keys: std::collections::HashMap::new(),
            vault_stage: crate::sync::ui_vault_setup::VaultStage::default(),
            show_vault_unlock_dialog: false,
            vault_remote_bundle: None,
            vault_passphrase_input: String::new(),
            vault_passphrase_confirm_input: String::new(),
            vault_recovery_code_input: String::new(),
            vault_recovery_code_display: None,
            vault_recovery_code_saved_confirmed: false,
            vault_error: None,
            vault_check_receiver: None,
            vault_upload_receiver: None,
            vault_team_keys_receiver: None,
            vault_team_bootstrap_receiver: None,
            db_init_receiver: None,
            yaak_workspaces: Vec::new(),
            http_runtime_vars: Default::default(),
            http_net: Default::default(),
            workspaces_load_receiver: None,
            collection_search: String::new(),
            collection_expanded_folders: std::collections::HashSet::new(),
            http_repo: Default::default(),
            http_env_store: crate::http_env::HttpEnvStore::load(),
            collection_just_saved_workspace: None,
            show_yaak_import_dialog: false,
            show_postman_import_dialog: false,
            show_flexurio_import_dialog: false,
            queries_load_receiver: None,
            db_icons_receiver: None,
        };

        // Clear any old cached pools
        app.connection_pools.clear();

        // Beri tahu user jika sesi sebelumnya berakhir karena crash.
        if let Some(report) = crate::app_logging::take_unseen_crash_report() {
            app.toasts.warning(format!(
                "Tabular closed unexpectedly last time. A crash report was saved to {}. Tools > Copy Diagnostics helps when reporting the bug.",
                report.display()
            ));
        }

        // Asynchronously initialize database and load connections in background thread
        crate::log_startup_step("spawning async background thread for initialize_database");
        let (db_tx, db_rx) = std::sync::mpsc::channel();
        app.db_init_receiver = Some(db_rx);
        std::thread::spawn(move || {
            if let Some(res) = sidebar_database::initialize_database_background() {
                let _ = db_tx.send(res);
            }
        });

        // Asynchronously load saved queries from directory in background thread
        crate::log_startup_step(
            "spawning async background thread for sidebar_query::load_queries_tree",
        );
        let (q_tx, q_rx) = std::sync::mpsc::channel();
        app.queries_load_receiver = Some(q_rx);
        std::thread::spawn(move || {
            let tree = sidebar_query::load_queries_tree();
            let _ = q_tx.send(tree);
        });

        // Asynchronously load saved HTTP collections (Yaak imports) in background thread
        crate::log_startup_step(
            "spawning async background thread for http_collection::load_workspaces",
        );
        let (ws_tx, ws_rx) = std::sync::mpsc::channel();
        app.workspaces_load_receiver = Some(ws_rx);
        std::thread::spawn(move || {
            let ws = crate::http_collection::load_workspaces();
            let _ = ws_tx.send(ws);
        });

        // Pengaturan klien HTTP dimuat di latar; sampai selesai, default berlaku.
        app.spawn_then(
            async {
                tokio::task::spawn_blocking(crate::http_client_config::ClientSettings::load)
                    .await
                    .unwrap_or_default()
            },
            crate::window_egui::http_client_prefs::apply_loaded_settings,
        );

        // Asynchronously load and decode DB icon textures in background thread
        crate::log_startup_step("spawning async background thread for db_icons");
        let (icons_tx, icons_rx) = std::sync::mpsc::channel();
        app.db_icons_receiver = Some(icons_rx);
        std::thread::spawn(move || {
            use models::enums::DatabaseType;
            let types = [
                DatabaseType::MySQL,
                DatabaseType::PostgreSQL,
                DatabaseType::SQLite,
                DatabaseType::Redis,
                DatabaseType::MsSQL,
                DatabaseType::MongoDB,
                DatabaseType::ApiHttp,
            ];
            for db_type in &types {
                let key = db_type.icon_key();
                let path = format!("assets/db_icons/{}.png", key);
                if let Ok(bytes) = std::fs::read(&path)
                    && let Ok(img) = image::load_from_memory(&bytes)
                {
                    let rgba = img.to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    let pixels = rgba.as_flat_samples();
                    let color_image =
                        egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_slice());
                    let _ = icons_tx.send((key.to_string(), color_image));
                }
            }
        });

        // Create initial query tab
        crate::log_startup_step("creating initial query tab");
        editor::create_new_tab(&mut app, "Untitled Query".to_string(), String::new());

        // Start background thread AFTER database is initialized
        crate::log_startup_step("starting background worker thread");
        app.start_background_worker(background_receiver, result_sender);
        crate::log_startup_step("background worker thread started");

        // Do NOT force an immediate update check here; let the preference load path enforce 24h throttling.
        // If preferences haven't been loaded yet (first run path) we can perform a very conservative check:
        // Only queue if default auto_check_updates is true AND no persisted timestamp available or older than 24h.
        // if app.auto_check_updates
        //     && let (Some(sender), Some(rt)) = (&app.background_sender, &app.runtime)
        //     && let Ok(store) = rt.block_on(crate::config::ConfigStore::new())
        // {
        //     println!("Checking last update check timestamp for initial check...");
        //     let mut should_queue = true;
        //     if let Some(last_iso) = rt.block_on(store.get_last_update_check())
        //         && let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(&last_iso)
        //     {
        //         let last_utc = parsed.with_timezone(&chrono::Utc);
        //         if chrono::Utc::now().signed_duration_since(last_utc) < chrono::Duration::days(1) {
        //             should_queue = false;
        //         }
        //     }
        //     if should_queue {
        //         // Persist immediately to prevent multiple queues in rapid restarts
        //         rt.block_on(store.set_last_update_check_now());
        //         let _ = sender.send(models::enums::BackgroundTask::CheckForUpdates);
        //     }
        // }
        app
    }

    pub fn set_db_pool(&mut self, pool: Option<Arc<sqlx::SqlitePool>>) {
        self.db_pool = pool.clone();
        if let Ok(mut lock) = self.shared_db_pool.write() {
            *lock = pool;
        }
    }

    /// Ensure an active SQLite database pool is available, waiting for async startup or
    /// initializing on-demand if necessary.
    pub fn ensure_db_pool(&mut self) -> Result<Arc<sqlx::SqlitePool>, String> {
        eprintln!("[RESTORE-DB] ensure_db_pool() called. Inspecting active SQLite pool...");
        // 1. Fast path: already active in self.db_pool and not closed
        if let Some(ref pool) = self.db_pool {
            if !pool.is_closed() {
                eprintln!("[RESTORE-DB] Fast path: Reusing existing self.db_pool (active).");
                return Ok(pool.clone());
            } else {
                eprintln!("[RESTORE-DB] Warning: self.db_pool is present but closed!");
            }
        } else {
            eprintln!("[RESTORE-DB] self.db_pool is None.");
        }

        // 2. Check shared_db_pool in case another thread populated it
        if let Some(pool) = self.shared_db_pool.read().ok().and_then(|g| g.clone()) {
            if !pool.is_closed() {
                eprintln!(
                    "[RESTORE-DB] Found active pool in shared_db_pool. Adopting into self.db_pool."
                );
                self.db_pool = Some(pool.clone());
                return Ok(pool);
            } else {
                eprintln!("[RESTORE-DB] Warning: shared_db_pool is present but closed!");
            }
        } else {
            eprintln!("[RESTORE-DB] shared_db_pool is currently empty.");
        }

        // 3. If background initialization is pending, wait for it
        if let Some(rx) = self.db_init_receiver.take() {
            eprintln!(
                "[RESTORE-DB] Background db initialization is in flight. Waiting up to 5s..."
            );
            match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(res) => {
                    eprintln!(
                        "[RESTORE-DB] Background db initialization receiver completed successfully."
                    );
                    let pool = res.db_pool.clone();
                    self.set_db_pool(Some(res.db_pool));
                    self.connections = res.connections;
                    self.connection_folders = res.connection_folders;
                    self.history_items = res.history_items;
                    if !res.teams.is_empty() {
                        self.teams = res.teams;
                    }
                    if !res.team_members.is_empty() {
                        self.team_members = res.team_members;
                    }
                    if !res.shared_folders_cache.is_empty() {
                        self.shared_folders_cache = res.shared_folders_cache;
                    }
                    if let Some(account) = res.sync_account {
                        self.sync_account = Some(account);
                        self.sync_profile_inputs_from_account();
                    }
                    self.connection_last_synced = res.connection_last_synced;
                    crate::sidebar_database::refresh_connections_tree(self);
                    if self.projects.ui.active_id.is_some() {
                        crate::sidebar_history::load_query_history(self);
                    } else {
                        crate::sidebar_history::refresh_history_tree(self);
                    }
                    crate::log_startup_step(
                        "async background database & connections init completed via ensure_db_pool",
                    );
                    return Ok(pool);
                }
                Err(e) => {
                    eprintln!(
                        "[RESTORE-DB] ⚠️ Timed out or failed waiting for background db init: {:?}",
                        e
                    );
                    log::warn!(
                        "Timed out or failed waiting for background db init in ensure_db_pool: {:?}",
                        e
                    );
                }
            }
        } else {
            eprintln!("[RESTORE-DB] No pending background db_init_receiver.");
        }

        // 4. Synchronously initialize database as fallback
        eprintln!(
            "[RESTORE-DB] Triggering synchronous crate::sidebar_database::initialize_database(self)..."
        );
        let init_failure = crate::sidebar_database::initialize_database(self);
        if let Some(ref pool) = self.db_pool {
            if !pool.is_closed() {
                eprintln!("[RESTORE-DB] Synchronous initialize_database succeeded.");
                return Ok(pool.clone());
            } else {
                eprintln!(
                    "[RESTORE-DB] Warning: self.db_pool is closed after initialize_database!"
                );
            }
        } else {
            eprintln!(
                "[RESTORE-DB] Warning: self.db_pool is still None after initialize_database!"
            );
        }

        // 5. Corrupt db reset recovery as last resort. Hanya untuk korupsi
        // sungguhan: busy/locked, izin, atau disk penuh tidak boleh membuat
        // connections.db disisihkan dan diganti file kosong.
        if init_failure == Some(crate::sidebar_database::SqliteFailureKind::Corrupt) {
            eprintln!(
                "[RESTORE-DB] Triggering crate::sidebar_database::reset_corrupted_sqlite_db(self)..."
            );
            if crate::sidebar_database::reset_corrupted_sqlite_db(self) {
                if let Some(ref pool) = self.db_pool {
                    if !pool.is_closed() {
                        eprintln!("[RESTORE-DB] Corruption reset succeeded, new pool active.");
                        return Ok(pool.clone());
                    }
                }
            }
        } else {
            log::error!(
                "[DB] connections.db could not be opened ({:?}); not a corruption, the file was left untouched",
                init_failure
            );
        }

        eprintln!(
            "[RESTORE-DB] ❌ All 5 defense layers failed to acquire or initialize SQLite database pool!"
        );
        Err(
            "No active database pool available and failed to initialize SQLite database"
                .to_string(),
        )
    }

    pub fn start_background_worker(
        &self,
        task_receiver: Receiver<models::enums::BackgroundTask>,
        result_sender: Sender<models::enums::BackgroundResult>,
    ) {
        // Spawn a background thread to process queued tasks
        let shared_db_pool = self.shared_db_pool.clone();
        let shared_pools = self.shared_connection_pools.clone();
        let shared_runtime = self.runtime.clone();
        // Job database dicatat di sini supaya tampil di panel Background Processes.
        let db_jobs = self.db_jobs.clone();

        fn get_cache_pool(
            shared: &std::sync::Arc<std::sync::RwLock<Option<Arc<sqlx::SqlitePool>>>>,
        ) -> Option<Arc<sqlx::SqlitePool>> {
            // Wait up to 3 seconds for async database bootstrap to complete if called immediately at startup
            for _ in 0..60 {
                if let Ok(guard) = shared.read() {
                    if let Some(pool) = guard.as_ref() {
                        return Some(pool.clone());
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            shared.read().ok().and_then(|guard| guard.clone())
        }

        let worker = std::thread::Builder::new().name("tabular-bg-worker".to_string());
        let spawned = worker.spawn(move || {
            while let Ok(task) = task_receiver.recv() {
                crate::window_egui::connection_mgr::autosync_log(&format!(
                    "[WORKER-LOOP] received background task: {:?}",
                    task
                ));
                match task {
                    models::enums::BackgroundTask::FetchDatabases { connection_id } => {
                        // Spawn a thread so this does NOT block the worker loop.
                        // The old block_on approach caused the worker to stall for the
                        // entire MySQL/PG connection time, preventing RefreshConnection
                        // from being processed concurrently.
                        let shared_db_pool_thread = shared_db_pool.clone();
                        let shared_pools_thread = shared_pools.clone();
                        let shared_runtime_thread = shared_runtime.clone();
                        let job = db_jobs.start("Loading databases", DbJobTarget::Connection(connection_id), "Reading the database list");
                        let result_sender_thread = job.sender(&result_sender);
                        let on_panic = Some(models::enums::BackgroundResult::ConnectionFailed {
                            connection_id,
                            error_message: TASK_PANIC_MESSAGE.to_string(),
                        });
                        spawn_named_task("fetch-databases", &result_sender, on_panic, Some(job), move || {
                            debug!("[FETCH-DB] FetchDatabases id={} STARTED", connection_id);
                            let cache_pool_thread = get_cache_pool(&shared_db_pool_thread);
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            if let (Some(pool), Some(rt)) = (&cache_pool_thread, &rt_opt) {
                                let dbs_opt =
                                    rt.block_on(connection::fetch_databases_background_task(
                                        connection_id,
                                        pool,
                                        &shared_pools_thread,
                                    ));
                                debug!(
                                    "[FETCH-DB] FetchDatabases id={} result: {} dbs",
                                    connection_id,
                                    dbs_opt.as_ref().map(|d| d.len()).unwrap_or(0)
                                );

                                if let Some(dbs) = dbs_opt {
                                    let _ = result_sender_thread.send(
                                        models::enums::BackgroundResult::DatabasesFetched {
                                            connection_id,
                                            databases: dbs,
                                        },
                                    );
                                } else {
                                    let _ = result_sender_thread.send(
                                        models::enums::BackgroundResult::ConnectionFailed {
                                            connection_id,
                                            error_message:
                                                "Failed to connect or fetch databases from server"
                                                    .to_string(),
                                        },
                                    );
                                }
                            } else {
                                let _ = result_sender_thread.send(
                                    models::enums::BackgroundResult::ConnectionFailed {
                                        connection_id,
                                        error_message: "Database pool not available or runtime initialization error".to_string(),
                                    },
                                );
                            }
                        });
                    }
                    models::enums::BackgroundTask::TestConnection { connection } => {
                        // Spawn a thread so this does NOT block the worker loop.
                        // Testing a hung host can take the full connect budget,
                        // and running it inline stalled every other queued task
                        // behind it — the app looked frozen even though the UI
                        // thread itself was fine.
                        let job = db_jobs.start("Testing connection", DbJobTarget::Named(connection.display_name()), "Checking that the server accepts the connection");
                        let result_sender_thread = job.sender(&result_sender);
                        let on_panic = Some(models::enums::BackgroundResult::TestConnectionComplete {
                            success: false,
                            message: TASK_PANIC_MESSAGE.to_string(),
                        });
                        spawn_named_task("test-connection", &result_sender, on_panic, Some(job), move || {
                            let (success, message) =
                                crate::connection::test_database_connection(&connection);
                            let _ = result_sender_thread.send(
                                models::enums::BackgroundResult::TestConnectionComplete {
                                    success,
                                    message,
                                },
                            );
                        });
                    }
                    models::enums::BackgroundTask::FetchRedisKeys {
                        connection_id,
                        database_name,
                    } => {
                        // Spawn a thread so a slow Redis server does not stall
                        // the worker loop and every task queued behind it.
                        let shared_db_pool_thread = shared_db_pool.clone();
                        let shared_pools_thread = shared_pools.clone();
                        let shared_runtime_thread = shared_runtime.clone();
                        let job = db_jobs.start("Loading Redis keys", DbJobTarget::Connection(connection_id), format!("Database {database_name}"));
                        let result_sender_thread = job.sender(&result_sender);
                        let on_panic = Some(models::enums::BackgroundResult::RedisKeysFetched {
                            connection_id,
                            database_name: database_name.clone(),
                            keys: Vec::new(),
                        });
                        spawn_named_task("fetch-redis-keys", &result_sender, on_panic, Some(job), move || {
                            let cache_pool_thread = get_cache_pool(&shared_db_pool_thread);
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            if let Some(rt) = rt_opt {
                                let keys = rt.block_on(async {
                                    if database_name == driver_redis::REDIS_CLUSTER_KEYSPACE {
                                        let redis_manager = {
                                            let pools = shared_pools_thread
                                                .lock()
                                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                                            if let Some(models::enums::DatabasePool::Redis(mgr)) = pools.get(&connection_id) {
                                                Some(mgr.as_ref().clone())
                                            } else {
                                                None
                                            }
                                        }?;

                                        let cache_pool_ref = cache_pool_thread.as_ref()?;
                                        let connection = driver_redis::load_redis_connection_config(
                                            cache_pool_ref.as_ref(),
                                            connection_id,
                                        )
                                        .await?;

                                        return Some(
                                            driver_redis::fetch_cluster_keys_with_types(
                                                &connection,
                                                &redis_manager,
                                                500,
                                            )
                                            .await,
                                        );
                                    }

                                    log::debug!(
                                        "[redis_keys] background standalone fetch start conn={} keyspace={}",
                                        connection_id,
                                        database_name
                                    );

                                    let cache_pool_ref = cache_pool_thread.as_ref()?;
                                    let connection = driver_redis::load_redis_connection_config(
                                        cache_pool_ref.as_ref(),
                                        connection_id,
                                    )
                                    .await?;

                                    let all_keys = driver_redis::fetch_standalone_keys_with_types(
                                        &connection,
                                        &database_name,
                                        500,
                                    )
                                    .await;

                                    log::debug!(
                                        "[redis_keys] background standalone fetch done conn={} keyspace={} total_keys={}",
                                        connection_id,
                                        database_name,
                                        all_keys.len()
                                    );

                                    Some(all_keys)
                                });

                                let _ = result_sender_thread.send(
                                    models::enums::BackgroundResult::RedisKeysFetched {
                                        connection_id,
                                        database_name,
                                        keys: keys.unwrap_or_default(),
                                    },
                                );
                            }
                        });
                    }
                    models::enums::BackgroundTask::FetchRedisBrowserState {
                        connection_id,
                        database_name,
                    } => {
                        // Off the worker loop: see FetchRedisKeys above.
                        let shared_db_pool_thread = shared_db_pool.clone();
                        let shared_pools_thread = shared_pools.clone();
                        let shared_runtime_thread = shared_runtime.clone();
                        let job = db_jobs.start("Loading Redis browser", DbJobTarget::Connection(connection_id), database_name.clone().map(|d| format!("Database {d}")).unwrap_or_default());
                        let result_sender_thread = job.sender(&result_sender);
                        let on_panic = Some(models::enums::BackgroundResult::RedisBrowserStateFetched {
                            connection_id,
                            state: models::structs::RedisBrowserState {
                                last_error: Some(TASK_PANIC_MESSAGE.to_string()),
                                ..Default::default()
                            },
                        });
                        spawn_named_task("fetch-redis-browser", &result_sender, on_panic, Some(job), move || {
                            let cache_pool_thread = get_cache_pool(&shared_db_pool_thread);
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            if let Some(rt) = rt_opt {
                                let state = rt.block_on(async {
                                    let redis_manager = {
                                        let pools = shared_pools_thread
                                                .lock()
                                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                                        if let Some(models::enums::DatabasePool::Redis(mgr)) = pools.get(&connection_id) {
                                            Some(mgr.as_ref().clone())
                                        } else {
                                            None
                                        }
                                    }?;

                                    let cache_pool_ref = cache_pool_thread.as_ref()?;
                                    let connection = driver_redis::load_redis_connection_config(
                                        cache_pool_ref.as_ref(),
                                        connection_id,
                                    )
                                    .await?;

                                    match driver_redis::load_redis_browser_state_for_keyspace(
                                        &connection,
                                        &redis_manager,
                                        database_name.as_deref(),
                                    )
                                    .await
                                    {
                                        Ok((available_keyspaces, keyspace_label, key_pairs, is_cluster)) => {
                                            let key_count = key_pairs.len();
                                            Some(models::structs::RedisBrowserState {
                                                available_keyspaces,
                                                keyspace_label: keyspace_label.clone(),
                                                keys: key_pairs
                                                    .into_iter()
                                                    .map(|(key_name, key_type)| models::structs::RedisBrowserKeyEntry {
                                                        key_name,
                                                        key_type,
                                                        ttl_label: if is_cluster {
                                                            "Cluster".to_string()
                                                        } else {
                                                            keyspace_label.clone()
                                                        },
                                                        size_label: "-".to_string(),
                                                    })
                                                    .collect(),
                                                status_text: if is_cluster {
                                                    format!("Redis Cluster keyspace · {} keys loaded · metadata loads on selection", key_count)
                                                } else {
                                                    format!("{} · {} keys loaded", keyspace_label, key_count)
                                                },
                                                ..Default::default()
                                            })
                                        }
                                        Err(error) => Some(models::structs::RedisBrowserState {
                                            last_error: Some(error),
                                            ..Default::default()
                                        }),
                                    }
                                });

                                let _ = result_sender_thread.send(models::enums::BackgroundResult::RedisBrowserStateFetched {
                                    connection_id,
                                    state: state.unwrap_or_else(|| models::structs::RedisBrowserState {
                                        last_error: Some(format!("Failed to load Redis browser for connection {}", connection_id)),
                                        ..Default::default()
                                    }),
                                });
                            }
                        });
                    }
                    models::enums::BackgroundTask::SearchRedisBrowserKeys {
                        connection_id,
                        database_name,
                        search_text,
                    } => {
                        // Off the worker loop: see FetchRedisKeys above.
                        let shared_db_pool_thread = shared_db_pool.clone();
                        let shared_pools_thread = shared_pools.clone();
                        let shared_runtime_thread = shared_runtime.clone();
                        let result_sender_thread = result_sender.clone();
                        let on_panic = Some(models::enums::BackgroundResult::RedisBrowserSearchFetched {
                            connection_id,
                            database_name: database_name.clone(),
                            search_text: search_text.clone(),
                            keys: Vec::new(),
                        });
                        spawn_named_task("search-redis-keys", &result_sender, on_panic, None, move || {
                            let cache_pool_thread = get_cache_pool(&shared_db_pool_thread);
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            if let Some(rt) = rt_opt {
                                let keys = rt.block_on(async {
                                    let redis_manager = {
                                        let pools = shared_pools_thread
                                                .lock()
                                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                                        if let Some(models::enums::DatabasePool::Redis(mgr)) =
                                            pools.get(&connection_id)
                                        {
                                            Some(mgr.as_ref().clone())
                                        } else {
                                            None
                                        }
                                    }?;

                                    let cache_pool_ref = cache_pool_thread.as_ref()?;
                                    let connection = driver_redis::load_redis_connection_config(
                                        cache_pool_ref.as_ref(),
                                        connection_id,
                                    )
                                    .await?;

                                    Some(
                                        driver_redis::search_redis_browser_keys_from_connection(
                                            &connection,
                                            &redis_manager,
                                            &database_name,
                                            &search_text,
                                            200,
                                        )
                                        .await,
                                    )
                                });

                                let _ = result_sender_thread.send(
                                    models::enums::BackgroundResult::RedisBrowserSearchFetched {
                                        connection_id,
                                        database_name,
                                        search_text,
                                        keys: keys.unwrap_or_default(),
                                    },
                                );
                            }
                        });
                    }
                    models::enums::BackgroundTask::RefreshConnection { connection_id } => {
                        let shared_db_pool_thread = shared_db_pool.clone();
                        let shared_pools_thread = shared_pools.clone();
                        let shared_runtime_thread = shared_runtime.clone();
                        let job = db_jobs.start("Refreshing", DbJobTarget::Connection(connection_id), "Reloading databases, tables and columns");
                        let result_sender_thread = job.sender(&result_sender);
                        let on_panic = Some(models::enums::BackgroundResult::RefreshComplete {
                            connection_id,
                            success: false,
                            databases: Vec::new(),
                        });
                        spawn_named_task("refresh-connection", &result_sender, on_panic, Some(job), move || {
                            let cache_pool_thread = get_cache_pool(&shared_db_pool_thread);
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            debug!(
                                "[AUTO-SYNC] bg RefreshConnection id={} STARTED cache_pool_present={}",
                                connection_id,
                                cache_pool_thread.is_some()
                            );
                            let (success, databases) = if let (Some(cache_pool_arc), Some(rt)) =
                                (&cache_pool_thread, &rt_opt)
                            {
                                rt.block_on(crate::connection::refresh_connection_background_async(
                                    connection_id,
                                    &Some(cache_pool_arc.clone()),
                                    &shared_pools_thread,
                                ))
                            } else {
                                debug!(
                                    "[AUTO-SYNC] bg RefreshConnection id={} cache_pool or runtime is None!",
                                    connection_id
                                );
                                (false, vec![])
                            };
                            debug!(
                                "[AUTO-SYNC] bg RefreshConnection id={} FINISHED success={} db_count={}",
                                connection_id,
                                success,
                                databases.len()
                            );
                            let _ = result_sender_thread.send(
                                models::enums::BackgroundResult::RefreshComplete {
                                    connection_id,
                                    success,
                                    databases,
                                },
                            );
                        });
                    }
                    models::enums::BackgroundTask::EnsureConnectionPool { connection_id } => {
                        // Spawn a thread so pool creation doesn't block the worker loop.
                        let shared_db_pool_thread = shared_db_pool.clone();
                        let shared_pools_thread = shared_pools.clone();
                        let shared_runtime_thread = shared_runtime.clone();
                        let job = db_jobs.start("Connecting", DbJobTarget::Connection(connection_id), "Opening the connection pool");
                        let result_sender_thread = job.sender(&result_sender);
                        let on_panic = Some(models::enums::BackgroundResult::ConnectionFailed {
                            connection_id,
                            error_message: TASK_PANIC_MESSAGE.to_string(),
                        });
                        spawn_named_task("ensure-pool", &result_sender, on_panic, Some(job), move || {
                            debug!("[POOL] EnsureConnectionPool id={} STARTED", connection_id);
                            let cache_pool_thread = get_cache_pool(&shared_db_pool_thread);
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            if let (Some(pool), Some(rt)) = (&cache_pool_thread, &rt_opt) {
                                let res = rt.block_on(async {
                                    crate::connection::create_connection_pool_by_id(
                                        connection_id,
                                        pool,
                                    )
                                    .await
                                });
                                debug!(
                                    "[POOL] EnsureConnectionPool id={} result ok={}",
                                    connection_id,
                                    res.is_ok()
                                );
                                match res {
                                    // Cancel/disconnect bisa datang tepat setelah
                                    // connect selesai: jangan hidupkan lagi koneksi
                                    // yang baru saja diputus user.
                                    Ok(new_pool)
                                        if crate::connection::pool::connect_was_cancelled(
                                            connection_id,
                                        ) =>
                                    {
                                        debug!(
                                            "[POOL] EnsureConnectionPool id={} cancelled; dropping the new pool",
                                            connection_id
                                        );
                                        drop(new_pool);
                                    }
                                    Ok(new_pool) => {
                                        shared_pools_thread
                                            .lock()
                                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                                            .insert(connection_id, new_pool);
                                    }
                                    Err(err_msg) => {
                                        error!(
                                            "[POOL] EnsureConnectionPool id={} error: {}",
                                            connection_id, err_msg
                                        );
                                        let _ = result_sender_thread.send(
                                            models::enums::BackgroundResult::ConnectionFailed {
                                                connection_id,
                                                error_message: err_msg,
                                            },
                                        );
                                    }
                                }
                            } else {
                                let _ = result_sender_thread.send(
                                    models::enums::BackgroundResult::ConnectionFailed {
                                        connection_id,
                                        error_message: "Database pool not available".to_string(),
                                    },
                                );
                            }
                        });
                    }
                    models::enums::BackgroundTask::FetchTableStructure {
                        connection_id,
                        database_name,
                        table_name,
                    } => {
                        let shared_db_pool_thread = shared_db_pool.clone();
                        let shared_runtime_thread = shared_runtime.clone();
                        let job = db_jobs.start("Loading table structure", DbJobTarget::Connection(connection_id), format!("{database_name}.{table_name}"));
                        let result_sender_thread = job.sender(&result_sender);
                        let on_panic = Some(models::enums::BackgroundResult::TableStructureFetched {
                            connection_id,
                            database_name: database_name.clone(),
                            table_name: table_name.clone(),
                            columns: None,
                            columns_detail: None,
                            indexes: None,
                            partitions: None,
                        });
                        spawn_named_task("fetch-table-structure", &result_sender, on_panic, Some(job), move || {
                            let cache_pool_thread = get_cache_pool(&shared_db_pool_thread);
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            if let (Some(pool), Some(rt)) = (&cache_pool_thread, &rt_opt) {
                                debug!(
                                    "[WORKER] FetchTableStructure conn={} db='{}' tbl='{}' started",
                                    connection_id, database_name, table_name
                                );
                                let conn_opt = rt.block_on(async {
                                    crate::connection::pool::load_connection_by_id(
                                        connection_id,
                                        pool,
                                    )
                                    .await
                                });

                                if let Some(conn) = conn_opt {
                                    let (cols_detail, idxs, parts) = rt.block_on(async {
                                        let col_fut = crate::data_table::fetch_column_details_standalone_async(
                                            &conn,
                                            &database_name,
                                            &table_name,
                                        );
                                        let idx_fut = crate::data_table::fetch_index_details_standalone_async(
                                            &conn,
                                            &database_name,
                                            &table_name,
                                        );
                                        let part_fut = crate::data_table::fetch_partition_details_standalone_async(
                                            &conn,
                                            &database_name,
                                            &table_name,
                                        );
                                        (col_fut.await, idx_fut.await, part_fut.await)
                                    });

                                    let cols: Option<Vec<(String, String)>> =
                                        if !cols_detail.is_empty() {
                                            Some(
                                                cols_detail
                                                    .iter()
                                                    .map(|c| (c.name.clone(), c.data_type.clone()))
                                                    .collect(),
                                            )
                                        } else {
                                            crate::connection::fetch_columns_from_database(
                                                connection_id,
                                                &database_name,
                                                &table_name,
                                                &conn,
                                            )
                                        };

                                    debug!(
                                        "[WORKER] FetchTableStructure finished: {} cols ({} detailed), {} idxs for {}/{}",
                                        cols.as_ref().map(|c| c.len()).unwrap_or(0),
                                        cols_detail.len(),
                                        idxs.len(),
                                        database_name,
                                        table_name
                                    );

                                    let _ = result_sender_thread.send(
                                        models::enums::BackgroundResult::TableStructureFetched {
                                            connection_id,
                                            database_name,
                                            table_name,
                                            columns: cols,
                                            columns_detail: if !cols_detail.is_empty() {
                                                Some(cols_detail)
                                            } else {
                                                None
                                            },
                                            indexes: Some(idxs),
                                            partitions: Some(parts),
                                        },
                                    );
                                } else {
                                    error!(
                                        "[WORKER] FetchTableStructure: failed to load connection id={}",
                                        connection_id
                                    );
                                    // Tetap kabari UI agar indikator refresh struktur berhenti.
                                    let _ = result_sender_thread.send(
                                        models::enums::BackgroundResult::TableStructureFetched {
                                            connection_id,
                                            database_name,
                                            table_name,
                                            columns: None,
                                            columns_detail: None,
                                            indexes: None,
                                            partitions: None,
                                        },
                                    );
                                }
                            }
                        });
                    }
                    models::enums::BackgroundTask::CheckForUpdates => {
                        // Off the worker loop: this is an HTTP round-trip, so an
                        // unreachable update server would otherwise hold up every
                        // queued connection task behind it.
                        let shared_runtime_thread = shared_runtime.clone();
                        let result_sender_thread = result_sender.clone();
                        let on_panic = Some(models::enums::BackgroundResult::UpdateCheckComplete {
                            result: Err(TASK_PANIC_MESSAGE.to_string()),
                        });
                        spawn_named_task("check-updates", &result_sender, on_panic, None, move || {
                            let rt_opt = shared_runtime_thread
                                .or_else(crate::runtime::shared);
                            // Perform update check on shared runtime (if required by async API)
                            let result = if let Some(rt) = rt_opt {
                                rt.block_on(crate::self_update::check_for_updates())
                                    .map_err(|e| e.to_string())
                            } else {
                                Err("Failed to create runtime for update check".to_string())
                            };
                            let _ = result_sender_thread.send(
                                models::enums::BackgroundResult::UpdateCheckComplete { result },
                            );
                        });
                    }
                    models::enums::BackgroundTask::StartPrefetch {
                        connection_id,
                        show_progress: _,
                    } => {
                        // Start optional background prefetch with progress tracking
                        let shared_db_pool_thread = shared_db_pool.clone();
                        if let Some(_cache_pool_arc) = get_cache_pool(&shared_db_pool_thread) {
                            // Need to get connection config and pool
                            // This is a bit tricky since we're in background thread
                            // We'll need to pass the necessary data or fetch from cache
                            let _ = result_sender.send(
                                models::enums::BackgroundResult::PrefetchComplete { connection_id },
                            );
                        }
                    }
                    models::enums::BackgroundTask::PickSqlitePath => {
                        // Open the picker on its own thread. This blocks until the
                        // user chooses — potentially minutes — and running it on
                        // the worker loop meant no connection could be opened for
                        // as long as the file dialog stayed on screen.
                        let result_sender_thread = result_sender.clone();
                        let on_panic = None;
                        spawn_named_task("pick-sqlite-path", &result_sender, on_panic, None, move || {
                            if let Some(path) = rfd::FileDialog::new()
                                .set_title("Select SQLite Database File")
                                .add_filter(
                                    "SQLite Database (*.db, *.sqlite, *.sqlite3, *.db3, *.sdb, *.sl3)",
                                    &["db", "sqlite", "sqlite3", "db3", "sdb", "sl3"],
                                )
                                .add_filter("All Files", &["*"])
                                .pick_file()
                            {
                                let path = crate::platform_caps::keep_picked_file(path);
                                let _ = result_sender_thread.send(
                                    models::enums::BackgroundResult::SqlitePathPicked {
                                        path: path.to_string_lossy().to_string(),
                                    },
                                );
                            }
                        });
                    }
                }
            }
        });
        if let Err(e) = spawned {
            error!("[WORKER-LOOP] gagal membuat thread worker latar: {}", e);
        }
    }
}

use crate::window_egui::db_jobs::{DbJobHandle, DbJobTarget};

/// Pesan untuk UI bila task latar berhenti karena panik.
const TASK_PANIC_MESSAGE: &str =
    "Background task failed unexpectedly (internal error). Please try again.";

/// Ambil teks dari payload panik.
fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// Jalankan satu task latar di thread bernama `tabular-bg-<name>`. Bila task
/// panik (atau thread gagal dibuat), `on_panic_result` dikirim ke UI supaya
/// state "sedang memuat" (`fetching_databases`, `fetching_redis_keys`,
/// `refreshing_connections`, …) dibersihkan dan UI tidak menunggu selamanya.
fn spawn_named_task(
    name: &str,
    result_sender: &Sender<models::enums::BackgroundResult>,
    on_panic_result: Option<models::enums::BackgroundResult>,
    job: Option<DbJobHandle>,
    task: impl FnOnce() + Send + 'static,
) {
    let thread_name = format!("tabular-bg-{name}");
    let sender = result_sender.clone();
    let failure = on_panic_result.clone();
    let name_in_thread = thread_name.clone();
    let spawned = std::thread::Builder::new()
        .name(thread_name.clone())
        .spawn(move || {
            // Job selesai saat `job` dibuang di akhir thread ini.
            let job = job;
            if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task)) {
                error!(
                    "[WORKER] task latar '{}' panik: {}",
                    name_in_thread,
                    panic_payload_message(payload.as_ref())
                );
                if let Some(job) = &job {
                    job.fail(TASK_PANIC_MESSAGE);
                }
                if let Some(result) = failure {
                    let _ = sender.send(result);
                }
            }
        });
    if let Err(e) = spawned {
        error!("[WORKER] gagal membuat thread '{}': {}", thread_name, e);
        if let Some(result) = on_panic_result {
            let _ = result_sender.send(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::{AiProvider, AppPreferences};
    use crate::window_egui::Tabular;

    /// Regresi: pengaturan AI yang tersimpan harus termuat ke state saat
    /// startup, bukan tertinggal di nilai default konstruktor.
    #[test]
    fn set_initial_prefs_mirrors_ai_settings() {
        let mut profiles = crate::config::CliAgentProfile::defaults();
        if let Some(p) = profiles
            .iter_mut()
            .find(|p| p.kind == crate::config::CliAgentKind::ClaudeCode)
        {
            p.enabled = true;
            p.bin = "/opt/bin/claude".into();
            p.model = "opus".into();
            p.effort = "high".into();
            p.extra_args = "--verbose".into();
        }
        let prefs = AppPreferences {
            ai_api_key: "sk-test".into(),
            ai_model: "my-model".into(),
            ai_provider: AiProvider::Custom,
            ai_base_url: "http://localhost:1234/v1".into(),
            ai_default_target: crate::config::ChatTarget::Cli(
                crate::config::CliAgentKind::ClaudeCode,
            ),
            ai_chat_target: None,
            ai_cli_profiles: profiles,
            ai_cli_auto_apply_edits: false,
            ai_obsidian_vault_path: "/vaults/work".into(),
            ai_obsidian_enabled: true,
            ai_obsidian_allow_write: true,
            ai_panel_width: 420.0,
            ..AppPreferences::default()
        };

        let mut tabular = Tabular::new();
        tabular.set_initial_prefs(prefs);

        assert_eq!(tabular.ai_api_key, "sk-test");
        assert_eq!(tabular.ai_model, "my-model");
        assert_eq!(tabular.ai_provider, AiProvider::Custom);
        assert_eq!(tabular.ai_base_url, "http://localhost:1234/v1");
        assert_eq!(
            tabular.ai_default_target,
            crate::config::ChatTarget::Cli(crate::config::CliAgentKind::ClaudeCode)
        );
        assert_eq!(
            tabular.ai_chat_target,
            crate::config::ChatTarget::Cli(crate::config::CliAgentKind::ClaudeCode)
        );
        let claude = &tabular.ai_cli_profiles[&crate::config::CliAgentKind::ClaudeCode];
        assert!(claude.enabled);
        assert_eq!(claude.bin, "/opt/bin/claude");
        assert_eq!(claude.model, "opus");
        assert_eq!(claude.effort, "high");
        assert_eq!(claude.extra_args, "--verbose");
        assert!(!tabular.ai_cli_auto_apply_edits);
        assert_eq!(tabular.ai_obsidian_vault_path, "/vaults/work");
        assert!(tabular.ai_obsidian_enabled);
        assert!(tabular.ai_obsidian_allow_write);
        assert_eq!(tabular.ai_panel_width, 420.0);
        // Input di dialog Preferences ikut terisi
        assert_eq!(tabular.ai_settings_api_key_input, "sk-test");
        assert_eq!(tabular.ai_settings_model_input, "my-model");
        assert!(tabular.prefs_loaded);
    }
}
