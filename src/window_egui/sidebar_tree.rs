use super::Tabular;
use crate::gui_glue::icons::DatabaseTypeIcon;
use crate::spreadsheet::SpreadsheetOperations;
use crate::{
    connection, data_table, directory, driver_mssql, editor, models, sidebar_database,
    sidebar_query,
};
use eframe::egui;
use log::debug;
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) struct RenderTreeNodeParams<'a> {
    node_index: usize,
    refreshing_connections: &'a std::collections::HashSet<i64>,
    connection_errors: &'a std::collections::HashMap<i64, String>,
    connection_pools: &'a std::collections::HashMap<i64, models::enums::DatabasePool>,
    pending_connection_pools: &'a std::collections::HashSet<i64>,
    // When each pending connect started, so the row can show elapsed time.
    pending_started_at: &'a HashMap<i64, std::time::Instant>,
    shared_connection_pools:
        &'a Arc<std::sync::Mutex<std::collections::HashMap<i64, models::enums::DatabasePool>>>,
    is_search_mode: bool,
    // New: fallback map of connection_id -> DatabaseType for DB type detection when pool not ready
    connection_types: &'a std::collections::HashMap<i64, models::enums::DatabaseType>,
    // Prefetch progress tracking
    prefetch_progress: &'a HashMap<i64, (usize, usize)>,
    // Pre-loaded PNG textures for DB type icons (key = DatabaseType::icon_key())
    db_icon_textures: &'a HashMap<String, egui::TextureHandle>,
    /// Proses latar per koneksi (skema diagram, group per service) untuk
    /// spinner di baris koneksi; nilainya teks tooltip.
    connection_activity: &'a HashMap<i64, String>,
}

impl super::Tabular {
    /// Proses latar yang sedang berjalan per koneksi, digabung per baris.
    fn connection_activity(&self) -> HashMap<i64, String> {
        let mut out: HashMap<i64, Vec<String>> = HashMap::new();
        for (conn_id, db) in self.diagram_schema_activity() {
            out.entry(conn_id)
                .or_default()
                .push(format!("Loading diagram schema of '{db}'"));
        }
        for (conn_id, text) in self.repo_setup.diagram_activity() {
            let lines = out.entry(conn_id).or_default();
            if !lines.contains(&text) {
                lines.push(text);
            }
        }
        out.into_iter()
            .map(|(id, lines)| (id, format!("{}…", lines.join("…\n"))))
            .collect()
    }

    pub fn get_connection_name(&self, connection_id: i64) -> Option<String> {
        self.connections
            .iter()
            .find(|conn| conn.id == Some(connection_id))
            .map(|conn| conn.display_name())
    }
    /// Buka (atau aktifkan) tab untuk koneksi: tab query, tab HTTP untuk
    /// koneksi API, atau Redis browser. Dipakai klik koneksi di sidebar dan
    /// pemulihan sesi. Mengembalikan `true` bila koneksinya API HTTP.
    pub(crate) fn open_connection_tab(&mut self, connection_id: i64) -> bool {
        // Find connection name and type for tab title & behavior
        let (connection_name, connection_type, is_api_http) = self
            .connections
            .iter()
            .find(|conn| conn.id == Some(connection_id))
            .map(|conn| {
                (
                    conn.name.clone(),
                    conn.connection_type.clone(),
                    conn.connection_type == models::enums::DatabaseType::ApiHttp,
                )
            })
            .unwrap_or_else(|| {
                (
                    format!("Connection {}", connection_id),
                    models::enums::DatabaseType::SQLite,
                    false,
                )
            });

        let is_redis = connection_type == models::enums::DatabaseType::Redis;

        // Check if there is already an open unsaved query tab for this connection
        if let Some(existing_index) = editor::find_unsaved_query_tab_for_connection(
            self,
            connection_id,
            is_api_http,
            is_redis,
        ) {
            if existing_index != self.active_tab_index {
                editor::switch_to_tab(self, existing_index);
            }
            self.current_connection_id = Some(connection_id);
        } else {
            // Create new tab with this connection pre-selected
            let tab_title = if is_api_http || is_redis {
                connection_name.clone()
            } else {
                format!("Query - {}", connection_name)
            };

            // If only an untouched blank "Untitled Query" tab is open, reuse it instead of spawning a 2nd tab
            if let Some(blank_index) = editor::find_initial_blank_tab(self) {
                if let Some(tab) = self.query_tabs.get_mut(blank_index) {
                    tab.title = tab_title;
                    tab.connection_id = Some(connection_id);
                }
                self.current_connection_id = Some(connection_id);
            } else {
                editor::create_new_tab_with_connection(
                    self,
                    tab_title,
                    String::new(),
                    Some(connection_id),
                );
            }

            // For API-HTTP connections, set up the HTTP client state on the new tab
            if is_api_http && let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                // Load previously saved state if available, else use defaults
                let state = crate::http_client::load_http_state(connection_id).unwrap_or_default();
                tab.http_client_state = Some(state);
            }

            if is_redis {
                let cached_state =
                    crate::gui_glue::drivers::load_cached_redis_browser_state(self, connection_id);
                if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                    let mut redis_state = cached_state
                        .or_else(|| {
                            Some(crate::driver_redis::redis_browser_loading_state(
                                "Loading Redis browser in background...",
                            ))
                        })
                        .unwrap_or_default();
                    redis_state.auto_refresh_enabled = true;
                    redis_state.auto_refresh_interval_seconds =
                        self.redis_browser_auto_refresh_default_seconds.max(1);
                    tab.redis_browser_state = Some(redis_state);
                }
                if self.fetching_redis_browser.insert(connection_id)
                    && let Some(sender) = &self.background_sender
                {
                    let _ = sender.send(models::enums::BackgroundTask::FetchRedisBrowserState {
                        connection_id,
                        database_name: None,
                    });
                }
                self.query_message.clear();
                self.current_table_headers.clear();
                self.current_table_data.clear();
                self.all_table_data.clear();
                self.current_table_name.clear();
                self.total_rows = 0;
                self.current_page = 0;
            }

            debug!("Created new tab with connection ID: {}", connection_id);
        }
        is_api_http
    }

    pub fn render_tree(
        &mut self,
        ui: &mut egui::Ui,
        nodes: &mut [models::structs::TreeNode],
        is_search_mode: bool,
    ) -> Vec<(String, String, String, Option<i64>)> {
        // Database PostgreSQL mendapat folder objek lengkap (matview, fungsi, tipe, …).
        super::schema_menus::ensure_pg_object_folders(nodes, &self.cached_connection_types);

        // Process pending auto-load requests FIRST, before rendering
        // This ensures expanded nodes are loaded from cache before first render
        let pending_loads: Vec<i64> = self.pending_auto_load.drain().collect();
        if !pending_loads.is_empty() {
            debug!(
                "📂 Processing {} pending auto-loads BEFORE render",
                pending_loads.len()
            );
        }
        for connection_id in pending_loads {
            if self.cached_connection_types.get(&connection_id)
                == Some(&models::enums::DatabaseType::ApiHttp)
            {
                continue;
            }
            debug!("📂 Processing auto-load for connection {}", connection_id);
            // Use recursive search so connections inside folder nodes are found
            if let Some(conn_node) = Self::find_connection_node_recursive(nodes, connection_id) {
                debug!("   ✅ Found connection node: {}", conn_node.name);
                debug!("   🔄 Loading expanded nodes recursively from cache...");
                self.load_expanded_nodes_recursive(connection_id, conn_node);
            } else {
                debug!("   ❌ Connection node {} not found in tree!", connection_id);
            }
        }

        // Rebuild connection_type cache only when connections list length changes
        if self.cached_connection_types.len()
            != self.connections.iter().filter(|c| c.id.is_some()).count()
        {
            self.cached_connection_types.clear();
            for c in &self.connections {
                if let Some(id) = c.id {
                    self.cached_connection_types
                        .insert(id, c.connection_type.clone());
                }
            }
        }
        let connection_activity = self.connection_activity();
        if !connection_activity.is_empty() {
            // Spinner perlu digambar ulang walau user diam.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        let connection_types = &self.cached_connection_types;
        let mut expansion_requests = Vec::new();
        let mut tables_to_expand = Vec::new();
        let mut context_menu_requests = Vec::new();
        let mut table_click_requests: Vec<(i64, String, models::enums::NodeType, Option<String>)> =
            Vec::new();
        let mut connection_click_requests = Vec::new();
        let mut index_click_requests: Vec<(i64, String, Option<String>, Option<String>)> =
            Vec::new();
        let mut create_index_requests: Vec<(i64, Option<String>, Option<String>)> = Vec::new();
        let mut alter_table_requests: Vec<(i64, Option<String>, String)> = Vec::new();
        let mut query_files_to_open: Vec<(String, String, String, Option<i64>)> = Vec::new();
        let mut create_table_requests: Vec<(i64, Option<String>)> = Vec::new();
        let mut stored_procedure_click_requests: Vec<(i64, Option<String>, String)> = Vec::new();
        let mut generate_ddl_requests: Vec<(i64, Option<String>, String)> = Vec::new();
        let mut copy_ddl_requests: Vec<(i64, Option<String>, String)> = Vec::new();
        let mut open_diagram_requests: Vec<(i64, String)> = Vec::new();
        let mut schema_compare_requests: Vec<(i64, String)> = Vec::new();
        let mut backup_requests: Vec<(i64, String)> = Vec::new();
        let mut restore_requests: Vec<(i64, String)> = Vec::new();
        let mut copy_database_requests: Vec<(i64, String)> = Vec::new();
        let mut drop_database_requests: Vec<(i64, String)> = Vec::new();
        let mut add_view_requests: Vec<i64> = Vec::new();
        let mut custom_view_click_requests: Vec<(i64, String, String)> = Vec::new();
        let mut delete_custom_view_requests: Vec<(i64, String)> = Vec::new();
        let mut edit_custom_view_requests: Vec<(i64, String, String)> = Vec::new();
        let mut csv_import_requests: Vec<(i64, Option<String>, String)> = Vec::new();
        let mut dba_click_requests: Vec<(i64, models::enums::NodeType)> = Vec::new();

        for (index, node) in nodes.iter_mut().enumerate() {
            let (
                expansion_request,
                table_expansion,
                context_menu_request,
                table_click_request,
                connection_click_request,
                query_file_to_open,
                folder_for_removal,
                parent_for_creation,
                folder_removal_mapping,
                _dba_click_request,
                index_click_request,
                create_index_request,
                alter_table_request,
                request_add_replication_dialog,
                drop_collection_request,
                drop_table_request,
                create_table_request,
                stored_procedure_click_request,
                generate_ddl_request,
                open_diagram_request,
                request_add_view_dialog,
                custom_view_click_request,
                delete_custom_view_request,
                edit_custom_view_request,
                csv_import_request,
                copy_ddl_request,
                schema_compare_request,
                backup_request,
                restore_request,
                copy_database_request,
                drop_database_request,
            ) = Self::render_tree_node_with_table_expansion(
                ui,
                node,
                &mut self.editor,
                RenderTreeNodeParams {
                    node_index: index,
                    refreshing_connections: &self.refreshing_connections,
                    connection_errors: &self.connection_errors,
                    connection_pools: &self.connection_pools,
                    pending_connection_pools: &self.pending_connection_pools,
                    pending_started_at: &self.pending_started_at,
                    shared_connection_pools: &self.shared_connection_pools,
                    is_search_mode,
                    connection_types,
                    prefetch_progress: &self.prefetch_progress,
                    db_icon_textures: &self.db_icon_textures,
                    connection_activity: &connection_activity,
                },
            );
            if let Some(expansion_req) = expansion_request {
                expansion_requests.push(expansion_req);
            }
            if let Some((table_index, connection_id, table_name)) = table_expansion {
                tables_to_expand.push((table_index, connection_id, table_name));
            }
            if let Some(folder_name) = folder_for_removal {
                self.selected_folder_for_removal = Some(folder_name.clone());
            }
            if let Some((hash, folder_path)) = folder_removal_mapping {
                self.folder_removal_map.insert(hash, folder_path);
            }
            if let Some(parent_folder) = parent_for_creation {
                self.parent_folder_for_creation = Some(parent_folder);
            }
            if let Some(context_id) = context_menu_request {
                context_menu_requests.push(context_id);
            }
            if let Some((connection_id, table_name, node_type, db_name)) = table_click_request {
                table_click_requests.push((connection_id, table_name, node_type, db_name));
            }
            if let Some(connection_id) = connection_click_request {
                connection_click_requests.push(connection_id);
            }
            if let Some((filename, content, file_path)) = query_file_to_open {
                query_files_to_open.push((filename, content, file_path, node.connection_id));
            }
            if let Some((conn_id, db_name, table_name)) = alter_table_request {
                alter_table_requests.push((conn_id, db_name, table_name));
            }
            // Collect DBA quick view requests
            if let Some(req) = _dba_click_request {
                dba_click_requests.push(req);
            }
            // Collect Custom View click requests (Run immediately like DBA Views)
            if let Some(req) = custom_view_click_request {
                custom_view_click_requests.push(req);
            }
            // Collect index click requests
            if let Some((conn_id, index_name, db_name, table_name)) = index_click_request {
                index_click_requests.push((conn_id, index_name, db_name, table_name));
            }
            // Collect create index requests
            if let Some((conn_id, db_name, table_name)) = create_index_request {
                create_index_requests.push((conn_id, db_name, table_name));
            }
            // Collect Mongo drop collection requests
            if let Some((conn_id, db, coll)) = drop_collection_request {
                // Store pending state for confirmation window outside the loop
                self.pending_drop_collection = Some((conn_id, db, coll));
            }
            // Collect DROP TABLE requests
            if let Some((conn_id, db, table, stmt)) = drop_table_request {
                // Store pending state for confirmation window outside the loop
                self.pending_drop_table = Some((conn_id, db, table, stmt));
            }
            if let Some((conn_id, db_name)) = create_table_request {
                create_table_requests.push((conn_id, db_name));
            }
            if let Some((conn_id, db_name, proc_name)) = stored_procedure_click_request {
                stored_procedure_click_requests.push((conn_id, db_name, proc_name));
            }
            if let Some((conn_id, db_name, table_name)) = generate_ddl_request {
                generate_ddl_requests.push((conn_id, db_name, table_name));
            }
            if let Some((conn_id, db_name, table_name)) = copy_ddl_request {
                copy_ddl_requests.push((conn_id, db_name, table_name));
            }
            if let Some((conn_id, db_name)) = open_diagram_request {
                open_diagram_requests.push((conn_id, db_name));
            }
            if let Some((conn_id, db_name)) = schema_compare_request {
                schema_compare_requests.push((conn_id, db_name));
            }
            if let Some((conn_id, db_name)) = backup_request {
                backup_requests.push((conn_id, db_name));
            }
            if let Some((conn_id, db_name)) = restore_request {
                restore_requests.push((conn_id, db_name));
            }
            if let Some((conn_id, db_name)) = copy_database_request {
                copy_database_requests.push((conn_id, db_name));
            }
            if let Some((conn_id, db_name)) = drop_database_request {
                drop_database_requests.push((conn_id, db_name));
            }

            if let Some(conn_id) = request_add_view_dialog {
                log::warn!("!!! REQUEST ADD VIEW DIALOG for conn_id: {}", conn_id);
                add_view_requests.push(conn_id);
            }
            if let Some(conn_id) = request_add_replication_dialog {
                self.show_add_replication_dialog = true;
                self.replication_dialog =
                    Some(models::structs::ReplicationDialogState::new(conn_id));
            }
            if let Some(req) = delete_custom_view_request {
                delete_custom_view_requests.push(req);
            }
            if let Some(req) = edit_custom_view_request {
                edit_custom_view_requests.push(req);
            }
            if let Some(req) = csv_import_request {
                csv_import_requests.push(req);
            }
        }

        // Process collected CSV import requests OUTSIDE the loop
        for (conn_id, db_name, table_name) in csv_import_requests {
            if let Some(conn) = self.connections.iter().find(|c| c.id == Some(conn_id)) {
                let db_type = conn.connection_type.clone();
                let table_cols: Vec<String> = if let Some(db) = db_name.as_deref() {
                    crate::cache_data::get_columns_from_cache(self, conn_id, db, &table_name)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(name, _)| name)
                        .collect()
                } else {
                    vec![]
                };
                // Auto-map by position (will be refined in the dialog)
                let column_mappings = vec![];
                self.csv_import_state = Some(crate::models::structs::CsvImportState {
                    source: Default::default(),
                    connection_id: conn_id,
                    database_name: db_name,
                    table_name,
                    db_type,
                    file_path: None,
                    delimiter: ',',
                    has_header_row: true,
                    null_value: String::new(),
                    preview_headers: vec![],
                    preview_rows: vec![],
                    table_columns: table_cols,
                    column_mappings,
                    status: crate::models::structs::CsvImportStatus::Idle,
                    progress_message: String::new(),
                });
                self.show_csv_import_dialog = true;
            }
        }

        // Process collected DBA click requests OUTSIDE the loop
        for (conn_id, node_type) in dba_click_requests {
            match node_type {
                models::enums::NodeType::BlockedQueriesFolder => {
                    editor::open_dba_monitor_tab(
                        self,
                        conn_id,
                        models::enums::DbaMonitorTab::LockTree,
                    );
                }
                models::enums::NodeType::ProcessesFolder => {
                    editor::open_dba_monitor_tab(
                        self,
                        conn_id,
                        models::enums::DbaMonitorTab::Processlist,
                    );
                }
                models::enums::NodeType::UsersFolder => {
                    editor::open_user_manager_tab(
                        self,
                        conn_id,
                        crate::user_manager::UserManagerTab::Users,
                    );
                }
                models::enums::NodeType::PrivilegesFolder => {
                    editor::open_user_manager_tab(
                        self,
                        conn_id,
                        crate::user_manager::UserManagerTab::ObjectGrants,
                    );
                }
                _ => {
                    editor::open_dba_monitor_tab(
                        self,
                        conn_id,
                        models::enums::DbaMonitorTab::Processlist,
                    );
                }
            }
        }

        // Process collected Custom View requests OUTSIDE the loop
        for (conn_id, view_name, query) in custom_view_click_requests {
            // If this is Processes or Blocked Query DBA View, open the Live DBA Monitor tab
            if view_name == "Processes" || view_name == "Blocked Query" {
                let initial_tab = if view_name == "Blocked Query" {
                    models::enums::DbaMonitorTab::LockTree
                } else {
                    models::enums::DbaMonitorTab::Processlist
                };
                editor::open_dba_monitor_tab(self, conn_id, initial_tab);
                continue;
            }

            // If this is Users or Privileges DBA View, open the User Manager tab
            if view_name == "Users" || view_name == "Privileges" {
                let initial_tab = if view_name == "Privileges" {
                    crate::user_manager::UserManagerTab::ObjectGrants
                } else {
                    crate::user_manager::UserManagerTab::Users
                };
                editor::open_user_manager_tab(self, conn_id, initial_tab);
                continue;
            }

            // If this DBA/custom view is already open in a tab, just activate it
            // instead of opening (and re-running) a duplicate tab.
            if let Some(existing_index) =
                editor::find_tab_for_target(self, &view_name, conn_id, None)
            {
                if existing_index != self.active_tab_index {
                    editor::switch_to_tab(self, existing_index);
                }
                continue;
            }

            // Create (and switch to) the tab first so it's visible immediately,
            // before any connection/query work happens.
            editor::create_new_tab_with_connection(
                self,
                view_name.clone(),
                query.clone(),
                Some(conn_id),
            );

            // Detect special mode from query (Preserve DBA special modes)
            let trimmed_query = query.trim();
            let special_mode = if trimmed_query.eq_ignore_ascii_case("SHOW REPLICA STATUS;") {
                Some(models::enums::DBASpecialMode::ReplicationStatus)
            } else if trimmed_query.eq_ignore_ascii_case("SHOW MASTER STATUS;") {
                Some(models::enums::DBASpecialMode::MasterStatus)
            } else {
                None
            };

            if let Some(mode) = special_mode
                && let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
            {
                tab.dba_special_mode = Some(mode);
            }

            self.current_connection_id = Some(conn_id);
            self.is_table_browse_mode = false;
            self.current_table_name = view_name;

            // Don't block the UI thread waiting for the pool/query. If the pool is
            // already available, dispatch the query as a background job right away;
            // otherwise queue it and let the per-frame pool-wait poller in
            // app_impl.rs run it as soon as the pool becomes ready.
            let pool_ready = self.connection_pools.contains_key(&conn_id)
                || crate::connection::pool::lock_or_recover(&self.shared_connection_pools)
                    .contains_key(&conn_id);

            if pool_ready {
                let job_id = self.jobs.allocate_id();
                match crate::gui_glue::connection::prepare_query_job(
                    self,
                    conn_id,
                    query.clone(),
                    job_id,
                ) {
                    Ok(job) => {
                        match crate::gui_glue::connection::spawn_query_job(
                            self,
                            job,
                            self.query_result_sender.clone(),
                        ) {
                            Ok(handle) => {
                                self.jobs.active.insert(
                                    job_id,
                                    connection::QueryJobStatus {
                                        job_id,
                                        connection_id: conn_id,
                                        query_preview: query.chars().take(80).collect(),
                                        started_at: std::time::Instant::now(),
                                        completed: false,
                                    },
                                );
                                self.jobs.handles.insert(job_id, handle);
                                self.current_table_name = "Running query…".to_string();
                            }
                            Err(err) => {
                                debug!("⚠️ Failed to spawn custom view query job: {:?}", err);
                            }
                        }
                    }
                    Err(err) => {
                        debug!("⚠️ Failed to prepare custom view query job: {:?}", err);
                    }
                }
            } else {
                crate::gui_glue::connection::ensure_background_pool_creation(self, conn_id);
                self.pool_wait_in_progress = true;
                self.pool_wait_connection_id = Some(conn_id);
                self.pool_wait_query = query.clone();
                self.pool_wait_started_at = Some(std::time::Instant::now());
                self.current_table_name = "Connecting… waiting for pool".to_string();
            }
        }

        // Process add view requests
        for conn_id in add_view_requests {
            self.show_add_view_dialog = true;
            self.new_view_connection_id = Some(conn_id);
            self.new_view_name = String::new();
            self.new_view_query = "SELECT * FROM ...".to_string();
        }

        if let Some((conn_id, view_name)) = delete_custom_view_requests.pop() {
            let mut conn_to_save = None;
            // Find connection and remove view
            if let Some(conn) = self.connections.iter_mut().find(|c| c.id == Some(conn_id)) {
                conn.custom_views.retain(|v| v.name != view_name);
                conn_to_save = Some(conn.clone());
            }

            // Save connection (outside of mutable borrow of connections)
            if let Some(conn) = conn_to_save {
                crate::sidebar_database::refresh_connections_tree(self);
                crate::sidebar_database::update_connection_in_database_background(self, &conn);
            }
        }

        if let Some((conn_id, view_name, query)) = edit_custom_view_requests.pop() {
            self.show_add_view_dialog = true;
            self.new_view_connection_id = Some(conn_id);
            self.new_view_name = view_name.clone();
            self.new_view_query = query;
            self.edit_view_original_name = Some(view_name);
        }

        for (conn_id, db_name) in create_table_requests {
            self.open_create_table_wizard(conn_id, db_name);
        }

        for (conn_id, db_name) in open_diagram_requests {
            self.open_database_diagram(conn_id, db_name);
        }

        for (conn_id, db_name, table_name) in generate_ddl_requests {
            if let Some(conn) = self
                .connections
                .iter()
                .find(|c| c.id == Some(conn_id))
                .cloned()
            {
                let definition = crate::connection::fetch_table_definition(
                    &conn,
                    db_name.as_deref(),
                    &table_name,
                );
                if let Some(sql) = definition {
                    let title = format!("DDL: {}", table_name);
                    crate::editor::create_new_tab_with_connection_and_database(
                        self,
                        title,
                        sql,
                        Some(conn_id),
                        db_name.clone(),
                    );
                    self.table_bottom_view = models::structs::TableBottomView::Query;
                } else {
                    self.toasts.error(format!("Could not generate DDL for table '{}'. It might not be supported for this database type.", table_name));
                }
            }
        }

        for (conn_id, db_name, table_name) in copy_ddl_requests {
            if let Some(conn) = self
                .connections
                .iter()
                .find(|c| c.id == Some(conn_id))
                .cloned()
            {
                match crate::connection::fetch_table_definition(
                    &conn,
                    db_name.as_deref(),
                    &table_name,
                ) {
                    Some(sql) => {
                        self.toasts
                            .success(format!("DDL for '{}' copied to clipboard", table_name));
                        // egui clipboard write happens next frame via ctx; store in a field
                        self.pending_clipboard_text = Some(sql);
                    }
                    None => {
                        self.toasts
                            .error(format!("Could not generate DDL for '{}'", table_name));
                    }
                }
            }
        }

        for (conn_id, db_name) in schema_compare_requests {
            let database = Some(db_name).filter(|d| !d.trim().is_empty());
            crate::window_egui::schema_compare_ui::open_schema_compare_tab(
                self,
                Some((conn_id, database)),
            );
        }

        for (conn_id, db_name) in backup_requests {
            self.show_backup_dialog = true;
            self.backup_state = Some(crate::dialog_backup_restore::BackupDialogState::new(
                conn_id,
                db_name,
                &self.connections,
            ));
        }

        for (conn_id, db_name) in restore_requests {
            self.show_restore_dialog = true;
            self.restore_state = Some(crate::dialog_backup_restore::RestoreDialogState::new(
                conn_id,
                db_name,
                &self.connections,
            ));
        }

        for (conn_id, db_name) in copy_database_requests {
            self.show_copy_database_dialog = true;
            self.copy_database_state =
                Some(crate::dialog_copy_database::CopyDatabaseDialogState::new(
                    conn_id,
                    db_name,
                    &self.connections,
                ));
        }

        for (conn_id, db_name) in drop_database_requests {
            let conn_type = self
                .connections
                .iter()
                .find(|c| c.id == Some(conn_id))
                .map(|c| c.connection_type.clone())
                .unwrap_or(models::enums::DatabaseType::MySQL);
            self.pending_drop_database = Some(models::structs::PendingDropDatabase::new(
                conn_id, db_name, conn_type,
            ));
        }

        for (connection_id, database_name, table_name) in alter_table_requests {
            self.handle_alter_table_request(connection_id, database_name, table_name);
        }

        // Handle stored procedure clicks - open the actual definition in a new tab (no templates)
        for (conn_id, db_name, proc_name) in stored_procedure_click_requests {
            if let Some(conn) = self
                .connections
                .iter()
                .find(|c| c.id == Some(conn_id))
                .cloned()
            {
                // Source diambil async bila engine didukung `ViewSource` (MySQL,
                // PostgreSQL, SQL Server); jalur blocking hanya cadangan.
                let async_supported = crate::schema_objects::catalog::routine_source_query(
                    &conn.connection_type,
                    crate::schema_objects::catalog::RoutineKind::Procedure,
                    &proc_name,
                )
                .is_some();
                let script = if async_supported {
                    None
                } else {
                    connection::fetch_procedure_definition(&conn, db_name.as_deref(), &proc_name)
                };
                let Some(script) = script else {
                    super::schema_actions::queue_action(
                        ui.ctx(),
                        super::schema_actions::SchemaAction::ViewSource {
                            conn_id,
                            database: db_name.clone(),
                            kind: crate::schema_objects::catalog::RoutineKind::Procedure,
                            name: proc_name.clone(),
                            export: false,
                        },
                    );
                    continue;
                };

                let title = format!("Procedure: {}", proc_name);
                editor::create_new_tab_with_connection_and_database(
                    self,
                    title,
                    script,
                    Some(conn_id),
                    db_name.clone(),
                );
                // Ensure the active tab stores selected database context for later executions
                if let (Some(dbn), Some(active_tab)) =
                    (db_name, self.query_tabs.get_mut(self.active_tab_index))
                {
                    active_tab.database_name = Some(dbn);
                }
                // Focus Query view
                self.table_bottom_view = models::structs::TableBottomView::Query;
            }
        }

        // Handle connection clicks (create new tab with that connection)
        // We'll collect connection IDs needing eager pool creation to process after loop
        let mut pools_to_create: Vec<i64> = Vec::new();

        // Check table clicks for missing pools too
        for (connection_id, _, _, _) in &table_click_requests {
            if !self.connection_pools.contains_key(connection_id)
                && !pools_to_create.contains(connection_id)
            {
                pools_to_create.push(*connection_id);
            }
        }

        for connection_id in connection_click_requests {
            let is_api_http = self.open_connection_tab(connection_id);

            // If connection had previously failed, clear error and retry connecting
            if self.connection_errors.contains_key(&connection_id) {
                self.connection_errors.remove(&connection_id);
                self.fetching_databases.remove(&connection_id);
                self.refreshing_connections.remove(&connection_id);
                if let Some(connection_node) =
                    Self::find_connection_node_recursive(nodes, connection_id)
                {
                    connection_node.is_loaded = false;
                    self.load_connection_tables(connection_id, connection_node);
                }
            }

            // Immediately (lazily-once) create the underlying connection pool so that
            // first table/data click feels faster. Previously pool was only created
            // when executing a query or expanding tables.
            if !is_api_http && !self.connection_pools.contains_key(&connection_id) {
                pools_to_create.push(connection_id);
            } else if !is_api_http {
                debug!(
                    "✅ Connection pool already exists for {} (click)",
                    connection_id
                );
            }
        }

        // Now create pools (after mutable/immutable borrows ended)
        // Now create pools (after mutable/immutable borrows ended)
        if !pools_to_create.is_empty() {
            for cid in pools_to_create {
                if !self.connection_pools.contains_key(&cid) {
                    crate::gui_glue::connection::start_background_pool_creation(self, cid);
                }
            }
        }

        // Handle expansions after rendering
        for expansion_req in expansion_requests {
            match expansion_req.node_type {
                models::enums::NodeType::Connection => {
                    // Find Connection node recursively and load if not already loaded or if previously failed
                    let is_failed = self
                        .connection_errors
                        .contains_key(&expansion_req.connection_id);
                    if let Some(connection_node) =
                        Self::find_connection_node_recursive(nodes, expansion_req.connection_id)
                    {
                        if !connection_node.is_loaded || is_failed {
                            self.connection_errors.remove(&expansion_req.connection_id);
                            self.fetching_databases.remove(&expansion_req.connection_id);
                            self.refreshing_connections
                                .remove(&expansion_req.connection_id);
                            connection_node.is_loaded = false;
                            self.load_connection_tables(
                                expansion_req.connection_id,
                                connection_node,
                            );
                        }
                    } else {
                        debug!(
                            "Connection node not found for ID: {}",
                            expansion_req.connection_id
                        );
                    }
                }
                models::enums::NodeType::DatabasesFolder => {
                    // Handle DatabasesFolder expansion - load actual databases from server
                    if let Some(conn_node) =
                        Self::find_connection_node_recursive(nodes, expansion_req.connection_id)
                    {
                        for child in &mut conn_node.children {
                            if child.node_type == models::enums::NodeType::DatabasesFolder
                                && !child.is_loaded
                            {
                                self.load_databases_for_folder(expansion_req.connection_id, child);
                                break;
                            }
                        }
                    }
                }
                models::enums::NodeType::Database => {
                    debug!(
                        "🔍 Database expansion request received for connection_id: {}, database_name: {:?}",
                        expansion_req.connection_id, expansion_req.database_name
                    );

                    // Handle Database expansion for Redis - load keys for the database
                    if let Some(connection) = self
                        .connections
                        .iter()
                        .find(|c| c.id == Some(expansion_req.connection_id))
                    {
                        debug!(
                            "✅ Found connection: {} (type: {:?})",
                            connection.name, connection.connection_type
                        );

                        if connection.connection_type == models::enums::DatabaseType::Redis {
                            debug!("🔑 Processing Redis database expansion");

                            // Find the database node and load its keys
                            let mut node_found = false;
                            for (node_idx, node) in nodes.iter_mut().enumerate() {
                                debug!(
                                    "🌳 Checking tree node [{}]: '{}' (type: {:?}, connection_id: {:?})",
                                    node_idx, node.name, node.node_type, node.connection_id
                                );

                                if let Some(db_node) = Self::find_redis_database_node(
                                    node,
                                    expansion_req.connection_id,
                                    &expansion_req.database_name,
                                ) {
                                    debug!(
                                        "📁 Found database node: {}, is_loaded: {}",
                                        db_node.name, db_node.is_loaded
                                    );
                                    node_found = true;

                                    if !db_node.is_loaded {
                                        debug!(
                                            "⏳ Loading keys for database: {}",
                                            expansion_req.database_name.clone().unwrap_or_default()
                                        );
                                        self.load_redis_keys_for_database(
                                            expansion_req.connection_id,
                                            &expansion_req
                                                .database_name
                                                .clone()
                                                .unwrap_or_default(),
                                            db_node,
                                        );
                                    } else {
                                        debug!(
                                            "✅ Database already loaded with {} children",
                                            db_node.children.len()
                                        );
                                    }
                                    break;
                                }
                            }

                            if !node_found {
                                debug!(
                                    "❌ Database node not found in any tree branch for database: {:?}",
                                    expansion_req.database_name
                                );
                            }
                        } else {
                            debug!(
                                "❌ Connection is not Redis type: {:?}",
                                connection.connection_type
                            );
                        }
                    } else {
                        debug!(
                            "❌ Connection not found for ID: {}",
                            expansion_req.connection_id
                        );
                    }
                }
                models::enums::NodeType::TablesFolder
                | models::enums::NodeType::ViewsFolder
                | models::enums::NodeType::StoredProceduresFolder
                | models::enums::NodeType::UserFunctionsFolder
                | models::enums::NodeType::TriggersFolder
                | models::enums::NodeType::EventsFolder
                | models::enums::NodeType::MaterializedViewsFolder
                | models::enums::NodeType::TypesFolder => {
                    // Find the specific folder node and load if not already loaded

                    // We need to find the exact folder node in the tree
                    let connection_id = expansion_req.connection_id;
                    let folder_type = expansion_req.node_type.clone();
                    let database_name = expansion_req.database_name.clone();

                    debug!(
                        "[TABULAR-DEBUG] expansion_handler: conn={} folder_type={:?} db={:?} force_clear={}",
                        connection_id, folder_type, database_name, expansion_req.force_clear_cache
                    );

                    // If this is a forced refresh, clear the table_cache first so the
                    // live-fetch path is always taken instead of stale cache.
                    if expansion_req.force_clear_cache {
                        if let Some(ref db) = database_name {
                            debug!(
                                "[TABULAR-DEBUG] expansion_handler: forcing cache clear for db={:?}",
                                db
                            );
                            crate::cache_data::clear_tables_from_cache_for_db(
                                self,
                                connection_id,
                                db,
                            );
                        } else {
                            debug!(
                                "[TABULAR-DEBUG] expansion_handler: force_clear=true but database_name is None! Cannot clear cache."
                            );
                        }
                    }

                    // Search for folder node by traversing the tree recursively
                    let mut found = false;
                    for node in nodes.iter_mut() {
                        // Search recursively through all nodes, not just top level
                        if let Some(folder_node) = Self::find_specific_folder_node(
                            node,
                            connection_id,
                            &folder_type,
                            &database_name,
                        ) {
                            debug!(
                                "[TABULAR-DEBUG] expansion_handler: found folder node is_loaded={} db={:?}",
                                folder_node.is_loaded, folder_node.database_name
                            );
                            if !folder_node.is_loaded {
                                self.load_folder_content(
                                    connection_id,
                                    folder_node,
                                    folder_type.clone(),
                                    expansion_req.force_clear_cache,
                                );
                                found = true;
                            }
                            break;
                        }
                    }
                    if !found {
                        debug!(
                            "Could not find folder node with type {:?} and database {:?} in any of the nodes",
                            folder_type, database_name
                        );
                    }
                }
                models::enums::NodeType::PartitionsFolder => {
                    for node in nodes.iter_mut() {
                        if let Some(folder) = Self::find_specific_folder_node(
                            node,
                            expansion_req.connection_id,
                            &models::enums::NodeType::PartitionsFolder,
                            &expansion_req.database_name,
                        ) {
                            self.load_partitions_folder(expansion_req.connection_id, folder);
                            break;
                        }
                    }
                }
                _ => {
                    debug!("Unhandled node type: {:?}", expansion_req.node_type);
                }
            }
        }

        // Handle table column expansions
        // Handle table expansions
        for (table_index, connection_id, table_name) in tables_to_expand {
            self.load_table_columns_for_node(connection_id, &table_name, nodes, table_index);
        }

        // Handle table click requests - create new tab for each table
        for (connection_id, table_name, node_type, predefined_db_name) in table_click_requests {
            // Find the connection to determine the database type and database name
            let connection = self
                .connections
                .iter()
                .find(|conn| conn.id == Some(connection_id))
                .cloned();

            if let Some(conn) = connection {
                let is_view = node_type == models::enums::NodeType::View;
                // Find the database name from the tree structure
                let mut database_name: Option<String> = predefined_db_name;

                // Optimization: Only search if not provided (should be provided for most table clicks)
                if database_name.is_none() {
                    for node in nodes.iter() {
                        if let Some(db_name) =
                            Tabular::find_database_name_for_table(node, connection_id, &table_name)
                        {
                            database_name = Some(db_name);
                            break;
                        }
                    }
                }

                // If no database found in tree, use connection default
                if database_name.is_none() {
                    database_name = Some(conn.database.clone());
                }

                match conn.connection_type {
                    models::enums::DatabaseType::Redis => {
                        // Redis objects never carry ALTER view DDL
                        self.current_object_ddl = None;
                        // Check if this is a Redis key (has specific Redis data types in the tree structure)
                        // For Redis keys, we need to find which database they belong to
                        let mut is_redis_key = false;
                        let mut key_type: Option<String> = None;

                        for node in nodes.iter() {
                            if let Some((_, k_type)) =
                                Tabular::find_redis_key_info(node, &table_name)
                            {
                                key_type = Some(k_type.clone());
                                is_redis_key = true;
                                break;
                            }
                        }

                        if is_redis_key {
                            if let Some(k_type) = key_type {
                                let keyspace = database_name.clone().unwrap_or_default();
                                let tab_title = format!("Redis Key: {} ({})", table_name, k_type);

                                if let Some(existing_index) = editor::find_tab_for_target(
                                    self,
                                    &tab_title,
                                    connection_id,
                                    database_name.as_deref(),
                                ) {
                                    if existing_index != self.active_tab_index {
                                        editor::switch_to_tab(self, existing_index);
                                    }
                                } else {
                                    self.open_redis_key_tab(
                                        tab_title,
                                        connection_id,
                                        database_name.clone(),
                                        keyspace.clone(),
                                        table_name.clone(),
                                        k_type.clone(),
                                    );

                                    if let Some(active_tab) =
                                        self.query_tabs.get_mut(self.active_tab_index)
                                    {
                                        active_tab.file_path = Some(
                                            crate::driver_redis::fetch_redis_key_preview_filename(
                                                &table_name,
                                            ),
                                        );
                                        active_tab.query_message = format!(
                                            "Loaded Redis key '{}' as JSON preview",
                                            table_name
                                        );
                                        active_tab.query_message_is_error = false;
                                    }

                                    self.current_connection_id = Some(connection_id);
                                    self.query_message = format!(
                                        "Loaded Redis key '{}' as JSON preview",
                                        table_name
                                    );
                                    self.query_message_is_error = false;
                                    self.current_table_headers.clear();
                                    self.current_table_data.clear();
                                    self.all_table_data.clear();
                                    self.current_table_name.clear();
                                    self.total_rows = 0;
                                    self.current_page = 0;
                                    self.is_table_browse_mode = false;
                                }
                            }
                        } else {
                            // This is a Redis folder/type - create a query tab for scanning keys
                            let redis_command = match table_name.as_str() {
                                "hashes" => "SCAN 0 MATCH *:* TYPE hash COUNT 100".to_string(),
                                "strings" => "SCAN 0 MATCH *:* TYPE string COUNT 100".to_string(),
                                "lists" => "SCAN 0 MATCH *:* TYPE list COUNT 100".to_string(),
                                "sets" => "SCAN 0 MATCH *:* TYPE set COUNT 100".to_string(),
                                "sorted_sets" => "SCAN 0 MATCH *:* TYPE zset COUNT 100".to_string(),
                                "streams" => "SCAN 0 MATCH *:* TYPE stream COUNT 100".to_string(),
                                _ => {
                                    // Extract folder name from display format like "Strings (5)"
                                    let clean_name =
                                        table_name.split('(').next().unwrap_or(&table_name).trim();
                                    format!("SCAN 0 MATCH *:* COUNT 100 # Browse {}", clean_name)
                                }
                            };
                            let tab_title = format!("Redis {}", table_name);

                            if let Some(existing_index) = editor::find_tab_for_target(
                                self,
                                &tab_title,
                                connection_id,
                                database_name.as_deref(),
                            ) {
                                if existing_index != self.active_tab_index {
                                    editor::switch_to_tab(self, existing_index);
                                }
                            } else {
                                editor::create_new_tab_with_connection_and_database(
                                    self,
                                    tab_title,
                                    redis_command.clone(),
                                    Some(connection_id),
                                    database_name.clone(),
                                );

                                // Set database and auto-execute
                                self.current_connection_id = Some(connection_id);
                                // Reset spreadsheet editing state when opening a key browse
                                self.reset_spreadsheet_state();
                                self.run_query_for_active_tab(connection_id, redis_command);
                            }
                        }
                    }
                    models::enums::DatabaseType::MongoDB => {
                        // For MongoDB, treat table_name as a collection; database_name must be present
                        if let Some(db_name) = &database_name {
                            let tab_title = format!("Collection: {}.{}", db_name, table_name);

                            if let Some(existing_index) = editor::find_tab_for_target(
                                self,
                                &tab_title,
                                connection_id,
                                database_name.as_deref(),
                            ) {
                                if existing_index != self.active_tab_index {
                                    editor::switch_to_tab(self, existing_index);
                                }
                            } else {
                                let tab_id = editor::create_new_tab_with_connection_and_database(
                                    self,
                                    tab_title.clone(),
                                    super::mongo_sample_jobs::mongo_query_template(&table_name),
                                    Some(connection_id),
                                    database_name.clone(),
                                );
                                self.current_connection_id = Some(connection_id);
                                // Reset spreadsheet editing state when opening a collection
                                self.reset_spreadsheet_state();
                                self.start_mongo_sample(
                                    tab_id,
                                    connection_id,
                                    db_name.clone(),
                                    table_name.clone(),
                                    tab_title,
                                );
                            }
                        } else {
                            self.toasts.error(
                                "MongoDB requires a database; please select a database."
                                    .to_string(),
                            );
                        }
                    }
                    _ => {
                        if !is_view
                            && self.table_bottom_view == models::structs::TableBottomView::Query
                        {
                            self.table_bottom_view = models::structs::TableBottomView::Data;
                        }
                        self.current_object_ddl = None;
                        if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
                            active_tab.object_ddl = None;
                        }
                        // SQL databases - use regular SELECT query with proper database context
                        let query_content = if let Some(db_name) = &database_name {
                            match conn.connection_type {
                                models::enums::DatabaseType::Plugin(ref id) => {
                                    crate::driver_api::query::preview_query(
                                        &crate::driver_api::query::capabilities(id),
                                        db_name,
                                        &table_name,
                                        100,
                                    )
                                }
                                models::enums::DatabaseType::MySQL => {
                                    format!(
                                        "USE `{}`;\nSELECT * FROM `{}` LIMIT 100;",
                                        db_name, table_name
                                    )
                                }
                                models::enums::DatabaseType::PostgreSQL => {
                                    // Di PostgreSQL `"a"."b"` berarti schema.tabel, bukan
                                    // database.tabel: tab sudah terikat ke database, jadi
                                    // cukup nama tabel (`schema.tabel` di luar public).
                                    format!(
                                        "SELECT * FROM {} LIMIT 100;",
                                        crate::schema_objects::sql::quote_qualified(
                                            &conn.connection_type,
                                            &table_name
                                        )
                                    )
                                }
                                models::enums::DatabaseType::MsSQL => {
                                    // Build robust MsSQL SELECT with explicit database context
                                    driver_mssql::build_mssql_select_query(
                                        db_name.clone(),
                                        table_name.clone(),
                                    )
                                }
                                models::enums::DatabaseType::SQLite
                                | models::enums::DatabaseType::Redis => {
                                    format!("SELECT * FROM `{}` LIMIT 100;", table_name)
                                }
                                models::enums::DatabaseType::MongoDB
                                | models::enums::DatabaseType::ApiHttp => {
                                    // Unreachable here; MongoDB/ApiHttp handled above with sampling
                                    String::new()
                                }
                            }
                        } else {
                            match conn.connection_type {
                                models::enums::DatabaseType::MsSQL => {
                                    driver_mssql::build_mssql_select_query(
                                        "".to_string(),
                                        table_name.clone(),
                                    )
                                }
                                _ => format!("SELECT * FROM `{}` LIMIT 100;", table_name),
                            }
                        };
                        let tab_title = if is_view {
                            format!("View: {}", table_name)
                        } else {
                            format!("Table: {}", table_name)
                        };

                        if let Some(existing_index) = editor::find_tab_for_target(
                            self,
                            &tab_title,
                            connection_id,
                            database_name.as_deref(),
                        ) {
                            if existing_index != self.active_tab_index {
                                editor::switch_to_tab(self, existing_index);
                            }
                            self.current_connection_id = Some(connection_id);
                        } else {
                            editor::create_new_tab_with_connection_and_database(
                                self,
                                tab_title.clone(),
                                query_content.clone(),
                                Some(connection_id),
                                database_name.clone(),
                            );

                            // Reset spreadsheet editing state when opening a table
                            self.reset_spreadsheet_state();
                            self.current_column_metadata = None;

                            // Set database context for current tab and auto-execute the query and display results in bottom
                            self.current_connection_id = Some(connection_id);
                            // Ensure the newly created tab stores selected database (important for MsSQL)
                            if let Some(dbn) = &database_name
                                && let Some(active_tab) =
                                    self.query_tabs.get_mut(self.active_tab_index)
                            {
                                active_tab.database_name = Some(dbn.clone());
                            }

                            // Set early so infer_current_table_name() bekerja saat Structure view aktif
                            let label_prefix = if is_view { "View" } else { "Table" };
                            self.current_table_name = format!(
                                "{}: {} (Database: {})",
                                label_prefix,
                                table_name,
                                database_name.as_deref().unwrap_or("Unknown")
                            );

                            // Clear newly created rows highlight when switching tables
                            self.newly_created_rows.clear();

                            if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index)
                            {
                                active_tab.result_table_name = self.current_table_name.clone();
                            }

                            // Tabel baru dibuka: filter tabel sebelumnya tidak berlaku lagi.
                            self.sql_filter_text.clear();
                            self.visual_filter = Default::default();

                            // Try show cached 100 rows immediately (cache-first UX)
                            let mut had_cache = false;
                            if let Some(dbn) = &database_name
                                && let Some((cached_headers, cached_rows)) =
                                    crate::cache_data::get_table_rows_from_cache(
                                        self,
                                        connection_id,
                                        dbn,
                                        &table_name,
                                    )
                                && !cached_headers.is_empty()
                            {
                                debug!(
                                    "📦 Showing cached data for table {}/{} ({} cols, {} rows)",
                                    dbn,
                                    table_name,
                                    cached_headers.len(),
                                    cached_rows.len()
                                );
                                self.current_table_headers = cached_headers.clone();
                                self.current_table_data = cached_rows.clone();
                                self.all_table_data = cached_rows;
                                self.total_rows = self.all_table_data.len();
                                self.current_page = 0;
                                had_cache = true;
                                // Table context changed; ensure future Structure load is for this table
                                self.last_structure_target = None;
                                if let Some(active_tab) =
                                    self.query_tabs.get_mut(self.active_tab_index)
                                {
                                    active_tab.result_headers = self.current_table_headers.clone();
                                    active_tab.result_rows = self.current_table_data.clone();
                                    active_tab.result_all_rows = self.all_table_data.clone();
                                    active_tab.result_table_name = self.current_table_name.clone();
                                    active_tab.is_table_browse_mode = true;
                                    active_tab.current_page = self.current_page;
                                    active_tab.page_size = self.page_size;
                                    active_tab.total_rows = self.total_rows;
                                }
                            }

                            // Use server-side pagination only when refreshing or when no cache available.
                            if self.use_server_pagination {
                                // Build base query without LIMIT for potential server pagination (store for future refresh),
                                // but don't execute it if we already have cache.
                                let base_query = if let Some(db_name) = &database_name {
                                    match conn.connection_type {
                                        models::enums::DatabaseType::Plugin(ref id) => {
                                            let caps = crate::driver_api::query::capabilities(id);
                                            let sql = caps.query_language
                                                == crate::driver_api::QueryLanguage::Sql;
                                            if sql {
                                                format!(
                                                    "SELECT * FROM {}",
                                                    crate::driver_api::query::quote_ident(
                                                        caps.sql_dialect.as_deref(),
                                                        &table_name
                                                    )
                                                )
                                            } else {
                                                crate::driver_api::query::preview_query(
                                                    &caps,
                                                    db_name,
                                                    &table_name,
                                                    100,
                                                )
                                            }
                                        }
                                        models::enums::DatabaseType::MySQL => {
                                            format!(
                                                "USE `{}`;\nSELECT * FROM `{}`",
                                                db_name, table_name
                                            )
                                        }
                                        models::enums::DatabaseType::PostgreSQL => {
                                            format!(
                                                "SELECT * FROM {}",
                                                crate::schema_objects::sql::quote_qualified(
                                                    &conn.connection_type,
                                                    &table_name
                                                )
                                            )
                                        }
                                        models::enums::DatabaseType::MsSQL => {
                                            // Build robust MsSQL SELECT with explicit database context but without LIMIT
                                            let mssql_query =
                                                driver_mssql::build_mssql_select_query(
                                                    db_name.clone(),
                                                    table_name.clone(),
                                                );
                                            // Remove the LIMIT part from MsSQL query
                                            mssql_query.replace("SELECT TOP 100", "SELECT")
                                        }
                                        models::enums::DatabaseType::SQLite
                                        | models::enums::DatabaseType::Redis => {
                                            format!("SELECT * FROM `{}`", table_name)
                                        }
                                        models::enums::DatabaseType::MongoDB
                                        | models::enums::DatabaseType::ApiHttp => {
                                            // MongoDB/ApiHttp handled separately above
                                            String::new()
                                        }
                                    }
                                } else {
                                    match conn.connection_type {
                                        models::enums::DatabaseType::MsSQL => {
                                            let mssql_query =
                                                driver_mssql::build_mssql_select_query(
                                                    "".to_string(),
                                                    table_name.clone(),
                                                );
                                            mssql_query.replace("SELECT TOP 100", "SELECT")
                                        }
                                        _ => format!("SELECT * FROM `{}`", table_name),
                                    }
                                };
                                // Always store base_query for potential manual refresh
                                if let Some(active_tab) =
                                    self.query_tabs.get_mut(self.active_tab_index)
                                {
                                    active_tab.base_query = base_query.clone();
                                }
                                self.current_base_query = base_query;

                                // If we already showed cache, do NOT auto-fetch from server now.
                                if had_cache {
                                    debug!(
                                        "Skipping live server load on table click because cache exists"
                                    );
                                    // Keep browse mode enabled for filters to apply on cached data
                                    self.is_table_browse_mode = true;
                                    self.sql_filter_text.clear();
                                    // New table opened; structure target should refresh on demand
                                    self.last_structure_target = None;
                                } else {
                                    // Set browse mode when opening table via sidebar click
                                    self.is_table_browse_mode = true;
                                    // If the pool is not ready, queue the first-page query; otherwise execute.
                                    // Only ever check the cache here — never block the UI thread waiting
                                    // for a pool to be created; the pool-wait poller in app_impl.rs handles
                                    // running the query as soon as the pool becomes available.
                                    let pool_ready =
                                        self.connection_pools.contains_key(&connection_id)
                                            || crate::connection::pool::lock_or_recover(
                                                &self.shared_connection_pools,
                                            )
                                            .contains_key(&connection_id);

                                    if !pool_ready {
                                        crate::gui_glue::connection::ensure_background_pool_creation(
                                            self,
                                            connection_id,
                                        );
                                        // Prepare server pagination state but defer execution
                                        self.current_page = 0;
                                        if let Some(total) = self.execute_count_query() {
                                            self.actual_total_rows = Some(total);
                                        }
                                        let first_query =
                                            self.build_paginated_query(0, self.page_size);
                                        self.pool_wait_in_progress = true;
                                        self.pool_wait_connection_id = Some(connection_id);
                                        self.pool_wait_query = first_query;
                                        self.pool_wait_started_at = Some(std::time::Instant::now());
                                        self.current_table_name =
                                            "Connecting… waiting for pool".to_string();
                                    } else {
                                        self.initialize_server_pagination(
                                            self.current_base_query.clone(),
                                        );
                                    }
                                }
                            } else {
                                // Client-side path (rare). Only run live query if no cache.
                                if !had_cache {
                                    // Set browse mode when opening table via sidebar click
                                    self.is_table_browse_mode = true;
                                    debug!("🔄 Taking client-side pagination fallback path");
                                    debug!(
                                        "🌐 Loading live data from server for table {}/{} (client pagination)",
                                        database_name.clone().unwrap_or_default(),
                                        table_name
                                    );
                                    // New table; force structure reload on next toggle
                                    self.last_structure_target = None;
                                    // Fallback to client-side pagination (original behavior)
                                    // For MsSQL, we need to strip TOP from query_content to avoid conflicts
                                    let safe_query = if conn.connection_type
                                        == models::enums::DatabaseType::MsSQL
                                    {
                                        driver_mssql::sanitize_mssql_select_for_pagination(
                                            &query_content,
                                        )
                                    } else {
                                        query_content.clone()
                                    };
                                    debug!(
                                        "🔄 Client-side query after sanitization: {}",
                                        safe_query
                                    );

                                    // If pool not ready, queue and show loading; otherwise execute now.
                                    // Only check the cache here — never block the UI thread waiting for
                                    // a pool to be created; the pool-wait poller in app_impl.rs handles
                                    // running the query as soon as the pool becomes available.
                                    let pool_ready =
                                        self.connection_pools.contains_key(&connection_id)
                                            || crate::connection::pool::lock_or_recover(
                                                &self.shared_connection_pools,
                                            )
                                            .contains_key(&connection_id);

                                    if !pool_ready {
                                        crate::gui_glue::connection::ensure_background_pool_creation(
                                            self,
                                            connection_id,
                                        );
                                        self.pool_wait_in_progress = true;
                                        self.pool_wait_connection_id = Some(connection_id);
                                        self.pool_wait_query = safe_query;
                                        self.pool_wait_started_at = Some(std::time::Instant::now());
                                        self.current_table_name =
                                            "Connecting… waiting for pool".to_string();
                                    } else {
                                        let job_id = self.jobs.allocate_id();
                                        if let Ok(mut job) =
                                            crate::gui_glue::connection::prepare_query_job(
                                                self,
                                                connection_id,
                                                safe_query.clone(),
                                                job_id,
                                            )
                                        {
                                            job.options.save_to_history = false;
                                            let status = connection::QueryJobStatus {
                                                job_id,
                                                connection_id,
                                                query_preview: safe_query
                                                    .chars()
                                                    .take(80)
                                                    .collect(),
                                                started_at: std::time::Instant::now(),
                                                completed: false,
                                            };
                                            self.jobs.active.insert(job_id, status);
                                            self.query_execution_in_progress = true;
                                            self.extend_query_icon_hold();
                                            self.current_table_name = format!(
                                                "Table: {} (Database: {})",
                                                table_name,
                                                database_name.as_deref().unwrap_or("Unknown")
                                            );
                                            if let Some(active_tab) =
                                                self.query_tabs.get_mut(self.active_tab_index)
                                            {
                                                active_tab.result_table_name =
                                                    self.current_table_name.clone();
                                            }
                                            let _ = crate::gui_glue::connection::spawn_query_job(
                                                self,
                                                job,
                                                self.query_result_sender.clone(),
                                            );
                                        }
                                    }
                                } else {
                                    debug!(
                                        "Skipping client-side live load on table click because cache exists"
                                    );
                                    self.last_structure_target = None;
                                }
                            }
                        }
                    }
                };

                if is_view {
                    // DDL view diambil di thread latar (koneksi sekali pakai bisa
                    // lambat); panel menampilkan placeholder sampai hasil tiba.
                    let placeholder = format!("-- Loading definition of {table_name}…");
                    self.current_object_ddl = Some(placeholder.clone());
                    let tab_id = self.query_tabs.get(self.active_tab_index).map(|t| t.id);
                    if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
                        active_tab.object_ddl = Some(placeholder);
                    }
                    self.table_bottom_view = models::structs::TableBottomView::Query;
                    let (tx, rx) = std::sync::mpsc::channel();
                    let conn_for_job = conn.clone();
                    let db_for_job = database_name.clone();
                    let view_name = table_name.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let ddl = connection::fetch_view_definition(
                            &conn_for_job,
                            db_for_job.as_deref(),
                            &view_name,
                        )
                        .unwrap_or_else(|| {
                            format!("-- Unable to fetch view definition for {view_name}")
                        });
                        let _ = tx.send(ddl);
                        ctx.request_repaint();
                    });
                    self.pending_view_ddl = tab_id.map(|id| (id, rx));
                }
            }

            // Eagerly pre-load structure (columns & indexes) for this table in the background
            // so switching to Structure or Indexes tab is instantaneous
            self.last_structure_target = None;
            data_table::load_structure_info_for_current_table(self);
        }

        // Handle index click requests - open Edit Index dialog
        for (connection_id, index_name, database_name, table_name) in index_click_requests {
            if let Some(conn) = self
                .connections
                .iter()
                .find(|c| c.id == Some(connection_id))
                .cloned()
            {
                // Prefill dialog state for Edit
                if let Some(tn) = table_name.clone() {
                    self.index_dialog = Some(models::structs::IndexDialogState {
                        mode: models::structs::IndexDialogMode::Edit,
                        connection_id,
                        database_name: database_name.clone(),
                        table_name: tn,
                        existing_index_name: Some(index_name.clone()),
                        index_name: index_name.clone(),
                        columns: String::new(),
                        unique: false,
                        method: None,
                        db_type: conn.connection_type.clone(),
                    });
                    self.show_index_dialog = true;
                }
            }
        }

        // Handle create index requests - open Create Index dialog
        for (connection_id, database_name, table_name) in create_index_requests {
            if let Some(conn) = self
                .connections
                .iter()
                .find(|c| c.id == Some(connection_id))
                .cloned()
                && let Some(tn) = table_name.clone()
            {
                self.index_dialog = Some(models::structs::IndexDialogState {
                    mode: models::structs::IndexDialogMode::Create,
                    connection_id,
                    database_name: database_name.clone(),
                    table_name: tn.clone(),
                    existing_index_name: None,
                    index_name: format!("idx_{}_col", tn),
                    columns: "columns comma-separated".to_string(),
                    unique: false,
                    method: None,
                    db_type: conn.connection_type.clone(),
                });
                self.show_index_dialog = true;
            }
        }

        let results = query_files_to_open.clone();

        // Handle context menu requests (deduplicate to avoid multiple calls)
        let mut processed_removals = std::collections::HashSet::new();
        let mut processed_refreshes = std::collections::HashSet::new();
        let mut needs_full_refresh = false;

        for context_id in context_menu_requests {
            debug!("🔍 Processing context_id: {}", context_id);

            if context_id >= 62000 {
                // Restart Replication
                let conn_id = context_id - 62000;
                let replica_pool_opt = self.connection_pools.get(&conn_id).cloned();
                let mut master_id_opt = None;
                if let Some(conn) = self.connections.iter().find(|c| c.id == Some(conn_id)) {
                    master_id_opt = conn.replication_master_id;
                }

                if let (Some(models::enums::DatabasePool::MySQL(replica_pool)), Some(master_id)) =
                    (replica_pool_opt, master_id_opt)
                {
                    if let Some(models::enums::DatabasePool::MySQL(master_pool)) =
                        self.connection_pools.get(&master_id).cloned()
                    {
                        let rt = self.get_runtime();
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.replication_setup_receiver = Some(rx);

                        rt.spawn(async move {
                            let res = crate::driver_mysql::restart_replication(
                                &master_pool,
                                &replica_pool,
                            )
                            .await;
                            let _ = tx.send(res);
                        });

                        self.query_message = "Restarting replication...".to_string();
                        self.show_message_panel = true;
                        self.query_message_is_error = false;
                    } else {
                        self.query_message =
                            "Master connection is not active. Please connect to Master first."
                                .to_string();
                        self.show_message_panel = true;
                        self.query_message_is_error = true;
                    }
                } else {
                    self.query_message =
                        "Could not identify Master connection or pools not active.".to_string();
                    self.show_message_panel = true;
                    self.query_message_is_error = true;
                }
            } else if context_id >= 61000 {
                // Stop Replication
                let conn_id = context_id - 61000;
                if let Some(models::enums::DatabasePool::MySQL(pool)) =
                    self.connection_pools.get(&conn_id).cloned()
                {
                    let rt = self.get_runtime();
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.replication_setup_receiver = Some(rx);
                    rt.spawn(async move {
                        let res = crate::driver_mysql::stop_replication(&pool).await;
                        let _ = tx.send(res);
                    });
                    self.query_message = "Stopping replication...".to_string();
                    self.show_message_panel = true;
                    self.query_message_is_error = false;
                }
            } else if context_id >= 60000 {
                // Start Replication
                let conn_id = context_id - 60000;
                if let Some(models::enums::DatabasePool::MySQL(pool)) =
                    self.connection_pools.get(&conn_id).cloned()
                {
                    let rt = self.get_runtime();
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.replication_setup_receiver = Some(rx);
                    rt.spawn(async move {
                        let res = crate::driver_mysql::start_replication(&pool).await;
                        let _ = tx.send(res);
                    });
                    self.query_message = "Starting replication...".to_string();
                    self.show_message_panel = true;
                    self.query_message_is_error = false;
                }
            } else if context_id >= 50000 {
                // ID >= 50000 means create folder in folder operation
                let hash = context_id - 50000;
                debug!("📁 Create folder operation with hash: {}", hash);
                self.handle_create_folder_in_folder_request(hash);
                // Force immediate UI repaint after create folder request
                ui.ctx().request_repaint();
            } else if context_id >= 40000 {
                // ID >= 40000 means move query to folder operation
                let hash = context_id - 40000;
                debug!("📦 Move query operation with hash: {}", hash);
                sidebar_query::handle_query_move_request(self, hash);
            } else if context_id >= 20000 {
                // ID >= 20000 means query edit operation
                let hash = context_id - 20000;
                debug!("✏️ Query edit operation with hash: {}", hash);
                sidebar_query::handle_query_edit_request(self, hash);
            } else if context_id <= -50000 {
                // ID <= -50000 means remove folder operation
                let hash = (-context_id) - 50000;
                debug!("🗑️ Remove folder operation with hash: {}", hash);
                self.handle_remove_folder_request(hash);
                // Force immediate UI repaint after folder removal
                ui.ctx().request_repaint();
            } else if context_id <= -20000 {
                // ID <= -20000 means query removal operation
                let hash = (-context_id) - 20000;
                debug!("🗑️ Remove query operation with hash: {}", hash);
                if sidebar_query::handle_query_remove_request_by_hash(self, hash) {
                    // Force refresh of queries tree if removal was successful
                    sidebar_query::load_queries_from_directory(self);

                    // Force immediate UI repaint - this is crucial!
                    ui.ctx().request_repaint();

                    // Set needs_refresh flag to ensure UI updates
                    self.needs_refresh = true;
                }
            } else if context_id > 10000 {
                // ID > 10000 means copy connection (connection_id = context_id - 10000)
                let connection_id = context_id - 10000;
                debug!(
                    "📋 Copy connection operation for connection: {}",
                    connection_id
                );
                sidebar_database::copy_connection(self, connection_id);

                // Force immediate tree refresh and UI update
                self.items_tree.clear();
                sidebar_database::refresh_connections_tree(self);
                needs_full_refresh = true;
                ui.ctx().request_repaint();

                // Break early to prevent further processing
                break;
            } else if (4000..5000).contains(&context_id) {
                // ID 4000-4999 means cancel an in-flight connect
                let connection_id = context_id - 4000;
                debug!("Cancel connect for connection: {}", connection_id);
                crate::gui_glue::connection::cancel_connection_attempt(self, connection_id);
                // Mark for repaint so status updates immediately
                ui.ctx().request_repaint();
            } else if (3000..4000).contains(&context_id) {
                // ID 3000-3999 means disconnect (connection_id = context_id - 3000)
                let connection_id = context_id - 3000;
                debug!("🔌 Disconnect operation for connection: {}", connection_id);
                self.disconnect_connection(connection_id);
                // Mark for repaint so status updates immediately
                ui.ctx().request_repaint();
            } else if (1000..10000).contains(&context_id) {
                // ID 1000-9999 means refresh connection (connection_id = context_id - 1000)
                let connection_id = context_id - 1000;
                self.connection_errors.remove(&connection_id);
                debug!(
                    "🔄 Refresh connection operation for connection: {}",
                    connection_id
                );
                if !processed_refreshes.contains(&connection_id) {
                    processed_refreshes.insert(connection_id);
                    // Only refresh that single connection node without rebuilding the whole tree
                    self.refresh_connection(connection_id);
                    // Mark for repaint so spinner state shows immediately
                    ui.ctx().request_repaint();
                    // Do NOT trigger full tree rebuild here; preserving folder expansion avoids the
                    // perception that the connection disappeared after refresh.
                }
            } else if context_id > 0 {
                // Positive ID means edit connection
                self.connection_errors.remove(&context_id);
                sidebar_database::start_edit_connection(self, context_id);
            } else {
                // Negative ID means remove connection
                let connection_id = -context_id;
                if !processed_removals.contains(&connection_id) {
                    processed_removals.insert(connection_id);
                    let conn_name = self
                        .connections
                        .iter()
                        .find(|c| c.id == Some(connection_id))
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| "Connection".to_string());
                    self.pending_delete_connection = Some((connection_id, conn_name));

                    needs_full_refresh = true;
                    ui.ctx().request_repaint();

                    break;
                }
            }
        }

        // Force complete UI refresh after any removal
        if needs_full_refresh {
            // Completely clear and rebuild the tree
            self.items_tree.clear();
            sidebar_database::refresh_connections_tree(self);
            self.needs_refresh = true; // Set flag for next update cycle
            ui.ctx().request_repaint();

            // Return early to prevent any further processing of the old tree
            return Vec::new();
        }

        // Clean up processed folder removal mappings (optional - only if we want to prevent memory buildup)
        // We could also keep them for potential retry scenarios

        // Handle DnD drop: move connection to target folder
        let dnd_drop: Option<(i64, String)> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("conn_dnd_drop")));
        if let Some((drag_conn_id, target_folder)) = dnd_drop {
            log::warn!(
                "[DnD] EXECUTING DROP conn_id={} -> folder='{}'",
                drag_conn_id,
                target_folder
            );
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(i64, String)>(egui::Id::new("conn_dnd_drop"));
                d.remove_temp::<i64>(egui::Id::new("conn_dnd_source"));
            });
            // Simpan dulu, baru ubah memori: bila gagal (toast sudah tampil)
            // koneksi tetap di folder lama, sesuai yang ada di disk.
            if let Some(mut conn_clone) = self
                .connections
                .iter()
                .find(|c| c.id == Some(drag_conn_id))
                .cloned()
            {
                conn_clone.folder = Some(target_folder);
                if crate::gui_glue::connection::update_connection_in_database(self, &conn_clone) {
                    if let Some(conn) = self
                        .connections
                        .iter_mut()
                        .find(|c| c.id == Some(drag_conn_id))
                    {
                        *conn = conn_clone;
                    }
                    sidebar_database::refresh_connections_tree(self);
                    self.needs_refresh = true;
                }
                ui.ctx().request_repaint();
            }
        }

        // Handle "Create Subfolder" context menu request
        let subfolder_req: Option<String> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("conn_subfolder_req")));
        if let Some(parent_path) = subfolder_req {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<String>(egui::Id::new("conn_subfolder_req"));
            });
            self.subfolder_parent_path = parent_path;
            self.new_subfolder_name.clear();
            self.show_create_subfolder_dialog = true;
        }

        // M10: pilihan environment dari menu konteks koneksi.
        let env_request: Option<(i64, String)> =
            ui.ctx().data(|d| d.get_temp(egui::Id::new(ENV_REQUEST_ID)));
        if let Some((conn_id, key)) = env_request {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(i64, String)>(egui::Id::new(ENV_REQUEST_ID));
            });
            self.set_connection_environment(
                conn_id,
                crate::connection_env::Environment::parse(&key),
            );
        }
        // Mode keamanan dari menu konteks koneksi.
        let safety_request: Option<(i64, String)> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new(SAFETY_REQUEST_ID)));
        if let Some((conn_id, key)) = safety_request {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(i64, String)>(egui::Id::new(SAFETY_REQUEST_ID));
            });
            self.set_connection_safety_mode(
                conn_id,
                crate::connection_safety::SafetyMode::parse(&key),
            );
        }
        let safety_snapshot: std::collections::HashMap<i64, (&'static str, bool)> = self
            .connections
            .iter()
            .filter_map(|c| c.id)
            .map(|id| {
                (
                    id,
                    (
                        self.connection_safety_mode(id).key(),
                        self.platform_ui.connection_safety.contains_key(&id),
                    ),
                )
            })
            .collect();
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(SAFETY_SNAPSHOT_ID), safety_snapshot));
        let env_snapshot: std::collections::HashMap<i64, &'static str> = self
            .platform_ui
            .connection_envs
            .iter()
            .map(|(id, e)| (*id, e.key()))
            .collect();
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(ENV_SNAPSHOT_ID), env_snapshot));
        // Wave 7I: koneksi dengan host SSH mendapat "Browse Files over SSH".
        let ssh_snapshot: std::collections::HashSet<i64> = self
            .connections
            .iter()
            .filter(|c| crate::sftp::args::has_ssh_settings(c))
            .filter_map(|c| c.id)
            .collect();
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(SSH_FILES_SNAPSHOT_ID), ssh_snapshot));
        let ssh_files_request: Option<i64> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new(SSH_FILES_REQUEST_ID)));
        if let Some(conn_id) = ssh_files_request {
            ui.ctx()
                .data_mut(|d| d.remove_temp::<i64>(egui::Id::new(SSH_FILES_REQUEST_ID)));
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            crate::window_egui::sftp_ui::open(self, conn_id);
            #[cfg(any(target_os = "ios", target_os = "android"))]
            {
                let _ = conn_id;
                self.toasts
                    .info("Browsing files over SSH is available in the desktop app");
            }
        }

        // Tangani permintaan buka Table Group dialog dari menu konteks
        let table_group_req: Option<(i64, String)> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("open_table_group_dialog")));
        if let Some((conn_id, db_name)) = table_group_req {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(i64, String)>(egui::Id::new("open_table_group_dialog"));
            });
            self.open_table_group_dialog(conn_id, db_name);
        }

        // Handle "Add Connection Here" context menu request
        let add_to_folder: Option<String> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("conn_add_to_folder")));
        if let Some(folder_path) = add_to_folder {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<String>(egui::Id::new("conn_add_to_folder"));
            });
            self.new_connection.folder = Some(folder_path);
            self.show_add_connection = true;
        }

        // Handle "Delete Folder" context menu request
        let delete_folder: Option<String> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("conn_delete_folder")));
        if let Some(folder_path) = delete_folder {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<String>(egui::Id::new("conn_delete_folder"));
            });
            sidebar_database::delete_connection_folder(self, &folder_path);
        }

        // Handle "Rename Folder" context menu request for connections
        let conn_rename_req: Option<String> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("conn_rename_folder_req")));
        if let Some(folder_path) = conn_rename_req {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<String>(egui::Id::new("conn_rename_folder_req"));
            });
            let folder_name = folder_path
                .rsplit('/')
                .next()
                .unwrap_or(&folder_path)
                .to_string();
            self.pending_rename_connection_folder =
                Some((folder_path, folder_name.clone(), folder_name));
        }

        // Handle "Rename Folder" context menu request for queries
        let query_rename_req: Option<(String, String)> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("query_rename_folder_req")));
        if let Some((rel_path, folder_name)) = query_rename_req {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(String, String)>(egui::Id::new("query_rename_folder_req"));
            });
            self.pending_rename_query_folder = Some((rel_path, folder_name.clone(), folder_name));
        }

        // Handle "Convert to Project" context menu request
        let convert_req: Option<(String, String)> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("project_convert_req")));
        if let Some((kind, path)) = convert_req {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(String, String)>(egui::Id::new("project_convert_req"));
            });
            crate::window_egui::project_ui::convert_folder(self, &kind, &path);
        }

        // Handle "Share to Team" context menu request
        let share_req: Option<(String, String)> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("share_folder_req")));
        if let Some((res_type, folder_path)) = share_req {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(String, String)>(egui::Id::new("share_folder_req"));
            });
            self.share_folder_target = Some((res_type, folder_path));
            self.show_share_folder_dialog = true;
            crate::sync::ui_teams::refresh_all_shared_folders(self);
        }

        // Handle "Open as SQL Editor Tab" request for DBA views
        let dba_sql_req: Option<(i64, String, String)> = ui
            .ctx()
            .data(|d| d.get_temp(egui::Id::new("open_dba_sql_tab_req")));
        if let Some((conn_id, tab_title, sql_query)) = dba_sql_req {
            ui.ctx().data_mut(|d| {
                d.remove_temp::<(i64, String, String)>(egui::Id::new("open_dba_sql_tab_req"));
            });
            crate::editor::create_new_tab_with_connection(
                self,
                tab_title,
                sql_query,
                Some(conn_id),
            );
        }

        // Return query files that were clicked
        results
    }
    pub(crate) fn render_tree_node_with_table_expansion(
        ui: &mut egui::Ui,
        node: &mut models::structs::TreeNode,
        editor: &mut crate::editor_buffer::EditorBuffer,
        params: RenderTreeNodeParams,
    ) -> models::structs::RenderTreeNodeResult {
        let has_children = !node.children.is_empty();
        let mut expansion_request = None;
        let mut table_expansion = None;
        let mut context_menu_request = None;
        let mut table_click_request: Option<(
            i64,
            String,
            models::enums::NodeType,
            Option<String>,
        )> = None;
        let mut folder_removal_mapping: Option<(i64, String)> = None;
        let mut connection_click_request = None;
        let mut query_file_to_open = None;
        let mut folder_name_for_removal = None;
        let mut parent_folder_for_creation = None;
        let mut dba_click_request: Option<(i64, models::enums::NodeType)> = None;
        let mut index_click_request: Option<(i64, String, Option<String>, Option<String>)> = None;
        let mut create_index_request: Option<(i64, Option<String>, Option<String>)> = None;
        let mut alter_table_request: Option<(i64, Option<String>, String)> = None;
        let mut drop_collection_request: Option<(i64, String, String)> = None;
        let mut drop_table_request: Option<(i64, String, String, String)> = None;
        let mut create_table_request: Option<(i64, Option<String>)> = None;
        let mut request_add_view_dialog: Option<i64> = None;
        let mut stored_procedure_click_request: Option<(i64, Option<String>, String)> = None;
        let mut generate_ddl_request: Option<(i64, Option<String>, String)> = None;
        let mut open_diagram_request: Option<(i64, String)> = None;
        let mut custom_view_click_request: Option<(i64, String, String)> = None;
        let mut delete_custom_view_request: Option<(i64, String)> = None;
        let mut edit_custom_view_request: Option<(i64, String, String)> = None;
        let mut request_add_replication_dialog: Option<i64> = None;
        let mut csv_import_request: Option<(i64, Option<String>, String)> = None;
        let mut copy_ddl_request: Option<(i64, Option<String>, String)> = None;
        let mut schema_compare_request: Option<(i64, String)> = None;
        let mut backup_request: Option<(i64, String)> = None;
        let mut restore_request: Option<(i64, String)> = None;
        let mut copy_database_request: Option<(i64, String)> = None;
        let mut drop_database_request: Option<(i64, String)> = None;

        let is_api_http = if node.node_type == models::enums::NodeType::Connection
            && let Some(conn_id) = node.connection_id
        {
            params.connection_types.get(&conn_id) == Some(&models::enums::DatabaseType::ApiHttp)
        } else {
            false
        };

        if is_api_http {
            node.is_expanded = false;
        }

        // Virtualisasi murah untuk folder berisi ribuan tabel: baris Table/View
        // yang tertutup dan berada di luar area terlihat hanya mengalokasikan
        // tingginya (dipelajari dari baris sejenis yang terakhir digambar),
        // tanpa membangun widget, menu konteks, dan label. Satu `allocate_space`
        // memakai satu auto-id, sama seperti `ui.horizontal` baris aslinya,
        // jadi id baris-baris berikutnya tidak bergeser.
        let learned_row_height_id = match node.node_type {
            models::enums::NodeType::Table => Some(egui::Id::new("sidebar_tree_row_h_table")),
            models::enums::NodeType::View => Some(egui::Id::new("sidebar_tree_row_h_view")),
            _ => None,
        };
        let skip_hidden_row = !node.is_expanded
            && learned_row_height_id
                .and_then(|id| ui.ctx().data(|d| d.get_temp::<f32>(id)))
                .filter(|h| h.is_finite() && *h > 0.0)
                .is_some_and(|row_h| {
                    let rect = egui::Rect::from_min_size(
                        ui.cursor().min,
                        egui::vec2(ui.available_width().max(1.0), row_h),
                    );
                    if ui.is_rect_visible(rect) {
                        false
                    } else {
                        ui.allocate_space(egui::vec2(1.0, row_h));
                        true
                    }
                });

        if skip_hidden_row {
            // Tidak ada yang digambar; semua request tetap `None`.
        } else if has_children || node.node_type == models::enums::NodeType::Connection || node.node_type == models::enums::NodeType::Table ||
       node.node_type == models::enums::NodeType::View ||
        // Show expand toggles for container folders and schema folders only
       node.node_type == models::enums::NodeType::DatabasesFolder || node.node_type == models::enums::NodeType::TablesFolder ||
       node.node_type == models::enums::NodeType::ViewsFolder || node.node_type == models::enums::NodeType::StoredProceduresFolder ||
       node.node_type == models::enums::NodeType::UserFunctionsFolder || node.node_type == models::enums::NodeType::TriggersFolder ||
    node.node_type == models::enums::NodeType::EventsFolder || node.node_type == models::enums::NodeType::DBAViewsFolder ||
       node.node_type == models::enums::NodeType::MaterializedViewsFolder || node.node_type == models::enums::NodeType::TypesFolder ||
       node.node_type == models::enums::NodeType::PartitionsFolder ||
       // Do NOT show expand toggles for DBA leaf items; they act as actions when clicked
    node.node_type == models::enums::NodeType::Database || node.node_type == models::enums::NodeType::QueryFolder
       // Always use the main (expandable) path for CustomFolder so DnD drop target code runs
       // regardless of whether the folder currently has children.
       || node.node_type == models::enums::NodeType::CustomFolder
        {
            // Use more unique ID including connection_id for connections
            let unique_id = match node.node_type {
                models::enums::NodeType::Connection => {
                    format!(
                        "conn_{}_{}",
                        params.node_index,
                        node.connection_id.unwrap_or(0)
                    )
                }
                _ => format!("node_{}_{:?}", params.node_index, node.node_type),
            };
            let id = egui::Id::new(&unique_id);
            let header_row = ui.horizontal(|ui| {
                // Painter-drawn triangle toggle (no font dependency) for expandable nodes, or spacer for REST API
                let triangle_clicked = if is_api_http {
                    ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                    false
                } else {
                    Self::triangle_toggle(ui, node.is_expanded).clicked()
                };

                if triangle_clicked {
                    node.is_expanded = !node.is_expanded;

                    // If this is a connection node and not loaded, request expansion
                    if node.node_type == models::enums::NodeType::Connection
                        && !node.is_loaded
                        && node.is_expanded
                        && let Some(conn_id) = node.connection_id
                    {
                        expansion_request = Some(models::structs::ExpansionRequest {
                            node_type: models::enums::NodeType::Connection,
                            connection_id: conn_id,
                            database_name: None,
                            force_clear_cache: false,
                        });
                        // Also set as active connection when expanding
                        connection_click_request = Some(conn_id);
                    }

                    // If this is a table or view node and not loaded, request column expansion
                    // In search mode, always allow expansion even if already loaded
                    if (node.node_type == models::enums::NodeType::Table
                        || node.node_type == models::enums::NodeType::View)
                        && node.is_expanded
                        && ((!node.is_loaded) || params.is_search_mode)
                        && let Some(conn_id) = node.connection_id
                    {
                        // Use stored raw table_name if present; otherwise sanitize display name (strip emojis / annotations)
                        let raw_name = node
                            .table_name
                            .clone()
                            .unwrap_or_else(|| Self::sanitize_display_table_name(&node.name));
                        table_expansion = Some((params.node_index, conn_id, raw_name));
                    }

                    // If this is a folder node and not loaded, request folder content expansion
                    if (node.node_type == models::enums::NodeType::DatabasesFolder
                        || node.node_type == models::enums::NodeType::TablesFolder
                        || node.node_type == models::enums::NodeType::ViewsFolder
                        || node.node_type == models::enums::NodeType::StoredProceduresFolder
                        || node.node_type == models::enums::NodeType::UserFunctionsFolder
                        || node.node_type == models::enums::NodeType::TriggersFolder
                        || node.node_type == models::enums::NodeType::EventsFolder
                        || node.node_type == models::enums::NodeType::MaterializedViewsFolder
                        || node.node_type == models::enums::NodeType::TypesFolder
                        || node.node_type == models::enums::NodeType::ColumnsFolder
                        || node.node_type == models::enums::NodeType::IndexesFolder
                        || node.node_type == models::enums::NodeType::PrimaryKeysFolder
                        || node.node_type == models::enums::NodeType::PartitionsFolder)
                        && !node.is_loaded
                        && node.is_expanded
                        && let Some(conn_id) = node.connection_id
                    {
                        expansion_request = Some(models::structs::ExpansionRequest {
                            node_type: node.node_type.clone(),
                            connection_id: conn_id,
                            database_name: node.database_name.clone(),
                            force_clear_cache: false,
                        });
                    }

                    // If this is a Database node and not loaded, request database expansion (for Redis keys)
                    if node.node_type == models::enums::NodeType::Database
                        && !node.is_loaded
                        && node.is_expanded
                        && let Some(conn_id) = node.connection_id
                    {
                        expansion_request = Some(models::structs::ExpansionRequest {
                            node_type: models::enums::NodeType::Database,
                            connection_id: conn_id,
                            database_name: node.database_name.clone(),
                            force_clear_cache: false,
                        });
                    }
                }

                let icon = match node.node_type {
                    models::enums::NodeType::Database => egui_icons::icons::MDI_DATABASE.codepoint,
                    models::enums::NodeType::Table => egui_icons::icons::MDI_TABLE.codepoint,
                    models::enums::NodeType::Column => egui_icons::icons::ICON_VIEW_COLUMN.codepoint,
                    models::enums::NodeType::ColumnsFolder => egui_icons::icons::ICON_VIEW_COLUMN.codepoint,
                    models::enums::NodeType::IndexesFolder => egui_icons::icons::ICON_TAG.codepoint,
                    models::enums::NodeType::PrimaryKeysFolder => egui_icons::icons::ICON_KEY.codepoint,
                    models::enums::NodeType::PartitionsFolder => egui_icons::icons::ICON_BAR_CHART.codepoint,
                    models::enums::NodeType::Index => egui_icons::icons::ICON_TAG.codepoint,
                    models::enums::NodeType::Query => egui_icons::icons::ICON_SEARCH.codepoint,
                    models::enums::NodeType::QueryHistItem => "",
                    models::enums::NodeType::Connection => "",
                    models::enums::NodeType::DatabasesFolder => egui_icons::icons::ICON_FOLDER.codepoint,
                    models::enums::NodeType::TablesFolder => egui_icons::icons::MDI_TABLE.codepoint,
                    models::enums::NodeType::ViewsFolder => egui_icons::icons::ICON_VISIBILITY.codepoint,
                    models::enums::NodeType::StoredProceduresFolder => egui_icons::icons::MDI_PACKAGE_VARIANT.codepoint,
                    models::enums::NodeType::CustomView => egui_icons::icons::ICON_VISIBILITY.codepoint,
                    models::enums::NodeType::UserFunctionsFolder => egui_icons::icons::MDI_FUNCTION.codepoint,
                    models::enums::NodeType::TriggersFolder => egui_icons::icons::ICON_BOLT.codepoint,
                    models::enums::NodeType::EventsFolder => egui_icons::icons::ICON_EVENT.codepoint,
                    models::enums::NodeType::DBAViewsFolder => egui_icons::icons::ICON_SHIELD.codepoint,
                    models::enums::NodeType::UsersFolder => egui_icons::icons::ICON_GROUP.codepoint,
                    models::enums::NodeType::PrivilegesFolder => egui_icons::icons::ICON_LOCK.codepoint,
                    models::enums::NodeType::ProcessesFolder => egui_icons::icons::ICON_BOLT.codepoint,
                    models::enums::NodeType::StatusFolder => egui_icons::icons::ICON_BAR_CHART.codepoint,
                    models::enums::NodeType::BlockedQueriesFolder => egui_icons::icons::ICON_BLOCK.codepoint,
                    models::enums::NodeType::ReplicationStatusFolder => egui_icons::icons::ICON_SYNC.codepoint,
                    models::enums::NodeType::MasterStatusFolder => egui_icons::icons::ICON_STAR.codepoint,
                    models::enums::NodeType::MetricsUserActiveFolder => egui_icons::icons::ICON_PERSON.codepoint,
                    models::enums::NodeType::View => egui_icons::icons::ICON_VISIBILITY.codepoint,
                    models::enums::NodeType::StoredProcedure => egui_icons::icons::MDI_PACKAGE_VARIANT.codepoint,
                    models::enums::NodeType::UserFunction => egui_icons::icons::MDI_FUNCTION.codepoint,
                    models::enums::NodeType::Trigger => egui_icons::icons::ICON_BOLT.codepoint,
                    models::enums::NodeType::Event => egui_icons::icons::ICON_EVENT.codepoint,
                    models::enums::NodeType::MaterializedViewsFolder
                    | models::enums::NodeType::MaterializedView => egui_icons::icons::ICON_VISIBILITY.codepoint,
                    models::enums::NodeType::TypesFolder
                    | models::enums::NodeType::UserType => egui_icons::icons::ICON_TAG.codepoint,
                    models::enums::NodeType::MySQLFolder
                    | models::enums::NodeType::PostgreSQLFolder
                    | models::enums::NodeType::SQLiteFolder
                    | models::enums::NodeType::RedisFolder
                    | models::enums::NodeType::MongoDBFolder
                    | models::enums::NodeType::MsSQLFolder => egui_icons::icons::ICON_FOLDER.codepoint,
                    models::enums::NodeType::CustomFolder
                    | models::enums::NodeType::TableGroupFolder => egui_icons::icons::ICON_FOLDER.codepoint,
                    models::enums::NodeType::QueryFolder => egui_icons::icons::ICON_FOLDER.codepoint,
                    models::enums::NodeType::HistoryDateFolder => "",
                    models::enums::NodeType::DiagramsFolder => egui_icons::icons::ICON_FOLDER.codepoint,
                    models::enums::NodeType::Diagram => egui_icons::icons::ICON_SCHEMA.codepoint,
                };

                // Build status info for Connection nodes (used below)
                let (mut status_color, status_text) = if node.node_type == models::enums::NodeType::Connection {
                    if let Some(conn_id) = node.connection_id {
                        // Determine connected/connecting/disconnected
                        let has_shared =
                            crate::connection::pool::lock_or_recover(params.shared_connection_pools)
                                .contains_key(&conn_id);
                        if params.connection_pools.contains_key(&conn_id) || has_shared {
                            (super::style::theme_success(ui.ctx()), "Connected")
                        } else if params.pending_connection_pools.contains(&conn_id) {
                            (super::style::theme_warning(ui.ctx()), "Connecting")
                        } else {
                            (super::style::theme_muted_text(ui.ctx()), "Disconnected")
                        }
                    } else {
                        (super::style::theme_muted_text(ui.ctx()), "Disconnected")
                    }
                } else { (ui.visuals().text_color(), "") };

                let mut response = if node.node_type == models::enums::NodeType::Connection {
                    // Draw PNG icon (or emoji fallback) + connection name on a clean single line
                    let mut icon_response: Option<egui::Response> = None;
                    if let Some(conn_id) = node.connection_id
                        && let Some(db_type) = params.connection_types.get(&conn_id) {
                            let icon_key = db_type.icon_key();
                            if let Some(texture) = params.db_icon_textures.get(icon_key) {
                                icon_response = Some(ui.add(
                                    egui::Image::new(texture)
                                        .fit_to_exact_size(egui::Vec2::splat(21.0))
                                        .sense(super::device_profile::item_sense(ui.ctx(), false)),
                                ));
                            } else {
                                icon_response = Some(ui.add(
                                    egui::Label::new(db_type.icon())
                                        .sense(super::device_profile::item_sense(ui.ctx(), false)),
                                ));
                            }
                        }
                    let mut name_text = node.name.clone();
                    if let Some(conn_id) = node.connection_id {
                        // Show refreshing spinner
                        if params.refreshing_connections.contains(&conn_id) {
                            name_text.push_str(&format!(" {} Syncing…", egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint));
                        } else if params.pending_connection_pools.contains(&conn_id) {
                            // Surface an in-progress connect with elapsed time, so a
                            // slow server reads as slow rather than as a hung app.
                            match params.pending_started_at.get(&conn_id) {
                                Some(started) => name_text.push_str(&format!(
                                    " {} Connecting… ({}s)",
                                    egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint,
                                    started.elapsed().as_secs()
                                )),
                                None => name_text.push_str(&format!(" {} Connecting…", egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint)),
                            }
                        } else if params.connection_errors.contains_key(&conn_id) {
                            name_text.push_str(&format!(" {} Failed", egui_icons::icons::ICON_ERROR.codepoint));
                            status_color = egui::Color32::from_rgb(235, 75, 75);
                        }
                        // Show prefetch progress
                        if let Some((completed, total)) = params.prefetch_progress.get(&conn_id) {
                            name_text.push_str(&format!(" {} {}/{}", egui_icons::icons::ICON_INVENTORY_2.codepoint, completed, total));
                        }
                    }
                    // Proses latar (skema diagram, group per service): spinner
                    // kecil sebelum nama, keterangannya di tooltip.
                    if let Some(activity) = node
                        .connection_id
                        .and_then(|id| params.connection_activity.get(&id))
                    {
                        ui.add(egui::Spinner::new().size(12.0))
                            .on_hover_text(activity);
                    }
                    // Color the connection name: green = connected, red = disconnected/connecting
                    let name_response = ui.add(
                        egui::Label::new(egui::RichText::new(name_text).color(status_color))
                            .truncate()
                            .sense(super::device_profile::item_sense(ui.ctx(), false)),
                    );
                    // Union response so click/drag on icon works too
                    let mut combined = name_response;
                    if let Some(r) = icon_response { combined |= r; }
                    combined
                } else if node.node_type == models::enums::NodeType::HistoryDateFolder {
                    // History date section header: uppercase, muted, no emoji — VS Code style
                    let muted_color = if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(105, 113, 130)
                    } else {
                        egui::Color32::from_rgb(130, 138, 155)
                    };
                    let header_text = node.name.to_uppercase();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(header_text)
                                .size(11.0)
                                .color(muted_color)
                                .strong(),
                        )
                        .selectable(false)
                        .truncate()
                        .sense(egui::Sense::click()),
                    )
                } else {
                    // Non-connection nodes: icon + name, truncated to available width and clickable
                    let is_dark = ui.visuals().dark_mode;
                    let (icon_color, text_color) =
                        super::style::sidebar_node_colors(&node.node_type, is_dark);

                    let mut job = egui::text::LayoutJob::default();
                    if !icon.is_empty() {
                        job.append(
                            icon,
                            0.0,
                            egui::TextFormat {
                                color: icon_color,
                                font_id: egui::FontId::proportional(13.0),
                                ..Default::default()
                            },
                        );
                        job.append(
                            &format!(" {}", node.name),
                            0.0,
                            egui::TextFormat {
                                color: text_color,
                                font_id: egui::FontId::proportional(13.0),
                                ..Default::default()
                            },
                        );
                    } else {
                        job.append(
                            &node.name,
                            0.0,
                            egui::TextFormat {
                                color: text_color,
                                font_id: egui::FontId::proportional(13.0),
                                ..Default::default()
                            },
                        );
                    }

                    // Left-align non-connection labels as well; rely on parent row width for truncation.
                    let mut resp = ui.add(
                        egui::Label::new(job)
                            .selectable(false)
                            .truncate()
                            .sense(egui::Sense::click()),
                    );
                    if let Some(ref desc) = node.description {
                        let trimmed = desc.trim();
                        if !trimmed.is_empty() {
                            resp = resp.on_hover_text(format!("{} {}", egui_icons::icons::ICON_CHAT_BUBBLE_OUTLINE.codepoint, trimmed));
                        }
                    }
                    resp
                };

                if response.hovered() || response.is_pointer_button_down_on() {
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let is_dark = ui.visuals().dark_mode;
                    let is_active = response.is_pointer_button_down_on();
                    let bg = if is_active {
                        if is_dark { egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26) }
                        else { egui::Color32::from_rgba_unmultiplied(0, 0, 0, 18) }
                    } else {
                        if is_dark { egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14) }
                        else { egui::Color32::from_rgba_unmultiplied(0, 0, 0, 10) }
                    };
                    let accent_color = super::style::theme_accent(ui.ctx());
                    let row_rect = response.rect;
                    let bar_rect = egui::Rect::from_min_size(
                        egui::pos2(row_rect.left(), row_rect.top() + 2.0),
                        egui::vec2(2.0, row_rect.height() - 4.0),
                    );
                    ui.painter().rect_filled(row_rect, 3.0, bg);
                    ui.painter().rect_filled(bar_rect, 1.0, accent_color);
                    ui.ctx().request_repaint();
                }

                // Tooltip for connection status
                if node.node_type == models::enums::NodeType::Connection {
                    let mut tip = if let Some(conn_id) = node.connection_id
                        && let Some(err_msg) = params.connection_errors.get(&conn_id)
                    {
                        format!("{} Connection Failed: {}\nUse Reconnect or Edit Connection from the context menu", egui_icons::icons::ICON_ERROR.codepoint, err_msg)
                    } else if !status_text.is_empty() {
                        format!("Status: {}", status_text)
                    } else {
                        String::new()
                    };

                    if !tip.is_empty() {
                        if let Some(conn_id) = node.connection_id
                            && let Some(db_type) = params.connection_types.get(&conn_id) {
                                let db_name: std::borrow::Cow<str> = match db_type {
                                    models::enums::DatabaseType::MySQL => "MySQL".into(),
                                    models::enums::DatabaseType::PostgreSQL => "PostgreSQL".into(),
                                    models::enums::DatabaseType::SQLite => "SQLite".into(),
                                    models::enums::DatabaseType::Redis => "Redis".into(),
                                    models::enums::DatabaseType::MsSQL => "Microsoft SQL Server".into(),
                                    models::enums::DatabaseType::MongoDB => "MongoDB".into(),
                                    models::enums::DatabaseType::ApiHttp => "HTTP API".into(),
                                    models::enums::DatabaseType::Plugin(_) => db_type.display_name().into(),
                                };
                                tip = format!("{} · {}", db_name, tip);
                            }
                        response = response.on_hover_text(tip);
                    }
                }

                // Drag source: Connection nodes can be dragged to a folder.
                if node.node_type == models::enums::NodeType::Connection
                    && let Some(conn_id) = node.connection_id {
                        if response.drag_started() {
                            log::warn!("[DnD] DRAG STARTED conn_id={} name='{}'", conn_id, node.name);
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::new("conn_dnd_source"), conn_id);
                                d.remove_temp::<String>(egui::Id::new("conn_dnd_pending_folder"));
                            });
                        }
                        // Show drag cursor & ghost label while dragging
                        if response.dragged() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            if let Some(pos) = ui.ctx().input(|i| i.pointer.hover_pos()) {
                                let painter = ui.ctx().layer_painter(egui::LayerId::new(
                                    egui::Order::Tooltip,
                                    egui::Id::new("conn_drag_label"),
                                ));
                                painter.text(
                                    pos + egui::vec2(12.0, -8.0),
                                    egui::Align2::LEFT_TOP,
                                    format!("{} {}", egui_icons::icons::ICON_INVENTORY_2.codepoint, node.name),
                                    egui::FontId::proportional(13.0),
                                    ui.visuals().text_color(),
                                );
                            }
                        }
                        // On drop: read the last hovered folder (set in PREVIOUS frame, so render
                        // order doesn't matter) and execute the move.
                        if response.drag_stopped() {
                            let pending_folder: Option<String> = ui
                                .ctx()
                                .data(|d| d.get_temp(egui::Id::new("conn_dnd_pending_folder")));
                            log::warn!("[DnD] DRAG STOPPED conn_id={} pending_folder={:?}", conn_id, pending_folder);
                            if let Some(folder_path) = pending_folder {
                                log::warn!("[DnD] => setting conn_dnd_drop: ({}, '{}')", conn_id, folder_path);
                                ui.ctx().data_mut(|d| {
                                    d.insert_temp(
                                        egui::Id::new("conn_dnd_drop"),
                                        (conn_id, folder_path),
                                    );
                                });
                            }
                            ui.ctx().data_mut(|d| {
                                d.remove_temp::<i64>(egui::Id::new("conn_dnd_source"));
                                d.remove_temp::<String>(egui::Id::new("conn_dnd_pending_folder"));
                            });
                        }
                    }

                // Drop target: CustomFolder nodes accept dragged connections.
                // We update conn_dnd_pending_folder every frame the pointer hovers over a folder
                // while a drag is active.  drag_stopped() on the source reads this value from
                // the PREVIOUS frame so render order doesn't matter.
                // Use Y-only containment so indented subfolders (where label rect is shifted right)
                // are detected as long as the pointer is on the same row, regardless of X offset.
                if node.node_type == models::enums::NodeType::CustomFolder {
                    let is_dragging: bool = ui
                        .ctx()
                        .data(|d| d.get_temp::<i64>(egui::Id::new("conn_dnd_source")).is_some());
                    if is_dragging {
                        let row_rect = response.rect;
                        let ptr_pos = ui.ctx().input(|i| i.pointer.hover_pos());
                        let pointer_over = ptr_pos
                            .is_some_and(|p| p.y >= row_rect.min.y && p.y <= row_rect.max.y);
                        log::warn!(
                            "[DnD] CustomFolder='{}' path={:?} row_rect=({:.0},{:.0})-({:.0},{:.0}) ptr={:?} over={}",
                            node.name,
                            node.file_path,
                            row_rect.min.x, row_rect.min.y,
                            row_rect.max.x, row_rect.max.y,
                            ptr_pos.map(|p| (p.x as i32, p.y as i32)),
                            pointer_over
                        );
                        if pointer_over {
                            // Use foreground layer painter so the highlight isn't clipped by the
                            // indent, but constrain X to the sidebar clip rect (not full screen).
                            let clip = ui.clip_rect();
                            let highlight_rect = egui::Rect::from_min_max(
                                egui::pos2(clip.min.x, row_rect.min.y - 1.0),
                                egui::pos2(clip.max.x, row_rect.max.y + 1.0),
                            );
                            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                                egui::Order::Foreground,
                                egui::Id::new("conn_dnd_highlight"),
                            ));
                            painter.rect_filled(
                                highlight_rect,
                                2.0,
                                egui::Color32::from_rgba_unmultiplied(52, 152, 219, 30),
                            );
                            painter.rect_stroke(
                                highlight_rect,
                                2.0,
                                egui::Stroke::new(2.0, egui::Color32::from_rgb(52, 152, 219)),
                                egui::StrokeKind::Outside,
                            );
                            ui.ctx().request_repaint();
                            // Update the pending folder every frame we hover over it
                            let folder_path = node
                                .file_path
                                .clone()
                                .unwrap_or_else(|| node.name.clone());
                            log::warn!("[DnD] => pending_folder set to '{}'", folder_path);
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::new("conn_dnd_pending_folder"),
                                    folder_path,
                                );
                            });
                        }
                    }
                }

                // New: Allow clicking the label to also expand/collapse for expandable nodes
                if response.clicked() {
                    // We toggle on label click for expandable/container nodes, but not for Table/View (they open data) or ApiHttp REST API
                    let allow_label_toggle = !is_api_http
                        && (has_children
                            || matches!(
                                node.node_type,
                                models::enums::NodeType::Connection
                                    | models::enums::NodeType::Database
                                    | models::enums::NodeType::DatabasesFolder
                                    | models::enums::NodeType::TablesFolder
                                    | models::enums::NodeType::ViewsFolder
                                    | models::enums::NodeType::StoredProceduresFolder
                                    | models::enums::NodeType::UserFunctionsFolder
                                    | models::enums::NodeType::TriggersFolder
                                    | models::enums::NodeType::EventsFolder
                                    | models::enums::NodeType::MaterializedViewsFolder
                                    | models::enums::NodeType::TypesFolder
                                    | models::enums::NodeType::DBAViewsFolder
                                    | models::enums::NodeType::UsersFolder
                                    | models::enums::NodeType::PrivilegesFolder
                                    | models::enums::NodeType::ProcessesFolder
                                    | models::enums::NodeType::StatusFolder
                                    | models::enums::NodeType::BlockedQueriesFolder
                                    | models::enums::NodeType::ReplicationStatusFolder
                                    | models::enums::NodeType::MasterStatusFolder
                                    | models::enums::NodeType::MetricsUserActiveFolder
                                    | models::enums::NodeType::ColumnsFolder
                                    | models::enums::NodeType::IndexesFolder
                                    | models::enums::NodeType::PrimaryKeysFolder
                                    | models::enums::NodeType::PartitionsFolder
                                    | models::enums::NodeType::QueryFolder
                                    | models::enums::NodeType::CustomFolder
                                    | models::enums::NodeType::TableGroupFolder
                            ))
                        && node.node_type != models::enums::NodeType::Table
                        && node.node_type != models::enums::NodeType::View;

                    if allow_label_toggle {
                        node.is_expanded = !node.is_expanded;

                        // Mirror triangle click behaviors for lazy-loading
                        if node.node_type == models::enums::NodeType::Connection
                            && !node.is_loaded
                            && node.is_expanded
                            && let Some(conn_id) = node.connection_id
                        {
                            expansion_request = Some(models::structs::ExpansionRequest {
                                node_type: models::enums::NodeType::Connection,
                                connection_id: conn_id,
                                database_name: None,
                                force_clear_cache: false,
                            });
                            // Also set as active connection when expanding
                            connection_click_request = Some(conn_id);
                        }

                        if (node.node_type == models::enums::NodeType::DatabasesFolder
                            || node.node_type == models::enums::NodeType::TablesFolder
                            || node.node_type == models::enums::NodeType::ViewsFolder
                            || node.node_type == models::enums::NodeType::StoredProceduresFolder
                            || node.node_type == models::enums::NodeType::UserFunctionsFolder
                            || node.node_type == models::enums::NodeType::TriggersFolder
                            || node.node_type == models::enums::NodeType::EventsFolder
                            || node.node_type == models::enums::NodeType::MaterializedViewsFolder
                            || node.node_type == models::enums::NodeType::TypesFolder
                            || node.node_type == models::enums::NodeType::ColumnsFolder
                            || node.node_type == models::enums::NodeType::IndexesFolder
                            || node.node_type == models::enums::NodeType::PrimaryKeysFolder
                            || node.node_type == models::enums::NodeType::PartitionsFolder)
                            && !node.is_loaded
                            && node.is_expanded
                            && let Some(conn_id) = node.connection_id
                        {
                            expansion_request = Some(models::structs::ExpansionRequest {
                                node_type: node.node_type.clone(),
                                connection_id: conn_id,
                                database_name: node.database_name.clone(),
                                force_clear_cache: false,
                            });
                        }

                        // Database node expansion (e.g., Redis keys)
                        if node.node_type == models::enums::NodeType::Database
                            && !node.is_loaded
                            && node.is_expanded
                            && let Some(conn_id) = node.connection_id
                        {
                            expansion_request = Some(models::structs::ExpansionRequest {
                                node_type: models::enums::NodeType::Database,
                                connection_id: conn_id,
                                database_name: node.database_name.clone(),
                                force_clear_cache: false,
                            });
                        }
                    }
                }

                // Handle clicks on connection labels to set active connection
                if node.node_type == models::enums::NodeType::Connection
                    && response.clicked()
                    && let Some(conn_id) = node.connection_id
                {
                    connection_click_request = Some(conn_id);
                }

                // Handle clicks on table/view labels to load data - open in new tab (single click)
                if (node.node_type == models::enums::NodeType::Table
                    || node.node_type == models::enums::NodeType::View)
                    && response.clicked()
                    && let Some(conn_id) = node.connection_id
                {
                    // Use table_name field if available (for search results), otherwise use node.name
                    let actual_table_name = node.table_name.as_ref().unwrap_or(&node.name).clone();
                    table_click_request = Some((conn_id, actual_table_name, node.node_type.clone(), node.database_name.clone()));
                }

                // Handle clicks on Diagram nodes
                if node.node_type == models::enums::NodeType::Diagram
                    && response.clicked()
                    && let Some(conn_id) = node.connection_id
                {
                    open_diagram_request = Some((conn_id, node.database_name.clone().unwrap_or_default()));
                }

                // Index items: no left-click action; use context menu for Alter Index

                // Add context menu for connection nodes
                if node.node_type == models::enums::NodeType::Connection {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} Reconnect", egui_icons::icons::ICON_BOLT.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                context_menu_request = Some(conn_id + 1000);
                            }
                            ui.close();
                        }
                        let is_plugin = node
                            .connection_id
                            .and_then(|id| params.connection_types.get(&id))
                            .is_some_and(|t| t.plugin_id().is_some());
                        if !is_plugin && ui.button(format!("{} Live DBA Process Monitor…", egui_icons::icons::ICON_BOLT.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                dba_click_request = Some((conn_id, models::enums::NodeType::ProcessesFolder));
                            }
                            ui.close();
                        }
                        if !is_plugin && ui.button(format!("{} Manage Users & Privileges…", egui_icons::icons::ICON_ACCOUNT_GROUP.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                dba_click_request = Some((conn_id, models::enums::NodeType::UsersFolder));
                            }
                            ui.close();
                        }
                        if ui.button(format!("{} Copy Connection", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                context_menu_request = Some(conn_id + 10000); // Use +10000 to indicate copy
                            }
                            ui.close();
                        }
                        if ui.button(format!("{} Refresh Connection", egui_icons::icons::ICON_REFRESH.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                // Use +1000 range to indicate refresh (handled in render_tree handler)
                                context_menu_request = Some(conn_id + 1000);
                            }
                            ui.close();
                        }
                        // Only offered while a connect is actually in flight.
                        if let Some(conn_id) = node.connection_id
                            && params.pending_connection_pools.contains(&conn_id)
                            && ui.button(format!("{} Cancel Connecting", egui_icons::icons::ICON_CLOSE.codepoint)).clicked()
                        {
                            // Use +4000 range to indicate cancel (handled in render_tree handler)
                            context_menu_request = Some(conn_id + 4000);
                            ui.close();
                        }
                        // NEW: Disconnect option
                        if ui.button(format!("{} Disconnect", egui_icons::icons::ICON_POWER_OFF.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                // Use +3000 range to indicate disconnect (handled in render_tree handler)
                                context_menu_request = Some(conn_id + 3000);
                            }
                            ui.close();
                        }
                        if ui.button(format!("{} Edit Connection", egui_icons::icons::ICON_EDIT.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                context_menu_request = Some(conn_id);
                            }
                            ui.close();
                        }
                        // M10: tandai environment koneksi (warna tab/toolbar).
                        if let Some(conn_id) = node.connection_id {
                            render_ssh_files_item(ui, conn_id);
                            render_environment_menu(ui, conn_id);
                            render_safety_menu(ui, conn_id);
                        }
                        // Add Replication option for MySQL
                        if let Some(conn_id) = node.connection_id
                            && let Some(models::enums::DatabaseType::MySQL) =
                                params.connection_types.get(&conn_id)
                            && ui.button(format!("{} Add Replication", egui_icons::icons::ICON_LINK.codepoint)).clicked()
                        {
                            request_add_replication_dialog = Some(conn_id);
                            ui.close();
                        }
                        if ui.button(format!("{} Delete Connection…", egui_icons::icons::ICON_DELETE.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                context_menu_request = Some(-conn_id); // Negative ID indicates removal
                            }
                            ui.close();
                        }
                    });
                }

                // Add context menu for Replication Status Folder
                if node.node_type == models::enums::NodeType::ReplicationStatusFolder {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} Start Replication", egui_icons::icons::ICON_PLAY_ARROW.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                context_menu_request = Some(conn_id + 60000);
                            }
                            ui.close();
                        }
                        if ui.button(format!("{} Stop Replication", egui_icons::icons::ICON_STOP.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                context_menu_request = Some(conn_id + 61000);
                            }
                            ui.close();
                        }
                        if ui.button(format!("{} Restart Replication", egui_icons::icons::ICON_REFRESH.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                context_menu_request = Some(conn_id + 62000);
                            }
                            ui.close();
                        }
                    });
                }

                // Add context menu for DBA Views folder
                if node.node_type == models::enums::NodeType::DBAViewsFolder {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} Add New View", egui_icons::icons::ICON_ADD.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                // Set state to show dialog
                                request_add_view_dialog = Some(conn_id);
                            }
                            ui.close();
                        }
                    });
                }

                // Add context menu and drop target for query folder nodes
                if node.node_type == models::enums::NodeType::QueryFolder {
                    let is_hovering_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
                    let has_dropped_files = ui.ctx().input(|i| !i.raw.dropped_files.is_empty());
                    if (is_hovering_files || has_dropped_files) && ui.rect_contains_pointer(response.rect) {
                        let rel_path = if let Some(full_path) = &node.file_path {
                            let query_dir = directory::get_query_dir();
                            std::path::Path::new(full_path)
                                .strip_prefix(&query_dir)
                                .unwrap_or(std::path::Path::new(&node.name))
                                .to_string_lossy()
                                .to_string()
                        } else {
                            node.name.clone()
                        };
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(egui::Id::new("query_drop_folder_active"), rel_path);
                        });
                        if is_hovering_files {
                            ui.painter().rect_stroke(
                                response.rect,
                                3.0,
                                egui::Stroke::new(1.5, super::style::theme_accent(ui.ctx())),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }

                    response.context_menu(|ui| {
                        if ui.button(format!("{} Open .sql File Here…", egui_icons::icons::ICON_FOLDER_OPEN.codepoint)).clicked() {
                            let rel_path = if let Some(full_path) = &node.file_path {
                                let query_dir = directory::get_query_dir();
                                std::path::Path::new(full_path)
                                    .strip_prefix(&query_dir)
                                    .unwrap_or(std::path::Path::new(&node.name))
                                    .to_string_lossy()
                                    .to_string()
                            } else {
                                node.name.clone()
                            };
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::new("query_import_folder_req"), rel_path);
                            });
                            ui.close();
                        }

                        if ui.button(format!("{} Create New Folder", egui_icons::icons::ICON_FOLDER.codepoint)).clicked() {
                            // Store the parent folder name for creation
                            parent_folder_for_creation = Some(node.name.clone());
                            // Use ID range 50000+ for create folder in folder operations
                            let create_in_folder_id = 50000 + (node.name.len() as i64 % 1000);
                            context_menu_request = Some(create_in_folder_id);
                            ui.close();
                        }

                        if ui.button(format!("{} Share to Team…", egui_icons::icons::ICON_SHARE.codepoint)).clicked() {
                            let fpath = node.file_path.clone().unwrap_or_else(|| format!("/{}", node.name));
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::new("share_folder_req"), ("query".to_string(), fpath));
                            });
                            ui.close();
                        }

                        let is_root_query_folder = node
                            .file_path
                            .as_deref()
                            .map(std::path::Path::new)
                            .and_then(|p| p.parent())
                            .is_some_and(|parent| parent == directory::get_query_dir());
                        if is_root_query_folder && ui.button("Convert to Project…").clicked() {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::new("project_convert_req"), ("query".to_string(), node.name.clone()));
                            });
                            ui.close();
                        }

                        if ui.button(format!("{} Rename Folder", egui_icons::icons::ICON_EDIT.codepoint)).clicked() {
                            let relative_path = if let Some(full_path) = &node.file_path {
                                let query_dir = directory::get_query_dir();
                                std::path::Path::new(full_path)
                                    .strip_prefix(&query_dir)
                                    .unwrap_or(std::path::Path::new(&node.name))
                                    .to_string_lossy()
                                    .to_string()
                            } else {
                                node.name.clone()
                            };
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::new("query_rename_folder_req"),
                                    (relative_path, node.name.clone()),
                                );
                            });
                            ui.close();
                        }

                        if ui.button(format!("{} Delete Folder…", egui_icons::icons::ICON_DELETE.codepoint)).clicked() {
                            // Store the full folder path for removal (relative to query dir)
                            if let Some(full_path) = &node.file_path {
                                let query_dir = directory::get_query_dir();
                                // Get relative path from query directory
                                let relative_path = std::path::Path::new(full_path)
                                    .strip_prefix(&query_dir)
                                    .unwrap_or(std::path::Path::new(&node.name))
                                    .to_string_lossy()
                                    .to_string();
                                folder_name_for_removal = Some(relative_path.clone());

                                // Use ID range -50000 for remove folder operations
                                let remove_folder_id = -50000 - (node.name.len() as i64 % 1000);
                                let hash = (-remove_folder_id) - 50000;
                                folder_removal_mapping = Some((hash, relative_path));
                                context_menu_request = Some(remove_folder_id);
                            } else {
                                // Fallback to just folder name for root folders
                                let folder_name = node.name.clone();
                                folder_name_for_removal = Some(folder_name.clone());

                                // Use ID range -50000 for remove folder operations
                                let remove_folder_id = -50000 - (node.name.len() as i64 % 1000);
                                let hash = (-remove_folder_id) - 50000;
                                folder_removal_mapping = Some((hash, folder_name));
                                context_menu_request = Some(remove_folder_id);
                            }
                            ui.close();
                        }
                    });
                }

                // Context menu for connection group/subfolder nodes
                if node.node_type == models::enums::NodeType::CustomFolder {
                    let folder_path = node
                        .file_path
                        .clone()
                        .unwrap_or_else(|| node.name.clone());
                    response.context_menu(|ui| {
                        if ui.button(format!("{} Create Subfolder", egui_icons::icons::ICON_FOLDER.codepoint)).clicked() {
                            // Signal: "subfolder_req:<folder_path>"
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::new("conn_subfolder_req"),
                                    folder_path.clone(),
                                );
                            });
                            ui.close();
                        }
                        if ui.button(format!("{} Add Connection Here", egui_icons::icons::ICON_ADD.codepoint)).clicked() {
                            // Signal: "add_to_folder_req:<folder_path>"
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::new("conn_add_to_folder"),
                                    folder_path.clone(),
                                );
                            });
                            ui.close();
                        }
                        if ui.button(format!("{} Share to Team…", egui_icons::icons::ICON_SHARE.codepoint)).clicked() {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::new("share_folder_req"), ("connection".to_string(), folder_path.clone()));
                            });
                            ui.close();
                        }
                        if !folder_path.contains('/') && node.name != "Default" && ui.button("Convert to Project…").clicked() {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::new("project_convert_req"), ("connection".to_string(), folder_path.clone()));
                            });
                            ui.close();
                        }
                        if node.name != "Default" {
                            if ui.button(format!("{} Rename Folder", egui_icons::icons::ICON_EDIT.codepoint)).clicked() {
                                ui.ctx().data_mut(|d| {
                                    d.insert_temp(
                                        egui::Id::new("conn_rename_folder_req"),
                                        folder_path.clone(),
                                    );
                                });
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(format!("{} Delete Folder…", egui_icons::icons::ICON_DELETE.codepoint)).clicked() {
                                ui.ctx().data_mut(|d| {
                                    d.insert_temp(
                                        egui::Id::new("conn_delete_folder"),
                                        folder_path.clone(),
                                    );
                                });
                                ui.close();
                            }
                        }
                    });
                }

                if node.node_type == models::enums::NodeType::Database {
                    response.context_menu(|ui| {
                        if let Some(conn_id) = node.connection_id {
                            let db_type = params.connection_types.get(&conn_id);
                            let supported = matches!(
                                db_type,
                                Some(models::enums::DatabaseType::MySQL)
                                    | Some(models::enums::DatabaseType::PostgreSQL)
                                    | Some(models::enums::DatabaseType::SQLite)
                                    | Some(models::enums::DatabaseType::MsSQL)
                            );
                            if supported {
                                if ui.button(format!("{} Create New Table", egui_icons::icons::ICON_ADD.codepoint)).clicked() {
                                    let database_name = node
                                        .database_name
                                        .clone()
                                        .or_else(|| Some(node.name.clone()));
                                    create_table_request = Some((conn_id, database_name));
                                    ui.close();
                                }
                                if ui.button(format!("{} Diagrams", egui_icons::icons::ICON_SITEMAP.codepoint)).clicked() {
                                    let database_name = node
                                        .database_name
                                        .clone()
                                        .or_else(|| Some(node.name.clone()))
                                        .unwrap_or_default();
                                    open_diagram_request = Some((conn_id, database_name));
                                    ui.close();
                                }
                                if ui.button(format!("{} Live DBA Process Monitor…", egui_icons::icons::ICON_BOLT.codepoint)).clicked() {
                                    dba_click_request = Some((conn_id, models::enums::NodeType::ProcessesFolder));
                                    ui.close();
                                }
                                if ui.button(format!("{} Manage Users & Privileges…", egui_icons::icons::ICON_ACCOUNT_GROUP.codepoint)).clicked() {
                                    dba_click_request = Some((conn_id, models::enums::NodeType::UsersFolder));
                                    ui.close();
                                }
                                if ui.button(format!("{} Schema Compare…", egui_icons::icons::ICON_DIFFERENCE.codepoint)).clicked() {
                                    let database_name = node
                                        .database_name
                                        .clone()
                                        .or_else(|| Some(node.name.clone()))
                                        .unwrap_or_default();
                                    schema_compare_request = Some((conn_id, database_name));
                                    ui.close();
                                }
                                if ui.button(format!("{} Backup Database…", egui_icons::icons::ICON_SAVE.codepoint)).clicked() {
                                    let database_name = node
                                        .database_name
                                        .clone()
                                        .or_else(|| Some(node.name.clone()))
                                        .unwrap_or_default();
                                    backup_request = Some((conn_id, database_name));
                                    ui.close();
                                }
                                if ui.button(format!("{} Restore Database…", egui_icons::icons::ICON_SETTINGS_BACKUP_RESTORE.codepoint)).clicked() {
                                    let database_name = node
                                        .database_name
                                        .clone()
                                        .or_else(|| Some(node.name.clone()))
                                        .unwrap_or_default();
                                    restore_request = Some((conn_id, database_name));
                                    ui.close();
                                }
                                if ui.button(format!("{} Copy Database…", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked() {
                                    let database_name = node
                                        .database_name
                                        .clone()
                                        .or_else(|| Some(node.name.clone()))
                                        .unwrap_or_default();
                                    copy_database_request = Some((conn_id, database_name));
                                    ui.close();
                                }
                                super::schema_menus::database_menu_items(ui, node, db_type);
                            }
                            super::transfer_ui::database_menu_items(ui, node, db_type);

                            let can_drop = matches!(
                                db_type,
                                Some(models::enums::DatabaseType::MySQL)
                                    | Some(models::enums::DatabaseType::PostgreSQL)
                                    | Some(models::enums::DatabaseType::MsSQL)
                                    | Some(models::enums::DatabaseType::MongoDB)
                            );
                            if can_drop {
                                if supported {
                                    ui.separator();
                                }
                                if ui.button(format!("{} Drop Database…", egui_icons::icons::ICON_DELETE.codepoint)).clicked() {
                                    let database_name = node
                                        .database_name
                                        .clone()
                                        .or_else(|| Some(node.name.clone()))
                                        .unwrap_or_default();
                                    drop_database_request = Some((conn_id, database_name));
                                    ui.close();
                                }
                            } else if !supported {
                                ui.label("Create table not supported for this database");
                            }
                        }
                    });
                }

                if node.node_type == models::enums::NodeType::TablesFolder {
                    response.context_menu(|ui| {
                        if let Some(conn_id) = node.connection_id {
                            let db_type = params.connection_types.get(&conn_id);
                            let supported = matches!(
                                db_type,
                                Some(models::enums::DatabaseType::MySQL)
                                    | Some(models::enums::DatabaseType::PostgreSQL)
                                    | Some(models::enums::DatabaseType::SQLite)
                                    | Some(models::enums::DatabaseType::MsSQL)
                            );
                            if supported {
                                if ui.button(format!("{} Create New Table", egui_icons::icons::ICON_ADD.codepoint)).clicked() {
                                    create_table_request = Some((
                                        conn_id,
                                        node.database_name.clone(),
                                    ));
                                    ui.close();
                                }
                            } else {
                                ui.label("Create table not supported for this database");
                            }
                            // Refresh: force reload from cache/server
                            if ui.button(format!("{} Refresh Tables", egui_icons::icons::ICON_REFRESH.codepoint)).clicked() {
                                node.is_loaded = false;
                                node.children.clear();
                                expansion_request = Some(models::structs::ExpansionRequest {
                                    node_type: models::enums::NodeType::TablesFolder,
                                    connection_id: conn_id,
                                    database_name: node.database_name.clone(),
                                    force_clear_cache: true,
                                });
                                ui.close();
                            }
                        }
                    });
                }

                // Refresh context menu for Views, Stored Procedures, Functions, Triggers, Events folders
                let folder_refresh_info: Option<(&str, models::enums::NodeType)> = match node.node_type {
                    models::enums::NodeType::ViewsFolder => Some(("Refresh Views", models::enums::NodeType::ViewsFolder)),
                    models::enums::NodeType::StoredProceduresFolder => Some(("Refresh Procedures", models::enums::NodeType::StoredProceduresFolder)),
                    models::enums::NodeType::UserFunctionsFolder => Some(("Refresh Functions", models::enums::NodeType::UserFunctionsFolder)),
                    models::enums::NodeType::TriggersFolder => Some(("Refresh Triggers", models::enums::NodeType::TriggersFolder)),
                    models::enums::NodeType::EventsFolder => Some(("Refresh Events", models::enums::NodeType::EventsFolder)),
                    models::enums::NodeType::MaterializedViewsFolder => Some(("Refresh Materialized Views", models::enums::NodeType::MaterializedViewsFolder)),
                    models::enums::NodeType::TypesFolder => Some(("Refresh Types", models::enums::NodeType::TypesFolder)),
                    _ => None,
                };
                if let Some((label, folder_node_type)) = folder_refresh_info
                    && let Some(conn_id) = node.connection_id
                {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} {}", egui_icons::icons::ICON_REFRESH.codepoint, label)).clicked() {
                            node.is_loaded = false;
                            node.children.clear();
                            expansion_request = Some(models::structs::ExpansionRequest {
                                node_type: folder_node_type,
                                connection_id: conn_id,
                                database_name: node.database_name.clone(),
                                force_clear_cache: true,
                            });
                            ui.close();
                        }
                    });
                }

                // Add context menu for table nodes
                if node.node_type == models::enums::NodeType::Table {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} View Data", egui_icons::icons::ICON_TABLE.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                let actual_table_name =
                                    node.table_name.as_ref().unwrap_or(&node.name).clone();
                                table_click_request = Some((conn_id, actual_table_name, models::enums::NodeType::Table, node.database_name.clone()));
                            }
                            ui.close();
                        }
                        // Engine plugin hanya punya aksi generik; DDL/index/drop
                        // khusus engine builtin tidak ditawarkan.
                        let is_plugin = node
                            .connection_id
                            .and_then(|id| params.connection_types.get(&id))
                            .is_some_and(|t| t.plugin_id().is_some());
                        if is_plugin {
                            if ui.button(format!("{} Copy Table Name", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked() {
                                let name = node.table_name.as_ref().unwrap_or(&node.name).clone();
                                ui.ctx().copy_text(name);
                                ui.close();
                            }
                            return;
                        }
                        // Detect DB type for MongoDB-specific options using available pools; fallback to connection_types
                        let mut is_mongodb = false;
                        if let Some(conn_id) = node.connection_id {
                            if let Some(pool) = params.connection_pools.get(&conn_id) {
                                if let models::enums::DatabasePool::MongoDB(_) = pool {
                                    is_mongodb = true;
                                }
                            } else if let Some(t) = params.connection_types.get(&conn_id)
                                && *t == models::enums::DatabaseType::MongoDB {
                                    is_mongodb = true;
                                }
                        }

                        if !is_mongodb {
                            if ui.button(format!("{} Generate Query Create Table", egui_icons::icons::ICON_DESCRIPTION.codepoint)).clicked() {
                                if let Some(conn_id) = node.connection_id {
                                    let actual_table_name =
                                        node.table_name.as_ref().unwrap_or(&node.name).clone();
                                    generate_ddl_request = Some((
                                        conn_id,
                                        node.database_name.clone(),
                                        actual_table_name,
                                    ));
                                }
                                ui.close();
                            }
                            if ui.button(format!("{} Copy Table DDL", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked() {
                                if let Some(conn_id) = node.connection_id {
                                    let actual_table_name =
                                        node.table_name.as_ref().unwrap_or(&node.name).clone();
                                    copy_ddl_request = Some((
                                        conn_id,
                                        node.database_name.clone(),
                                        actual_table_name,
                                    ));
                                }
                                ui.close();
                            }
                            super::schema_menus::table_menu_items(
                                ui,
                                node,
                                node.connection_id.and_then(|id| params.connection_types.get(&id)),
                            );
                            super::transfer_ui::table_menu_items(
                                ui,
                                node,
                                node.connection_id.and_then(|id| params.connection_types.get(&id)),
                            );
                        } else {
                            // MongoDB specific quick actions
                            if ui.button(format!("{} Count Documents (Current Tab)", egui_icons::icons::ICON_SEARCH.codepoint)).clicked() {
                                if let Some(db) = node.database_name.as_ref() {
                                    let coll = node.table_name.as_ref().unwrap_or(&node.name);
                                    editor.set_text(format!("// MongoDB mongo shell snippet\ndb.{}.{}.countDocuments({{}});", db, coll));
                                } else {
                                    editor.set_text("// Select a database first for MongoDB operations".to_string());
                                }
                                editor.mark_text_modified();
                                ui.close();
                            }
                            if ui.button(format!("{} Show Collection Stats (Current Tab)", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked() {
                                if let Some(db) = node.database_name.as_ref() {
                                    let coll = node.table_name.as_ref().unwrap_or(&node.name);
                                    editor.set_text(format!("db.{}.runCommand({{ collStats: \"{}\" }});", db, coll));
                                } else {
                                    editor.set_text("// Select a database first for MongoDB operations".to_string());
                                }
                                editor.mark_text_modified();
                                ui.close();
                            }
                        }
                        if !is_mongodb
                            && ui.button(format!("{} Import Data (CSV, JSON, Excel)…", egui_icons::icons::ICON_DOWNLOAD.codepoint)).clicked() {
                                if let Some(conn_id) = node.connection_id {
                                    let actual_table_name =
                                        node.table_name.as_ref().unwrap_or(&node.name).clone();
                                    csv_import_request = Some((
                                        conn_id,
                                        node.database_name.clone(),
                                        actual_table_name,
                                    ));
                                }
                                ui.close();
                            }
                        ui.separator();
                        if !is_mongodb {
                            if ui.button(format!("{} Drop Table", egui_icons::icons::ICON_DELETE.codepoint)).clicked() {
                                if let (Some(conn_id), Some(db)) = (node.connection_id, node.database_name.as_ref()) {
                                    let actual_table_name = node.table_name.as_ref().unwrap_or(&node.name).clone();
                                    // Generate the DROP TABLE statement with USE database
                                    let stmt = format!("USE [{}];\nDROP TABLE IF EXISTS {};", db, actual_table_name);
                                    drop_table_request = Some((conn_id, db.clone(), actual_table_name, stmt));
                                }
                                ui.close();
                            }
                        } else if ui.button(format!("{} Drop Collection", egui_icons::icons::ICON_DELETE.codepoint)).clicked() {
                            if let (Some(conn_id), Some(db)) = (node.connection_id, node.database_name.as_ref()) {
                                let coll = node.table_name.as_ref().unwrap_or(&node.name).clone();
                                drop_collection_request = Some((conn_id, db.clone(), coll));
                            }
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(format!("{} Add Index (New Tab)", egui_icons::icons::ICON_ADD.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                let actual_table_name =
                                    node.table_name.as_ref().unwrap_or(&node.name).clone();
                                create_index_request = Some((
                                    conn_id,
                                    node.database_name.clone(),
                                    Some(actual_table_name),
                                ));
                            }
                            ui.close();
                        }
                        ui.separator();
                        if !is_mongodb && ui.button(format!("{} Alter Table", egui_icons::icons::ICON_EDIT.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                let actual_table_name =
                                    node.table_name.as_ref().unwrap_or(&node.name).clone();
                                alter_table_request = Some((
                                    conn_id,
                                    node.database_name.clone(),
                                    actual_table_name,
                                ));
                            }
                            ui.close();
                        }
                    });
                }

                // Add context menu for view nodes
                if node.node_type == models::enums::NodeType::View {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} View Data", egui_icons::icons::ICON_TABLE.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                let actual_table_name =
                                    node.table_name.as_ref().unwrap_or(&node.name).clone();
                                table_click_request = Some((conn_id, actual_table_name, models::enums::NodeType::View, node.database_name.clone()));
                            }
                            ui.close();
                        }
                        if ui.button(format!("{} DESCRIBE View (Current Tab)", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked() {
                            // Different DESCRIBE syntax for different database types
                            if node.database_name.is_some() {
                                editor.set_text(format!("DESCRIBE {};", node.name));
                            } else {
                                editor.set_text(format!("PRAGMA table_info(\"{}\");", node.name.replace('\"', "\"\""))); // SQLite syntax
                            }
                            editor.mark_text_modified();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(format!("{} Show Columns", egui_icons::icons::ICON_VIEW_COLUMN.codepoint)).clicked() {
                            // Trigger table expansion to show columns
                            if let Some(conn_id) = node.connection_id {
                                table_expansion = Some((0, conn_id, node.name.clone()));
                            }
                            ui.close();
                        }
                        super::schema_menus::view_menu_items(
                            ui,
                            node,
                            node.connection_id.and_then(|id| params.connection_types.get(&id)),
                        );
                    });
                }

                if node.node_type == models::enums::NodeType::DatabasesFolder {
                    response.context_menu(|ui| {
                        super::schema_menus::databases_folder_menu_items(ui);
                    });
                }

                // Context menu for Indexes folder: create index
                if node.node_type == models::enums::NodeType::IndexesFolder {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} New Index", egui_icons::icons::ICON_ADD.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                create_index_request = Some((
                                    conn_id,
                                    node.database_name.clone(),
                                    node.table_name.clone(),
                                ));
                            }
                            ui.close();
                        }
                    });
                }

                // Context menu for Index node: edit index
                if node.node_type == models::enums::NodeType::Index {
                    response.context_menu(|ui| {
                        if ui.button(format!("{} Edit Index", egui_icons::icons::ICON_EDIT.codepoint)).clicked() {
                            if let Some(conn_id) = node.connection_id {
                                index_click_request = Some((
                                    conn_id,
                                    node.name.clone(),
                                    node.database_name.clone(),
                                    node.table_name.clone(),
                                ));
                            }
                            ui.close();
                        }
                    });
                }
            });
            // Catat tinggi baris untuk virtualisasi di atas. Baris yang sedang
            // di-hover dilewati karena bisa menampilkan kontrol tambahan.
            if let Some(height_id) = learned_row_height_id {
                let row_rect = header_row.response.rect;
                if !ui.rect_contains_pointer(row_rect) {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(height_id, row_rect.height()));
                }
            }

            // (central panel logic handled inside update previously)

            if node.is_expanded {
                // Loading indicator: an expanded node whose children are still being
                // fetched asynchronously (connection / database / table / folder).
                // Derived purely from existing state — no extra flag to keep in sync.
                if !node.is_loaded
                    && node.children.is_empty()
                    && !params.is_search_mode
                    && node.node_type != models::enums::NodeType::HistoryDateFolder
                {
                    ui.indent(id.with("loading"), |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0));
                            ui.label(
                                egui::RichText::new("Loading…")
                                    .italics()
                                    .color(ui.visuals().weak_text_color()),
                            );
                        });
                    });
                    ui.ctx().request_repaint();
                }
                // Khusus HistoryDateFolder: render children tanpa indent tambahan (full width)
                let is_history_date_folder =
                    node.node_type == models::enums::NodeType::HistoryDateFolder;
                if is_history_date_folder {
                    for (child_index, child) in node.children.iter_mut().enumerate() {
                        let (
                            child_expansion_request,
                            child_table_expansion,
                            child_context,
                            child_table_click,
                            child_connection_click,
                            _child_query_file,
                            _child_folder_removal,
                            _child_parent_creation,
                            _child_folder_removal_mapping,
                            child_dba_click,
                            child_index_click,
                            child_create_index_request,
                            child_alter_table_request,
                            _child_request_add_replication_dialog,
                            _child_drop_collection_request,
                            _child_drop_table_request,
                            _child_create_table_request,
                            _child_sp_click,
                            child_generate_ddl_request,
                            child_open_diagram_request,
                            child_request_add_view_dialog,
                            child_custom_view_click_request,
                            child_delete_custom_view,
                            child_edit_custom_view,
                            _child_csv_import_request,
                            child_copy_ddl_request,
                            child_schema_compare_request,
                            child_backup_request,
                            child_restore_request,
                            child_copy_database_request,
                            child_drop_database_request,
                        ) = Self::render_tree_node_with_table_expansion(
                            ui,
                            child,
                            editor,
                            RenderTreeNodeParams {
                                node_index: child_index,
                                refreshing_connections: params.refreshing_connections,
                                connection_errors: params.connection_errors,
                                connection_pools: params.connection_pools,
                                pending_connection_pools: params.pending_connection_pools,
                                pending_started_at: params.pending_started_at,
                                shared_connection_pools: params.shared_connection_pools,
                                is_search_mode: params.is_search_mode,
                                connection_types: params.connection_types,
                                prefetch_progress: params.prefetch_progress,
                                db_icon_textures: params.db_icon_textures,
                                connection_activity: params.connection_activity,
                            },
                        );
                        if let Some(child_expansion) = child_expansion_request {
                            expansion_request = Some(child_expansion);
                        }
                        if table_expansion.is_none()
                            && let Some((child_index, child_conn_id, table_name)) =
                                child_table_expansion
                        {
                            if let Some(conn_id) = node.connection_id {
                                table_expansion = Some((child_index, conn_id, table_name));
                            } else {
                                table_expansion = Some((child_index, child_conn_id, table_name));
                            }
                        }
                        if let Some((conn_id, table_name, node_type, db_name)) = child_table_click {
                            table_click_request = Some((conn_id, table_name, node_type, db_name));
                        }
                        if let Some(v) = child_connection_click {
                            connection_click_request = Some(v);
                        }
                        if let Some(v) = _child_drop_collection_request {
                            drop_collection_request = Some(v);
                        }
                        if let Some(v) = _child_drop_table_request {
                            drop_table_request = Some(v);
                        }
                        if let Some(v) = child_dba_click {
                            dba_click_request = Some(v);
                        }
                        if let Some(v) = child_index_click {
                            index_click_request = Some(v);
                        }
                        if let Some(v) = child_create_index_request {
                            create_index_request = Some(v);
                        }
                        if let Some(v) = child_alter_table_request {
                            alter_table_request = Some(v);
                        }
                        if let Some(v) = _child_create_table_request {
                            create_table_request = Some(v);
                        }
                        if let Some(v) = _child_sp_click {
                            stored_procedure_click_request = Some(v);
                        }
                        if let Some(v) = child_generate_ddl_request {
                            generate_ddl_request = Some(v);
                        }
                        if let Some(v) = child_copy_ddl_request {
                            copy_ddl_request = Some(v);
                        }
                        if let Some(v) = child_schema_compare_request {
                            schema_compare_request = Some(v);
                        }
                        if let Some(v) = child_backup_request {
                            backup_request = Some(v);
                        }
                        if let Some(v) = child_restore_request {
                            restore_request = Some(v);
                        }
                        if let Some(v) = child_copy_database_request {
                            copy_database_request = Some(v);
                        }
                        if let Some(v) = child_drop_database_request {
                            drop_database_request = Some(v);
                        }
                        if let Some(v) = child_open_diagram_request {
                            open_diagram_request = Some(v);
                        }
                        if let Some(child_context_id) = child_context {
                            context_menu_request = Some(child_context_id);
                        }
                        if let Some(child_query_file) = _child_query_file {
                            query_file_to_open = Some(child_query_file);
                        }
                        if let Some(child_req) = child_request_add_view_dialog {
                            request_add_view_dialog = Some(child_req);
                        }
                        if let Some(child_req) = child_custom_view_click_request {
                            custom_view_click_request = Some(child_req);
                        }
                        if let Some(child_req) = child_delete_custom_view {
                            delete_custom_view_request = Some(child_req);
                        }
                        if let Some(child_req) = child_edit_custom_view {
                            edit_custom_view_request = Some(child_req);
                        }
                        let _ = _child_csv_import_request;
                    }
                } else {
                    ui.indent(id, |ui| {
                        for (child_index, child) in node.children.iter_mut().enumerate() {
                            let (
                                child_expansion_request,
                                child_table_expansion,
                                child_context,
                                child_table_click,
                                child_connection_click,
                                _child_query_file,
                                _child_folder_removal,
                                _child_parent_creation,
                                _child_folder_removal_mapping,
                                child_dba_click,
                                child_index_click,
                                child_create_index_request,
                                child_alter_table_request,
                                child_request_add_replication_dialog,
                                _child_drop_collection_request,
                                child_drop_table_request,
                                child_create_table_request,
                                child_stored_procedure_click_request,
                                child_generate_ddl_request,
                                child_open_diagram_request,
                                child_request_add_view_dialog,
                                child_custom_view_click_request,
                                child_delete_custom_view_request,
                                child_edit_custom_view_request,
                                child_csv_import_request,
                                child_copy_ddl_request2,
                                child_schema_compare_request2,
                                child_backup_request2,
                                child_restore_request2,
                                child_copy_database_request2,
                                child_drop_database_request2,
                            ) = Self::render_tree_node_with_table_expansion(
                                ui,
                                child,
                                editor,
                                RenderTreeNodeParams {
                                    node_index: child_index,
                                    refreshing_connections: params.refreshing_connections,
                                    connection_errors: params.connection_errors,
                                    connection_pools: params.connection_pools,
                                    pending_connection_pools: params.pending_connection_pools,
                                    pending_started_at: params.pending_started_at,
                                    shared_connection_pools: params.shared_connection_pools,
                                    is_search_mode: params.is_search_mode,
                                    connection_types: params.connection_types,
                                    prefetch_progress: params.prefetch_progress,
                                    db_icon_textures: params.db_icon_textures,
                                    connection_activity: params.connection_activity,
                                },
                            );

                            // Handle child expansion requests - propagate to parent
                            if let Some(child_expansion) = child_expansion_request {
                                expansion_request = Some(child_expansion);
                            }

                            // Handle child table expansions with the parent connection ID
                            // Only set if we don't already have a table expansion from this node
                            if table_expansion.is_none()
                                && let Some((child_index, child_conn_id, table_name)) =
                                    child_table_expansion
                            {
                                if let Some(conn_id) = node.connection_id {
                                    table_expansion = Some((child_index, conn_id, table_name));
                                } else {
                                    table_expansion =
                                        Some((child_index, child_conn_id, table_name));
                                }
                            }

                            // Handle child table clicks - propagate to parent
                            if let Some((conn_id, table_name, node_type, db_name)) =
                                child_table_click
                            {
                                table_click_request =
                                    Some((conn_id, table_name, node_type, db_name));
                            }
                            // Propagate connection click to parent
                            if let Some(v) = child_connection_click {
                                connection_click_request = Some(v);
                            }
                            // Propagate drop collection request to parent
                            if let Some(v) = _child_drop_collection_request {
                                drop_collection_request = Some(v);
                            }
                            // Propagate drop table request to parent
                            if let Some(v) = child_drop_table_request {
                                drop_table_request = Some(v);
                            }
                            // Propagate DBA click to parent
                            if let Some(v) = child_dba_click {
                                dba_click_request = Some(v);
                            }
                            if let Some(v) = child_index_click {
                                index_click_request = Some(v);
                            }
                            if let Some(v) = child_create_index_request {
                                create_index_request = Some(v);
                            }
                            if let Some(v) = child_alter_table_request {
                                alter_table_request = Some(v);
                            }
                            if let Some(v) = child_create_table_request {
                                create_table_request = Some(v);
                            }
                            if let Some(v) = child_stored_procedure_click_request {
                                stored_procedure_click_request = Some(v);
                            }
                            if let Some(v) = child_generate_ddl_request {
                                generate_ddl_request = Some(v);
                            }
                            if let Some(v) = child_copy_ddl_request2 {
                                copy_ddl_request = Some(v);
                            }
                            if let Some(v) = child_schema_compare_request2 {
                                schema_compare_request = Some(v);
                            }
                            if let Some(v) = child_backup_request2 {
                                backup_request = Some(v);
                            }
                            if let Some(v) = child_restore_request2 {
                                restore_request = Some(v);
                            }
                            if let Some(v) = child_copy_database_request2 {
                                copy_database_request = Some(v);
                            }
                            if let Some(v) = child_drop_database_request2 {
                                drop_database_request = Some(v);
                            }
                            if let Some(v) = child_open_diagram_request {
                                open_diagram_request = Some(v);
                            }
                            if let Some(child_req) = child_request_add_view_dialog {
                                request_add_view_dialog = Some(child_req);
                            }
                            if let Some(child_req) = child_custom_view_click_request {
                                custom_view_click_request = Some(child_req);
                            }
                            if let Some(child_req) = child_delete_custom_view_request {
                                delete_custom_view_request = Some(child_req);
                            }
                            if let Some(child_req) = child_edit_custom_view_request {
                                edit_custom_view_request = Some(child_req);
                            }
                            if let Some(child_req) = child_request_add_replication_dialog {
                                request_add_replication_dialog = Some(child_req);
                            }
                            if let Some(v) = child_csv_import_request {
                                csv_import_request = Some(v);
                            }

                            // Handle child folder removal - propagate to parent
                            if let Some(child_folder_name) = _child_folder_removal {
                                folder_name_for_removal = Some(child_folder_name);
                            }

                            // Handle child parent folder creation - propagate to parent
                            if let Some(child_parent) = _child_parent_creation {
                                parent_folder_for_creation = Some(child_parent);
                            }

                            // Handle child folder removal mapping - propagate to parent
                            if let Some(child_mapping) = _child_folder_removal_mapping {
                                folder_removal_mapping = Some(child_mapping);
                            }

                            // Handle child query file open requests - propagate to parent
                            if let Some(child_query_file) = _child_query_file {
                                query_file_to_open = Some(child_query_file);
                            }

                            // Handle child context menu requests - propagate to parent
                            if let Some(child_context_id) = child_context {
                                context_menu_request = Some(child_context_id);
                            }
                        }
                    });
                }
            }
        } else {
            let response = if node.node_type == models::enums::NodeType::QueryHistItem {
                // --- Professional 2-line history item row (IDE style) ---
                let is_dark = ui.visuals().dark_mode;
                let available_width = ui.available_width();
                let body_h = ui.text_style_height(&egui::TextStyle::Body);
                let item_h = body_h * 2.0 + 6.0; // Two text lines + padding

                // Parse metadata from file_path: "connection_name||executed_at||original_query"
                let (conn_label, time_label) = if let Some(data) = &node.file_path {
                    // Format: connection_name||executed_at||...
                    let mut parts = data.splitn(3, "||");
                    let conn = parts.next().unwrap_or("").to_string();
                    let ts = parts.next().unwrap_or("");
                    // Extract HH:MM from timestamp like "2026-07-31 11:45:56"
                    let time_str = ts.get(11..16).unwrap_or("").to_string();
                    (conn, time_str)
                } else {
                    (String::new(), String::new())
                };

                let meta_line = if !time_label.is_empty() && !conn_label.is_empty() {
                    format!("{} · {}", time_label, conn_label)
                } else if !conn_label.is_empty() {
                    conn_label.clone()
                } else {
                    String::new()
                };

                // Allocate the full-width row rect
                let (rect, mut row_response) = ui
                    .allocate_exact_size(egui::vec2(available_width, item_h), egui::Sense::click());

                if ui.is_rect_visible(rect) {
                    let hovered = row_response.hovered();

                    // Hover background highlight
                    if hovered {
                        let hover_bg = if is_dark {
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 10)
                        };
                        ui.painter().rect_filled(rect, 0.0, hover_bg);

                        // Left accent bar (2px)
                        let accent_color = egui::Color32::from_rgb(255, 0, 0); // theme accent
                        let bar_rect = egui::Rect::from_min_size(
                            egui::pos2(rect.left(), rect.top()),
                            egui::vec2(2.0, rect.height()),
                        );
                        ui.painter().rect_filled(bar_rect, 0.0, accent_color);
                    }

                    let text_x = rect.left() + 8.0;
                    let line1_y = rect.top() + 4.0;
                    let line2_y = line1_y + body_h + 1.0;

                    // Line 1: Query preview — monospace, primary text
                    let primary_color = if is_dark {
                        egui::Color32::from_rgb(220, 225, 235)
                    } else {
                        egui::Color32::from_rgb(30, 35, 50)
                    };
                    ui.painter().text(
                        egui::pos2(text_x, line1_y),
                        egui::Align2::LEFT_TOP,
                        &node.name,
                        egui::FontId::new(12.5, egui::FontFamily::Monospace),
                        primary_color,
                    );

                    // Line 2: time · connection — small, muted
                    if !meta_line.is_empty() {
                        let muted_color = if is_dark {
                            egui::Color32::from_rgb(105, 113, 130)
                        } else {
                            egui::Color32::from_rgb(130, 138, 155)
                        };
                        ui.painter().text(
                            egui::pos2(text_x, line2_y),
                            egui::Align2::LEFT_TOP,
                            &meta_line,
                            egui::FontId::new(11.0, egui::FontFamily::Proportional),
                            muted_color,
                        );
                    }
                }

                // Tooltip with full query
                if let Some((_conn, rest)) =
                    node.file_path.as_deref().and_then(|d| d.split_once("||"))
                {
                    let (_ts, original_query) = rest.split_once("||").unwrap_or(("", rest));
                    row_response = row_response
                        .on_hover_text_at_pointer(format!("Full query:\n{}", original_query));
                }
                if row_response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                row_response
            } else if node.node_type == models::enums::NodeType::Query {
                // --- Premium interactive Saved Query row (with hover, active, and instant click) ---
                let is_dark = ui.visuals().dark_mode;
                let available_width = ui.available_width();
                let body_h = ui.text_style_height(&egui::TextStyle::Body);
                let item_h = body_h + 8.0;

                let (rect, row_response) = ui
                    .allocate_exact_size(egui::vec2(available_width, item_h), egui::Sense::click());

                if ui.is_rect_visible(rect) {
                    let hovered = row_response.hovered();
                    let active = row_response.is_pointer_button_down_on();

                    // Background highlight on hover / click
                    if active {
                        let active_bg = if is_dark {
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 18)
                        };
                        ui.painter().rect_filled(rect, 3.0, active_bg);
                    } else if hovered {
                        let hover_bg = if is_dark {
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 10)
                        };
                        ui.painter().rect_filled(rect, 3.0, hover_bg);

                        // Subtle left accent bar (2px)
                        let accent_color = super::style::theme_accent(ui.ctx());
                        let bar_rect = egui::Rect::from_min_size(
                            egui::pos2(rect.left(), rect.top() + 2.0),
                            egui::vec2(2.0, rect.height() - 4.0),
                        );
                        ui.painter().rect_filled(bar_rect, 1.0, accent_color);
                    }

                    // Spacer (16px) for triangle alignment + Search icon + Query name
                    let text_color = if hovered || active {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().text_color()
                    };

                    let icon = egui_icons::icons::ICON_SEARCH.codepoint;
                    let icon_color = if hovered || active {
                        super::style::theme_accent(ui.ctx())
                    } else {
                        super::style::theme_muted_text(ui.ctx())
                    };

                    // Draw icon (at x = left + 18.0)
                    let icon_pos = egui::pos2(rect.left() + 18.0, rect.center().y);
                    ui.painter().text(
                        icon_pos,
                        egui::Align2::LEFT_CENTER,
                        icon,
                        egui::FontId::proportional(12.0),
                        icon_color,
                    );

                    // Draw file name (at x = left + 34.0)
                    let text_pos = egui::pos2(rect.left() + 34.0, rect.center().y - 7.0);
                    let max_text_width = (rect.right() - text_pos.x - 4.0).max(10.0);
                    let galley = ui.painter().layout_no_wrap(
                        node.name.clone(),
                        egui::FontId::proportional(13.0),
                        text_color,
                    );
                    let clip_rect = egui::Rect::from_min_size(
                        egui::pos2(text_pos.x, rect.top()),
                        egui::vec2(max_text_width, rect.height()),
                    );
                    ui.painter()
                        .with_clip_rect(clip_rect)
                        .galley(text_pos, galley, text_color);
                }

                if row_response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if row_response.hovered() || row_response.clicked() {
                    ui.ctx().request_repaint();
                }

                row_response
            } else {
                // For all other node types, use horizontal layout with icons.
                // Add a spacer equal to the triangle width so leaf rows align with expandable rows (left-aligned look).
                let inner_resp = ui.horizontal(|ui| {
                    // Reserve space equal to triangle toggle width (16px) for alignment
                    let _sp = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());

                    let icon = match node.node_type {
                        models::enums::NodeType::Database => {
                            egui_icons::icons::MDI_DATABASE.codepoint
                        }
                        models::enums::NodeType::Table => egui_icons::icons::MDI_TABLE.codepoint,
                        models::enums::NodeType::Column => {
                            egui_icons::icons::ICON_VIEW_COLUMN.codepoint
                        }
                        models::enums::NodeType::Query => egui_icons::icons::ICON_SEARCH.codepoint,
                        models::enums::NodeType::Connection => {
                            egui_icons::icons::ICON_LINK.codepoint
                        }
                        models::enums::NodeType::DatabasesFolder => {
                            egui_icons::icons::ICON_FOLDER.codepoint
                        }
                        models::enums::NodeType::TablesFolder => {
                            egui_icons::icons::MDI_TABLE.codepoint
                        }
                        models::enums::NodeType::ViewsFolder => {
                            egui_icons::icons::ICON_VISIBILITY.codepoint
                        }
                        models::enums::NodeType::StoredProceduresFolder => {
                            egui_icons::icons::MDI_PACKAGE_VARIANT.codepoint
                        }
                        models::enums::NodeType::UserFunctionsFolder => {
                            egui_icons::icons::MDI_FUNCTION.codepoint
                        }
                        models::enums::NodeType::TriggersFolder => {
                            egui_icons::icons::ICON_BOLT.codepoint
                        }
                        models::enums::NodeType::EventsFolder => {
                            egui_icons::icons::ICON_EVENT.codepoint
                        }
                        models::enums::NodeType::DBAViewsFolder => {
                            egui_icons::icons::ICON_SHIELD.codepoint
                        }
                        models::enums::NodeType::UsersFolder => {
                            egui_icons::icons::ICON_GROUP.codepoint
                        }
                        models::enums::NodeType::PrivilegesFolder => {
                            egui_icons::icons::ICON_LOCK.codepoint
                        }
                        models::enums::NodeType::ProcessesFolder => {
                            egui_icons::icons::ICON_BOLT.codepoint
                        }
                        models::enums::NodeType::StatusFolder => {
                            egui_icons::icons::ICON_BAR_CHART.codepoint
                        }
                        models::enums::NodeType::BlockedQueriesFolder => {
                            egui_icons::icons::ICON_BLOCK.codepoint
                        }
                        models::enums::NodeType::ReplicationStatusFolder => {
                            egui_icons::icons::ICON_SYNC.codepoint
                        }
                        models::enums::NodeType::MasterStatusFolder => {
                            egui_icons::icons::ICON_STAR.codepoint
                        }
                        models::enums::NodeType::View => {
                            egui_icons::icons::ICON_VISIBILITY.codepoint
                        }
                        models::enums::NodeType::StoredProcedure => {
                            egui_icons::icons::MDI_PACKAGE_VARIANT.codepoint
                        }
                        models::enums::NodeType::UserFunction => {
                            egui_icons::icons::MDI_FUNCTION.codepoint
                        }
                        models::enums::NodeType::Trigger => egui_icons::icons::ICON_BOLT.codepoint,
                        models::enums::NodeType::Event => egui_icons::icons::ICON_EVENT.codepoint,
                        models::enums::NodeType::MaterializedViewsFolder
                        | models::enums::NodeType::MaterializedView => {
                            egui_icons::icons::ICON_VISIBILITY.codepoint
                        }
                        models::enums::NodeType::TypesFolder
                        | models::enums::NodeType::UserType => {
                            egui_icons::icons::ICON_TAG.codepoint
                        }
                        models::enums::NodeType::MySQLFolder
                        | models::enums::NodeType::PostgreSQLFolder
                        | models::enums::NodeType::SQLiteFolder
                        | models::enums::NodeType::RedisFolder
                        | models::enums::NodeType::MongoDBFolder
                        | models::enums::NodeType::MsSQLFolder => {
                            egui_icons::icons::ICON_FOLDER.codepoint
                        }
                        models::enums::NodeType::CustomFolder
                        | models::enums::NodeType::TableGroupFolder => {
                            egui_icons::icons::ICON_FOLDER.codepoint
                        }
                        models::enums::NodeType::QueryFolder => {
                            egui_icons::icons::ICON_FOLDER.codepoint
                        }
                        models::enums::NodeType::HistoryDateFolder => "",
                        models::enums::NodeType::ColumnsFolder => {
                            egui_icons::icons::ICON_VIEW_COLUMN.codepoint
                        }
                        models::enums::NodeType::IndexesFolder => {
                            egui_icons::icons::ICON_TAG.codepoint
                        }
                        models::enums::NodeType::PrimaryKeysFolder => {
                            egui_icons::icons::ICON_KEY.codepoint
                        }
                        models::enums::NodeType::PartitionsFolder => {
                            egui_icons::icons::ICON_BAR_CHART.codepoint
                        }
                        models::enums::NodeType::Index => egui_icons::icons::ICON_TAG.codepoint,
                        _ => egui_icons::icons::ICON_DESCRIPTION.codepoint,
                    };

                    let is_dark = ui.visuals().dark_mode;
                    let (icon_color, text_color) =
                        super::style::sidebar_node_colors(&node.node_type, is_dark);

                    let mut job = egui::text::LayoutJob::default();
                    if !icon.is_empty() {
                        job.append(
                            icon,
                            0.0,
                            egui::TextFormat {
                                color: icon_color,
                                font_id: egui::FontId::proportional(13.0),
                                ..Default::default()
                            },
                        );
                        job.append(
                            &format!(" {}", node.name),
                            0.0,
                            egui::TextFormat {
                                color: text_color,
                                font_id: egui::FontId::proportional(13.0),
                                ..Default::default()
                            },
                        );
                    } else {
                        job.append(
                            &node.name,
                            0.0,
                            egui::TextFormat {
                                color: text_color,
                                font_id: egui::FontId::proportional(13.0),
                                ..Default::default()
                            },
                        );
                    }

                    // Use left-aligned label without forcing a full-row size to avoid centered look.
                    ui.add(
                        egui::Label::new(job)
                            .selectable(false)
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                });
                let resp = inner_resp.inner;
                let row_rect = inner_resp.response.rect;

                if resp.hovered() || resp.is_pointer_button_down_on() {
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let is_dark = ui.visuals().dark_mode;
                    let is_active = resp.is_pointer_button_down_on();
                    let bg = if is_active {
                        if is_dark {
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 18)
                        }
                    } else {
                        if is_dark {
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 10)
                        }
                    };
                    let accent_color = super::style::theme_accent(ui.ctx());
                    let bar_rect = egui::Rect::from_min_size(
                        egui::pos2(row_rect.left(), row_rect.top() + 2.0),
                        egui::vec2(2.0, row_rect.height() - 4.0),
                    );
                    ui.painter().rect_filled(row_rect, 3.0, bg);
                    ui.painter().rect_filled(bar_rect, 1.0, accent_color);
                    ui.ctx().request_repaint();
                }
                resp
            };

            let activated = response.clicked();

            if activated {
                debug!(
                    "🎯 CLICK DETECTED! Node type: {:?}, Name: {}",
                    node.node_type, node.name
                );
                // Handle node selection
                match node.node_type {
                    models::enums::NodeType::Table | models::enums::NodeType::View => {
                        // Don't modify current editor_text, we'll create a new tab
                        // Just trigger table data loading
                        if let Some(conn_id) = node.connection_id {
                            let actual_table_name =
                                node.table_name.as_ref().unwrap_or(&node.name).clone();
                            table_click_request = Some((
                                conn_id,
                                actual_table_name,
                                node.node_type.clone(),
                                node.database_name.clone(),
                            ));
                        }
                    }
                    // DBA quick views: emit a click request to be handled by parent (needs self)
                    // Unified View Processing (DBA Views + Custom Views)
                    models::enums::NodeType::UsersFolder
                    | models::enums::NodeType::PrivilegesFolder
                    | models::enums::NodeType::ProcessesFolder
                    | models::enums::NodeType::StatusFolder
                    | models::enums::NodeType::BlockedQueriesFolder
                    | models::enums::NodeType::ReplicationStatusFolder
                    | models::enums::NodeType::MasterStatusFolder
                    | models::enums::NodeType::MetricsUserActiveFolder
                    | models::enums::NodeType::CustomView => {
                        debug!("👁️ View clicked: {}", node.name);
                        if let Some(query) = &node.query {
                            // Use the robust execution path
                            if let Some(conn_id) = node.connection_id {
                                custom_view_click_request =
                                    Some((conn_id, node.name.clone(), query.clone()));
                            }
                        }
                    }
                    models::enums::NodeType::Query => {
                        // Load query file content
                        debug!("🔍 Query node clicked: {}", node.name);
                        if let Some(file_path) = &node.file_path {
                            debug!("📁 File path: {}", file_path);
                            if let Ok(content) = std::fs::read_to_string(file_path) {
                                debug!(
                                    "✅ File read successfully, content length: {}",
                                    content.len()
                                );
                                // Don't modify editor_text directly, let open_query_file handle it
                                query_file_to_open =
                                    Some((node.name.clone(), content, file_path.clone()));
                            } else {
                                debug!("❌ Failed to read file: {}", file_path);
                                // Handle read error case
                                query_file_to_open = Some((
                                    node.name.clone(),
                                    format!("-- Failed to load query file: {}", node.name),
                                    file_path.clone(),
                                ));
                            }
                        } else {
                            debug!("❌ No file path for query node: {}", node.name);
                            // Handle missing file path case - create a placeholder query
                            let placeholder_content =
                                format!("-- {}\nSELECT * FROM table_name;", node.name);
                            // For files without path, we'll create a new unsaved tab
                            query_file_to_open =
                                Some((node.name.clone(), placeholder_content, String::new()));
                        }
                    }
                    models::enums::NodeType::QueryHistItem => {
                        debug!("🖱️ QueryHistItem clicked: {}", node.name);
                        // For history items, create a new tab with the original query
                        if let Some(data) = &node.file_path {
                            // Parse connection name, timestamp, and query from the stored data
                            // Format: "connection_name||executed_at||original_query"
                            if let Some((_connection_name, rest)) = data.split_once("||") {
                                let (executed_at, original_query) =
                                    rest.split_once("||").unwrap_or(("", rest));
                                // Build compact tab title: Hist-YYMMDD HH:MM:SS
                                let tab_title = {
                                    // executed_at is e.g. "2026-03-11 11:45:56" or "2026-03-11T11:45:56"
                                    let ts = executed_at.trim();
                                    let yy = ts.get(2..4).unwrap_or("");
                                    let mm = ts.get(5..7).unwrap_or("");
                                    let dd = ts.get(8..10).unwrap_or("");
                                    let time_part =
                                        ts.get(11..19).or_else(|| ts.get(11..)).unwrap_or("");
                                    if !yy.is_empty() && !time_part.is_empty() {
                                        format!("Hist-{}{}{} {}", yy, mm, dd, time_part)
                                    } else {
                                        "Hist".to_string()
                                    }
                                };
                                // Collect to be handled by parent (render_tree) -> will create a NEW TAB
                                debug!(
                                    "📝 Setting query_file_to_open (history): title='{}', query_len={}",
                                    tab_title,
                                    original_query.len()
                                );
                                // Pass the original data in the 3rd field so caller can bind connection
                                query_file_to_open =
                                    Some((tab_title, original_query.to_string(), data.clone()));
                            } else {
                                debug!("📝 Using fallback format for old history item");
                                // Fallback for old format without connection name
                                query_file_to_open =
                                    Some(("Hist".to_string(), data.clone(), String::new()));
                            }
                        } else {
                            debug!("❌ No file_path data for history item");
                            // Fallback to display name if no original query stored
                        }
                    }
                    models::enums::NodeType::StoredProcedure => {
                        if let Some(conn_id) = node.connection_id {
                            stored_procedure_click_request =
                                Some((conn_id, node.database_name.clone(), node.name.clone()));
                        }
                    }
                    // Klik routine/objek lain membuka source-nya di tab baru.
                    models::enums::NodeType::UserFunction
                    | models::enums::NodeType::Trigger
                    | models::enums::NodeType::Event
                    | models::enums::NodeType::MaterializedView
                    | models::enums::NodeType::UserType => {
                        super::schema_menus::queue_view_source(ui.ctx(), node);
                    }
                    _ => {}
                }
            }

            // Context menu untuk routine, trigger, event, materialized view, dan tipe.
            if matches!(
                node.node_type,
                models::enums::NodeType::StoredProcedure
                    | models::enums::NodeType::UserFunction
                    | models::enums::NodeType::Trigger
                    | models::enums::NodeType::Event
                    | models::enums::NodeType::MaterializedView
                    | models::enums::NodeType::UserType
            ) {
                response.context_menu(|ui| {
                    if node.node_type == models::enums::NodeType::MaterializedView
                        && ui
                            .button(format!(
                                "{} View Data",
                                egui_icons::icons::ICON_TABLE.codepoint
                            ))
                            .clicked()
                    {
                        if let Some(conn_id) = node.connection_id {
                            let name = node.table_name.as_ref().unwrap_or(&node.name).clone();
                            table_click_request = Some((
                                conn_id,
                                name,
                                models::enums::NodeType::View,
                                node.database_name.clone(),
                            ));
                        }
                        ui.close();
                    }
                    super::schema_menus::object_node_menu_items(
                        ui,
                        node,
                        node.connection_id
                            .and_then(|id| params.connection_types.get(&id)),
                    );
                });
            }

            // Add context menu for query nodes
            if node.node_type == models::enums::NodeType::Query {
                response.context_menu(|ui| {
                    if ui.button("Edit Query").clicked() {
                        if let Some(file_path) = &node.file_path {
                            // Use the file path directly as context identifier
                            // Format: 20000 + simple index to differentiate from connections
                            let edit_id = 20000 + (file_path.len() as i64 % 1000); // Simple deterministic ID
                            context_menu_request = Some(edit_id);
                        }
                        ui.close();
                    }

                    if ui.button("Move to Folder").clicked() {
                        if let Some(file_path) = &node.file_path {
                            // Use a different ID range for move operations
                            let move_id = 40000 + (file_path.len() as i64 % 1000);
                            context_menu_request = Some(move_id);
                        }
                        ui.close();
                    }

                    if ui.button("Remove Query").clicked() {
                        if let Some(file_path) = &node.file_path {
                            // Use the file path directly as context identifier
                            // Format: -20000 - simple index to differentiate from connections
                            let remove_id = -20000 - (file_path.len() as i64 % 1000); // Simple deterministic ID
                            context_menu_request = Some(remove_id);
                        }
                        ui.close();
                    }
                });
            }

            // Add context menu for history items
            if node.node_type == models::enums::NodeType::QueryHistItem {
                response.context_menu(|ui| {
                    if ui
                        .button(format!(
                            "{} Copy Query",
                            egui_icons::icons::ICON_CONTENT_COPY.codepoint
                        ))
                        .clicked()
                    {
                        if let Some(data) = &node.file_path {
                            if let Some((_connection_name, original_query)) = data.split_once("||")
                            {
                                ui.ctx().copy_text(original_query.to_string());
                            } else {
                                ui.ctx().copy_text(data.clone());
                            }
                        }
                        ui.close();
                    }

                    if ui
                        .button(format!(
                            "{} Execute Query",
                            egui_icons::icons::ICON_PLAY_ARROW.codepoint
                        ))
                        .clicked()
                    {
                        if let Some(data) = &node.file_path {
                            if let Some((_connection_name, original_query)) = data.split_once("||")
                            {
                                editor.set_text(original_query.to_string());
                            } else {
                                editor.set_text(data.clone());
                            }
                            editor.mark_text_modified();
                            // This will trigger the execution flow when the context menu closes
                        }
                        ui.close();
                    }

                    if ui
                        .button(format!(
                            "{} Auto Refresh Execute",
                            egui_icons::icons::ICON_REFRESH.codepoint
                        ))
                        .clicked()
                    {
                        if let Some(data) = &node.file_path {
                            if let Some((_connection_name, original_query)) = data.split_once("||")
                            {
                                editor.set_text(original_query.to_string());
                            } else {
                                editor.set_text(data.clone());
                            }
                            editor.mark_text_modified();
                            // Store query + connection for auto refresh; central UI will read these fields
                            if let Some(conn_id) = node.connection_id {
                                let query_text = editor.text_snapshot();
                                ui.ctx().data_mut(|data| {
                                    data.insert_persisted(
                                        egui::Id::new("auto_refresh_request_conn_id"),
                                        conn_id,
                                    );
                                    data.insert_persisted(
                                        egui::Id::new("auto_refresh_request_query"),
                                        query_text,
                                    );
                                });
                            }
                        }
                        ui.close();
                    }
                });
            }

            // Add context menu for DBA Views and Custom View items
            let is_dba_item = matches!(
                node.node_type,
                models::enums::NodeType::UsersFolder
                    | models::enums::NodeType::PrivilegesFolder
                    | models::enums::NodeType::ProcessesFolder
                    | models::enums::NodeType::StatusFolder
                    | models::enums::NodeType::BlockedQueriesFolder
                    | models::enums::NodeType::ReplicationStatusFolder
                    | models::enums::NodeType::MasterStatusFolder
                    | models::enums::NodeType::MetricsUserActiveFolder
                    | models::enums::NodeType::CustomView
            );

            if is_dba_item {
                response.context_menu(|ui| {
                    if let Some(conn_id) = node.connection_id {
                        if ui
                            .button(format!(
                                "{} Open View / Interactive Tab",
                                egui_icons::icons::ICON_BOLT.codepoint
                            ))
                            .clicked()
                        {
                            match node.node_type {
                                models::enums::NodeType::ProcessesFolder => {
                                    dba_click_request =
                                        Some((conn_id, models::enums::NodeType::ProcessesFolder));
                                }
                                models::enums::NodeType::BlockedQueriesFolder => {
                                    dba_click_request = Some((
                                        conn_id,
                                        models::enums::NodeType::BlockedQueriesFolder,
                                    ));
                                }
                                models::enums::NodeType::UsersFolder => {
                                    dba_click_request =
                                        Some((conn_id, models::enums::NodeType::UsersFolder));
                                }
                                models::enums::NodeType::PrivilegesFolder => {
                                    dba_click_request =
                                        Some((conn_id, models::enums::NodeType::PrivilegesFolder));
                                }
                                _ => {
                                    if let Some(query) = &node.query {
                                        custom_view_click_request =
                                            Some((conn_id, node.name.clone(), query.clone()));
                                    }
                                }
                            }
                            ui.close();
                        }

                        if let Some(query) = &node.query {
                            if ui
                                .button(format!(
                                    "{} Open as SQL Editor Tab",
                                    egui_icons::icons::ICON_EDIT_NOTE.codepoint
                                ))
                                .clicked()
                            {
                                ui.ctx().data_mut(|d| {
                                    d.insert_temp(
                                        egui::Id::new("open_dba_sql_tab_req"),
                                        (conn_id, node.name.clone(), query.clone()),
                                    );
                                });
                                ui.close();
                            }

                            if ui
                                .button(format!(
                                    "{} Copy SQL Query",
                                    egui_icons::icons::ICON_CONTENT_COPY.codepoint
                                ))
                                .clicked()
                            {
                                ui.ctx().copy_text(query.clone());
                                ui.close();
                            }
                        }

                        if node.node_type == models::enums::NodeType::CustomView {
                            ui.separator();
                            if let Some(query) = &node.query {
                                if ui
                                    .button(format!(
                                        "{} Edit View",
                                        egui_icons::icons::ICON_EDIT.codepoint
                                    ))
                                    .clicked()
                                {
                                    edit_custom_view_request =
                                        Some((conn_id, node.name.clone(), query.clone()));
                                    ui.close();
                                }
                            }
                            if ui
                                .button(format!(
                                    "{} Delete View",
                                    egui_icons::icons::ICON_DELETE.codepoint
                                ))
                                .clicked()
                            {
                                delete_custom_view_request = Some((conn_id, node.name.clone()));
                                ui.close();
                            }
                        }
                    }
                });
            }

            // Add context menu for Index nodes (non-expandable branch)
            if node.node_type == models::enums::NodeType::Index {
                response.context_menu(|ui| {
                    if ui
                        .button(format!(
                            "{} Edit Index",
                            egui_icons::icons::ICON_EDIT.codepoint
                        ))
                        .clicked()
                    {
                        if let Some(conn_id) = node.connection_id {
                            index_click_request = Some((
                                conn_id,
                                node.name.clone(),
                                node.database_name.clone(),
                                node.table_name.clone(),
                            ));
                        }
                        ui.close();
                    }
                });
            }
        }

        (
            expansion_request,
            table_expansion,
            context_menu_request,
            table_click_request,
            connection_click_request,
            query_file_to_open,
            folder_name_for_removal,
            parent_folder_for_creation,
            folder_removal_mapping,
            dba_click_request,
            index_click_request,
            create_index_request,
            alter_table_request,
            request_add_replication_dialog,
            drop_collection_request,
            drop_table_request,
            create_table_request,
            stored_procedure_click_request,
            generate_ddl_request,
            open_diagram_request,
            request_add_view_dialog,
            custom_view_click_request,
            delete_custom_view_request,
            edit_custom_view_request,
            csv_import_request,
            copy_ddl_request,
            schema_compare_request,
            backup_request,
            restore_request,
            copy_database_request,
            drop_database_request,
        )
    }

    pub fn sanitize_display_table_name(display: &str) -> String {
        // Remove leading known emoji + whitespace
        let mut s = display.trim_start();
        for prefix in ["📋", "📁", "🔧", "🗄", "•", "#", "📑"] {
            // extend as needed
            if s.starts_with(prefix) {
                s = s[prefix.len()..].trim_start();
            }
        }
        // Truncate at first " (" which denotes annotations like "(table name match)" or column counts
        if let Some(pos) = s.find(" (") {
            s[..pos].trim().to_string()
        } else {
            s.to_string()
        }
    }

    /// Daftar tabel/view berbintang di atas pohon koneksi. Klik membuka datanya
    /// lewat jalur Quick Open, jadi query per engine sama persis.
    fn render_favorites_section(&mut self, ui: &mut egui::Ui) {
        let favorites: Vec<crate::favorites::Favorite> = crate::favorites::all()
            .into_iter()
            .filter(|f| {
                self.connections
                    .iter()
                    .any(|c| c.id == Some(f.connection_id))
            })
            .collect();
        if favorites.is_empty() {
            return;
        }
        let mut open: Option<crate::favorites::Favorite> = None;
        let mut remove: Option<crate::favorites::Favorite> = None;
        egui::CollapsingHeader::new(format!(
            "{} Favorites",
            egui_icons::icons::ICON_STAR.codepoint
        ))
        .id_salt("sidebar_favorites")
        .default_open(true)
        .show(ui, |ui| {
            for fav in &favorites {
                let conn_name = self
                    .connections
                    .iter()
                    .find(|c| c.id == Some(fav.connection_id))
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                let icon = match fav.kind {
                    crate::favorites::FavoriteKind::Table => egui_icons::icons::ICON_TABLE_CHART,
                    crate::favorites::FavoriteKind::View => egui_icons::icons::ICON_VISIBILITY,
                };
                let location = match &fav.database {
                    Some(db) if !db.is_empty() => format!("{conn_name} / {db}"),
                    _ => conn_name,
                };
                let resp = ui
                    .add(egui::Button::new(format!("{} {}", icon.codepoint, fav.name)).frame(false))
                    .on_hover_text(location);
                if resp.clicked() {
                    open = Some(fav.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button("Remove from Favorites").clicked() {
                        remove = Some(fav.clone());
                        ui.close();
                    }
                });
            }
        });
        if let Some(fav) = remove
            && let Err(e) = crate::favorites::toggle(fav)
        {
            self.toasts.error(format!("Could not save favorites: {e}"));
        }
        if let Some(fav) = open {
            let kind = match fav.kind {
                crate::favorites::FavoriteKind::Table => crate::quick_open::QuickOpenKind::Table,
                crate::favorites::FavoriteKind::View => crate::quick_open::QuickOpenKind::View,
            };
            let item = crate::quick_open::QuickOpenItem {
                id: format!("favorite:{}:{}", fav.connection_id, fav.name),
                title: fav.name.clone(),
                subtitle: String::new(),
                title_lower: fav.name.to_lowercase(),
                subtitle_lower: String::new(),
                kind,
                connection_id: Some(fav.connection_id),
                connection_name: None,
                database_name: fav.database.clone(),
                table_name: Some(fav.name.clone()),
                file_path: None,
                sql_content: None,
                shortcut: None,
                request_id: None,
            };
            crate::quick_open::execute_quick_open_item(self, &item);
        }
    }

    pub fn render_tree_for_database_section(&mut self, ui: &mut egui::Ui) {
        // Use search results if search is active, otherwise use normal tree
        if self.show_search_results && !self.database_search_text.trim().is_empty() {
            // Show search results
            let mut filtered_tree = std::mem::take(&mut self.filtered_items_tree);
            let _ = self.render_tree(ui, &mut filtered_tree, true);
            self.filtered_items_tree = filtered_tree;
        } else {
            self.render_favorites_section(ui);
            // Show normal tree
            // Use slice to avoid borrowing issues
            let items_tree = std::mem::take(&mut self.items_tree);
            // Filter "Show only this project": root lain disembunyikan lalu
            // digabung lagi dengan urutan semula.
            let (mut items_tree, hidden_roots) =
                crate::window_egui::project_ui::split_connection_roots(self, items_tree);

            let query_files_to_open = self.render_tree(ui, &mut items_tree, false);
            let items_tree = crate::window_egui::project_ui::merge_roots(items_tree, hidden_roots);

            for (filename, content, file_path, context_connection_id) in query_files_to_open {
                if file_path.is_empty() {
                    // Custom View or similar: Use the context connection ID if available
                    let _ = crate::editor::create_new_tab_with_connection_and_database(
                        self,
                        filename,
                        content,
                        context_connection_id,
                        None, // Database name is usually baked into the query or will be selected
                    );

                    // Auto-execute if it's a Custom View (implied by having a connection ID context)
                    if context_connection_id.is_some()
                        && let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                    {
                        tab.should_run_on_open = true;
                    }
                } else if let Err(err) = crate::sidebar_query::open_query_file(self, &file_path) {
                    log::error!("Failed to open query file: {}", err);
                }
            }

            // Check if tree was refreshed inside render_tree
            if self.items_tree.is_empty() {
                // Tree was not refreshed, restore the modified tree
                self.items_tree = items_tree;
            } else {
                // Tree was refreshed inside render_tree, keep the new tree
                debug!("Tree was refreshed inside render_tree, keeping the new tree");
            }
        }
    }
}

const ENV_REQUEST_ID: &str = "conn_set_environment";
const ENV_SNAPSHOT_ID: &str = "conn_environment_snapshot";
const SAFETY_REQUEST_ID: &str = "conn_set_safety_mode";
const SAFETY_SNAPSHOT_ID: &str = "conn_safety_snapshot";
const SSH_FILES_REQUEST_ID: &str = "conn_browse_files_ssh";
const SSH_FILES_SNAPSHOT_ID: &str = "conn_ssh_files_snapshot";

/// Item "Browse Files over SSH" untuk koneksi yang punya host SSH; aksinya
/// dijalankan di frame yang sama lewat data temp egui (seperti Environment).
fn render_ssh_files_item(ui: &mut egui::Ui, conn_id: i64) {
    let has_ssh = ui.ctx().data(|d| {
        d.get_temp::<std::collections::HashSet<i64>>(egui::Id::new(SSH_FILES_SNAPSHOT_ID))
            .is_some_and(|s| s.contains(&conn_id))
    });
    if has_ssh
        && ui
            .button(format!(
                "{} Browse Files over SSH",
                egui_icons::icons::ICON_FOLDER_OPEN.codepoint
            ))
            .clicked()
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(SSH_FILES_REQUEST_ID), conn_id));
        ui.close();
    }
}

/// Submenu "Safety" di menu konteks koneksi: Standard / Confirm all writes /
/// Read-only, atau kembali ke default (Production = Confirm all writes).
fn render_safety_menu(ui: &mut egui::Ui, conn_id: i64) {
    use crate::connection_safety::SafetyMode;
    use egui_icons::icons::ICON_SHIELD;

    let current: Option<(&'static str, bool)> = ui.ctx().data(|d| {
        d.get_temp::<std::collections::HashMap<i64, (&'static str, bool)>>(egui::Id::new(
            SAFETY_SNAPSHOT_ID,
        ))
        .and_then(|m| m.get(&conn_id).copied())
    });
    let (current_key, explicit) = current.unwrap_or(("standard", false));
    ui.menu_button(format!("{} Safety", ICON_SHIELD.codepoint), |ui| {
        let mut choice: Option<String> = None;
        if ui
            .radio(!explicit, "Default")
            .on_hover_text("Standard, or Confirm all writes for Production connections")
            .clicked()
        {
            choice = Some(String::new());
        }
        for mode in SafetyMode::ALL {
            if ui
                .radio(explicit && current_key == mode.key(), mode.label())
                .on_hover_text(mode.description())
                .clicked()
            {
                choice = Some(mode.key().to_string());
            }
        }
        if let Some(key) = choice {
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new(SAFETY_REQUEST_ID), (conn_id, key)));
            ui.close();
        }
    });
}

/// Submenu "Environment" di menu konteks koneksi. Pilihan dikirim lewat data
/// temp egui karena renderer pohon tidak memegang `&mut Tabular`.
fn render_environment_menu(ui: &mut egui::Ui, conn_id: i64) {
    use crate::connection_env::Environment;
    use crate::i18n::tr;
    use egui_icons::icons::{ICON_CIRCLE, ICON_PALETTE};

    let current: Option<&'static str> = ui.ctx().data(|d| {
        d.get_temp::<std::collections::HashMap<i64, &'static str>>(egui::Id::new(ENV_SNAPSHOT_ID))
            .and_then(|m| m.get(&conn_id).copied())
    });
    let title = format!("{} {}", ICON_PALETTE.codepoint, tr("Environment"));
    ui.menu_button(title, |ui| {
        let mut choice: Option<String> = None;
        if ui.radio(current.is_none(), tr("None")).clicked() {
            choice = Some(String::new());
        }
        for env in Environment::ALL {
            let label = egui::RichText::new(format!("{} {}", ICON_CIRCLE.codepoint, env.label()))
                .color(env.color());
            if ui.radio(current == Some(env.key()), label).clicked() {
                choice = Some(env.key().to_string());
            }
        }
        if let Some(key) = choice {
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new(ENV_REQUEST_ID), (conn_id, key)));
            ui.close();
        }
    });
}
