use crate::{cache_data, data_table, directory, editor, models, sidebar_query};
use log::debug;

/// Diagnostic logger for the auto-sync feature. Uses log::debug! for zero overhead when disabled.
pub(crate) fn autosync_log(msg: &str) {
    log::debug!("[AUTOSYNC] {}", msg);
}

impl super::Tabular {
    pub fn handle_alter_table_request(
        &mut self,
        connection_id: i64,
        database_name: Option<String>,
        table_name: String,
    ) {
        debug!(
            "🔍 handle_alter_table_request called with connection_id: {}, table: {}",
            connection_id, table_name
        );

        let connection = match self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .cloned()
        {
            Some(conn) => conn,
            None => {
                debug!("❌ Connection with ID {} not found", connection_id);
                return;
            }
        };

        let resolved_db = database_name
            .filter(|db| !db.trim().is_empty())
            .or_else(|| {
                let default_db = connection.database.trim();
                if default_db.is_empty() {
                    None
                } else {
                    Some(connection.database.clone())
                }
            });

        let table_title = format!("Table: {}", table_name);
        let matches_target = |tab: &crate::ui_models::QueryTab| {
            tab.title == table_title
                && tab.connection_id == Some(connection_id)
                && match (&resolved_db, &tab.database_name) {
                    (Some(expected), Some(existing)) => expected == existing,
                    (Some(_), None) => false,
                    _ => true,
                }
        };

        if let Some((existing_index, _)) = self
            .query_tabs
            .iter()
            .enumerate()
            .find(|(_, tab)| matches_target(tab))
        {
            if existing_index != self.active_tab_index {
                editor::switch_to_tab(self, existing_index);
            }
        } else {
            editor::create_new_tab_with_connection_and_database(
                self,
                table_title.clone(),
                String::new(),
                Some(connection_id),
                resolved_db.clone(),
            );
        }

        self.current_connection_id = Some(connection_id);
        // Tab tabel yang sedang menampilkan result pinned kembali ke live view-nya.
        super::result_tabs::return_to_live_view(self);
        self.is_table_browse_mode = true;

        let caption = resolved_db
            .as_ref()
            .map(|db| format!("Table: {} (Database: {})", table_name, db))
            .unwrap_or_else(|| format!("Table: {}", table_name));

        self.current_table_name = caption.clone();
        self.table_bottom_view = models::structs::TableBottomView::Structure;
        self.structure_sub_view = models::structs::StructureSubView::Columns;
        self.last_structure_target = None;
        self.request_structure_refresh = false;

        if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
            active_tab.title = table_title;
            active_tab.connection_id = Some(connection_id);
            if resolved_db.is_some() {
                active_tab.database_name = resolved_db.clone();
            }
            active_tab.is_table_browse_mode = true;
            active_tab.result_table_name = caption.clone();
        }

        data_table::load_structure_info_for_current_table(self);
    }
    pub fn handle_create_folder_in_folder_request(&mut self, _hash: i64) {
        debug!(
            "🔍 handle_create_folder_in_folder_request called with hash: {}",
            _hash
        );
        // Parent folder should already be set when context menu was clicked
        if self.parent_folder_for_creation.is_some() {
            // Show the create folder dialog
            self.show_create_folder_dialog = true;
        } else {
            debug!("❌ No parent folder set for creation! This should not happen.");
            self.toasts
                .error("No parent folder selected for creation".to_string());
        }
    }
    pub fn handle_remove_folder_request(&mut self, hash: i64) {
        // Look up the folder path using the hash
        if let Some(folder_relative_path) = self.folder_removal_map.get(&hash).cloned() {
            let query_dir = directory::get_query_dir();
            let folder_path = query_dir.join(&folder_relative_path);

            if folder_path.exists() && folder_path.is_dir() {
                // Check if folder is empty (recursively)
                let is_empty = Self::is_directory_empty(&folder_path);

                if is_empty {
                    // Remove empty folder
                    match std::fs::remove_dir(&folder_path) {
                        Ok(()) => {
                            // Refresh the queries tree
                            sidebar_query::load_queries_from_directory(self);
                            // Force UI refresh
                            self.needs_refresh = true;
                        }
                        Err(e) => {
                            debug!("❌ Failed to remove folder: {}", e);
                            self.toasts.error(format!(
                                "Failed to remove folder '{}': {}",
                                folder_relative_path, e
                            ));
                        }
                    }
                } else {
                    // Offer option to remove folder and all contents
                    self.toasts.error(format!(
                        "Folder '{}' is not empty.\n\nWould you like to remove it and all its contents?",
                        folder_relative_path
                    ));
                    debug!(
                        "❌ Cannot remove non-empty folder: {}",
                        folder_relative_path
                    );
                }
            } else {
                self.toasts
                    .error(format!("Folder '{}' does not exist", folder_relative_path));
                debug!("❌ Folder does not exist: {}", folder_relative_path);
            }

            // Remove the mapping after processing
            self.folder_removal_map.remove(&hash);
        } else {
            debug!("❌ No folder path found for hash: {}", hash);
            debug!("❌ Available mappings: {:?}", self.folder_removal_map);
            // Fallback to the old method
            if let Some(folder_relative_path) = &self.selected_folder_for_removal {
                let query_dir = directory::get_query_dir();
                let folder_path = query_dir.join(folder_relative_path);

                if folder_path.exists() && folder_path.is_dir() {
                    let is_empty = Self::is_directory_empty(&folder_path);

                    if is_empty {
                        match std::fs::remove_dir(&folder_path) {
                            Ok(()) => {
                                sidebar_query::load_queries_from_directory(self);
                                self.needs_refresh = true;
                            }
                            Err(e) => {
                                debug!("❌ Failed to remove folder: {}", e);
                                self.toasts.error(format!(
                                    "Failed to remove folder '{}': {}",
                                    folder_relative_path, e
                                ));
                            }
                        }
                    } else {
                        self.toasts.error(format!(
                            "Folder '{}' is not empty.\n\nWould you like to remove it and all its contents?",
                            folder_relative_path
                        ));
                        debug!(
                            "❌ Cannot remove non-empty folder: {}",
                            folder_relative_path
                        );
                    }
                } else {
                    self.toasts
                        .error(format!("Folder '{}' does not exist", folder_relative_path));
                    debug!("❌ Folder does not exist: {}", folder_relative_path);
                }

                self.selected_folder_for_removal = None;
            } else {
                debug!("❌ No folder selected for removal in fallback either");
            }
        }
    }
    pub fn is_directory_empty(dir_path: &std::path::Path) -> bool {
        if let Ok(entries) = std::fs::read_dir(dir_path) {
            entries.count() == 0
        } else {
            false
        }
    }
    pub fn find_connection_node_recursive(
        nodes: &mut [models::structs::TreeNode],
        connection_id: i64,
    ) -> Option<&mut models::structs::TreeNode> {
        for node in nodes.iter_mut() {
            // Check if this is the connection node we're looking for
            if node.node_type == models::enums::NodeType::Connection
                && node.connection_id == Some(connection_id)
            {
                return Some(node);
            }

            // Recursively search in children
            if !node.children.is_empty()
                && let Some(found) =
                    Self::find_connection_node_recursive(&mut node.children, connection_id)
            {
                return Some(found);
            }
        }
        None
    }
    /// Check if a connection needs schema sync (e.g. at most once per 24 hours).
    pub fn should_sync_connection(&self, connection_id: i64) -> bool {
        let conn = match self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
        {
            Some(c) => c,
            None => return false,
        };

        // Skip ApiHttp connections (no database tables/schema)
        if conn.connection_type == models::enums::DatabaseType::ApiHttp {
            return false;
        }

        // Check if currently refreshing or pending pool creation
        if self.refreshing_connections.contains(&connection_id)
            || self.pending_connection_pools.contains(&connection_id)
        {
            return false;
        }

        // Jangan ulangi auto-sync untuk koneksi yang terakhir gagal dibuat pool-nya
        if self.auto_sync_disabled.contains(&connection_id) {
            return false;
        }

        // Check if connection was already synced within the last 24 hours
        if let Some(last_sync) = self.connection_last_synced.get(&connection_id) {
            let elapsed = chrono::Utc::now().signed_duration_since(*last_sync);
            if elapsed < chrono::Duration::hours(24) {
                return false;
            }
        }

        true
    }

    /// Record connection sync timestamp both in-memory and persistently in SQLite.
    pub fn record_connection_synced(&mut self, connection_id: i64) {
        let now = chrono::Utc::now();
        self.connection_last_synced.insert(connection_id, now);

        if let Some(pool) = &self.db_pool {
            let pool = pool.clone();
            let now_str = now.to_rfc3339();
            let rt = self.get_runtime();
            rt.spawn(async move {
                let _ = sqlx::query(
                    r#"INSERT INTO connection_sync_cache (connection_id, last_synced_at)
                       VALUES (?, ?)
                       ON CONFLICT(connection_id)
                       DO UPDATE SET last_synced_at = excluded.last_synced_at"#,
                )
                .bind(connection_id)
                .bind(now_str)
                .execute(pool.as_ref())
                .await;
            });
        }
    }

    /// Check if the application is idle (> 3 minutes without user activity)
    /// and trigger background schema sync for connections that haven't synced in the last 24h.
    pub fn check_idle_and_auto_sync(&mut self) {
        const IDLE_DURATION: std::time::Duration = std::time::Duration::from_secs(180); // 3 minutes
        const CHECK_THROTTLE: std::time::Duration = std::time::Duration::from_secs(15); // check every 15s when idle

        if self.last_user_interaction.elapsed() < IDLE_DURATION {
            return;
        }

        if self.last_idle_sync_check.elapsed() < CHECK_THROTTLE {
            return;
        }
        self.last_idle_sync_check = std::time::Instant::now();

        // If any connection is currently refreshing, wait for it to finish before starting another
        if !self.refreshing_connections.is_empty() {
            return;
        }

        // Find the first eligible connection that needs daily sync
        let candidate_id = self
            .connections
            .iter()
            .filter_map(|c| c.id)
            .find(|&id| self.should_sync_connection(id));

        if let Some(conn_id) = candidate_id {
            autosync_log(&format!(
                "[IDLE-SYNC] App idle for {}s. Starting background 24h table sync for connection id={}",
                self.last_user_interaction.elapsed().as_secs(),
                conn_id
            ));
            self.refreshing_connections.insert(conn_id);
            if let Some(sender) = &self.background_sender {
                if let Err(e) = sender.send(models::enums::BackgroundTask::RefreshConnection {
                    connection_id: conn_id,
                }) {
                    autosync_log(&format!(
                        "[IDLE-SYNC] Failed to queue RefreshConnection task for id={}: {}",
                        conn_id, e
                    ));
                    self.refreshing_connections.remove(&conn_id);
                }
            } else {
                self.refreshing_connections.remove(&conn_id);
            }
        }
    }

    /// Trigger a background schema-cache sync if the connection needs sync (e.g. on new connection add).
    pub fn maybe_auto_sync_connection(&mut self, connection_id: i64) {
        if !self.should_sync_connection(connection_id) {
            return;
        }
        autosync_log(&format!(
            "[AUTO-SYNC] triggering background cache sync for id={}",
            connection_id
        ));
        self.refreshing_connections.insert(connection_id);
        if let Some(sender) = &self.background_sender {
            if let Err(e) =
                sender.send(models::enums::BackgroundTask::RefreshConnection { connection_id })
            {
                autosync_log(&format!(
                    "[AUTO-SYNC] Failed to send background auto-sync task for id={}: {}",
                    connection_id, e
                ));
                self.refreshing_connections.remove(&connection_id);
            } else {
                autosync_log(&format!(
                    "[AUTO-SYNC] SUCCESSFULLY sent RefreshConnection task to background_sender for id={}",
                    connection_id
                ));
            }
        } else {
            self.refreshing_connections.remove(&connection_id);
        }
    }

    pub fn refresh_connection(&mut self, connection_id: i64) {
        log::debug!(
            "[REFRESH-CONN] manual refresh_connection started for id={}",
            connection_id
        );
        self.auto_synced_connections.remove(&connection_id);

        // Clear in-memory database cache so next load gets fresh data
        self.database_cache.remove(&connection_id);
        self.database_cache_time.remove(&connection_id);
        self.pk_columns_memo.retain(|k, _| k.0 != connection_id);
        crate::data_table::grid_state::invalidate_fk_cache(self, connection_id);

        // Mark as refreshing (shows syncing badge in UI)
        self.refreshing_connections.insert(connection_id);

        // Find the connection node in the tree (recursively) and reset its loaded state
        if let Some(conn_node) =
            Self::find_connection_node_recursive(&mut self.items_tree, connection_id)
        {
            // Save expansion state before clearing so it can be restored after refresh
            let mut expansion_state = std::collections::HashMap::new();
            Self::save_expansion_state(conn_node, &mut expansion_state);
            self.pending_expansion_restore
                .insert(connection_id, expansion_state);

            conn_node.is_loaded = false;
            // Keep current expansion state so it doesn't visually disappear; we'll repopulate on next expand
            let was_expanded = conn_node.is_expanded;
            conn_node.children.clear();
            conn_node.is_expanded = was_expanded; // preserve state
            debug!(
                "🔄 Reset (cached cleared) connection node: {} (expanded: {})",
                conn_node.name, was_expanded
            );
        } else {
            debug!(
                "⚠️ Could not locate connection node {} in primary tree; trying filtered tree / rebuild",
                connection_id
            );
            // Try filtered tree (search results)
            if let Some(conn_node) =
                Self::find_connection_node_recursive(&mut self.filtered_items_tree, connection_id)
            {
                let mut expansion_state = std::collections::HashMap::new();
                Self::save_expansion_state(conn_node, &mut expansion_state);
                self.pending_expansion_restore
                    .insert(connection_id, expansion_state);

                let was_expanded = conn_node.is_expanded;
                conn_node.children.clear();
                conn_node.is_loaded = false;
                conn_node.is_expanded = was_expanded;
                debug!(
                    "🔄 Reset connection node in filtered tree: {} (expanded: {})",
                    conn_node.name, was_expanded
                );
            } else {
                // As a last resort rebuild the whole tree then search again
                crate::sidebar_database::refresh_connections_tree(self);
                if let Some(conn_node2) =
                    Self::find_connection_node_recursive(&mut self.items_tree, connection_id)
                {
                    let mut expansion_state = std::collections::HashMap::new();
                    Self::save_expansion_state(conn_node2, &mut expansion_state);
                    self.pending_expansion_restore
                        .insert(connection_id, expansion_state);

                    let was_expanded = conn_node2.is_expanded;
                    conn_node2.children.clear();
                    conn_node2.is_loaded = false;
                    conn_node2.is_expanded = was_expanded;
                    debug!(
                        "🔄 Reset connection node after rebuild: {} (expanded: {})",
                        conn_node2.name, was_expanded
                    );
                } else {
                    debug!(
                        "❌ Still could not locate connection node {} after rebuild. Existing connection IDs: {:?}",
                        connection_id,
                        self.connections
                            .iter()
                            .filter_map(|c| c.id)
                            .collect::<Vec<_>>()
                    );
                }
            }
        }

        // Send background task instead of blocking refresh
        if let Some(sender) = &self.background_sender {
            if let Err(e) =
                sender.send(models::enums::BackgroundTask::RefreshConnection { connection_id })
            {
                debug!("Failed to send background refresh task: {}", e);
                // Fallback to synchronous refresh if background thread is not available
                self.refreshing_connections.remove(&connection_id);
                cache_data::fetch_and_cache_connection_data(self, connection_id);
            } else {
                debug!(
                    "Background refresh task sent for connection {}",
                    connection_id
                );
            }
        } else {
            // Fallback to synchronous refresh if background system is not initialized
            self.refreshing_connections.remove(&connection_id);
            cache_data::fetch_and_cache_connection_data(self, connection_id);
        }
    }

    pub fn restore_expansion_state(
        node: &mut models::structs::TreeNode,
        state_map: &std::collections::HashMap<String, bool>,
    ) {
        // Create unique key for this node
        let node_type_str = format!("{:?}", node.node_type);
        let key = format!(
            "{}:{}:{}:{}",
            node.connection_id.unwrap_or(0),
            node.database_name.as_ref().unwrap_or(&String::new()),
            node_type_str,
            node.name
        );

        // Restore expansion state from saved map
        if let Some(&expanded) = state_map.get(&key) {
            node.is_expanded = expanded;
            if expanded {
                debug!(
                    "   📂 Restoring expanded: {:?} - {}",
                    node.node_type, node.name
                );
            }
        }

        // Force expand important container folders if they were expanded before
        // This ensures Database and TablesFolder are visible after refresh
        match node.node_type {
            models::enums::NodeType::Connection => {
                // Connection expansion is preserved if saved in state_map (restored above at line 415),
                // but for REST API (ApiHttp) connections, node.is_expanded is forced false during render in sidebar_tree.rs.
                if state_map.get(&key).copied().unwrap_or(false) {
                    node.is_expanded = true;
                }
            }
            models::enums::NodeType::DatabasesFolder => {
                // If DatabasesFolder was expanded, keep it expanded
                if state_map.get(&key).copied().unwrap_or(false) {
                    node.is_expanded = true;
                }
            }
            models::enums::NodeType::Database => {
                // If Database was expanded, keep it expanded
                if state_map.get(&key).copied().unwrap_or(false) {
                    node.is_expanded = true;
                }
            }
            models::enums::NodeType::TablesFolder
                // If TablesFolder was expanded, keep it expanded
                if state_map.get(&key).copied().unwrap_or(false) => {
                    node.is_expanded = true;
                }
            _ => {}
        }

        // Recursively restore children
        for child in &mut node.children {
            Self::restore_expansion_state(child, state_map);
        }
    }

    pub fn save_expansion_state(
        node: &models::structs::TreeNode,
        state_map: &mut std::collections::HashMap<String, bool>,
    ) {
        let node_type_str = format!("{:?}", node.node_type);
        let key = format!(
            "{}:{}:{}:{}",
            node.connection_id.unwrap_or(0),
            node.database_name.as_ref().unwrap_or(&String::new()),
            node_type_str,
            node.name
        );
        state_map.insert(key, node.is_expanded);
        for child in &node.children {
            Self::save_expansion_state(child, state_map);
        }
    }

    pub fn mark_expanded_nodes_loaded(node: &mut models::structs::TreeNode) {
        use log::debug;

        // If this node is expanded, mark it as not loaded so it will reload from cache
        if node.is_expanded {
            match node.node_type {
                models::enums::NodeType::Database
                | models::enums::NodeType::TablesFolder
                | models::enums::NodeType::ViewsFolder
                | models::enums::NodeType::StoredProceduresFolder
                | models::enums::NodeType::UserFunctionsFolder
                | models::enums::NodeType::TriggersFolder
                | models::enums::NodeType::EventsFolder
                | models::enums::NodeType::MaterializedViewsFolder
                | models::enums::NodeType::TypesFolder => {
                    // Mark as not loaded so it will trigger loading from cache on next render
                    node.is_loaded = false;
                    debug!(
                        "   📂 Marked expanded {:?} as needing reload: {}",
                        node.node_type, node.name
                    );
                }
                _ => {}
            }
        }

        // Recursively process children
        for child in &mut node.children {
            Self::mark_expanded_nodes_loaded(child);
        }
    }

    pub fn load_expanded_nodes_recursive(
        &mut self,
        connection_id: i64,
        node: &mut models::structs::TreeNode,
    ) {
        debug!(
            "🔍 Checking node: {:?} '{}' - expanded={}, loaded={}",
            node.node_type, node.name, node.is_expanded, node.is_loaded
        );

        // If this node is expanded and not loaded, load it
        if node.is_expanded && !node.is_loaded {
            match node.node_type {
                models::enums::NodeType::Connection => {
                    debug!("   📂 Loading Connection node from cache");
                    self.load_connection_tables(connection_id, node);
                }
                models::enums::NodeType::DatabasesFolder => {
                    debug!("   📂 Loading DatabasesFolder from cache");
                    self.load_databases_for_folder(connection_id, node);
                }
                models::enums::NodeType::Database => {
                    debug!("   📂 Loading Database node from cache: {}", node.name);
                    // Database node contains folders (Tables, Views, etc), they'll be loaded by their children
                    node.is_loaded = true;
                }
                models::enums::NodeType::TablesFolder => {
                    debug!("   📂 Loading TablesFolder from cache");
                    self.load_folder_content(
                        connection_id,
                        node,
                        models::enums::NodeType::TablesFolder,
                        false,
                    );
                }
                models::enums::NodeType::ViewsFolder => {
                    debug!("   📂 Loading ViewsFolder from cache");
                    self.load_folder_content(
                        connection_id,
                        node,
                        models::enums::NodeType::ViewsFolder,
                        false,
                    );
                }
                models::enums::NodeType::StoredProceduresFolder => {
                    debug!("   📂 Loading StoredProceduresFolder from cache");
                    self.load_folder_content(
                        connection_id,
                        node,
                        models::enums::NodeType::StoredProceduresFolder,
                        false,
                    );
                }
                _ => {
                    debug!("   ⏭️  Skipping {:?} node (no loader)", node.node_type);
                }
            }
            // After populating children, apply any saved expansion state so the recursive
            // descent below will expand and load the correct child nodes.
            if let Some(state) = self.pending_expansion_restore.get(&connection_id).cloned() {
                Self::restore_expansion_state(node, &state);
            }
        } else if node.is_expanded {
            debug!("   ⏭️  Node already loaded, skipping");
        }

        // Recursively process children (depth-first)
        // Clone children vec to avoid borrow issues
        let children_count = node.children.len();
        debug!("   👶 Processing {} children...", children_count);
        for i in 0..children_count {
            // Process each child
            if let Some(child) = node.children.get_mut(i) {
                Self::load_expanded_nodes_recursive(self, connection_id, child);
            }
        }
    }

    pub fn disconnect_connection(&mut self, connection_id: i64) {
        debug!("🔌 Disconnecting connection: {}", connection_id);

        // 1. Remove from local connection pool cache
        if self.connection_pools.remove(&connection_id).is_some() {
            debug!("✅ Removed connection pool from local cache");
        }

        // 2. Remove from shared connection pools
        if crate::connection::pool::lock_or_recover(&self.shared_connection_pools)
            .remove(&connection_id)
            .is_some()
        {
            debug!("✅ Removed connection pool from shared cache");
        }

        // 3. Cancel any in-flight connect. Previously this only dropped the
        // pending marker, leaving the attempt running: it could still land a
        // pool afterwards and resurrect the connection the user just closed.
        if crate::gui_glue::connection::cancel_connection_attempt(self, connection_id) {
            debug!("✅ Cancelled in-flight connection attempt");
            // Disconnecting is not a failure worth surfacing in the sidebar.
            self.connection_errors.remove(&connection_id);
        }

        // 4. Stop any prefetch in progress
        if self.prefetch_in_progress.remove(&connection_id) {
            debug!("✅ Stopped prefetch for connection");
        }
        self.prefetch_progress.remove(&connection_id);

        // 5. Remove from refreshing set
        if self.refreshing_connections.remove(&connection_id) {
            debug!("✅ Removed from refreshing connections");
        }

        // 6. Clear database cache for this connection
        self.database_cache.remove(&connection_id);
        self.database_cache_time.remove(&connection_id);

        // 7. Clear connection cache (database/table/column metadata)
        self.clear_connection_cache(connection_id);

        // 8. Reset connection node state in tree
        if let Some(conn_node) =
            Self::find_connection_node_recursive(&mut self.items_tree, connection_id)
        {
            conn_node.is_loaded = false;
            conn_node.is_expanded = false; // Collapse node
            conn_node.children.clear();
            debug!(
                "✅ Reset connection node: {} (collapsed and cleared)",
                conn_node.name
            );
        }

        // Also check filtered tree
        if let Some(conn_node) =
            Self::find_connection_node_recursive(&mut self.filtered_items_tree, connection_id)
        {
            conn_node.is_loaded = false;
            conn_node.is_expanded = false;
            conn_node.children.clear();
        }

        debug!("✅ Connection {} disconnected successfully", connection_id);
    }

    pub fn clear_connection_cache(&mut self, connection_id: i64) {
        // Memo in-memory yang diturunkan dari cache ini ikut dibuang.
        self.pk_columns_memo.retain(|k, _| k.0 != connection_id);
        crate::data_table::grid_state::invalidate_fk_cache(self, connection_id);
        if let Some(ref pool) = self.db_pool {
            let pool_clone = pool.clone();
            // Reuse the shared runtime rather than standing up a whole new
            // multi-threaded runtime, and its worker threads, on every call.
            // These methods take `&self`, so `get_runtime()` is unavailable.
            let rt = match self.runtime.clone() {
                Some(rt) => rt,
                None => match crate::runtime::shared() {
                    Some(rt) => rt,
                    None => return,
                },
            };

            rt.block_on(async {
                log::debug!(
                    "[clear_connection_cache] clearing sqlite cache for connection {}",
                    connection_id
                );

                // Semua DELETE dalam satu transaksi: satu fsync, bukan lima.
                // (Tanpa `PRAGMA integrity_check`: itu memindai seluruh file
                // cache di UI thread pada setiap refresh.)
                let mut tx = match pool_clone.begin().await {
                    Ok(tx) => tx,
                    Err(e) => {
                        log::warn!(
                            "[clear_connection_cache] gagal memulai transaksi untuk koneksi {}: {}",
                            connection_id,
                            e
                        );
                        return;
                    }
                };
                // Termasuk row dan index cache agar tidak ada data basi setelah refresh.
                for sql in [
                    "DELETE FROM database_cache WHERE connection_id = ?",
                    "DELETE FROM table_cache WHERE connection_id = ?",
                    "DELETE FROM column_cache WHERE connection_id = ?",
                    "DELETE FROM row_cache WHERE connection_id = ?",
                    "DELETE FROM index_cache WHERE connection_id = ?",
                ] {
                    if let Err(e) = sqlx::query(sql).bind(connection_id).execute(&mut *tx).await {
                        log::warn!("[clear_connection_cache] `{}` gagal: {}", sql, e);
                    }
                }
                if let Err(e) = tx.commit().await {
                    log::warn!(
                        "[clear_connection_cache] commit gagal untuk koneksi {}: {}",
                        connection_id,
                        e
                    );
                }

                log::debug!(
                    "[clear_connection_cache] finished clearing sqlite cache for connection {}",
                    connection_id
                );
            });
        }
    }

    // Clear cache for a specific table only
    pub(crate) fn clear_table_cache(
        &self,
        connection_id: i64,
        database_name: &str,
        table_name: &str,
    ) {
        if let Some(ref pool) = self.db_pool {
            let pool_clone = pool.clone();
            let db = database_name.to_string();
            let tbl = table_name.to_string();
            // Reuse the shared runtime rather than standing up a whole new
            // multi-threaded runtime, and its worker threads, on every call.
            // These methods take `&self`, so `get_runtime()` is unavailable.
            let rt = match self.runtime.clone() {
                Some(rt) => rt,
                None => match crate::runtime::shared() {
                    Some(rt) => rt,
                    None => return,
                },
            };

            rt.block_on(async {
                debug!("Clearing cache for table {}.{}", db, tbl);

                // Clear table cache entry
                if let Err(e) = sqlx::query("DELETE FROM table_cache WHERE connection_id = ? AND database_name = ? AND table_name = ?")
                    .bind(connection_id)
                    .bind(&db)
                    .bind(&tbl)
                    .execute(pool_clone.as_ref())
                    .await {
 crate::connection::note_cache_clear_failure("table_cache", connection_id, &e);
 }

                // Clear column cache for this table
                if let Err(e) = sqlx::query("DELETE FROM column_cache WHERE connection_id = ? AND database_name = ? AND table_name = ?")
                    .bind(connection_id)
                    .bind(&db)
                    .bind(&tbl)
                    .execute(pool_clone.as_ref())
                    .await {
 crate::connection::note_cache_clear_failure("column_cache", connection_id, &e);
 }

                // Clear row cache for this table
                if let Err(e) = sqlx::query("DELETE FROM row_cache WHERE connection_id = ? AND database_name = ? AND table_name = ?")
                    .bind(connection_id)
                    .bind(&db)
                    .bind(&tbl)
                    .execute(pool_clone.as_ref())
                    .await {
 crate::connection::note_cache_clear_failure("row_cache", connection_id, &e);
 }

                // Clear index cache for this table
                if let Err(e) = sqlx::query("DELETE FROM index_cache WHERE connection_id = ? AND database_name = ? AND table_name = ?")
                    .bind(connection_id)
                    .bind(&db)
                    .bind(&tbl)
                    .execute(pool_clone.as_ref())
                    .await {
 crate::connection::note_cache_clear_failure("index_cache", connection_id, &e);
 }

                debug!("✅ Cache cleared for table {}.{}", db, tbl);
            });
        }
    }

    // Remove a specific table from the sidebar tree without reloading entire connection
    pub(crate) fn remove_table_from_tree(
        &mut self,
        connection_id: i64,
        database_name: &str,
        table_name: &str,
    ) {
        use log::debug;

        debug!(
            "🌲 Removing table {}.{} from sidebar tree",
            database_name, table_name
        );
        debug!("   Connection ID: {}", connection_id);
        debug!("   Database name: '{}'", database_name);
        debug!("   Table name: '{}'", table_name);

        // Debug: print tree structure
        debug!("   Current tree structure:");
        for (i, conn_node) in self.items_tree.iter().enumerate() {
            debug!(
                "     [{}] Connection: {} (id={:?}, type={:?})",
                i, conn_node.name, conn_node.connection_id, conn_node.node_type
            );
            for (j, child) in conn_node.children.iter().enumerate() {
                debug!(
                    "       [{}] Child: {} (type={:?}, db={:?})",
                    j, child.name, child.node_type, child.database_name
                );
            }
        }

        // Helper to match table names - handles [schema].[table], schema.table, or just table
        let matches_table = |node_name: &str, search_name: &str| -> bool {
            // Direct match
            if node_name == search_name {
                return true;
            }

            // Remove brackets and compare
            let clean_node = node_name.replace("[", "").replace("]", "");
            let clean_search = search_name.replace("[", "").replace("]", "");

            if clean_node == clean_search {
                return true;
            }

            // Compare just the table part (after last dot)
            let node_table = clean_node.split('.').next_back().unwrap_or(&clean_node);
            let search_table = clean_search.split('.').next_back().unwrap_or(&clean_search);

            node_table == search_table
        };

        // Find the connection node (may be inside a CustomFolder)
        for folder_or_conn in &mut self.items_tree {
            // First check if this is a CustomFolder, if so search its children for the connection
            if folder_or_conn.node_type == models::enums::NodeType::CustomFolder {
                debug!("   Searching in folder: {}", folder_or_conn.name);
                for conn_node in &mut folder_or_conn.children {
                    if conn_node.connection_id == Some(connection_id) {
                        debug!(
                            "   Found connection node: {} (ID: {})",
                            conn_node.name, connection_id
                        );

                        // Navigate through the tree structure to find the table
                        // Structure: Connection -> Databases Folder -> Database -> Tables Folder -> Table
                        if Self::remove_table_from_connection_node(
                            conn_node,
                            database_name,
                            table_name,
                            &matches_table,
                        ) {
                            return;
                        }
                    }
                }
            }
            // Also check if this node itself is a connection (for backward compatibility with non-folder structure)
            else if folder_or_conn.connection_id == Some(connection_id) {
                debug!("   Found connection node (direct): {}", folder_or_conn.name);

                // Navigate through the tree structure to find the table
                if Self::remove_table_from_connection_node(
                    folder_or_conn,
                    database_name,
                    table_name,
                    &matches_table,
                ) {
                    return;
                }
            }
        }

        debug!("   ⚠️ Connection {} not found in tree", connection_id);
        debug!(
            "   ⚠️ Table '{}' not found in tree (may have been already removed)",
            table_name
        );
    }

    // Remove a specific database from the sidebar tree without reloading entire connection
    pub(crate) fn remove_database_from_tree(&mut self, connection_id: i64, database_name: &str) {
        use log::debug;

        debug!(
            "🌲 Removing database '{}' from sidebar tree for connection {}",
            database_name, connection_id
        );

        let matches_db = |node_name: &str, search_name: &str| -> bool {
            if node_name.eq_ignore_ascii_case(search_name) {
                return true;
            }
            let clean_node = node_name.replace(['[', ']', '`', '"'], "");
            let clean_search = search_name.replace(['[', ']', '`', '"'], "");
            clean_node.eq_ignore_ascii_case(&clean_search)
        };

        // Remove from both main tree and filtered tree
        for tree in [&mut self.items_tree, &mut self.filtered_items_tree] {
            for folder_or_conn in tree.iter_mut() {
                if folder_or_conn.node_type == models::enums::NodeType::CustomFolder {
                    for conn_node in &mut folder_or_conn.children {
                        if conn_node.connection_id == Some(connection_id) {
                            if Self::remove_database_from_connection_node(
                                conn_node,
                                database_name,
                                &matches_db,
                            ) {
                                break;
                            }
                        }
                    }
                } else if folder_or_conn.connection_id == Some(connection_id) {
                    if Self::remove_database_from_connection_node(
                        folder_or_conn,
                        database_name,
                        &matches_db,
                    ) {
                        break;
                    }
                }
            }
        }
    }

    // Clear cache for a specific database
    pub(crate) fn clear_database_cache(&mut self, connection_id: i64, database_name: &str) {
        use log::debug;

        // 1. Remove from in-memory cache
        if let Some(dbs) = self.database_cache.get_mut(&connection_id) {
            dbs.retain(|d| !d.eq_ignore_ascii_case(database_name));
        }

        // 2. Clear from SQLite local cache
        if let Some(ref pool) = self.db_pool {
            let pool_clone = pool.clone();
            let db = database_name.to_string();
            let rt = match self.runtime.clone() {
                Some(rt) => rt,
                None => match crate::runtime::shared() {
                    Some(rt) => rt,
                    None => return,
                },
            };

            rt.block_on(async {
                debug!(
                    "Clearing database cache for db '{}' on conn {}",
                    db, connection_id
                );
                if let Err(e) = sqlx::query(
                    "DELETE FROM database_cache WHERE connection_id = ? AND database_name = ?",
                )
                .bind(connection_id)
                .bind(&db)
                .execute(pool_clone.as_ref())
                .await
                {
                    crate::connection::note_cache_clear_failure(
                        "database_cache",
                        connection_id,
                        &e,
                    );
                }
                if let Err(e) = sqlx::query(
                    "DELETE FROM table_cache WHERE connection_id = ? AND database_name = ?",
                )
                .bind(connection_id)
                .bind(&db)
                .execute(pool_clone.as_ref())
                .await
                {
                    crate::connection::note_cache_clear_failure("table_cache", connection_id, &e);
                }
                if let Err(e) = sqlx::query(
                    "DELETE FROM column_cache WHERE connection_id = ? AND database_name = ?",
                )
                .bind(connection_id)
                .bind(&db)
                .execute(pool_clone.as_ref())
                .await
                {
                    crate::connection::note_cache_clear_failure("column_cache", connection_id, &e);
                }
                if let Err(e) = sqlx::query(
                    "DELETE FROM row_cache WHERE connection_id = ? AND database_name = ?",
                )
                .bind(connection_id)
                .bind(&db)
                .execute(pool_clone.as_ref())
                .await
                {
                    crate::connection::note_cache_clear_failure("row_cache", connection_id, &e);
                }
                if let Err(e) = sqlx::query(
                    "DELETE FROM index_cache WHERE connection_id = ? AND database_name = ?",
                )
                .bind(connection_id)
                .bind(&db)
                .execute(pool_clone.as_ref())
                .await
                {
                    crate::connection::note_cache_clear_failure("index_cache", connection_id, &e);
                }
                if let Err(e) = sqlx::query(
                    "DELETE FROM partition_cache WHERE connection_id = ? AND database_name = ?",
                )
                .bind(connection_id)
                .bind(&db)
                .execute(pool_clone.as_ref())
                .await
                {
                    crate::connection::note_cache_clear_failure(
                        "partition_cache",
                        connection_id,
                        &e,
                    );
                }
                debug!(
                    "✅ Database cache cleared for db '{}' on conn {}",
                    db, connection_id
                );
            });
        }
    }
}

/// Aplikasi asal impor koneksi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportSource {
    DBeaver,
    DataGrip,
    TablePlus,
}

impl ImportSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::DBeaver => "DBeaver",
            Self::DataGrip => "DataGrip",
            Self::TablePlus => "TablePlus",
        }
    }

    /// Folder sidebar untuk koneksi hasil impor.
    pub fn folder(self) -> &'static str {
        match self {
            Self::DBeaver => "Imported from DBeaver",
            Self::DataGrip => "Imported from DataGrip",
            Self::TablePlus => "Imported from TablePlus",
        }
    }

    /// Lokasi file default di platform ini (DataGrip per project: tidak ada).
    pub fn default_path(self) -> Option<std::path::PathBuf> {
        match self {
            Self::DBeaver => crate::connection_import::dbeaver_default_path(),
            Self::DataGrip => None,
            Self::TablePlus => crate::connection_import::tableplus::tableplus_default_path(),
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn dialog(self) -> (&'static str, &'static str, &'static [&'static str]) {
        match self {
            Self::DBeaver => (
                "Select DBeaver data-sources.json",
                "DBeaver data sources",
                &["json"],
            ),
            Self::DataGrip => (
                "Select DataGrip dataSources.xml (in .idea or the IDE options folder)",
                "DataGrip data sources",
                &["xml"],
            ),
            Self::TablePlus => (
                "Select TablePlus Connections.plist",
                "TablePlus connections",
                &["plist"],
            ),
        }
    }

    /// Baca dan parse file sumber (dipanggil di thread latar).
    pub fn load(
        self,
        path: &std::path::Path,
    ) -> Result<crate::connection_import::ImportReport, String> {
        match self {
            Self::DBeaver => std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| crate::connection_import::parse_dbeaver(&text)),
            Self::DataGrip => crate::connection_import::datagrip::load_datagrip_file(path),
            Self::TablePlus => crate::connection_import::tableplus::load_tableplus(path),
        }
    }

    #[cfg(not(target_os = "ios"))]
    /// Folder untuk satu koneksi: folder sumber + grup asal sebagai sub-folder.
    fn folder_for(self, group: Option<&str>) -> String {
        match group
            .map(|g| g.trim().trim_matches('/'))
            .filter(|g| !g.is_empty())
        {
            Some(g) => format!("{}/{g}", self.folder()),
            None => self.folder().to_string(),
        }
    }
}

/// Ringkasan satu impor.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    pub added: usize,
    pub skipped_existing: usize,
    /// `(nama, alasan)` dari parser (driver tidak didukung, dsb.).
    pub skipped_other: Vec<(String, String)>,
    /// `(nama, alasan)` koneksi yang gagal disimpan.
    pub failed: Vec<(String, String)>,
    /// Profil SSH baru yang dibuat untuk bastion hasil impor.
    pub profiles_created: usize,
    /// Profil SSH yang gagal disimpan (koneksinya memakai field SSH sendiri).
    pub profiles_failed: usize,
}

impl ImportSummary {
    /// Teks toast ringkasan.
    pub fn text(&self) -> String {
        let mut parts = vec![format!("Imported {} connection(s)", self.added)];
        if self.skipped_existing > 0 {
            parts.push(format!(
                "Skipped (already exists): {}",
                self.skipped_existing
            ));
        }
        if !self.skipped_other.is_empty() {
            let names: Vec<String> = self
                .skipped_other
                .iter()
                .take(3)
                .map(|(n, why)| format!("{n} ({why})"))
                .collect();
            parts.push(format!(
                "{} skipped: {}{}",
                self.skipped_other.len(),
                names.join(", "),
                if self.skipped_other.len() > 3 {
                    ", …"
                } else {
                    ""
                }
            ));
        }
        if !self.failed.is_empty() {
            parts.push(format!("{} could not be saved", self.failed.len()));
        }
        if self.profiles_created > 0 {
            parts.push(format!("{} SSH profile(s) created", self.profiles_created));
        }
        if self.profiles_failed > 0 {
            parts.push(format!(
                "{} SSH profile(s) could not be saved",
                self.profiles_failed
            ));
        }
        parts.join(" • ")
    }
}

#[cfg(not(target_os = "ios"))]
/// Indeks koneksi impor yang akan ditambahkan (urutan file) dan jumlah
/// yang sudah ada. Duplikat di dalam file yang sama juga dihitung sudah ada.
pub(crate) fn plan_import(
    existing: &[models::structs::ConnectionConfig],
    report: &crate::connection_import::ImportReport,
) -> (Vec<usize>, usize) {
    let mut seen: Vec<models::structs::ConnectionConfig> = Vec::new();
    let mut add = Vec::new();
    let mut dupes = 0usize;
    for (i, c) in report.connections.iter().enumerate() {
        let in_existing = existing.iter().any(|e| same_target(e, &c.dsn));
        let in_file = seen.iter().any(|e| same_target(e, &c.dsn));
        if in_existing || in_file {
            dupes += 1;
            continue;
        }
        seen.push(c.dsn.to_connection_config(Some(&c.name)));
        add.push(i);
    }
    (add, dupes)
}

#[cfg(not(target_os = "ios"))]
/// Seperti `deeplink::find_matching_connection` untuk config tanpa id
/// (koneksi tersimpan tanpa id pun tetap dianggap sama).
fn same_target(c: &models::structs::ConnectionConfig, dsn: &crate::deeplink::ParsedDsn) -> bool {
    let mut probe = c.clone();
    probe.id = Some(0);
    crate::deeplink::find_matching_connection(std::slice::from_ref(&probe), dsn).is_some()
}

#[cfg(not(target_os = "ios"))]
/// Profil SSH untuk koneksi impor: id profil per koneksi di laporan.
#[derive(Debug, Default)]
pub(crate) struct ProfileLinks {
    pub per_connection: Vec<Option<i64>>,
    pub created: usize,
    pub failed: usize,
}

/// Job latar: tautkan tunnel SSH hasil impor ke profil yang cocok, atau buat
/// satu profil per bastion. Hanya untuk koneksi yang benar-benar akan
/// ditambahkan (bukan duplikat).
#[cfg(not(target_os = "ios"))]
async fn link_ssh_profiles(
    pool: &sqlx::SqlitePool,
    existing: &[models::structs::ConnectionConfig],
    report: &crate::connection_import::ImportReport,
) -> ProfileLinks {
    let mut links = ProfileLinks {
        per_connection: vec![None; report.connections.len()],
        ..Default::default()
    };
    let (add, _) = plan_import(existing, report);
    if !add.iter().any(|i| report.connections[*i].ssh.is_some()) {
        return links;
    }
    let profiles = match crate::connection_profiles::list_ssh_profiles(pool).await {
        Ok(p) => p,
        Err(e) => {
            log::warn!("[IMPORT] SSH profiles unavailable, keeping per-connection SSH: {e}");
            return links;
        }
    };
    let added = crate::connection_import::ImportReport {
        connections: add.iter().map(|i| report.connections[*i].clone()).collect(),
        skipped: Vec::new(),
    };
    let (new, idx) = super::profiles_ui::profiles_for_import(&profiles, &added);
    let mut ids: Vec<Option<i64>> = profiles.iter().map(|p| p.id).collect();
    for p in &new {
        match crate::connection_profiles::save_ssh_profile(pool, p).await {
            Ok(id) => {
                links.created += 1;
                ids.push(Some(id));
            }
            Err(e) => {
                log::warn!("[IMPORT] could not save SSH profile '{}': {e}", p.name);
                links.failed += 1;
                ids.push(None);
            }
        }
    }
    for (k, i) in add.iter().enumerate() {
        links.per_connection[*i] = idx[k].and_then(|j| ids.get(j).copied().flatten());
    }
    links
}

impl super::Tabular {
    /// "Database > Import Connections from …": pilih file, baca dan parse di
    /// thread latar, lalu simpan koneksi yang belum ada. Koneksi yang sama
    /// (host, port, database, user) dipakai ulang. Password tidak diimpor.
    #[cfg(not(target_os = "ios"))]
    pub(crate) fn import_connections(&mut self, source: ImportSource) {
        // Tes perintah menjalankan handler di Tabular baru: jangan buka dialog.
        if cfg!(test) {
            return;
        }
        let (title, filter, exts) = source.dialog();
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .add_filter(filter, exts);
        if let Some(dir) = source
            .default_path()
            .as_ref()
            .and_then(|p| p.parent())
            .filter(|d| d.exists())
        {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.pick_file() else {
            return;
        };
        let shown = path.display().to_string();
        let existing = self.connections.clone();
        let pool = self.db_pool.clone();
        self.spawn_then(
            async move {
                let report = tokio::task::spawn_blocking(move || source.load(&path))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)?;
                let links = match pool {
                    Some(pool) => link_ssh_profiles(&pool, &existing, &report).await,
                    None => ProfileLinks::default(),
                };
                Ok::<_, String>((report, links))
            },
            move |t: &mut super::Tabular, res| match res {
                Ok((report, links)) => {
                    let summary = t.apply_import(report, source, &links);
                    t.show_import_summary(&summary);
                    super::profiles_ui::reload(t);
                }
                Err(e) => t.toasts.error(format!("Could not import {shown}: {e}")),
            },
        );
    }

    /// Simpan koneksi hasil parse. Koneksi yang gagal disimpan masuk
    /// `failed`; sisanya tetap diproses.
    #[cfg(not(target_os = "ios"))]
    pub(crate) fn apply_import(
        &mut self,
        report: crate::connection_import::ImportReport,
        source: ImportSource,
        links: &ProfileLinks,
    ) -> ImportSummary {
        let (add, dupes) = plan_import(&self.connections, &report);
        let mut summary = ImportSummary {
            skipped_existing: dupes,
            skipped_other: report.skipped.clone(),
            profiles_created: links.created,
            profiles_failed: links.failed,
            ..Default::default()
        };
        let mut folders_ready: Vec<String> = Vec::new();
        for i in add {
            let c = &report.connections[i];
            let folder = source.folder_for(c.folder.as_deref());
            if !folders_ready.contains(&folder) {
                // Folder induk juga dicatat agar pohon sidebar lengkap.
                crate::sidebar_database::save_connection_folder(self, source.folder());
                crate::sidebar_database::save_connection_folder(self, &folder);
                folders_ready.push(folder.clone());
            }
            let mut cfg = c.dsn.to_connection_config(Some(&c.name));
            if cfg.connection_type == crate::models::enums::DatabaseType::SQLite {
                // Form SQLite menyimpan path di host dan database sekaligus.
                cfg.host = cfg.database.clone();
            }
            cfg.password.clear();
            cfg.folder = Some(folder);
            if let Some(ssh) = &c.ssh {
                cfg.ssh_enabled = true;
                cfg.ssh_host = ssh.host.clone();
                cfg.ssh_port = ssh.port.clone();
                cfg.ssh_username = ssh.username.clone();
                if !ssh.key_path.is_empty() {
                    cfg.ssh_auth_method = crate::models::enums::SshAuthMethod::Key;
                    cfg.ssh_private_key = ssh.key_path.clone();
                }
                cfg.ssh_profile_id = links.per_connection.get(i).copied().flatten();
            }
            if crate::sidebar_database::save_connection_to_database(self, &cfg) {
                summary.added += 1;
            } else {
                summary
                    .failed
                    .push((c.name.clone(), "could not be saved".to_string()));
            }
        }
        if summary.added > 0 {
            crate::sidebar_database::load_connections(self);
            crate::sidebar_database::refresh_connections_tree(self);
        }
        log::info!(
            "[IMPORT] {}: {} added, {} existing, {} skipped, {} failed",
            source.label(),
            summary.added,
            summary.skipped_existing,
            summary.skipped_other.len(),
            summary.failed.len()
        );
        summary
    }

    #[cfg(not(target_os = "ios"))]
    fn show_import_summary(&mut self, summary: &ImportSummary) {
        let text = summary.text();
        if summary.failed.is_empty() {
            self.toasts.success(text);
        } else {
            self.toasts.error(text);
        }
        if summary.added > 0 {
            self.toasts
                .info("Passwords were not imported; enter them when you first connect.");
        }
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;
    use crate::connection_import::{ImportReport, ImportedConnection};
    use crate::deeplink::parse_dsn;

    fn imported(name: &str, url: &str) -> ImportedConnection {
        ImportedConnection {
            name: name.to_string(),
            folder: None,
            dsn: parse_dsn(url).expect("dsn"),
            ssh: None,
        }
    }

    #[test]
    fn datagrip_import_skips_existing() {
        let report = crate::connection_import::datagrip::parse_datagrip(
            r#"<project><component name="DataSourceManagerImpl">
              <data-source name="shop" uuid="1"><driver-ref>postgresql</driver-ref>
                <jdbc-url>jdbc:postgresql://db.internal:5432/shop</jdbc-url><user-name>app</user-name></data-source>
              <data-source name="crm" uuid="2"><driver-ref>mysql</driver-ref>
                <jdbc-url>jdbc:mysql://db.internal:3306/crm</jdbc-url></data-source>
            </component></project>"#,
            None,
            None,
        )
        .expect("parse");
        let mut existing = parse_dsn("postgres://app@db.internal:5432/shop")
            .expect("dsn")
            .to_connection_config(Some("Shop"));
        existing.id = Some(7);
        let (add, dupes) = plan_import(&[existing], &report);
        assert_eq!(dupes, 1);
        assert_eq!(add.len(), 1);
        assert_eq!(report.connections[add[0]].name, "crm");
    }

    #[test]
    fn plan_import_keeps_order() {
        let report = ImportReport {
            connections: vec![
                imported("b", "postgres://h:5432/b"),
                imported("a", "postgres://h:5432/a"),
                imported("b again", "postgres://h:5432/b"),
                imported("c", "mysql://h:3306/c"),
            ],
            skipped: Vec::new(),
        };
        let (add, dupes) = plan_import(&[], &report);
        assert_eq!(add, vec![0, 1, 3]);
        assert_eq!(dupes, 1);
    }

    #[test]
    fn folder_for_groups() {
        assert_eq!(
            ImportSource::DataGrip.folder_for(None),
            "Imported from DataGrip"
        );
        assert_eq!(
            ImportSource::TablePlus.folder_for(Some("/Prod/")),
            "Imported from TablePlus/Prod"
        );
    }

    #[test]
    fn summary_text_counts() {
        let s = ImportSummary {
            added: 2,
            skipped_existing: 1,
            skipped_other: vec![("x".into(), "Unsupported driver y".into())],
            ..Default::default()
        };
        assert_eq!(
            s.text(),
            "Imported 2 connection(s) • Skipped (already exists): 1 • 1 skipped: x (Unsupported driver y)"
        );
    }
}
