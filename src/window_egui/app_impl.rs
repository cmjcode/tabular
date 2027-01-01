use super::{Tabular, style};
use crate::window_egui::style::WindowFit as _;
use chrono::{DateTime, Duration, Utc};
use eframe::{App, Frame, egui};
use log::debug;

use crate::{
    cache_data, data_table, dialog, editor, models, sidebar_database, sidebar_query,
    spreadsheet::SpreadsheetOperations,
};

/// Jeda tanpa perubahan sebelum preferensi yang berubah terus-menerus
/// (lebar panel) benar-benar ditulis ke storage.
pub(crate) const PREFS_SAVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(500);

/// Batas waktu perintah drop collection MongoDB.
const DROP_COLLECTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

impl Tabular {
    /// Render the "Auto Refresh Interval" modal dialog when requested.
    /// Extracted verbatim from `update()` (behavior-preserving).
    fn render_auto_refresh_dialog(&mut self, ctx: &egui::Context) {
        if self.show_auto_refresh_dialog {
            let mut close = false;
            crate::window_egui::style::render_modal_backdrop(
                ctx,
                "auto_refresh_backdrop",
                self.show_auto_refresh_dialog,
            );

            egui::Window::new("Auto Refresh Interval")
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(320.0)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(
                        ui,
                        "Auto Refresh Interval",
                        &mut close,
                    );
                    ui.add_space(8.0);

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label("Set auto refresh interval (seconds):");
                        ui.add_space(4.0);
                        crate::window_egui::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut self.auto_refresh_interval_input),
                            f32::INFINITY,
                            None,
                        );
                    });

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let ok_btn = egui::Button::new(
                                egui::RichText::new("OK")
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(crate::window_egui::style::theme_accent(ui.ctx()));

                            if ui.add(ok_btn).clicked() {
                                if let Ok(v) =
                                    self.auto_refresh_interval_input.trim().parse::<u32>()
                                {
                                    let v = std::cmp::max(1, v); // minimum 1 second
                                    self.auto_refresh_interval_seconds = v;
                                    self.auto_refresh_active = true;
                                    self.auto_refresh_last_run = None;
                                    self.show_auto_refresh_dialog = false;
                                }
                            }
                        });
                    });
                });

            if close {
                self.show_auto_refresh_dialog = false;
                self.stop_auto_refresh();
            }
        }
    }

    /// Render the centered "Connecting…" overlay while waiting for a
    /// connection pool. Extracted verbatim from `update()`.
    fn render_connecting_overlay(&mut self, ctx: &egui::Context) {
        if self.pool_wait_in_progress {
            crate::window_egui::style::render_modal_backdrop(ctx, "connecting_backdrop", true);
            let elapsed = self
                .pool_wait_started_at
                .map(|t| t.elapsed())
                .unwrap_or_default();
            let mut keep_open = true; // local to control overlay
            egui::Window::new("Connecting…")
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .collapsible(false)
                .resizable(false)
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .default_width(400.0)
                .show_fit(ctx, |ui| {
                    let mut close_dialog = false;
                    crate::window_egui::style::render_modal_header(
                        ui,
                        "Connecting…",
                        &mut close_dialog,
                    );
                    if close_dialog || ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                        keep_open = false;
                    }
                    ui.add_space(8.0);
                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            let conn_name = self
                                .pool_wait_connection_id
                                .and_then(|id| self.get_connection_name(id))
                                .unwrap_or_else(|| "(connection)".to_string());
                            ui.label(format!("Establishing connection pool for '{}'…", conn_name));
                        });
                        if elapsed.as_secs() >= 10 {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new("This can take a while for slow networks.")
                                    .size(11.0)
                                    .weak(),
                            );
                        }
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(format!("Waiting {}s", elapsed.as_secs()))
                                .size(11.0)
                                .weak(),
                        );
                    });
                });
            if !keep_open {
                // Cancel waiting and query execution
                self.pool_wait_in_progress = false;
                if let Some(conn_id) = self.pool_wait_connection_id {
                    crate::gui_glue::connection::cancel_connection_attempt(self, conn_id);
                }
                self.pool_wait_connection_id = None;
                self.pool_wait_query.clear();
                self.pool_wait_started_at = None;
                self.query_execution_in_progress = false;
            }
        }
    }

    /// Drain native file/directory picker result channels into state.
    /// Extracted verbatim from `update()`.
    fn process_file_picker_results(&mut self) {
        // Check for directory picker results
        if let Some(receiver) = &self.directory_picker_result
            && let Ok(selected_path) = receiver.try_recv()
        {
            self.temp_data_directory = selected_path;
            self.directory_picker_result = None; // Clean up the receiver
        }

        // Check for save directory picker results
        if let Some(receiver) = &self.save_directory_picker_result
            && let Ok(selected_path) = receiver.try_recv()
        {
            self.save_directory = selected_path;
            self.save_directory_picker_result = None; // Clean up the receiver
        }

        // Check for SQLite path picker results (for new SQLite connection)
        if let Some(receiver) = &self.sqlite_path_picker_result
            && let Ok(selected_path) = receiver.try_recv()
        {
            self.temp_sqlite_path = Some(selected_path);
            self.sqlite_path_picker_result = None;
        }
    }

    /// Drain and process all pending `BackgroundResult` messages.
    /// Extracted verbatim from `update()`.
    fn process_background_results(&mut self, ctx: &egui::Context) {
        // Check for background task results
        let mut results = Vec::new();
        if let Some(receiver) = &self.background_receiver {
            while let Ok(result) = receiver.try_recv() {
                results.push(result);
            }
        }

        for result in results {
            match result {
                models::enums::BackgroundResult::TableStructureFetched {
                    connection_id,
                    database_name,
                    table_name,
                    columns,
                    columns_detail,
                    indexes,
                    partitions,
                } => {
                    self.is_refreshing_structure = false;
                    if let Some(cols) = &columns {
                        crate::cache_data::save_columns_to_cache(
                            self,
                            connection_id,
                            &database_name,
                            &table_name,
                            cols,
                        );
                        let active_db = self
                            .query_tabs
                            .get(self.active_tab_index)
                            .and_then(|t| t.database_name.clone())
                            .unwrap_or_default();
                        let conn_db = self
                            .connections
                            .iter()
                            .find(|c| c.id == Some(connection_id))
                            .map(|c| c.database.clone())
                            .unwrap_or_default();
                        let resolved_db = if !active_db.is_empty() {
                            active_db.clone()
                        } else {
                            conn_db.clone()
                        };
                        let db_matches = active_db.eq_ignore_ascii_case(&database_name)
                            || resolved_db.eq_ignore_ascii_case(&database_name)
                            || database_name.is_empty()
                            || database_name == "main";
                        let current_table = data_table::infer_current_table_name(self);
                        let table_matches = current_table.eq_ignore_ascii_case(&table_name)
                            || (current_table.is_empty() && self.is_table_browse_mode);

                        if self.current_connection_id == Some(connection_id)
                            && db_matches
                            && table_matches
                        {
                            self.structure_columns.clear();
                            if let Some(detail) = columns_detail {
                                if !detail.is_empty() {
                                    self.structure_columns = detail;
                                } else {
                                    for (name, dtype) in cols {
                                        self.structure_columns.push(
                                            models::structs::ColumnStructInfo {
                                                name: name.clone(),
                                                data_type: dtype.clone(),
                                                ..Default::default()
                                            },
                                        );
                                    }
                                }
                            } else {
                                for (name, dtype) in cols {
                                    self.structure_columns.push(
                                        models::structs::ColumnStructInfo {
                                            name: name.clone(),
                                            data_type: dtype.clone(),
                                            ..Default::default()
                                        },
                                    );
                                }
                            }
                            self.last_structure_target =
                                Some((connection_id, database_name.clone(), table_name.clone()));
                        }
                    }
                    if let Some(idxs) = indexes {
                        crate::cache_data::save_indexes_to_cache(
                            self,
                            connection_id,
                            &database_name,
                            &table_name,
                            &idxs,
                        );
                        let active_db = self
                            .query_tabs
                            .get(self.active_tab_index)
                            .and_then(|t| t.database_name.clone())
                            .unwrap_or_default();
                        let conn_db = self
                            .connections
                            .iter()
                            .find(|c| c.id == Some(connection_id))
                            .map(|c| c.database.clone())
                            .unwrap_or_default();
                        let resolved_db = if !active_db.is_empty() {
                            active_db.clone()
                        } else {
                            conn_db.clone()
                        };
                        let db_matches = active_db.eq_ignore_ascii_case(&database_name)
                            || resolved_db.eq_ignore_ascii_case(&database_name)
                            || database_name.is_empty()
                            || database_name == "main";
                        let current_table = data_table::infer_current_table_name(self);
                        let clean_cur = current_table
                            .trim_matches(['`', '"', '[', ']'])
                            .to_lowercase();
                        let clean_tbl =
                            table_name.trim_matches(['`', '"', '[', ']']).to_lowercase();
                        let table_matches = clean_cur == clean_tbl
                            || (clean_cur.is_empty() && self.is_table_browse_mode)
                            || clean_cur.contains(&clean_tbl)
                            || clean_tbl.contains(&clean_cur);

                        debug!(
                            "[UI] TableStructureFetched conn={} db='{}' tbl='{}' idxs={} (cur_conn={:?}, cur_tbl='{}', db_ok={}, tbl_ok={})",
                            connection_id,
                            database_name,
                            table_name,
                            idxs.len(),
                            self.current_connection_id,
                            current_table,
                            db_matches,
                            table_matches
                        );

                        if self.current_connection_id == Some(connection_id)
                            && db_matches
                            && table_matches
                        {
                            self.structure_indexes = idxs;
                            debug!(
                                "[UI] structure_indexes UPDATED! count={}",
                                self.structure_indexes.len()
                            );
                        }
                    }
                    if let Some(parts) = partitions {
                        if !parts.is_empty() {
                            crate::cache_data::save_partitions_to_cache(
                                self,
                                connection_id,
                                &database_name,
                                &table_name,
                                &parts,
                            );
                        }
                    }
                    self.is_refreshing_structure = false;
                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::RefreshComplete {
                    connection_id,
                    success,
                    databases,
                } => {
                    // Remove from refreshing and pending sets
                    self.refreshing_connections.remove(&connection_id);
                    self.pending_connection_pools.remove(&connection_id);

                    if success {
                        self.connection_errors.remove(&connection_id);
                        self.auto_sync_disabled.remove(&connection_id);
                        self.record_connection_synced(connection_id);
                        debug!(
                            "✅ Background refresh completed successfully for connection {}",
                            connection_id
                        );

                        // Extract expansion state — only present when refresh_connection
                        // cleared the tree (user-triggered refresh). For background-only
                        // auto-syncs the tree is untouched and no reload is needed.
                        let expansion_state = self.pending_expansion_restore.remove(&connection_id);
                        let is_full_refresh = expansion_state.is_some();

                        if is_full_refresh {
                            // Re-expand connection node to show fresh data
                            let node_found = if let Some(conn_node) =
                                Self::find_connection_node_recursive(
                                    &mut self.items_tree,
                                    connection_id,
                                ) {
                                debug!("   ✅ Found connection node: {}", conn_node.name);
                                if let Some(state) = expansion_state {
                                    debug!(
                                        "🔄 Restoring {} expansion states for connection {}",
                                        state.len(),
                                        connection_id
                                    );
                                    conn_node.is_loaded = false;
                                    Self::restore_expansion_state(conn_node, &state);
                                    debug!("   ✅ Expansion state restored");
                                    Self::mark_expanded_nodes_loaded(conn_node);
                                    debug!("   ✅ Expanded nodes marked for loading");
                                }
                                true
                            } else {
                                false
                            };

                            if !node_found {
                                debug!(
                                    "   ❌ Connection node {} not found in tree!",
                                    connection_id
                                );
                            }

                            // Mark for auto-load only when the tree was actually cleared
                            self.pending_auto_load.insert(connection_id);
                            debug!(
                                "📂 Marked connection {} for auto-load after restore",
                                connection_id
                            );
                        } else {
                            // Background-only auto-sync: update in-memory DB cache
                            if !databases.is_empty() {
                                self.database_cache.insert(connection_id, databases.clone());
                                self.database_cache_time
                                    .insert(connection_id, std::time::Instant::now());
                            } else {
                                self.database_cache.remove(&connection_id);
                                self.database_cache_time.remove(&connection_id);
                            }

                            // Use the databases list that was read-back in the background thread
                            // (inside the same SQLite connection as the write) — no WAL race.
                            debug!(
                                "[REFRESH-COMPLETE] non-full-refresh for conn={} got {} databases inline",
                                connection_id,
                                databases.len()
                            );

                            // Populate DatabasesFolder node directly with the inline data
                            if let Some(conn_node) = Self::find_connection_node_recursive(
                                &mut self.items_tree,
                                connection_id,
                            ) {
                                conn_node.is_loaded = false;
                                for child in &mut conn_node.children {
                                    if child.node_type == models::enums::NodeType::DatabasesFolder {
                                        if !databases.is_empty() {
                                            child.children.clear();
                                            for db_name in &databases {
                                                let mut db_node = models::structs::TreeNode::new(
                                                    db_name.clone(),
                                                    models::enums::NodeType::Database,
                                                );
                                                db_node.connection_id = Some(connection_id);
                                                db_node.database_name = Some(db_name.clone());
                                                db_node.is_loaded = false;

                                                let mut tables_folder =
                                                    models::structs::TreeNode::new(
                                                        "Tables".to_string(),
                                                        models::enums::NodeType::TablesFolder,
                                                    );
                                                tables_folder.connection_id = Some(connection_id);
                                                tables_folder.database_name = Some(db_name.clone());
                                                tables_folder.is_loaded = false;

                                                let mut views_folder =
                                                    models::structs::TreeNode::new(
                                                        "Views".to_string(),
                                                        models::enums::NodeType::ViewsFolder,
                                                    );
                                                views_folder.connection_id = Some(connection_id);
                                                views_folder.database_name = Some(db_name.clone());
                                                views_folder.is_loaded = false;

                                                let mut sp_folder = models::structs::TreeNode::new(
                                                    "Stored Procedures".to_string(),
                                                    models::enums::NodeType::StoredProceduresFolder,
                                                );
                                                sp_folder.connection_id = Some(connection_id);
                                                sp_folder.database_name = Some(db_name.clone());
                                                sp_folder.is_loaded = false;

                                                db_node.children =
                                                    vec![tables_folder, views_folder, sp_folder];
                                                child.children.push(db_node);
                                            }
                                            child.is_loaded = true;
                                        } else {
                                            // sync succeeded but server returned 0 databases — keep unloaded
                                            child.is_loaded = false;
                                        }
                                        break;
                                    }
                                }
                            }
                            debug!(
                                "✅ Background auto-sync complete for connection {} — tree populated with {} databases",
                                connection_id,
                                databases.len()
                            );
                        }

                        // Request UI repaint to show updated data
                        ctx.request_repaint();
                    } else {
                        debug!("Background refresh failed for connection {}", connection_id);
                        self.connection_errors
                            .insert(connection_id, "Connection refresh failed".to_string());
                        // Matikan auto-sync koneksi ini agar idle-sync tidak mencoba ulang tiap 15 detik
                        if self.auto_sync_disabled.insert(connection_id) {
                            log::warn!(
                                "[AUTO-SYNC] disabling auto-sync for connection {} after failed refresh; refresh manually to re-enable",
                                connection_id
                            );
                        }
                        // Clean up pending restore state on failure
                        self.pending_expansion_restore.remove(&connection_id);
                        ctx.request_repaint();
                    }
                }
                models::enums::BackgroundResult::ConnectionFailed {
                    connection_id,
                    error_message,
                } => {
                    self.refreshing_connections.remove(&connection_id);
                    self.pending_connection_pools.remove(&connection_id);
                    self.fetching_databases.remove(&connection_id);
                    self.pending_expansion_restore.remove(&connection_id);
                    self.connection_errors
                        .insert(connection_id, error_message.clone());
                    if self.pool_wait_in_progress
                        && self.pool_wait_connection_id == Some(connection_id)
                    {
                        self.pool_wait_in_progress = false;
                        self.pool_wait_connection_id = None;
                        self.pool_wait_query.clear();
                        self.pool_wait_started_at = None;
                        self.query_execution_in_progress = false;
                        self.toasts
                            .error(format!("Connection failed: {}", error_message));
                        if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                            tab.query_message = format!("Connection error: {}", error_message);
                            tab.query_message_is_error = true;
                        }
                    }
                    self.toasts
                        .error(format!("Connection failed: {}", error_message));
                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::TestConnectionComplete { success, message } => {
                    self.test_connection_in_progress = false;
                    self.test_connection_status = Some((success, message));
                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::PrefetchProgress {
                    connection_id,
                    completed,
                    total,
                } => {
                    // Update prefetch progress
                    self.prefetch_progress
                        .insert(connection_id, (completed, total));
                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::PrefetchComplete { connection_id } => {
                    // Prefetch completed
                    self.prefetch_in_progress.remove(&connection_id);
                    self.prefetch_progress.remove(&connection_id);
                    debug!("Prefetch completed for connection {}", connection_id);
                    // Reload any already-expanded table/view folders so newly-cached
                    // tables become visible without the user having to re-click.
                    self.refresh_all_table_folders(connection_id);
                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::SqlitePathPicked { path } => {
                    self.temp_sqlite_path = Some(path);
                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::DatabasesFetched {
                    connection_id,
                    databases,
                } => {
                    debug!(
                        "✅ Received background databases fetch result: {} databases",
                        databases.len()
                    );
                    self.refreshing_connections.remove(&connection_id);
                    self.pending_connection_pools.remove(&connection_id);
                    self.connection_errors.remove(&connection_id);
                    self.fetching_databases.remove(&connection_id);

                    // Update in-memory cache
                    self.database_cache.insert(connection_id, databases.clone());
                    self.database_cache_time
                        .insert(connection_id, std::time::Instant::now());

                    // Persist to SQLite cache so load_databases_for_folder can read it
                    cache_data::save_databases_to_cache(self, connection_id, &databases);

                    // Immediately populate the DatabasesFolder tree node from the
                    // freshly-saved cache so the user doesn't need to re-click.
                    // We find the DatabasesFolder child of the connection node and
                    // call load_databases_for_folder on it directly.
                    if let Some(conn_node) =
                        Self::find_connection_node_recursive(&mut self.items_tree, connection_id)
                    {
                        conn_node.is_loaded = false;
                        // Find the DatabasesFolder child and reload it if it is expanded
                        for child in &mut conn_node.children {
                            if child.node_type == models::enums::NodeType::DatabasesFolder {
                                child.is_loaded = false;
                                // Clear the "Syncing..." / "Loading..." placeholder
                                child.children.clear();
                                for db_name in &databases {
                                    let mut db_node = models::structs::TreeNode::new(
                                        db_name.clone(),
                                        models::enums::NodeType::Database,
                                    );
                                    db_node.connection_id = Some(connection_id);
                                    db_node.database_name = Some(db_name.clone());
                                    db_node.is_loaded = false;

                                    let mut tables_folder = models::structs::TreeNode::new(
                                        "Tables".to_string(),
                                        models::enums::NodeType::TablesFolder,
                                    );
                                    tables_folder.connection_id = Some(connection_id);
                                    tables_folder.database_name = Some(db_name.clone());
                                    tables_folder.is_loaded = false;

                                    let mut views_folder = models::structs::TreeNode::new(
                                        "Views".to_string(),
                                        models::enums::NodeType::ViewsFolder,
                                    );
                                    views_folder.connection_id = Some(connection_id);
                                    views_folder.database_name = Some(db_name.clone());
                                    views_folder.is_loaded = false;

                                    let mut sp_folder = models::structs::TreeNode::new(
                                        "Stored Procedures".to_string(),
                                        models::enums::NodeType::StoredProceduresFolder,
                                    );
                                    sp_folder.connection_id = Some(connection_id);
                                    sp_folder.database_name = Some(db_name.clone());
                                    sp_folder.is_loaded = false;

                                    db_node.children = vec![tables_folder, views_folder, sp_folder];
                                    child.children.push(db_node);
                                }
                                child.is_loaded = true;
                                break;
                            }
                        }
                    }

                    // Refresh UI
                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::RedisKeysFetched {
                    connection_id,
                    database_name,
                    keys,
                } => {
                    log::debug!(
                        "[redis_keys] UI received fetch result conn={} keyspace={} keys={}",
                        connection_id,
                        database_name,
                        keys.len()
                    );
                    debug!(
                        "✅ Redis keys fetched for db '{}': {} keys",
                        database_name,
                        keys.len()
                    );

                    // Remove from in-progress set
                    self.fetching_redis_keys
                        .remove(&(connection_id, database_name.clone()));

                    // Group keys by type
                    let mut keys_by_type: std::collections::HashMap<String, Vec<String>> =
                        std::collections::HashMap::new();
                    for (key, key_type) in keys {
                        keys_by_type.entry(key_type).or_default().push(key);
                    }
                    let no_keys_found = keys_by_type.is_empty();

                    // Locate the database node in the tree and populate it
                    for root in &mut self.items_tree {
                        if let Some(db_node) = crate::window_egui::Tabular::find_redis_database_node(
                            root,
                            connection_id,
                            &Some(database_name.clone()),
                        ) {
                            log::debug!(
                                "[redis_keys] found UI node '{}' for conn={} keyspace={}",
                                db_node.name,
                                connection_id,
                                database_name
                            );
                            db_node.children.clear();

                            let mut sorted_types: Vec<_> = keys_by_type.into_iter().collect();
                            sorted_types.sort_by(|a, b| a.0.cmp(&b.0));

                            for (data_type, type_keys) in sorted_types {
                                let folder_name = match data_type.as_str() {
                                    "string" => "Strings",
                                    "hash" => "Hashes",
                                    "list" => "Lists",
                                    "set" => "Sets",
                                    "zset" => "Sorted Sets",
                                    "stream" => "Streams",
                                    other => other,
                                };
                                let mut type_folder = models::structs::TreeNode::new(
                                    format!("{} ({})", folder_name, type_keys.len()),
                                    models::enums::NodeType::TablesFolder,
                                );
                                type_folder.connection_id = Some(connection_id);
                                type_folder.database_name = Some(database_name.clone());
                                type_folder.is_expanded = false;
                                type_folder.is_loaded = true;

                                for key in type_keys {
                                    let mut key_node = models::structs::TreeNode::new(
                                        key,
                                        models::enums::NodeType::Table,
                                    );
                                    key_node.connection_id = Some(connection_id);
                                    key_node.database_name = Some(database_name.clone());
                                    type_folder.children.push(key_node);
                                }
                                db_node.children.push(type_folder);
                            }

                            db_node.is_loaded = true;
                            break;
                        }
                    }

                    if no_keys_found {
                        log::warn!(
                            "[redis_keys] no keys or no types available for conn={} keyspace={}",
                            connection_id,
                            database_name
                        );
                    }

                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::RedisBrowserStateFetched {
                    connection_id,
                    state,
                } => {
                    self.fetching_redis_browser.remove(&connection_id);

                    let keys_to_cache: Vec<(String, String)> = state
                        .keys
                        .iter()
                        .map(|entry| (entry.key_name.clone(), entry.key_type.clone()))
                        .collect();
                    if !state.keyspace_label.is_empty() && !keys_to_cache.is_empty() {
                        cache_data::save_redis_browser_keys_to_cache(
                            self,
                            connection_id,
                            &state.keyspace_label,
                            &keys_to_cache,
                        );
                    }

                    for tab in &mut self.query_tabs {
                        if tab.connection_id == Some(connection_id)
                            && tab.redis_browser_state.is_some()
                        {
                            let mut merged_state = state.clone();
                            if let Some(previous_state) = tab.redis_browser_state.as_ref() {
                                merged_state.filter_text = previous_state.filter_text.clone();
                                merged_state.type_filter = previous_state.type_filter.clone();
                                merged_state.remote_search_in_progress = false;
                                merged_state.last_remote_search =
                                    previous_state.last_remote_search.clone();
                                merged_state.auto_refresh_enabled =
                                    previous_state.auto_refresh_enabled;
                                merged_state.auto_refresh_interval_seconds =
                                    previous_state.auto_refresh_interval_seconds.max(1);
                                merged_state.auto_refresh_last_run =
                                    previous_state.auto_refresh_last_run;
                                merged_state.selected_key = previous_state.selected_key.clone();
                                merged_state.selected_key_type =
                                    previous_state.selected_key_type.clone();
                                merged_state.preview = previous_state.preview.clone();
                                if !previous_state
                                    .last_error
                                    .as_deref()
                                    .unwrap_or_default()
                                    .is_empty()
                                {
                                    merged_state.last_error = previous_state.last_error.clone();
                                }
                            } else {
                                merged_state.auto_refresh_enabled = true;
                                merged_state.auto_refresh_interval_seconds =
                                    self.redis_browser_auto_refresh_default_seconds.max(1);
                            }
                            tab.redis_browser_state = Some(merged_state);
                        }
                    }

                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::RedisBrowserSearchFetched {
                    connection_id,
                    database_name,
                    search_text,
                    keys,
                } => {
                    let mut merged_keys_for_cache: Option<Vec<(String, String)>> = None;

                    for tab in &mut self.query_tabs {
                        if tab.connection_id == Some(connection_id)
                            && let Some(state) = &mut tab.redis_browser_state
                        {
                            state.remote_search_in_progress = false;
                            state.last_remote_search = Some(search_text.clone());

                            for (key_name, key_type) in &keys {
                                if !state.keys.iter().any(|entry| entry.key_name == *key_name) {
                                    state.keys.push(models::structs::RedisBrowserKeyEntry {
                                        key_name: key_name.clone(),
                                        key_type: key_type.clone(),
                                        ttl_label: if database_name
                                            == crate::driver_redis::REDIS_CLUSTER_KEYSPACE
                                        {
                                            "Cluster".to_string()
                                        } else {
                                            database_name.clone()
                                        },
                                        size_label: "-".to_string(),
                                    });
                                }
                            }

                            state
                                .keys
                                .sort_by(|left, right| left.key_name.cmp(&right.key_name));
                            state.status_text = if keys.is_empty() {
                                format!("No Redis server matches for '{}'", search_text)
                            } else {
                                format!(
                                    "Loaded {} Redis server matches for '{}'",
                                    keys.len(),
                                    search_text
                                )
                            };
                            state.last_error = None;

                            merged_keys_for_cache = Some(
                                state
                                    .keys
                                    .iter()
                                    .map(|entry| (entry.key_name.clone(), entry.key_type.clone()))
                                    .collect(),
                            );
                        }
                    }

                    if let Some(keys_to_cache) = merged_keys_for_cache
                        && !database_name.is_empty()
                    {
                        cache_data::save_redis_browser_keys_to_cache(
                            self,
                            connection_id,
                            &database_name,
                            &keys_to_cache,
                        );
                    }

                    ctx.request_repaint();
                }
                models::enums::BackgroundResult::UpdateCheckComplete { result } => {
                    // Finish check state first
                    self.update_check_in_progress = false;
                    let was_manual = self.manual_update_check;
                    self.manual_update_check = false;

                    // Defer actions requiring mutable self in separate block to avoid borrow overlap
                    match result {
                        Ok(info) => {
                            let update_available = info.update_available;
                            self.update_info = Some(info.clone());
                            self.update_check_error = None;
                            if was_manual {
                                self.show_update_dialog = true;
                            } else if update_available
                                && crate::platform_prefs::current()
                                    .update_skipped_version
                                    .as_deref()
                                    != Some(info.latest_version.as_str())
                            {
                                self.show_update_notification = true;
                                // M8: unduh di latar belakang hanya bila diizinkan
                                // preferensi/kebijakan; selain itu cukup notifikasi.
                                if crate::platform_prefs::effective_auto_download()
                                    && !self.update_download_started
                                    && !self.update_download_in_progress
                                {
                                    self.update_download_started = true;
                                    // Start download after loop ends via flag (can't call method that mutably borrows self again inside borrow scope)
                                }
                            }
                        }
                        Err(err) => {
                            self.update_check_error = Some(err);
                            self.show_update_dialog = true;
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }

        // Petakan job ke tab asalnya dan batalkan job milik tab yang sudah
        // ditutup sebelum hasilnya diproses.
        self.sync_job_tabs();
        self.sync_tab_tx_state();
        self.poll_folder_fetches();
        self.poll_ui_tasks();
        self.poll_redis_key_search();
        self.poll_view_ddl();
        self.cancel_jobs_of_closed_tabs();
        while let Ok(message) = self.query_result_receiver.try_recv() {
            self.handle_query_result_message(message);
            ctx.request_repaint();
        }

        while let Ok((tab_id, result)) = self.dba_result_receiver.try_recv() {
            log::debug!(
                "[DBA-MONITOR] UI received result for tab_id={}, is_ok={}",
                tab_id,
                result.is_ok()
            );
            // Tab sudah ditutup: buang hasilnya (jangan mendarat di tab lain).
            if let Some(tab) = self.query_tabs.iter_mut().find(|t| t.id == tab_id) {
                if let Some(state) = &mut tab.dba_monitor_state {
                    state.is_loading = false;
                    state.last_refreshed = Some(std::time::Instant::now());
                    match result {
                        Ok(snapshot) => {
                            state.processes = snapshot.processes;
                            state.own_pid = snapshot.own_pid;
                            // Info (bukan error), mis. blocking MySQL tidak terbaca.
                            state.status_message = snapshot.notice.map(|n| (n, false));
                        }
                        Err(err) => {
                            state.status_message = Some((format!("Error: {}", err), true));
                        }
                    }
                }
            }
            ctx.request_repaint();
        }

        while let Ok((tab_id, result)) = self.server_metrics_receiver.try_recv() {
            let now = std::time::Instant::now();
            if let Some(state) = self
                .query_tabs
                .iter_mut()
                .find(|t| t.id == tab_id)
                .and_then(|t| t.dba_monitor_state.as_mut())
            {
                match result {
                    crate::server_metrics::MetricsResult::Counters(res) => {
                        state.is_loading = false;
                        state.last_refreshed = Some(now);
                        match res {
                            Ok(counters) => state.dashboard.push_counters(now, counters),
                            Err(e) => {
                                log::debug!("[DBA-METRICS] counters failed: {e}");
                                state.dashboard.error = Some(e);
                            }
                        }
                    }
                    crate::server_metrics::MetricsResult::Slow(res) => {
                        state.dashboard.slow_loading = false;
                        state.dashboard.slow_loaded_at = Some(now);
                        match res {
                            Ok(rows) => {
                                state.dashboard.slow = rows;
                                state.dashboard.slow_error = None;
                            }
                            Err(e) => state.dashboard.slow_error = Some(e),
                        }
                    }
                }
            }
            ctx.request_repaint();
        }

        while let Ok((tab_id, result)) = self.user_manager_result_receiver.try_recv() {
            log::debug!("[USER-MGR] UI received result for tab_id={}", tab_id);
            if let Some(tab) = self.query_tabs.iter_mut().find(|t| t.id == tab_id) {
                if let Some(state) = &mut tab.user_manager_state {
                    state.is_loading = false;
                    match result {
                        crate::user_manager::UserManagerResult::Data(res) => {
                            state.last_refreshed = Some(std::time::Instant::now());
                            match res {
                                Ok(payload) => {
                                    log::debug!(
                                        "[USER-MGR] UI applied payload: {} users, {} roles",
                                        payload.users.len(),
                                        payload.roles.len()
                                    );
                                    state.users = payload.users;
                                    state.roles = payload.roles;
                                    state.object_grants = payload.object_grants.clone();
                                    state.original_grants = payload.object_grants;
                                    state.all_privileges_map = payload.all_privileges_map;
                                    state.executed_queries = payload.executed_queries;
                                    if state.selected_user_index.is_none()
                                        && !state.users.is_empty()
                                    {
                                        state.selected_user_index = Some(0);
                                        state.selected_grantee =
                                            Some(state.users[0].username.clone());
                                        state.selected_grantee_host = state.users[0].host.clone();
                                    }
                                    let db_type = tab
                                        .connection_id
                                        .and_then(|cid| {
                                            self.connections.iter().find(|c| c.id == Some(cid))
                                        })
                                        .map(|c| c.connection_type.clone());
                                    state.sync_grants_for_selected_grantee(db_type.as_ref());
                                    state.status_message = None;
                                }
                                Err(err) => {
                                    log::error!("[USER-MGR] UI received error: {}", err);
                                    state.status_message = Some((format!("Error: {}", err), true));
                                    state.show_diagnostics_panel = true;
                                }
                            }
                        }
                        crate::user_manager::UserManagerResult::CommandExecuted {
                            action_name,
                            sql,
                            result,
                        } => {
                            if !sql.is_empty() {
                                state.generated_sql_log.push(sql);
                            }
                            match result {
                                Ok(msg) => {
                                    state.status_message =
                                        Some((format!("{}: {}", action_name, msg), false));
                                }
                                Err(err) => {
                                    state.status_message =
                                        Some((format!("{} failed: {}", action_name, err), true));
                                }
                            }
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    /// Render the resizable left sidebar (connections/queries/history tree).
    /// Extracted verbatim from `update()`.
    /// Shared search box used by the Connections/Queries/Compare tabs. Text is stored
    /// in one field (`database_search_text`) so switching tabs doesn't reset the query.
    fn render_sidebar_search_box(&mut self, ui: &mut egui::Ui, hint: &str) {
        let search_response =
            style::render_search_field(ui, &mut self.database_search_text, hint, f32::INFINITY);

        if search_response.changed() {
            self.update_all_database_search_results();
        }
    }

    fn render_left_sidebar(&mut self, root_ui: &mut egui::Ui) {
        let ctx = &root_ui.ctx().clone();
        // Tab Integration Testing menyembunyikan sidebar (user tetap bisa membukanya).
        crate::window_egui::integration_test_ui::sync_sidebar(self);
        crate::window_egui::activity_bar::render_activity_bar(self, root_ui);
        self.sync_single_pane(ctx);
        if !self.sidebar_visible {
            return;
        }
        if super::device_profile::single_pane(ctx) {
            super::device_profile::full_pane("sidebar_pane", root_ui, |ui| {
                self.render_sidebar_panel(ui);
            });
        } else {
            self.render_sidebar_panel(root_ui);
        }
    }

    /// Layar sempit: sidebar dan panel AI bergantian, yang baru dibuka menang.
    fn sync_single_pane(&mut self, ctx: &egui::Context) {
        if super::device_profile::one_side_panel(ctx) {
            let id = egui::Id::new("side_panels_state");
            let now = (self.sidebar_visible, self.show_ai_panel);
            let before = ctx.data(|d| d.get_temp(id)).unwrap_or(now);
            (self.sidebar_visible, self.show_ai_panel) =
                super::device_profile::exclusive_panels(before, now);
            ctx.data_mut(|d| d.insert_temp(id, (self.sidebar_visible, self.show_ai_panel)));
        }
        super::device_profile::publish_pane_covered(
            ctx,
            super::device_profile::single_pane(ctx) && (self.sidebar_visible || self.show_ai_panel),
        );
    }

    fn render_sidebar_panel(&mut self, root_ui: &mut egui::Ui) {
        let ctx = &root_ui.ctx().clone();
        {
            // Batas mengikuti lebar jendela supaya panel tengah tidak terjepit
            // di iPad Split View / Slide Over (M11).
            let width = ctx.content_rect().width();
            let full = super::device_profile::single_pane(ctx);
            let max_sidebar = if full {
                root_ui.available_width()
            } else {
                (width * 0.85).clamp(200.0, 600.0)
            };
            let min_sidebar = if full {
                max_sidebar
            } else {
                260.0_f32.min(max_sidebar)
            };
            // Id terpisah: lebar penuh di ponsel tidak boleh menimpa lebar pilihan pengguna.
            egui::Panel::left(if full { "sidebar_full" } else { "sidebar" })
                .resizable(true)
                .default_size(340.0_f32.min(max_sidebar))
                .min_size(min_sidebar)
                .max_size(max_sidebar)
                // Reduce default inner padding so tree rows (connection/database/table) start closer to the left edge
                .frame(
                    egui::Frame::default()
                        .fill(super::style::nav_surface(ctx))
                        .inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 6 }),
                )
                .show(root_ui, |ui| {
                    // Panel proses background: dasar sidebar, sama di semua tab.
                    crate::window_egui::db_jobs::sync_db_jobs(self);
                    crate::window_egui::background_dock::render_background_dock(&mut self.background_tasks, ui);
                    ui.vertical(|ui| {
                        // Top bar for sidebar tabs matching query tab bar height and alignment
                        let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(ctx, self.ui_mode);
                        let top_bar_height = metrics.tab_button_height;
                        let available_width = ui.available_width();
                        let (bar_rect, _) = ui.allocate_exact_size(
                            egui::vec2(available_width, top_bar_height),
                            egui::Sense::hover(),
                        );
                        // Bar menyatu dengan permukaan sidebar; cukup satu garis pemisah
                        // tipis di bawah tempat underline tab aktif "duduk".
                        ui.painter().hline(
                            bar_rect.x_range(),
                            bar_rect.bottom() - 0.5,
                            egui::Stroke::new(1.0, style::nav_border(ctx)),
                        );

                        // Judul panel; pilihan panel pindah ke activity bar.
                        let title = match self.selected_menu.as_str() {
                            "Database" => "DATABASES",
                            "APIs" => "APIS",
                            "Git" => "GIT",
                            "Collaborations" => "TEAM",
                            other => other,
                        };
                        ui.painter().text(
                            egui::pos2(bar_rect.left() + 2.0, bar_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            title,
                            egui::FontId::proportional(11.0),
                            ui.visuals().weak_text_color(),
                        );

                        // Sub-tab Database dirender di luar ScrollArea supaya tetap diam
                        // (statis) saat isi sidebar di-scroll.
                        if self.selected_menu == "Database" {
                            // ── Sub-tabs: Connections / Queries / Compare ──────────
                            // (Riwayat query pindah ke panel geser di editor: `history_panel`.)
                            // These used to be stacked accordions sharing one scroll
                            // area. They're now compact icon sub-tabs nested right
                            // under "Database" (like VS Code's view-container
                            // sub-views) so each gets full space + a contextual "+".
                            let segments = [
                                style::NavSegment { key: "Connections", icon: egui_icons::icons::ICON_CABLE.codepoint, label: crate::i18n::tr("Connections") },
                                style::NavSegment { key: "Queries", icon: egui_icons::icons::ICON_CODE.codepoint, label: crate::i18n::tr("Queries") },
                                style::NavSegment { key: "Comparisons", icon: egui_icons::icons::ICON_DIFFERENCE.codepoint, label: crate::i18n::tr("Compare") },
                            ];
                            let seg_height = if metrics.is_touch { 40.0 } else { 32.0 };
                            if let Some(key) = style::render_segmented_nav(
                                ui,
                                "db_sub_nav",
                                &segments,
                                &self.selected_database_sub_menu,
                                seg_height,
                            ) {
                                self.selected_database_sub_menu = key.to_string();
                            }
                        }

                        // Middle section with scrollable content
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            match self.selected_menu.as_str() {
                                "Database" => {
                                    match self.selected_database_sub_menu.as_str() {
                                "Connections" => {
                                    self.render_sidebar_search_box(ui, "Search connections…");
                                    ui.add_space(4.0);

                                    let db_area_response = ui.interact(
                                        ui.available_rect_before_wrap(),
                                        egui::Id::new("database_area"),
                                        egui::Sense::click(),
                                    );
                                    db_area_response.context_menu(|ui| {
                                        if ui.button(format!("{} Create Folder", egui_icons::icons::ICON_CREATE_NEW_FOLDER.codepoint)).clicked() {
                                            self.subfolder_parent_path = String::new();
                                            self.new_subfolder_name.clear();
                                            self.show_create_subfolder_dialog = true;
                                            ui.close();
                                        }
                                        if ui.button(format!("{} Add Connection", egui_icons::icons::ICON_ADD.codepoint)).clicked() {
                                            self.new_connection.folder = Some("Default".to_string());
                                            self.show_add_connection = true;
                                            ui.close();
                                        }
                                        if crate::platform_caps::has(crate::platform_caps::Capability::Git) && ui
                                            .button(format!(
                                                "{} Add from Git Folder…",
                                                egui_icons::icons::ICON_AUTO_AWESOME.codepoint
                                            ))
                                            .on_hover_text("Create the connections, API folders and diagrams of a repository from its .env, docker-compose and config files")
                                            .clicked()
                                        {
                                            ui.close();
                                            crate::window_egui::repo_setup_jobs::pick_and_start(self);
                                        }
                                    });
                                    if let Some((configured, used)) =
                                        crate::sidebar_database::local_db_fallback()
                                    {
                                        let msg = format!(
                                            "Your data folder {} could not be opened. Tabular is using a temporary local database at {}, so your saved connections are not shown. Reconnect the drive or fix the folder permissions, then restart Tabular.",
                                            configured.display(),
                                            used.display()
                                        );
                                        self.toasts.warning_once("local-db-fallback", msg.clone());
                                        ui.colored_label(
                                            egui::Color32::from_rgb(230, 150, 40),
                                            "Using a temporary local database",
                                        )
                                        .on_hover_text(msg);
                                    }
                                    if self.connections.is_empty() && self.items_tree.is_empty() {
                                        ui.add_space(8.0);
                                        ui.label(egui::RichText::new("No connections yet").strong());
                                        ui.label(
                                            egui::RichText::new(
                                                "Add your database, or explore Tabular with a small sample SQLite database.",
                                            )
                                            .weak(),
                                        );
                                        ui.add_space(6.0);
                                        if ui.add(style::btn_primary_ctx(ui.ctx(), "Add Connection…")).clicked() {
                                            self.new_connection.folder = Some("Default".to_string());
                                            self.show_add_connection = true;
                                        }
                                        if ui.button("Open Sample Database").clicked() {
                                            self.add_sample_database();
                                        }
                                    } else {
                                        self.render_tree_for_database_section(ui);
                                    }
                                    ui.add_space(4.0);
                                }
                                "Queries" => {
                                    self.render_sidebar_search_box(ui, "Search queries…");
                                    ui.add_space(4.0);

                                    let is_searching_queries = !self.database_search_text.trim().is_empty();
                                    let queries_tree = if is_searching_queries {
                                        std::mem::take(&mut self.filtered_queries_tree)
                                    } else {
                                        std::mem::take(&mut self.queries_tree)
                                    };

                                    let (mut queries_tree, hidden_query_roots) =
                                        crate::window_egui::project_ui::split_query_roots(self, queries_tree);
                                    let query_files_to_open = self.render_tree(ui, &mut queries_tree, false);
                                    let queries_tree =
                                        crate::window_egui::project_ui::merge_roots(queries_tree, hidden_query_roots);

                                    if is_searching_queries {
                                        self.filtered_queries_tree = queries_tree;
                                    } else {
                                        self.queries_tree = queries_tree;
                                    }

                                    let had_query_open_request = !query_files_to_open.is_empty();
                                    for (filename, content, file_path, _) in query_files_to_open {
                                        if file_path.is_empty() {
                                            log::debug!("✅ Processing query click: New unsaved tab '{}'", filename);
                                            crate::editor::create_new_tab(self, filename, content);
                                        } else {
                                            log::debug!("✅ Processing query click: Opening file '{}'", file_path);
                                            if let Err(err) = sidebar_query::open_query_file(self, &file_path) {
                                                log::debug!("❌ Failed to open query file '{}': {}", file_path, err);
                                            }
                                        }
                                    }
                                    if had_query_open_request {
                                        ui.ctx().request_repaint();
                                    }
                                    ui.add_space(4.0);

                                    if let Some(folder_path) = ui.ctx().data_mut(|d| {
                                        d.remove_temp::<String>(egui::Id::new("query_import_folder_req"))
                                    }) {
                                        sidebar_query::prompt_open_sql_file(self, Some(folder_path));
                                    }

                                    if self.queries_tree.is_empty() && !is_searching_queries {
                                        ui.add_space(8.0);
                                        ui.label("No saved queries yet");
                                        ui.label("Create a query with the + button, or open a .sql file.");
                                        ui.add_space(4.0);
                                        if ui.button(format!("{} Open .sql File", egui_icons::icons::ICON_FOLDER_OPEN.codepoint)).clicked() {
                                            sidebar_query::prompt_open_sql_file(self, None);
                                        }
                                    }

                                    if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
                                        sidebar_query::render_queries_drop_zone(ui);
                                    }

                                    // Empty bottom space context menu (without blocking tree click events)
                                    if ui.available_height() > 10.0 {
                                        let empty_response = ui.allocate_response(
                                            ui.available_size(),
                                            egui::Sense::click(),
                                        );
                                        empty_response.context_menu(|ui| {
                                            if ui.button(format!("{} Open .sql File…", egui_icons::icons::ICON_FOLDER_OPEN.codepoint)).clicked() {
                                                sidebar_query::prompt_open_sql_file(self, None);
                                                ui.close();
                                            }
                                            if ui.button(format!("{} Create Folder", egui_icons::icons::ICON_CREATE_NEW_FOLDER.codepoint)).clicked() {
                                                self.show_create_folder_dialog = true;
                                                ui.close();
                                            }
                                        });
                                    }
                                }
                                "Comparisons" => {
                                    self.render_sidebar_search_box(ui, "Search comparisons…");
                                    ui.add_space(4.0);
                                    let filter = self.database_search_text.clone();
                                    crate::window_egui::multi_compare_ui::render_sidebar(self, ui, &filter);
                                }
                                _ => {}
                                    }
                                }
                                "Collaborations" => {
                                    // ── Sub-tabs: Teams / Collaboration ──────────
                                    let segments = [
                                        style::NavSegment { key: "Teams", icon: egui_icons::icons::ICON_GROUPS.codepoint, label: "Teams" },
                                        style::NavSegment { key: "Collaboration", icon: egui_icons::icons::ICON_CLOUD.codepoint, label: "Collaboration" },
                                        style::NavSegment { key: "Projects", icon: egui_icons::icons::ICON_WORKSPACES.codepoint, label: "Projects" },
                                    ];
                                    let seg_height = if metrics.is_touch { 40.0 } else { 32.0 };
                                    if let Some(key) = style::render_segmented_nav(
                                        ui,
                                        "collab_sub_nav",
                                        &segments,
                                        &self.selected_collab_sub_menu,
                                        seg_height,
                                    ) {
                                        let was_active = self.selected_collab_sub_menu == key;
                                        self.selected_collab_sub_menu = key.to_string();
                                        if !was_active {
                                            if key == "Teams" {
                                                crate::sync::ui_teams::refresh_teams(self);
                                            } else if key == "Collaboration" {
                                                crate::sync::ui_collab::refresh_rooms(self);
                                            } else if key == "Projects" {
                                                crate::sync::ui_teams::refresh_teams(self);
                                                crate::sync::ui_teams::refresh_all_shared_folders(self);
                                            }
                                        }
                                    }

                                    match self.selected_collab_sub_menu.as_str() {
                                        "Teams" => {
                                            crate::sync::ui_teams::render_teams_content(self, ui);
                                        }
                                        "Collaboration" => {
                                            crate::sync::ui_collab::render_collab_content(self, ui);
                                        }
                                        "Projects" => {
                                            crate::window_egui::project_ui::render_collab_projects(self, ui);
                                        }
                                        _ => {}
                                    }
                                }
                                "Git" => {
                                    crate::window_egui::git_sidebar::render_git_sidebar(self, ui);
                                }
                                _ => {}
                            }

                            // ── HTTP Clients tab ───────────────────────────────────────────
                            if self.selected_menu == "APIs" {
                                crate::sidebar_collection::render_collections_sidebar(self, ui);
                            }
                        });

                        // Bottom section with add button - conditional based on active tab
                        ui.with_layout(egui::Layout::bottom_up(egui::Align::RIGHT), |ui| {
                            ui.add_space(10.0); // Bottom spacing

                            ui.horizontal(|ui| {
                                ui.add_space(5.0); // Right spacing (goes before button since layout is right-aligned)

                                match self.selected_menu.as_str() {
                                    "Database" => {
                                        match self.selected_database_sub_menu.as_str() {
                                            // Saat belum ada koneksi, empty state di atas sudah
                                            // menawarkan Add Connection; jangan tampilkan tombol ganda.
                                            "Connections" if self.connections.is_empty() && self.items_tree.is_empty() => {}
                                            "Connections" => {
                                                let plus_btn = ui.add_sized(
                                                    [24.0, 24.0],
                                                    egui::Button::new(egui::RichText::new(egui_icons::icons::ICON_ADD.codepoint).color(egui::Color32::WHITE))
                                                        .fill(style::theme_accent(ctx)),
                                                ).on_hover_text("Add Database Connection (right-click: add from a Git folder)");

                                                if plus_btn.clicked() {
                                                    self.test_connection_status = None;
                                                    self.test_connection_in_progress = false;
                                                    self.new_connection = models::structs::ConnectionConfig::default();
                                                    self.show_add_connection = true;
                                                }
                                                plus_btn.context_menu(|ui| {
                                                    if ui.button("Add Database Connection…").clicked() {
                                                        ui.close();
                                                        self.test_connection_status = None;
                                                        self.test_connection_in_progress = false;
                                                        self.new_connection = models::structs::ConnectionConfig::default();
                                                        self.show_add_connection = true;
                                                    }
                                                    if crate::platform_caps::has(crate::platform_caps::Capability::Git) && ui
                                                        .button(format!(
                                                            "{} Add from Git Folder…",
                                                            egui_icons::icons::ICON_AUTO_AWESOME.codepoint
                                                        ))
                                                        .on_hover_text("Create the connections, API folders and diagrams of a repository from its .env, docker-compose and config files")
                                                        .clicked()
                                                    {
                                                        ui.close();
                                                        crate::window_egui::repo_setup_jobs::pick_and_start(self);
                                                    }
                                                });
                                            }
                                            "Queries" => {
                                                let open_btn = ui.add_sized(
                                                    [24.0, 24.0],
                                                    egui::Button::new(egui::RichText::new(egui_icons::icons::ICON_FOLDER_OPEN.codepoint).color(egui::Color32::WHITE))
                                                        .fill(style::theme_accent(ctx)),
                                                ).on_hover_text(format!("Open SQL File ({})", self.keymap.label(crate::keymap::Action::OpenFile)));

                                                if open_btn.clicked() {
                                                    sidebar_query::prompt_open_sql_file(self, None);
                                                }

                                                let plus_btn = ui.add_sized(
                                                    [24.0, 24.0],
                                                    egui::Button::new(egui::RichText::new(egui_icons::icons::ICON_ADD.codepoint).color(egui::Color32::WHITE))
                                                        .fill(style::theme_accent(ctx)),
                                                ).on_hover_text("New Query");

                                                if plus_btn.clicked() {
                                                    editor::create_new_tab(self, "Untitled Query".to_string(), String::new());
                                                }
                                            }
                                            "Comparisons" => {
                                                let plus_btn = ui.add_sized(
                                                    [24.0, 24.0],
                                                    egui::Button::new(egui::RichText::new(egui_icons::icons::ICON_ADD.codepoint).color(egui::Color32::WHITE))
                                                        .fill(style::theme_accent(ctx)),
                                                ).on_hover_text("New comparison across connections");
                                                if plus_btn.clicked() {
                                                    crate::window_egui::multi_compare_ui::open_new(self);
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                    "Git" => {
                                        let plus_btn = ui.add_sized(
                                            [24.0, 24.0],
                                            egui::Button::new(egui::RichText::new(egui_icons::icons::ICON_ADD.codepoint).color(egui::Color32::WHITE))
                                                .fill(style::theme_accent(ctx)),
                                        ).on_hover_text("Add repository");
                                        egui::Popup::menu(&plus_btn).show(|ui| {
                                            crate::window_egui::git_sidebar::repo_menu(self, ui);
                                        });
                                    }
                                    "APIs" => {
                                        let plus_btn = ui.add_sized(
                                            [24.0, 24.0],
                                            egui::Button::new(egui::RichText::new(egui_icons::icons::ICON_ADD.codepoint).color(egui::Color32::WHITE))
                                                .fill(style::theme_accent(ctx)),
                                        ).on_hover_text("New HTTP Request, Add Collection/Connection, or Import");
                                        egui::Popup::menu(&plus_btn).show(|ui| {
                                            ui.set_min_width(170.0);
                                            if ui.button(format!("{} New HTTP Request", egui_icons::icons::ICON_DESCRIPTION.codepoint)).clicked() {
                                                editor::create_new_http_tab(self, "New Request".to_string(), None);
                                                ui.close();
                                            }
                                            if ui.button(format!("{} Add New Collection", egui_icons::icons::ICON_CREATE_NEW_FOLDER.codepoint)).clicked() {
                                                self.pending_create_http_workspace = Some(String::new());
                                                ui.close();
                                            }
                                            if ui.button(format!("{} Add HTTP Connection", egui_icons::icons::ICON_LANGUAGE.codepoint)).clicked() {
                                                self.test_connection_status = None;
                                                self.test_connection_in_progress = false;
                                                self.new_connection = models::structs::ConnectionConfig {
                                                    connection_type: models::enums::DatabaseType::ApiHttp,
                                                    ..Default::default()
                                                };
                                                self.show_add_connection = true;
                                                ui.close();
                                            }
                                            ui.separator();
                                            let download = egui_icons::icons::ICON_DOWNLOAD.codepoint;
                                            if ui.button(format!("{download} Import OpenAPI / Swagger…")).clicked() {
                                                super::http_import_ui::request_pick(self, super::http_import_ui::PickKind::OpenApi);
                                                ui.close();
                                            }
                                            if ui
                                                .button(format!(
                                                    "{} Import OpenAPI from URL…",
                                                    egui_icons::icons::ICON_LINK.codepoint
                                                ))
                                                .clicked()
                                            {
                                                super::http_import_ui::open_url_dialog(self);
                                                ui.close();
                                            }
                                            if ui.button(format!("{download} Import Insomnia…")).clicked() {
                                                super::http_import_ui::request_pick(self, super::http_import_ui::PickKind::Insomnia);
                                                ui.close();
                                            }
                                            if ui.button(format!("{download} Import HAR…")).clicked() {
                                                super::http_import_ui::request_pick(self, super::http_import_ui::PickKind::Har);
                                                ui.close();
                                            }
                                            if ui.button(format!("{download} Import Yaak")).clicked() {
                                                self.show_yaak_import_dialog = true;
                                                ui.close();
                                            }
                                            if ui.button(format!("{download} Import Postman")).clicked() {
                                                self.show_postman_import_dialog = true;
                                                ui.close();
                                            }
                                            if ui.button(format!("{download} Import Flexurio NoCode")).clicked() {
                                                self.show_flexurio_import_dialog = true;
                                                ui.close();
                                            }
                                        });
                                    }
                                    _ => {}
                                }
                            });
                        });
                    });
                });
        }
    }

    /// Render panel kanan AI Assistant.
    fn render_ai_right_panel(&mut self, root_ui: &mut egui::Ui) {
        let ctx = &root_ui.ctx().clone();
        if self.show_ai_panel && super::device_profile::single_pane(ctx) {
            super::device_profile::full_pane("ai_pane", root_ui, |ui| {
                let size = ui.available_size();
                egui::Frame::new()
                    .fill(super::style::ai_panel_bg(ctx))
                    .show(ui, |ui| {
                        ui.set_min_size(size);
                        editor::render_ai_panel(self, ui);
                    });
            });
        } else if self.show_ai_panel {
            self.ai_panel_width = self.ai_panel_width.clamp(280.0, 800.0);
            let panel_id = egui::Id::new("ai_right_panel");

            // Pulihkan state panel di memori egui jika sebelumnya tersimpan terlalu kecil/menyusut (< 280px).
            if let Some(mut state) = egui::containers::panel::PanelState::load(ctx, panel_id) {
                if state.outer_rect.width() < 280.0 {
                    let target_w = self.ai_panel_width.max(280.0);
                    state.outer_rect.min.x = state.outer_rect.max.x - target_w;
                    ctx.data_mut(|d| d.insert_persisted(panel_id, state));
                }
            }

            let panel_response = egui::Panel::right("ai_right_panel")
                .resizable(true)
                .default_size(self.ai_panel_width)
                .min_size(280.0)
                .max_size(800.0)
                .frame(
                    egui::Frame::default()
                        .fill(super::style::ai_panel_bg(ctx))
                        .inner_margin(egui::Margin::ZERO),
                )
                .show(root_ui, |ui| {
                    // Pastikan child UI mengisi penuh lebar panel yang dialokasikan
                    // agar tidak menyusut saat pesan chat streaming atau saat transkrip kosong.
                    ui.set_min_width(ui.available_width().max(280.0));
                    ui.take_available_width();
                    editor::render_ai_panel(self, ui);
                });

            // Rekam perubahan ukuran oleh pengguna untuk disimpan ke preferensi
            let actual_w = panel_response.response.rect.width();
            if actual_w >= 280.0 && (actual_w - self.ai_panel_width).abs() > 1.0 {
                self.ai_panel_width = actual_w;
                // Debounce: saat diseret lebar berubah tiap frame; simpan
                // sekali setelah berhenti berubah (lihat `flush_debounced_prefs`).
                self.prefs_save_due = Some(std::time::Instant::now() + PREFS_SAVE_DEBOUNCE);
                ctx.request_repaint_after(PREFS_SAVE_DEBOUNCE);
            }
        }
    }

    /// Render the central panel (editor / data grid / structure).
    /// Extracted verbatim from `update()`.
    /// Render tab HTTP client pada index `idx` (panel utama atau panel kanan).
    /// Mengembalikan true bila tab itu tab HTTP.
    pub(crate) fn render_http_tab(&mut self, ui: &mut egui::Ui, idx: usize) -> bool {
        let mut rendered = false;
        // Snapshot backend AI untuk bantuan AI di REST client. Diambil
        // sebelum `query_tabs` dipinjam mutable; hanya clone konfigurasi.
        let http_ai_backend: crate::http_client::AiBackend = if self
            .query_tabs
            .get(idx)
            .is_some_and(|t| t.http_client_state.is_some())
        {
            let target = self.effective_default_target();
            crate::gui_glue::ai::backend_ready_for(self, target)
                .map(|()| crate::gui_glue::ai::chat_backend_for(self, target))
        } else {
            Err(String::new())
        };

        // Variabel environment project dan scope host environment untuk tab HTTP aktif.
        let (http_env_vars, http_env_secret_keys, http_env_scope, http_vars_scope) = {
            let (ws_id, folder_id) = self
                .query_tabs
                .get(idx)
                .and_then(|t| t.http_client_state.as_ref())
                .map(|s| (s.saved_workspace_id.clone(), s.saved_folder_id.clone()))
                .unwrap_or((None, None));
            let vars =
                crate::window_egui::project_ui::http_vars_for_workspace(self, ws_id.as_deref());
            let secret_keys = crate::window_egui::project_ui::http_secret_keys_for_workspace(
                self,
                ws_id.as_deref(),
            );
            let ws = ws_id
                .as_deref()
                .and_then(|id| self.yaak_workspaces.iter().find(|w| w.id == id));
            let folder_chain = match (ws, folder_id.as_deref()) {
                (Some(w), Some(fid)) => crate::http_collection::folder_chain(&w.folders, fid),
                _ => Vec::new(),
            };
            let scope = crate::http_env::HttpEnvScopeInfo {
                workspace_id: ws_id.clone(),
                workspace_name: ws.map(|w| w.name.clone()),
                folder_chain,
            };
            // Variabel sesi per collection (request lepas: per project) dan
            // per environment aktif (environment project + host API).
            let (project_id, project_env) =
                crate::window_egui::project_ui::http_vars_context(self, ws_id.as_deref());
            let api_env = self.http_env_store.resolve(&scope).map(|r| r.env.name);
            let vars_scope = crate::http_script::scope_key(
                ws_id.as_deref(),
                project_id.as_deref(),
                &crate::http_script::env_label(project_env.as_deref(), api_env.as_deref()),
            );
            (vars, secret_keys, scope, vars_scope)
        };

        // Check for HTTP client tab
        if let Some(tab) = self.query_tabs.get_mut(idx)
            && tab.http_client_state.is_some()
        {
            let conn_id = tab.connection_id;
            let mut new_tab_title = None;
            let mut saved_ws_id = None;
            let mut saved_folder_id = None;
            let mut workspaces_saved = false;
            let mut open_jar = None;
            if let Some(state) = &mut tab.http_client_state {
                crate::http_script::prepare_state_vars(
                    &self.http_runtime_vars,
                    &http_vars_scope,
                    state,
                    http_env_vars,
                );
                state.env_secret_keys = http_env_secret_keys;
                workspaces_saved = crate::http_client::render_http_client(
                    ui,
                    state,
                    &mut self.toasts,
                    conn_id,
                    &http_ai_backend,
                    &mut self.http_env_store,
                    &http_env_scope,
                    &self.yaak_workspaces,
                    &self.http_net,
                );
                crate::http_script::drain_state_vars(
                    &mut self.http_runtime_vars,
                    &http_vars_scope,
                    state,
                );
                if std::mem::take(&mut state.open_cookie_jar) {
                    open_jar = Some(crate::http_cookies::jar_key(
                        state.saved_workspace_id.as_deref(),
                    ));
                }
                if workspaces_saved {
                    saved_ws_id = state.saved_workspace_id.clone();
                    saved_folder_id = state.saved_folder_id.clone();
                    if !state.save_dialog_name.trim().is_empty() {
                        new_tab_title = Some(state.save_dialog_name.trim().to_string());
                    }
                }
            }
            if workspaces_saved {
                // Reload in-memory collection so sidebar reflects the newly saved request
                self.yaak_workspaces = crate::http_collection::load_workspaces();
                self.selected_menu = "APIs".to_string();
                if let Some(ws_id) = saved_ws_id {
                    self.collection_just_saved_workspace = Some(ws_id);
                }
                if let Some(f_id) = saved_folder_id {
                    self.collection_expanded_folders.insert(f_id);
                }
                if let Some(title) = new_tab_title {
                    tab.title = title;
                }
                if self.sync_account.is_some() {
                    self.sync_trigger_http = true;
                }
            }
            if let Some(key) = open_jar {
                super::http_cookies_ui::open(self, Some(&key));
            }
            super::http_history_jobs::tick(self, idx);
            super::http_preview_ui::tick(self, idx);
            super::http_oauth_jobs::tick(self, idx);
            super::graphql_ui::tick(self, ui.ctx(), idx);
            rendered = true;
        }
        rendered
    }

    /// Render tab diagram pada index `idx` (panel utama atau panel kanan),
    /// termasuk simpan otomatis dan aksi diagram. True bila tab itu diagram.
    pub(crate) fn render_diagram_tab(&mut self, ui: &mut egui::Ui, idx: usize) -> bool {
        let mut rendered = false;
        let mut diagram_action = None;
        let mut diagram_to_save = None;
        if let Some(tab) = self.query_tabs.get_mut(idx)
            && let Some(diagram_state) = &mut tab.diagram_state
        {
            if let Some(action) = crate::diagram_view::render_diagram(ui, diagram_state) {
                diagram_action = Some((
                    action,
                    tab.connection_id,
                    tab.database_name.clone(),
                    diagram_state.clone(),
                ));
            }
            rendered = true;

            // Tab subset (`scoped_to`) tidak pernah disimpan:
            // isinya akan menimpa layout diagram database.
            // Auto save mati: perubahan hanya ditandai belum
            // tersimpan, kecuali ada permintaan simpan paksa.
            let force = std::mem::take(&mut diagram_state.force_save);
            if std::mem::take(&mut diagram_state.save_requested)
                && diagram_state.scoped_to.is_none()
            {
                if diagram_state.auto_save || force {
                    if force {
                        diagram_state.unsaved_changes = false;
                    }
                    // Autosave ke database menunggu jeda tanpa perubahan.
                    diagram_state.db_dirty_since = Some(std::time::Instant::now());
                    diagram_to_save = Some((
                        tab.connection_id,
                        tab.database_name.clone(),
                        diagram_state.clone(),
                    ));
                } else {
                    diagram_state.unsaved_changes = true;
                }
            }
        }

        if let Some((conn_id_opt, db_name_opt, state)) = diagram_to_save
            && let Some(cid) = conn_id_opt
        {
            let db = db_name_opt.unwrap_or_else(|| "default".to_string());
            self.save_diagram_and_propagate(cid, &db, &state);
        }
        if let Some((action, conn_id, db_name, state)) = diagram_action {
            self.handle_diagram_action(action, conn_id, db_name, &state, idx);
        }
        rendered
    }

    /// Isi tab aktif di bawah tab bar (tabel, editor, atau renderer jenis tab).
    pub(crate) fn render_tab_body(&mut self, ui: &mut egui::Ui) {
        // Check if this is a table/collection tab for different layout
        let is_table_tab = self
            .query_tabs
            .get(self.active_tab_index)
            .map(|t| {
                t.title.starts_with("Table:")
                    || t.title.starts_with("View:")
                    || t.title.starts_with("Collection:")
            })
            .unwrap_or(false);

        if is_table_tab {
            // Table tabs: Direct Data/Structure view without query editor
            ui.vertical(|ui| {
                // Data/Structure toggle at the top
                ui.scope(|ui| {
                    // Provide consistent active styling for the toggle buttons.
                    let mut style = ui.style().as_ref().clone();
                    style.visuals.selection.bg_fill = style::theme_accent(ui.ctx());
                    style.visuals.selection.stroke.color = style::theme_accent(ui.ctx());
                    ui.set_style(style);

                    ui.horizontal(|ui| {
                         let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(ui.ctx(), self.ui_mode);
                         let tab_h = if metrics.is_touch { 38.0 } else { 28.0 };
                         let data_tab_w = if metrics.is_touch { 105.0 } else { 90.0 };
                         let struct_tab_w = if metrics.is_touch { 125.0 } else { 105.0 };
                         let query_tab_w = if metrics.is_touch { 110.0 } else { 90.0 };

                         let is_data = self.table_bottom_view
                             == models::structs::TableBottomView::Data;
                         if style::render_custom_tab(ui, "📊 Data", is_data, egui::vec2(data_tab_w, tab_h)).clicked() {
                             self.table_bottom_view =
                                 models::structs::TableBottomView::Data;
                             // Ensure DATA view uses persisted cache when available.
                             if self.current_table_headers.is_empty() {
                                 if let Some(tab) = self.query_tabs.get(self.active_tab_index)
                                     && let Some(conn_id) = tab.connection_id {
                                         let db_name = tab.database_name.clone().unwrap_or_default();
                                         let table = data_table::infer_current_table_name(self);
                                         if !db_name.is_empty() && !table.is_empty()
                                             && let Some((hdrs, rows)) = crate::cache_data::get_table_rows_from_cache(self, conn_id, &db_name, &table)
                                                 && !hdrs.is_empty() {
                                                     debug!("📦 Showing cached data (toggle) for {}/{} ({} cols, {} rows)", db_name, table, hdrs.len(), rows.len());
                                                     self.current_table_headers = hdrs.clone();
                                                     self.current_table_data = rows.clone();
                                                     self.all_table_data = rows;
                                                     self.total_rows = self.all_table_data.len();
                                                     self.current_page = 0;
                                                     if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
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
                                     }
                             } else {
                                 // Data already present in memory; no need to hit persistent cache
                                 debug!("✅ Using in-memory data for Data tab (no cached reload)");
                             }
                         }

                         let is_struct = self.table_bottom_view
                             == models::structs::TableBottomView::Structure;
                         if style::render_custom_tab(ui, "⊞ Structure", is_struct, egui::vec2(struct_tab_w, tab_h)).clicked() {
                             self.table_bottom_view =
                                 models::structs::TableBottomView::Structure;
                             // Load structure only if target changed; otherwise keep in-memory (avoid repeated cache hits)
                             if let Some(conn_id) = self.current_connection_id {
                                 let db = self
                                     .query_tabs
                                     .get(self.active_tab_index)
                                     .and_then(|t| t.database_name.clone())
                                     .unwrap_or_default();
                                 let table = data_table::infer_current_table_name(self);
                                 let current_target = (conn_id, db.clone(), table.clone());
                                 if self
                                     .last_structure_target
                                     .as_ref()
                                     .map(|t| t != &current_target)
                                     .unwrap_or(true)
                                     || (self.structure_columns.is_empty() && !self.is_refreshing_structure)
                                 {
                                     data_table::load_structure_info_for_current_table(self);
                                 } else {
                                     debug!("✅ Using in-memory structure for {}/{} (no reload)", db, table);
                                 }
                             } else {
                                 // No active connection, try load to ensure state sane
                                 data_table::load_structure_info_for_current_table(self);
                             }
                         }

                         // Show Query toggle only for View tabs and when we have DDL
                         let is_view_tab = self
                             .query_tabs
                             .get(self.active_tab_index)
                             .map(|t| t.title.starts_with("View:"))
                             .unwrap_or(false);
                         let has_ddl = self.current_object_ddl.is_some()
                             || self
                                 .query_tabs
                                 .get(self.active_tab_index)
                                 .and_then(|t| t.object_ddl.clone())
                                 .is_some();
                         if is_view_tab && has_ddl {
                             let is_query = self.table_bottom_view
                                 == models::structs::TableBottomView::Query;
                             if style::render_custom_tab(ui, "📝 Query", is_query, egui::vec2(query_tab_w, tab_h)).clicked() {
                                 self.table_bottom_view = models::structs::TableBottomView::Query;
                             }
                         }
                    });
                });

                ui.separator();

                // Main content area takes remaining space
                let remaining_height = ui.available_height();
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), remaining_height),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        // Render Data / Structure / Query (DDL) based on toggle
                        match self.table_bottom_view {
                            models::structs::TableBottomView::Structure => {
                                if let Some(conn_id) = self.current_connection_id {
                                    let db = self
                                        .query_tabs
                                        .get(self.active_tab_index)
                                        .and_then(|t| t.database_name.clone())
                                        .unwrap_or_default();
                                    let table = data_table::infer_current_table_name(self);
                                    let current_target = (conn_id, db.clone(), table.clone());
                                    if self
                                        .last_structure_target
                                        .as_ref()
                                        .map(|t| t != &current_target)
                                        .unwrap_or(true)
                                        || (self.structure_columns.is_empty() && !self.is_refreshing_structure)
                                    {
                                        data_table::load_structure_info_for_current_table(self);
                                    } else {
                                        debug!("✅ Using in-memory structure for {}/{} (no reload)", db, table);
                                    }
                                } else {
                                    // No active connection, try load to ensure state sane
                                    data_table::load_structure_info_for_current_table(self);
                                }
                                data_table::render_structure_view(self, ui);
                            }
                            models::structs::TableBottomView::Query => {
                                // Ensure editor text = DDL for this view
                                let ddl_text = self
                                    .query_tabs
                                    .get(self.active_tab_index)
                                    .and_then(|tab| tab.object_ddl.clone())
                                    .or_else(|| self.current_object_ddl.clone())
                                    .unwrap_or_default();
                                if self.editor.text != ddl_text {
                                    self.editor.set_text(ddl_text.clone());
                                }

                                // Use consolidated query editor rendering
                                self.render_query_editor_with_split(ui, "view_query");

                                // Keep object_ddl in sync with the active editor content
                                let current_text = self.editor.text.clone();
                                self.current_object_ddl = Some(current_text.clone());
                                if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                                    tab.object_ddl = Some(current_text);
                                }
                            }
                            models::structs::TableBottomView::Explain => {
                                let explain_json = self
                                    .query_tabs
                                    .get(self.active_tab_index)
                                    .and_then(|tab| tab.explain_plan_json.clone())
                                    .unwrap_or_default();
                                crate::diagram_view::render_explain_plan_viewer(ui, &explain_json);
                            }
                            _ => {
                                data_table::render_table_data(self, ui);
                            }
                        }
                    },
                );
            });
        } else {
            // Regular query tabs: Use consolidated rendering
            let mut rendered_diagram = false;
            let mut rendered_http = false;
            let mut rendered_redis_browser = false;
            let mut rendered_dba_monitor = false;
            let mut rendered_user_manager = false;
            let mut rendered_git = false;
            let mut rendered_compare = false;
            let mut redis_action = None;
            let mut redis_connection_id = None;
            let mut dba_action = None;
            let mut dba_conn_info = None;
            let mut user_mgr_action = None;
            let mut user_mgr_conn_info = None;

            // Check for DBA Monitor tab
            if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                && tab.dba_monitor_state.is_some()
            {
                let conn_id = tab.connection_id;
                let conn =
                    conn_id.and_then(|cid| self.connections.iter().find(|c| c.id == Some(cid)));
                let db_type = conn
                    .map(|c| c.connection_type.clone())
                    .or_else(|| {
                        conn_id.and_then(|cid| self.cached_connection_types.get(&cid).cloned())
                    })
                    .or_else(|| {
                        conn_id.and_then(|cid| self.connection_pools.get(&cid).map(|p| p.db_type()))
                    })
                    .or_else(|| {
                        conn_id.and_then(|cid| {
                            crate::connection::pool::lock_or_recover(&self.shared_connection_pools)
                                .get(&cid)
                                .map(|pool| pool.db_type())
                        })
                    });
                let conn_name = conn
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "Database".to_string());
                dba_conn_info = Some((conn_id, db_type.clone()));

                if let Some(state) = &mut tab.dba_monitor_state {
                    if state.auto_refresh && !state.is_loading {
                        let should_refresh = match state.last_refreshed {
                            Some(last) => {
                                last.elapsed()
                                    >= std::time::Duration::from_secs(state.refresh_interval_secs)
                            }
                            None => true,
                        };
                        if should_refresh {
                            dba_action = Some(crate::dba_monitor::DbaAction::Refresh);
                        }
                    }

                    crate::dba_monitor::render_dba_monitor(
                        ui,
                        state,
                        db_type.as_ref(),
                        &conn_name,
                        &mut dba_action,
                    );
                }
                rendered_dba_monitor = true;
            }

            // Check for User & Role Manager tab
            if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                && tab.user_manager_state.is_some()
            {
                let conn_id = tab.connection_id;
                let conn =
                    conn_id.and_then(|cid| self.connections.iter().find(|c| c.id == Some(cid)));
                let db_type = conn
                    .map(|c| c.connection_type.clone())
                    .or_else(|| {
                        conn_id.and_then(|cid| self.cached_connection_types.get(&cid).cloned())
                    })
                    .or_else(|| {
                        conn_id.and_then(|cid| self.connection_pools.get(&cid).map(|p| p.db_type()))
                    })
                    .or_else(|| {
                        conn_id.and_then(|cid| {
                            crate::connection::pool::lock_or_recover(&self.shared_connection_pools)
                                .get(&cid)
                                .map(|pool| pool.db_type())
                        })
                    });
                let conn_name = conn
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "Database".to_string());
                let db_name = tab.database_name.clone();
                let schema_name = tab.schema_name.clone();
                user_mgr_conn_info = Some((conn_id, db_type.clone(), db_name, schema_name));

                if let Some(state) = &mut tab.user_manager_state {
                    // Auto-fetch initial data if empty and not loading
                    if state.users.is_empty() && !state.is_loading && state.last_refreshed.is_none()
                    {
                        log::debug!(
                            "[USER-MGR] Triggering auto-fetch on initial tab open: conn_id={:?}, db_type={:?}",
                            conn_id,
                            db_type
                        );
                        user_mgr_action = Some(crate::user_manager::UserManagerAction::Refresh);
                    }

                    crate::user_manager::render_user_manager(
                        ui,
                        state,
                        db_type.as_ref(),
                        &conn_name,
                        &mut user_mgr_action,
                    );
                }
                rendered_user_manager = true;
            }

            if self.render_http_tab(ui, self.active_tab_index) {
                rendered_http = true;
            }

            // Kontrol edit Redis browser mengikuti Safety mode koneksi.
            let redis_read_only = self
                .query_tabs
                .get(self.active_tab_index)
                .and_then(|tab| tab.connection_id)
                .map(|id| {
                    self.connection_safety_mode(id)
                        == crate::connection_safety::SafetyMode::ReadOnly
                })
                .unwrap_or(false);
            if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                && tab.redis_browser_state.is_some()
            {
                redis_connection_id = tab.connection_id;
                if let Some(state) = &mut tab.redis_browser_state {
                    state.read_only = redis_read_only;
                }
                if let Some(state) = &mut tab.redis_browser_state {
                    redis_action = crate::redis_browser::render_redis_browser(ui, state);
                }
                rendered_redis_browser = true;
            }

            if self.render_diagram_tab(ui, self.active_tab_index) {
                rendered_diagram = true;
            }

            if let Some(conn_id) = redis_connection_id
                && let Some(action) = redis_action
            {
                match action {
                    crate::redis_browser::RedisBrowserAction::Refresh => {
                        let selected_keyspace = self
                            .query_tabs
                            .get(self.active_tab_index)
                            .and_then(|tab| tab.redis_browser_state.as_ref())
                            .map(|state| state.keyspace_label.clone());
                        if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                            if let Some(state) = &mut tab.redis_browser_state {
                                state.status_text =
                                    "Refreshing Redis browser in background...".to_string();
                                state.last_error = None;
                            } else {
                                let mut state = crate::driver_redis::redis_browser_loading_state(
                                    "Refreshing Redis browser in background...",
                                );
                                state.auto_refresh_interval_seconds =
                                    self.redis_browser_auto_refresh_default_seconds.max(1);
                                tab.redis_browser_state = Some(state);
                            }
                        }
                        if self.fetching_redis_browser.insert(conn_id)
                            && let Some(sender) = &self.background_sender
                        {
                            let _ = sender.send(
                                models::enums::BackgroundTask::FetchRedisBrowserState {
                                    connection_id: conn_id,
                                    database_name: selected_keyspace,
                                },
                            );
                        }
                    }
                    crate::redis_browser::RedisBrowserAction::SelectKeyspace { database_name } => {
                        if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                            && let Some(state) = &mut tab.redis_browser_state
                        {
                            state.keyspace_label = database_name.clone();
                            state.keys.clear();
                            state.selected_key = None;
                            state.selected_key_type = None;
                            state.preview = None;
                            state.filter_text.clear();
                            state.last_remote_search = None;
                            state.remote_search_in_progress = false;
                            state.status_text =
                                format!("Loading {} in background...", database_name);
                            state.last_error = None;
                        }
                        if self.fetching_redis_browser.insert(conn_id)
                            && let Some(sender) = &self.background_sender
                        {
                            let _ = sender.send(
                                models::enums::BackgroundTask::FetchRedisBrowserState {
                                    connection_id: conn_id,
                                    database_name: Some(database_name),
                                },
                            );
                        }
                    }
                    crate::redis_browser::RedisBrowserAction::SearchServer { search_text } => {
                        let database_name = self
                            .query_tabs
                            .get(self.active_tab_index)
                            .and_then(|tab| tab.redis_browser_state.as_ref())
                            .map(|state| state.keyspace_label.clone())
                            .unwrap_or_else(|| {
                                crate::driver_redis::REDIS_CLUSTER_KEYSPACE.to_string()
                            });
                        if let Some(sender) = &self.background_sender {
                            let _ = sender.send(
                                models::enums::BackgroundTask::SearchRedisBrowserKeys {
                                    connection_id: conn_id,
                                    database_name,
                                    search_text,
                                },
                            );
                        }
                    }
                    crate::redis_browser::RedisBrowserAction::SelectKey { key_name, key_type } => {
                        let database_name = self
                            .query_tabs
                            .get(self.active_tab_index)
                            .and_then(|tab| tab.redis_browser_state.as_ref())
                            .map(|state| state.keyspace_label.clone())
                            .unwrap_or_else(|| {
                                crate::driver_redis::REDIS_CLUSTER_KEYSPACE.to_string()
                            });
                        let tab_id = self.query_tabs.get(self.active_tab_index).map(|tab| tab.id);
                        if let Some(tab_id) = tab_id {
                            self.start_redis_browser_preview(
                                tab_id,
                                conn_id,
                                database_name,
                                key_name,
                                key_type,
                            );
                        }
                    }
                    crate::redis_browser::RedisBrowserAction::Edit(edits) => {
                        if let Some(tab_id) =
                            self.query_tabs.get(self.active_tab_index).map(|tab| tab.id)
                        {
                            self.start_redis_edit(tab_id, conn_id, edits, false);
                        }
                    }
                    crate::redis_browser::RedisBrowserAction::ConfirmEdit(edits) => {
                        if let Some(tab_id) =
                            self.query_tabs.get(self.active_tab_index).map(|tab| tab.id)
                        {
                            self.start_redis_edit(tab_id, conn_id, edits, true);
                        }
                    }
                    crate::redis_browser::RedisBrowserAction::OpenPubSub => {
                        let keyspace = self
                            .query_tabs
                            .get(self.active_tab_index)
                            .and_then(|tab| tab.redis_browser_state.as_ref())
                            .map(|state| state.keyspace_label.clone())
                            .unwrap_or_default();
                        super::redis_pubsub_ui::open_tab(self, conn_id, keyspace);
                    }
                    crate::redis_browser::RedisBrowserAction::LoadMore { key } => {
                        if let Some(tab_id) =
                            self.query_tabs.get(self.active_tab_index).map(|tab| tab.id)
                        {
                            self.start_redis_load_more(tab_id, conn_id, key);
                        }
                    }
                }
            }

            if let Some((Some(conn_id), Some(db_type))) = dba_conn_info
                && let Some(action) = dba_action
            {
                let active_tab = self.active_tab_index;
                // Hasil async dialamatkan ke id tab yang stabil, bukan index:
                // tab bisa ditutup/digeser sebelum hasilnya tiba.
                let active_tab_id = self
                    .query_tabs
                    .get(active_tab)
                    .map(|t| t.id)
                    .unwrap_or(usize::MAX);
                crate::gui_glue::connection::ensure_background_pool_creation(self, conn_id);
                let direct_pool = self.connection_pools.get(&conn_id).cloned().or_else(|| {
                    crate::connection::pool::lock_or_recover(&self.shared_connection_pools)
                        .get(&conn_id)
                        .cloned()
                });
                let shared_pools = self.shared_connection_pools.clone();
                let rt_opt = self.runtime.clone();

                match action {
                    crate::dba_monitor::DbaAction::Refresh
                        if self
                            .query_tabs
                            .get(active_tab)
                            .and_then(|t| t.dba_monitor_state.as_ref())
                            .is_some_and(|s| {
                                s.selected_tab == models::enums::DbaMonitorTab::Dashboard
                            }) =>
                    {
                        // Tab Dashboard: baca counter server, dan slow statement bila sudah waktunya.
                        let mut fetch_slow = false;
                        if let Some(state) = self
                            .query_tabs
                            .get_mut(active_tab)
                            .and_then(|t| t.dba_monitor_state.as_mut())
                        {
                            state.is_loading = true;
                            fetch_slow = state.dashboard.slow_due(std::time::Instant::now());
                            state.dashboard.slow_loading |= fetch_slow;
                        }
                        if let Some(rt) = rt_opt {
                            let sender = self.server_metrics_sender.clone();
                            let ctx = ui.ctx().clone();
                            rt.spawn(async move {
                                use crate::server_metrics::{
                                    MetricsResult, fetch_counters, fetch_slow_statements,
                                };
                                match wait_for_connection_pool(direct_pool, shared_pools, conn_id)
                                    .await
                                {
                                    Ok(pool) => {
                                        let counters = fetch_counters(&pool, &db_type).await;
                                        let _ = sender.send((
                                            active_tab_id,
                                            MetricsResult::Counters(counters),
                                        ));
                                        if fetch_slow {
                                            let slow = fetch_slow_statements(&pool, &db_type).await;
                                            let _ = sender
                                                .send((active_tab_id, MetricsResult::Slow(slow)));
                                        }
                                    }
                                    Err(e) => {
                                        let _ = sender.send((
                                            active_tab_id,
                                            MetricsResult::Counters(Err(e.clone())),
                                        ));
                                        if fetch_slow {
                                            let _ = sender
                                                .send((active_tab_id, MetricsResult::Slow(Err(e))));
                                        }
                                    }
                                }
                                ctx.request_repaint();
                            });
                        }
                    }
                    crate::dba_monitor::DbaAction::RefreshSlowStatements => {
                        if let Some(state) = self
                            .query_tabs
                            .get_mut(active_tab)
                            .and_then(|t| t.dba_monitor_state.as_mut())
                        {
                            state.dashboard.slow_loading = true;
                        }
                        if let Some(rt) = rt_opt {
                            let sender = self.server_metrics_sender.clone();
                            let ctx = ui.ctx().clone();
                            rt.spawn(async move {
                                let slow = match wait_for_connection_pool(
                                    direct_pool,
                                    shared_pools,
                                    conn_id,
                                )
                                .await
                                {
                                    Ok(pool) => {
                                        crate::server_metrics::fetch_slow_statements(
                                            &pool, &db_type,
                                        )
                                        .await
                                    }
                                    Err(e) => Err(e),
                                };
                                let _ = sender.send((
                                    active_tab_id,
                                    crate::server_metrics::MetricsResult::Slow(slow),
                                ));
                                ctx.request_repaint();
                            });
                        }
                    }
                    crate::dba_monitor::DbaAction::LoadLockDetails(pid) => {
                        let fetch_type = db_type.clone();
                        self.spawn_then(
                            async move {
                                let pool =
                                    wait_for_connection_pool(direct_pool, shared_pools, conn_id)
                                        .await?;
                                crate::dba_monitor::fetch_lock_details(&pool, &fetch_type, pid)
                                    .await
                            },
                            move |t, result| {
                                if let Some(state) = t
                                    .query_tabs
                                    .iter_mut()
                                    .find(|tab| tab.id == active_tab_id)
                                    .and_then(|tab| tab.dba_monitor_state.as_mut())
                                    && state.selected_pid == Some(pid)
                                {
                                    state.lock_details_loading = false;
                                    state.lock_details = Some((pid, result));
                                }
                            },
                        );
                    }
                    crate::dba_monitor::DbaAction::Refresh => {
                        if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                            if let Some(state) = &mut tab.dba_monitor_state {
                                state.is_loading = true;
                            }
                        }
                        if let Some(rt) = rt_opt {
                            let sender = self.dba_result_sender.clone();
                            let ctx = ui.ctx().clone();
                            rt.spawn(async move {
                                let pool_res =
                                    wait_for_connection_pool(direct_pool, shared_pools, conn_id)
                                        .await;
                                let res = match pool_res {
                                    Ok(pool) => {
                                        crate::dba_monitor::fetch_dba_snapshot(&pool, &db_type)
                                            .await
                                    }
                                    Err(e) => Err(e),
                                };
                                let _ = sender.send((active_tab_id, res));
                                ctx.request_repaint();
                            });
                        }
                    }
                    crate::dba_monitor::DbaAction::CancelQuery(pid) => {
                        let own_pid = self
                            .query_tabs
                            .get(active_tab)
                            .and_then(|t| t.dba_monitor_state.as_ref())
                            .and_then(|st| st.own_pid);
                        // Sesi sistem / sesi sendiri: tolak tanpa mengirim SQL.
                        if let Err(reason) =
                            crate::dba_monitor::kill_allowed(&db_type, pid, own_pid)
                        {
                            if let Some(st) = self
                                .query_tabs
                                .get_mut(active_tab)
                                .and_then(|t| t.dba_monitor_state.as_mut())
                            {
                                st.status_message = Some((reason.to_string(), true));
                            }
                        } else if let Some(query) =
                            crate::dba_monitor::get_cancel_query(&db_type, pid)
                        {
                            if let Some(rt) = rt_opt {
                                let sender = self.dba_result_sender.clone();
                                let ctx = ui.ctx().clone();
                                rt.spawn(async move {
                                    if let Ok(pool) = wait_for_connection_pool(
                                        direct_pool.clone(),
                                        shared_pools.clone(),
                                        conn_id,
                                    )
                                    .await
                                    {
                                        match crate::dba_monitor::execute_dba_command(&pool, &query)
                                            .await
                                        {
                                            Ok(_) => log::info!("Cancelled query for PID {}", pid),
                                            Err(e) => log::error!(
                                                "Failed to cancel query for PID {}: {}",
                                                pid,
                                                e
                                            ),
                                        }
                                        let res =
                                            crate::dba_monitor::fetch_dba_snapshot(&pool, &db_type)
                                                .await;
                                        let _ = sender.send((active_tab_id, res));
                                        ctx.request_repaint();
                                    }
                                });
                            }
                        }
                    }
                    crate::dba_monitor::DbaAction::KillProcess(pid) => {
                        let own_pid = self
                            .query_tabs
                            .get(active_tab)
                            .and_then(|t| t.dba_monitor_state.as_ref())
                            .and_then(|st| st.own_pid);
                        // Sesi sistem / sesi sendiri: tolak tanpa mengirim SQL.
                        if let Err(reason) =
                            crate::dba_monitor::kill_allowed(&db_type, pid, own_pid)
                        {
                            if let Some(st) = self
                                .query_tabs
                                .get_mut(active_tab)
                                .and_then(|t| t.dba_monitor_state.as_mut())
                            {
                                st.status_message = Some((reason.to_string(), true));
                            }
                        } else if let Some(query) =
                            crate::dba_monitor::get_kill_query(&db_type, pid)
                        {
                            if let Some(rt) = rt_opt {
                                let sender = self.dba_result_sender.clone();
                                let ctx = ui.ctx().clone();
                                rt.spawn(async move {
                                    if let Ok(pool) = wait_for_connection_pool(
                                        direct_pool.clone(),
                                        shared_pools.clone(),
                                        conn_id,
                                    )
                                    .await
                                    {
                                        match crate::dba_monitor::execute_dba_command(&pool, &query)
                                            .await
                                        {
                                            Ok(_) => log::info!("Killed process PID {}", pid),
                                            Err(e) => log::error!(
                                                "Failed to kill process PID {}: {}",
                                                pid,
                                                e
                                            ),
                                        }
                                        let res =
                                            crate::dba_monitor::fetch_dba_snapshot(&pool, &db_type)
                                                .await;
                                        let _ = sender.send((active_tab_id, res));
                                        ctx.request_repaint();
                                    }
                                });
                            }
                        }
                    }
                    crate::dba_monitor::DbaAction::OpenInSqlTab(query) => {
                        let conn_name = self
                            .connections
                            .iter()
                            .find(|c| c.id == Some(conn_id))
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| "DB".to_string());
                        crate::editor::create_new_tab_with_connection_and_database(
                            self,
                            format!("⚡ DBA: {}", conn_name),
                            query,
                            Some(conn_id),
                            None,
                        );
                    }
                }
            }

            if let Some((conn_id_opt, db_type_opt, db_name, schema_name)) = user_mgr_conn_info
                && let Some(action) = user_mgr_action
            {
                let active_tab = self.active_tab_index;
                // Hasil async dialamatkan ke id tab yang stabil, bukan index:
                // tab bisa ditutup/digeser sebelum hasilnya tiba.
                let active_tab_id = self
                    .query_tabs
                    .get(active_tab)
                    .map(|t| t.id)
                    .unwrap_or(usize::MAX);
                if let (Some(conn_id), Some(db_type)) = (conn_id_opt, db_type_opt.clone()) {
                    log::debug!(
                        "[USER-MGR] Processing action={:?} for conn_id={}, db_type={:?}",
                        action,
                        conn_id,
                        db_type
                    );
                    crate::gui_glue::connection::ensure_background_pool_creation(self, conn_id);
                    let sender = self.user_manager_result_sender.clone();
                    let ctx = ui.ctx().clone();
                    let direct_pool = self.connection_pools.get(&conn_id).cloned().or_else(|| {
                        crate::connection::pool::lock_or_recover(&self.shared_connection_pools)
                            .get(&conn_id)
                            .cloned()
                    });
                    let shared_pools = self.shared_connection_pools.clone();
                    let rt_opt = self.runtime.clone();

                    // Safety mode: Block = toast error, Confirm = dialog dengan SQL-nya;
                    // aksi yang sudah dikonfirmasi datang lagi sebagai `Confirmed`.
                    let safety_mode = self.connection_safety_mode(conn_id);
                    let (action, user_cmd_confirmed) = match action {
                        crate::user_manager::UserManagerAction::Confirmed(inner) => (*inner, true),
                        other => (other, false),
                    };
                    let gated_sql = if user_cmd_confirmed {
                        None
                    } else {
                        self.query_tabs
                            .get(active_tab)
                            .and_then(|t| t.user_manager_state.as_ref())
                            .and_then(|state| {
                                crate::user_manager::action_sql(state, &action, &db_type)
                            })
                    };
                    let mut pending_action = Some(action);
                    if let Some(sql) = gated_sql {
                        match crate::user_manager::user_command_verdict(&db_type, &sql, safety_mode)
                        {
                            crate::connection_safety::Verdict::Block { reason } => {
                                self.toasts.error(reason);
                                pending_action = None;
                            }
                            crate::connection_safety::Verdict::Confirm { reason, .. } => {
                                if let Some(action) = pending_action.take()
                                    && let Some(state) = self
                                        .query_tabs
                                        .get_mut(active_tab)
                                        .and_then(|t| t.user_manager_state.as_mut())
                                {
                                    state.safety_confirm = Some((action, reason, sql));
                                }
                            }
                            crate::connection_safety::Verdict::Allow => {}
                        }
                    }
                    if let Some(action) = pending_action {
                        match action {
                            // Sudah dibuka di atas.
                            crate::user_manager::UserManagerAction::Confirmed(_) => {}
                            crate::user_manager::UserManagerAction::OpenInSqlTab(query) => {
                                let conn_name = self
                                    .connections
                                    .iter()
                                    .find(|c| c.id == Some(conn_id))
                                    .map(|c| c.name.clone())
                                    .unwrap_or_else(|| "DB".to_string());
                                crate::editor::create_new_tab_with_connection_and_database(
                                    self,
                                    format!("Users: {}", conn_name),
                                    query,
                                    Some(conn_id),
                                    db_name,
                                );
                            }
                            crate::user_manager::UserManagerAction::Refresh => {
                                if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                                    if let Some(state) = &mut tab.user_manager_state {
                                        state.is_loading = true;
                                    }
                                }
                                if let Some(rt) = rt_opt {
                                    rt.spawn(async move {
                                        let pool_res = wait_for_connection_pool(
                                            direct_pool,
                                            shared_pools,
                                            conn_id,
                                        )
                                        .await;
                                        let res = match pool_res {
                                            Ok(pool) => {
                                                crate::user_manager::fetch_user_manager_data(
                                                    &pool,
                                                    &db_type,
                                                    db_name.as_deref(),
                                                    schema_name.as_deref(),
                                                )
                                                .await
                                            }
                                            Err(e) => Err(e),
                                        };
                                        let _ = sender.send((
                                            active_tab_id,
                                            crate::user_manager::UserManagerResult::Data(res),
                                        ));
                                        ctx.request_repaint();
                                    });
                                }
                            }
                            crate::user_manager::UserManagerAction::CreateUser(form) => {
                                let sql =
                                    crate::user_manager::generate_create_user_sql(&form, &db_type);
                                if let Some(rt) = rt_opt {
                                    let sql_clone = sql.clone();
                                    rt.spawn(async move {
                                let pool_res = wait_for_connection_pool(direct_pool, shared_pools, conn_id).await;
                                match pool_res {
                                    Ok(pool) => {
                                        let exec_res = crate::user_manager::execute_user_manager_command(&pool, &sql_clone, &db_type, safety_mode, user_cmd_confirmed).await;
                                        let cmd_res = exec_res.map(|_| format!("User '{}' created successfully", form.username));
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Create User".to_string(),
                                            sql: sql_clone,
                                            result: cmd_res,
                                        }));

                                        // Re-fetch users
                                        let fetch_res = crate::user_manager::fetch_user_manager_data(
                                            &pool,
                                            &db_type,
                                            db_name.as_deref(),
                                            schema_name.as_deref(),
                                        ).await;
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::Data(fetch_res)));
                                    }
                                    Err(e) => {
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Create User".to_string(),
                                            sql: sql_clone,
                                            result: Err(e),
                                        }));
                                    }
                                }
                                ctx.request_repaint();
                            });
                                }
                            }
                            crate::user_manager::UserManagerAction::ChangePassword(form) => {
                                let sql = crate::user_manager::generate_alter_password_sql(
                                    &form.target_user,
                                    &form.target_host,
                                    &form.new_password,
                                    &db_type,
                                );
                                if let Some(rt) = rt_opt {
                                    let sql_clone = sql.clone();
                                    rt.spawn(async move {
                                let pool_res = wait_for_connection_pool(direct_pool, shared_pools, conn_id).await;
                                match pool_res {
                                    Ok(pool) => {
                                        let exec_res = crate::user_manager::execute_user_manager_command(&pool, &sql_clone, &db_type, safety_mode, user_cmd_confirmed).await;
                                        let cmd_res = exec_res.map(|_| format!("Password updated for user '{}'", form.target_user));
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Change Password".to_string(),
                                            sql: sql_clone,
                                            result: cmd_res,
                                        }));
                                    }
                                    Err(e) => {
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Change Password".to_string(),
                                            sql: sql_clone,
                                            result: Err(e),
                                        }));
                                    }
                                }
                                ctx.request_repaint();
                            });
                                }
                            }
                            crate::user_manager::UserManagerAction::DropUser(user, host) => {
                                let sql = self
                                    .query_tabs
                                    .get(active_tab)
                                    .and_then(|t| t.user_manager_state.as_ref())
                                    .map(|st| {
                                        crate::user_manager::drop_user_sql_for_state(
                                            st, &user, &host, &db_type,
                                        )
                                    })
                                    .unwrap_or_else(|| {
                                        crate::user_manager::generate_drop_user_sql(
                                            &user, &host, &db_type,
                                        )
                                    });
                                if let Some(rt) = rt_opt {
                                    let sql_clone = sql.clone();
                                    rt.spawn(async move {
                                let pool_res = wait_for_connection_pool(direct_pool, shared_pools, conn_id).await;
                                match pool_res {
                                    Ok(pool) => {
                                        let exec_res = crate::user_manager::execute_user_manager_command(&pool, &sql_clone, &db_type, safety_mode, user_cmd_confirmed).await;
                                        let cmd_res = exec_res.map(|_| format!("User '{}' dropped successfully", user));
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Drop User".to_string(),
                                            sql: sql_clone,
                                            result: cmd_res,
                                        }));

                                        // Re-fetch users
                                        let fetch_res = crate::user_manager::fetch_user_manager_data(
                                            &pool,
                                            &db_type,
                                            db_name.as_deref(),
                                            schema_name.as_deref(),
                                        ).await;
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::Data(fetch_res)));
                                    }
                                    Err(e) => {
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Drop User".to_string(),
                                            sql: sql_clone,
                                            result: Err(e),
                                        }));
                                    }
                                }
                                ctx.request_repaint();
                            });
                                }
                            }
                            crate::user_manager::UserManagerAction::ApplyPrivilegeChanges {
                                grantee,
                                grantee_host: _,
                                sql_statements,
                            } => {
                                if let Some(rt) = rt_opt {
                                    let all_sqls = sql_statements.join("\n");
                                    rt.spawn(async move {
                                let pool_res = wait_for_connection_pool(direct_pool, shared_pools, conn_id).await;
                                match pool_res {
                                    Ok(pool) => {
                                        let mut errors = Vec::new();
                                        for stmt in &sql_statements {
                                            if let Err(e) = crate::user_manager::execute_user_manager_command(&pool, stmt, &db_type, safety_mode, user_cmd_confirmed).await {
                                                errors.push(e);
                                            }
                                        }
                                        let cmd_res = if errors.is_empty() {
                                            Ok(format!("Privileges updated for '{}'", grantee))
                                        } else {
                                            Err(errors.join("; "))
                                        };
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Apply Privileges".to_string(),
                                            sql: all_sqls,
                                            result: cmd_res,
                                        }));

                                        // Re-fetch data
                                        let fetch_res = crate::user_manager::fetch_user_manager_data(
                                            &pool,
                                            &db_type,
                                            db_name.as_deref(),
                                            schema_name.as_deref(),
                                        ).await;
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::Data(fetch_res)));
                                    }
                                    Err(e) => {
                                        let _ = sender.send((active_tab_id, crate::user_manager::UserManagerResult::CommandExecuted {
                                            action_name: "Apply Privileges".to_string(),
                                            sql: all_sqls,
                                            result: Err(e),
                                        }));
                                    }
                                }
                                ctx.request_repaint();
                            });
                                }
                            }
                            crate::user_manager::UserManagerAction::OpenChangePasswordModal(
                                u,
                                h,
                            ) => {
                                if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                                    if let Some(state) = &mut tab.user_manager_state {
                                        state.change_password_form =
                                            Some(crate::user_manager::ChangePasswordForm {
                                                target_user: u,
                                                target_host: h,
                                                new_password: String::new(),
                                                confirm_password: String::new(),
                                                show_password: false,
                                                validation_error: None,
                                            });
                                    }
                                }
                            }
                            crate::user_manager::UserManagerAction::CloseChangePasswordModal => {
                                if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                                    if let Some(state) = &mut tab.user_manager_state {
                                        state.change_password_form = None;
                                    }
                                }
                            }
                            crate::user_manager::UserManagerAction::OpenDropConfirmModal(u, h) => {
                                if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                                    if let Some(state) = &mut tab.user_manager_state {
                                        state.drop_confirm_user = Some((u, h));
                                    }
                                }
                            }
                            crate::user_manager::UserManagerAction::CloseDropConfirmModal => {
                                if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                                    if let Some(state) = &mut tab.user_manager_state {
                                        state.drop_confirm_user = None;
                                    }
                                }
                            }
                            crate::user_manager::UserManagerAction::SelectUser(u, h) => {
                                if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                                    if let Some(state) = &mut tab.user_manager_state {
                                        state.selected_grantee = Some(u);
                                        state.selected_grantee_host = h;
                                    }
                                }
                            }
                        }
                    }
                } else {
                    log::error!(
                        "[USER-MGR] Cannot process action: conn_id={:?}, db_type={:?}",
                        conn_id_opt,
                        db_type_opt
                    );
                    if let Some(tab) = self.query_tabs.get_mut(active_tab) {
                        if let Some(state) = &mut tab.user_manager_state {
                            state.is_loading = false;
                            state.status_message = Some((
                                "Failed to identify database connection type".to_string(),
                                true,
                            ));
                            state.show_diagnostics_panel = true;
                        }
                    }
                }
            }

            // Tab Git: diff file, detail commit, atau merge request.
            if self
                .query_tabs
                .get(self.active_tab_index)
                .is_some_and(|t| t.git_state.is_some())
            {
                crate::window_egui::git_view::render_active_git_tab(self, ui);
                rendered_git = true;
            }

            // Tab Multi-source Comparison.
            if self
                .query_tabs
                .get(self.active_tab_index)
                .is_some_and(|t| t.compare_state.is_some())
            {
                crate::window_egui::multi_compare_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Schema Compare.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.schema_compare_state.is_some())
            {
                crate::window_egui::schema_compare_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Redis Pub/Sub Monitor.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.redis_pubsub_state.is_some())
            {
                crate::window_egui::redis_pubsub_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Integration Testing.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.integration_test_state.is_some())
            {
                crate::window_egui::integration_test_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Security Audit.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.security_audit_state.is_some())
            {
                crate::window_egui::security_audit_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Project Home.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.project_home_state.is_some())
            {
                crate::window_egui::project_home_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Migrations.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.migrations_state.is_some())
            {
                crate::window_egui::migrations_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Dev Toolbox.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.dev_toolbox_state.is_some())
            {
                crate::window_egui::dev_toolbox_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Mock Server.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.mock_server_state.is_some())
            {
                crate::window_egui::mock_server_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab log viewer.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.log_viewer_state.is_some())
            {
                crate::window_egui::log_viewer_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Environments Matrix.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.env_matrix_state.is_some())
            {
                crate::window_egui::env_matrix_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab Welcome.
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.welcome_state.is_some())
            {
                crate::window_egui::welcome_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            // Tab File Viewer (gambar, PDF, Markdown, CSV/XLSX, source code).
            if !rendered_compare
                && self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.file_viewer_state.is_some())
            {
                crate::window_egui::file_viewer_ui::render_active_tab(self, ui);
                rendered_compare = true;
            }

            if !rendered_diagram
                && !rendered_http
                && !rendered_redis_browser
                && !rendered_dba_monitor
                && !rendered_user_manager
                && !rendered_git
                && !rendered_compare
            {
                self.render_query_editor_with_split(ui, "regular_query");
            }

            // Unified bottom-right dock (renders tab buttons and expanded lint details in a single card)
            self.render_bottom_right_dock(ui.ctx(), rendered_http, rendered_redis_browser);
        }
    }

    fn render_central_panel(&mut self, root_ui: &mut egui::Ui) {
        let ctx = &root_ui.ctx().clone();
        egui::CentralPanel::default()
                .frame(
                    egui::Frame::default()
                        .fill(super::style::content_background(ctx))
                        // Kaca: konten tetap solid, sudut kirinya membulat seperti
                        // lembar di atas chrome tembus.
                        .corner_radius(super::style::content_sheet_radius())
                        .inner_margin(egui::Margin::ZERO),
                )
                .show(root_ui, |ui| {
                    // Remove the full_table_tab logic - all tabs will now show query editor + results
                    // Table tabs will just have additional Data/Structure toggle in the bottom panel

                    let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(ctx, self.ui_mode);
                    let top_bar_height = metrics.tab_button_height;
                    let available_width = ui.available_width();
                    // Grup kanan hanya berisi switcher project, AI, dan akun/gear
                    // (picker koneksi/database pindah ke kartu melayang editor).
                    let min_selectors = if metrics.is_touch { 340.0 } else { 280.0 };
                    let mut selectors_width = (available_width * 0.35).clamp(min_selectors, 420.0);
                    let mut left_width = available_width - selectors_width;
                    if left_width < 180.0 {
                        left_width = 180.0;
                        selectors_width = (available_width - left_width).max(280.0);
                    }
                    // Jendela sempit: switcher project pindah ke baris menu, alat project ada
                    // di activity bar; grup kanan tinggal AI dan akun.
                    // iPad dengan kedua panel samping terbuka: ruang tengahnya sesempit itu juga.
                    let narrow = super::device_profile::collapsed_chrome(ctx)
                        || (available_width < 520.0
                            && super::device_profile::touch_first(ctx));
                    if narrow {
                        selectors_width = 116.0_f32.min(available_width);
                        left_width = available_width - selectors_width;
                    }
                    if crate::window_chrome::integrated_title_bar() {
                        // macOS: switcher project dan akun ada di header; grup
                        // kanan tinggal tombol AI (Integration Testing dan Security Audit
                        // di header, di samping avatar).
                        // Picker koneksi/database pindah ke sini, di samping AI.
                        let pickers =
                            crate::window_egui::db_context_bar::inline_width(self, ctx);
                        // Hanya tombol AI; Integration Testing dan Security Audit di header.
                        let base = if metrics.is_touch { 64.0 } else { 50.0 };
                        selectors_width = (base + pickers).min((available_width - 180.0).max(base));
                        left_width = available_width - selectors_width;
                    }
                    let (bar_rect, _resp) = ui.allocate_exact_size(
                        egui::vec2(available_width, top_bar_height),
                        egui::Sense::hover(),
                    );
                    // Paint background untuk top bar agar mengikuti tema.
                    // Sebelumnya area ini tidak di-fill sehingga pada mode light tetap terlihat gelap.
                    let bar_bg = super::style::user_theme_color(|u| u.panel).unwrap_or(
                        if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(25, 25, 25)
                        } else {
                            egui::Color32::from_rgb(245, 245, 245)
                        },
                    );
                    ui.painter().rect_filled(bar_rect, 0.0, bar_bg);
                    // Garis bawah tipis sebagai pemisah dari area editor.
                    let bottom_y = bar_rect.bottom();
                    ui.painter().hline(
                        bar_rect.x_range(),
                        bottom_y - 0.5,
                        egui::Stroke::new(
                            1.0,
                            if ui.visuals().dark_mode {
                                egui::Color32::from_rgb(55, 55, 55)
                            } else {
                                egui::Color32::from_rgb(200, 200, 200)
                            },
                        ),
                    );
                    let left_rect = egui::Rect::from_min_size(
                        bar_rect.left_top(),
                        egui::vec2(left_width, top_bar_height),
                    );

                    // Pemisah visual tipis antara tab bar dan action toolbar kanan
                    let sep_x = bar_rect.right() - selectors_width;
                    let sep_color = if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(55, 55, 55)
                    } else {
                        egui::Color32::from_rgb(210, 210, 210)
                    };
                    ui.painter().vline(
                        sep_x,
                        bar_rect.y_range(),
                        egui::Stroke::new(1.0, sep_color),
                    );

                    let mut left_ui = ui.new_child(egui::UiBuilder::new().max_rect(left_rect));
                    left_ui.allocate_ui_with_layout(
                        left_rect.size(),
                        egui::Layout::left_to_right(egui::Align::TOP),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;

                            // Scrollable container for tab buttons + '+' button
                            egui::ScrollArea::horizontal()
                                .id_salt("query_tabs_scroll_bar")
                                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        // Tab pertama menempel ke tepi sidebar, tanpa jeda kiri.
                                        let mut to_close = None;
                                        let mut to_switch = None;
                                        let mut to_toggle_pin = None;
                                        let mut to_move = None;
                                        let mut to_close_others = None;
                                        let mut to_close_right = None;
                                        // Split view: tab panel kanan dan aksi tab terkait.
                                        let split_secondary_id = crate::window_egui::split_view::secondary_index(self)
                                            .map(|i| self.query_tabs[i].id);
                                        let mut to_focus_secondary = false;
                                        let mut to_open_side: Option<usize> = None;
                                        let mut to_open_window: Option<usize> = None;
                                        let mut to_close_split = false;

                                        if self.last_active_tab_index != Some(self.active_tab_index) {
                                            self.scroll_to_active_tab = true;
                                            self.last_active_tab_index = Some(self.active_tab_index);
                                        }

                                        // Cancel drag if Escape key pressed
                                        if ui.ctx().input(|inp| inp.key_pressed(egui::Key::Escape)) {
                                            if let Some(drag_idx) = self.dragged_tab_index.take() {
                                                eprintln!("[TabDrag] Drag of tab #{} cancelled via Escape key", drag_idx);
                                                log::info!("[TabDrag] Drag of tab #{} cancelled via Escape key", drag_idx);
                                                ui.ctx().request_repaint();
                                            }
                                        }

                                        let tab_count = self.query_tabs.len();
                                        let max_single_tab_w = 240.0;
                                        let min_single_tab_w = 110.0;
                                        let tab_width_cap = if tab_count > 0 {
                                            let approx_available = (left_width - 80.0).max(min_single_tab_w);
                                            (approx_available / tab_count as f32).clamp(min_single_tab_w, max_single_tab_w)
                                        } else {
                                            max_single_tab_w
                                        };

                                        let pointer_pos = ui.ctx().input(|inp| {
                                            inp.pointer
                                                .hover_pos()
                                                .or(inp.pointer.interact_pos())
                                                .or(inp.pointer.latest_pos())
                                        });
                                        let mouse_released = ui.ctx().input(|inp| inp.pointer.button_released(egui::PointerButton::Primary));

                                        let mut tab_rects = Vec::with_capacity(tab_count);
                                        let touch_first =
                                            super::device_profile::touch_first(ui.ctx());

                                        for (i, tab) in self.query_tabs.iter().enumerate() {
                                            let active = i == self.active_tab_index;
                                            let is_being_dragged = self.dragged_tab_index == Some(i);

                                            let inactive_bg = if ui.visuals().dark_mode {
                                                egui::Color32::from_rgb(35, 35, 35)
                                            } else {
                                                egui::Color32::from_rgb(240, 240, 240)
                                            };
                                            let tab_bg = if is_being_dragged {
                                                if ui.visuals().dark_mode {
                                                    egui::Color32::from_rgb(30, 34, 44)
                                                } else {
                                                    egui::Color32::from_rgb(220, 224, 235)
                                                }
                                            } else if active {
                                                if ui.visuals().dark_mode {
                                                    egui::Color32::from_rgb(45, 48, 56)
                                                } else {
                                                    egui::Color32::from_rgb(255, 255, 255)
                                                }
                                            } else {
                                                inactive_bg
                                            };
                                            let border_color = if is_being_dragged {
                                                super::style::theme_accent(ui.ctx()).linear_multiply(0.8)
                                            } else if active {
                                                if ui.visuals().dark_mode {
                                                    egui::Color32::from_rgb(55, 60, 76)
                                                } else {
                                                    egui::Color32::from_rgb(215, 222, 232)
                                                }
                                            } else if tab.is_pinned {
                                                if ui.visuals().dark_mode {
                                                    egui::Color32::from_rgb(65, 60, 48)
                                                } else {
                                                    egui::Color32::from_rgb(215, 210, 195)
                                                }
                                            } else {
                                                ui.visuals().widgets.inactive.bg_stroke.color
                                            };
                                            let text_color = if active {
                                                if ui.visuals().dark_mode {
                                                    egui::Color32::WHITE
                                                } else {
                                                    egui::Color32::from_rgb(20, 20, 20)
                                                }
                                            } else {
                                                ui.visuals().text_color()
                                            };
                                            let mut title = tab.title.clone();
                                            if let Some(cid) = tab.connection_id
                                                && let Some(n) = self.get_connection_name(cid)
                                            {
                                                title = format!("{} [{}]", title, n);
                                            }
                                            let close_size = 16.0;
                                            let pin_size = 16.0;
                                            let tab_width = (title.len() as f32 * 8.0 + 64.0)
                                                .clamp(min_single_tab_w, tab_width_cap);
                                            // Slot setinggi bar penuh; kotak tab digambar 4 px lebih
                                            // pendek dari atas supaya jedanya di atas dan tab menempel
                                            // ke garis bawah bar (tanpa celah dengan area editor).
                                            // Sentuh: geseran di tab lain menggulir bilah tab; hanya
                                            // tab aktif yang diseret untuk diurutkan.
                                            let (slot_rect, tab_resp) = ui.allocate_exact_size(
                                                egui::vec2(tab_width, top_bar_height),
                                                super::device_profile::item_sense(ui.ctx(), active),
                                            );
                                            let mut tab_rect = slot_rect;
                                            tab_rect.min.y += 4.0;
                                            tab_rects.push(tab_rect);

                                            let right_slot_rect = egui::Rect::from_min_size(
                                                egui::pos2(
                                                    tab_rect.right() - close_size - 6.0,
                                                    tab_rect.center().y - close_size / 2.0,
                                                ),
                                                egui::vec2(close_size, close_size),
                                            );
                                            let hover_pin_rect = egui::Rect::from_min_size(
                                                egui::pos2(
                                                    right_slot_rect.left() - pin_size - 4.0,
                                                    tab_rect.center().y - pin_size / 2.0,
                                                ),
                                                egui::vec2(pin_size, pin_size),
                                            );
                                            let right_slot_hit_rect = right_slot_rect.expand2(egui::vec2(3.0, 4.0));
                                            let hover_pin_hit_rect = hover_pin_rect.expand2(egui::vec2(3.0, 4.0));

                                            // Only initiate drag if the mouse press is NOT over the close or pin buttons
                                            if tab_resp.drag_started_by(egui::PointerButton::Primary) {
                                                let start_pos = tab_resp.interact_pointer_pos().or(pointer_pos);
                                                let on_btn = start_pos.map(|p| {
                                                    right_slot_hit_rect.contains(p) || hover_pin_hit_rect.contains(p)
                                                }).unwrap_or(false);

                                                if !on_btn {
                                                    eprintln!("[TabDrag] Drag started: tab #{} ('{}') at pos {:?}", i, tab.title, start_pos);
                                                    log::info!("[TabDrag] Drag started: tab #{} ('{}') at pos {:?}", i, tab.title, start_pos);
                                                    self.dragged_tab_index = Some(i);
                                                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                                                    ui.ctx().request_repaint();
                                                } else {
                                                    eprintln!("[TabDrag] Drag ignored: pointer started over button on tab #{}", i);
                                                    log::info!("[TabDrag] Drag ignored: pointer started over button on tab #{}", i);
                                                }
                                            }

                                            if active && self.scroll_to_active_tab {
                                                tab_resp.scroll_to_me(Some(egui::Align::Center));
                                            }

                                            // Kaca: sudut atas mengikuti radius kontrol kaca.
                                            let top_radius = if super::style::glass_on() {
                                                super::style::tokens::RADIUS_LG
                                            } else {
                                                super::style::tokens::RADIUS_SM
                                            };
                                            let tab_radius = egui::CornerRadius {
                                                nw: top_radius,
                                                ne: top_radius,
                                                sw: 0,
                                                se: 0,
                                            };
                                            ui.painter().rect_filled(tab_rect, tab_radius, tab_bg);
                                            ui.painter().rect_stroke(
                                                tab_rect,
                                                tab_radius,
                                                egui::Stroke::new(1.0, border_color),
                                                egui::StrokeKind::Outside,
                                            );
                                            // M10: strip warna environment koneksi di tepi atas tab.
                                            if let Some(env) = tab
                                                .connection_id
                                                .and_then(|cid| self.connection_environment_by_id(cid))
                                            {
                                                super::platform_ui::paint_environment_strip(ui, tab_rect, env);
                                            }
                                            if active {
                                                let line_height = 3.0;
                                                let accent_rect = egui::Rect::from_min_size(
                                                    egui::pos2(tab_rect.left(), tab_rect.bottom() - line_height),
                                                    egui::vec2(tab_rect.width(), line_height),
                                                );
                                                ui.painter().rect_filled(
                                                    accent_rect,
                                                    0.0,
                                                    super::style::theme_accent(ui.ctx()),
                                                );
                                            }

                                            let is_tab_hovered = pointer_pos.map(|p| tab_rect.contains(p)).unwrap_or(false);
                                            let mut pointer_over_button = false;

                                            if tab.is_pinned {
                                                // Pinned tab: show pin icon at right_slot_rect (replaces close button)
                                                let pin_resp = ui.interact(
                                                    right_slot_hit_rect,
                                                    ui.id().with(("tab_unpin", i)),
                                                    egui::Sense::click(),
                                                )
                                                .on_hover_text("Pinned tab. Click to unpin, or right-click for options.");
                                                if pin_resp.hovered() {
                                                    let hover_color = if active {
                                                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 30)
                                                    } else {
                                                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 20)
                                                    };
                                                    ui.painter().rect_filled(right_slot_rect, 4.0, hover_color);
                                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                                    pointer_over_button = true;
                                                }
                                                ui.painter().text(
                                                    right_slot_rect.center(),
                                                    egui::Align2::CENTER_CENTER,
                                                    egui_icons::icons::ICON_PUSH_PIN.codepoint,
                                                    egui::FontId::proportional(12.0),
                                                    text_color,
                                                );
                                                if pin_resp.clicked() {
                                                    eprintln!("[TabPin] Pinned tab pin icon clicked: tab #{} ('{}') -> unpinning", i, tab.title);
                                                    log::info!("[TabPin] Pinned tab pin icon clicked: tab #{} ('{}') -> unpinning", i, tab.title);
                                                    to_toggle_pin = Some(i);
                                                }
                                            } else {
                                                // Unpinned tab: show close button
                                                let show_close = self.query_tabs.len() > 1 || !active;
                                                if show_close {
                                                    let close_resp = ui.interact(
                                                        right_slot_hit_rect,
                                                        ui.id().with(("tab_close", i)),
                                                        egui::Sense::click(),
                                                    )
                                                    .on_hover_text("Close tab");
                                                    if close_resp.hovered() {
                                                        let hover_color = if active {
                                                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 30)
                                                        } else {
                                                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 20)
                                                        };
                                                        ui.painter().rect_filled(right_slot_rect, 4.0, hover_color);
                                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                                        pointer_over_button = true;
                                                    }
                                                    ui.painter().text(
                                                        right_slot_rect.center(),
                                                        egui::Align2::CENTER_CENTER,
                                                        egui_icons::icons::ICON_CLOSE.codepoint,
                                                        egui::FontId::proportional(13.0),
                                                        text_color,
                                                    );
                                                    if close_resp.clicked() {
                                                        log::debug!("[TabAction] Close button clicked: tab #{} ('{}')", i, tab.title);
                                                        to_close = Some(i);
                                                    }
                                                }

                                                // Quick pin button: allocate interactively whenever tab is not being dragged.
                                                // Tanpa hover (sentuh) ikonnya selalu tampil di tab aktif, dan tab
                                                // lain tidak punya tombol tak terlihat yang bisa tertekan.
                                                if !is_being_dragged && (active || !touch_first) {
                                                    let quick_pin_resp = ui.interact(
                                                        hover_pin_hit_rect,
                                                        ui.id().with(("tab_quick_pin", i)),
                                                        egui::Sense::click(),
                                                    )
                                                    .on_hover_text("Pin tab (keep on left)");

                                                    let pin_hovered = quick_pin_resp.hovered();
                                                    if pin_hovered {
                                                        let hover_color = if active {
                                                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 30)
                                                        } else {
                                                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 20)
                                                        };
                                                        ui.painter().rect_filled(hover_pin_rect, 4.0, hover_color);
                                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                                        pointer_over_button = true;
                                                    }

                                                    // Render pin icon when tab or button is hovered
                                                    if is_tab_hovered || pin_hovered || touch_first {
                                                        let icon_color = if pin_hovered {
                                                            text_color
                                                        } else {
                                                            text_color.linear_multiply(0.55)
                                                        };
                                                        ui.painter().text(
                                                            hover_pin_rect.center(),
                                                            egui::Align2::CENTER_CENTER,
                                                            egui_icons::icons::ICON_PUSH_PIN.codepoint,
                                                            egui::FontId::proportional(11.0),
                                                            icon_color,
                                                        );
                                                    }

                                                    if quick_pin_resp.clicked() {
                                                        eprintln!("[TabPin] Quick-pin clicked: tab #{} ('{}') -> pinning", i, tab.title);
                                                        log::info!("[TabPin] Quick-pin clicked: tab #{} ('{}') -> pinning", i, tab.title);
                                                        to_toggle_pin = Some(i);
                                                    }
                                                }
                                            }

                                            let right_margin = if tab.is_pinned {
                                                close_size + 12.0
                                            } else if (is_tab_hovered || (touch_first && active))
                                                && !is_being_dragged
                                            {
                                                close_size + pin_size + 16.0
                                            } else {
                                                close_size + 12.0
                                            };
                                            let label_max_width = (tab_rect.width() - right_margin - 10.0).max(20.0);
                                            let label_area = egui::Rect::from_min_size(
                                                egui::pos2(tab_rect.left() + 10.0, tab_rect.top()),
                                                egui::vec2(label_max_width, tab_rect.height()),
                                            );
                                            ui.painter()
                                                .with_clip_rect(label_area)
                                                .text(
                                                    label_area.left_center(),
                                                    egui::Align2::LEFT_CENTER,
                                                    &title,
                                                    egui::FontId::proportional(12.0),
                                                    text_color,
                                                );

                                            // Context menu on tab
                                            let tab_is_pinned = tab.is_pinned;
                                            let cur_tabs_len = self.query_tabs.len();
                                            let is_secondary = split_secondary_id == Some(tab.id);
                                            let can_open_side = !active
                                                && !is_secondary
                                                && crate::window_egui::split_view::pane_capable(tab);
                                            let tab_resp = if is_secondary {
                                                let accent = crate::window_egui::style::theme_accent(ui.ctx()).gamma_multiply(0.5);
                                                ui.painter().hline(
                                                    tab_resp.rect.x_range(),
                                                    tab_resp.rect.bottom() - 1.0,
                                                    egui::Stroke::new(2.0, accent),
                                                );
                                                tab_resp.on_hover_text("Shown in the right pane")
                                            } else {
                                                tab_resp
                                            };
                                            tab_resp.context_menu(|ui| {
                                                if can_open_side
                                                    && ui.button(format!("{} Open to the Side", egui_icons::icons::ICON_VERTICAL_SPLIT.codepoint)).clicked()
                                                {
                                                    to_open_side = Some(tab.id);
                                                    ui.close();
                                                }
                                                if crate::window_egui::split_view::pane_capable(tab)
                                                    && ui.button(format!("{} Move to New Window", egui_icons::icons::ICON_OPEN_IN_NEW.codepoint)).clicked()
                                                {
                                                    to_open_window = Some(tab.id);
                                                    ui.close();
                                                }
                                                if is_secondary && ui.button(format!("{} Close Split", egui_icons::icons::ICON_CLOSE.codepoint)).clicked() {
                                                    to_close_split = true;
                                                    ui.close();
                                                }
                                                if can_open_side || is_secondary {
                                                    ui.separator();
                                                }
                                                if tab_is_pinned {
                                                    if ui.button(format!("{} Unpin Tab", egui_icons::icons::ICON_PUSH_PIN.codepoint)).clicked() {
                                                        eprintln!("[TabPin] Context menu 'Unpin Tab' clicked: tab #{} ('{}')", i, tab.title);
                                                        log::info!("[TabPin] Context menu 'Unpin Tab' clicked: tab #{} ('{}')", i, tab.title);
                                                        to_toggle_pin = Some(i);
                                                        ui.close();
                                                    }
                                                } else {
                                                    if ui.button(format!("{} Pin Tab", egui_icons::icons::ICON_PUSH_PIN.codepoint)).clicked() {
                                                        eprintln!("[TabPin] Context menu 'Pin Tab' clicked: tab #{} ('{}')", i, tab.title);
                                                        log::info!("[TabPin] Context menu 'Pin Tab' clicked: tab #{} ('{}')", i, tab.title);
                                                        to_toggle_pin = Some(i);
                                                        ui.close();
                                                    }
                                                }
                                                ui.separator();
                                                if i > 0 && ui.button("⬅ Move Tab Left").clicked() {
                                                    log::debug!("[TabAction] Context menu 'Move Tab Left' clicked: tab #{} (to {})", i, i - 1);
                                                    to_move = Some((i, i - 1));
                                                    ui.close();
                                                }
                                                if i + 1 < cur_tabs_len && ui.button("➡ Move Tab Right").clicked() {
                                                    log::debug!("[TabAction] Context menu 'Move Tab Right' clicked: tab #{} (to {})", i, i + 1);
                                                    to_move = Some((i, i + 1));
                                                    ui.close();
                                                }
                                                ui.separator();
                                                let show_close_menu = cur_tabs_len > 1 || !active;
                                                if ui.add_enabled(show_close_menu, egui::Button::new(format!("{} Close Tab", egui_icons::icons::ICON_CLOSE.codepoint))).clicked() {
                                                    log::debug!("[TabAction] Context menu 'Close Tab' clicked: tab #{} ('{}')", i, tab.title);
                                                    to_close = Some(i);
                                                    ui.close();
                                                }
                                                if cur_tabs_len > 1 && ui.button("Close Other Tabs").clicked() {
                                                    log::debug!("[TabAction] Context menu 'Close Other Tabs' clicked (keeping tab #{})", i);
                                                    to_close_others = Some(i);
                                                    ui.close();
                                                }
                                                if i + 1 < cur_tabs_len && ui.button("Close Tabs to the Right").clicked() {
                                                    log::debug!("[TabAction] Context menu 'Close Tabs to the Right' clicked for tab #{}", i);
                                                    to_close_right = Some(i);
                                                    ui.close();
                                                }
                                            });

                                            let click_pos = tab_resp.interact_pointer_pos().or(pointer_pos).unwrap_or(egui::Pos2::ZERO);
                                            let on_button = right_slot_hit_rect.contains(click_pos)
                                                || (!tab.is_pinned && hover_pin_hit_rect.contains(click_pos));

                                            if tab_resp.clicked()
                                                && !on_button
                                                && !pointer_over_button
                                                && self.dragged_tab_index.is_none()
                                            {
                                                if is_secondary {
                                                    // Klik tab panel kanan hanya memindahkan fokus.
                                                    to_focus_secondary = true;
                                                } else if !active {
                                                    log::debug!("[TabAction] Tab #{} ('{}') clicked -> switching active tab from {} to {}", i, tab.title, self.active_tab_index, i);
                                                    to_switch = Some(i);
                                                } else {
                                                    self.scroll_to_active_tab = true;
                                                }
                                            }

                                            // Middle-click to close unpinned tabs
                                            if tab_resp.middle_clicked()
                                                && !tab.is_pinned
                                                && (self.query_tabs.len() > 1 || !active)
                                            {
                                                log::debug!("[TabAction] Middle-click close: tab #{} ('{}')", i, tab.title);
                                                to_close = Some(i);
                                            }

                                            // Divider between last pinned tab and first unpinned tab
                                            let is_last_pinned = tab.is_pinned
                                                && self.query_tabs.get(i + 1).map(|t| !t.is_pinned).unwrap_or(false);
                                            if is_last_pinned {
                                                let div_x = tab_rect.right() + 3.0;
                                                ui.painter().vline(
                                                    div_x,
                                                    (tab_rect.top() + 6.0)..=(tab_rect.bottom() - 6.0),
                                                    egui::Stroke::new(1.0, if ui.visuals().dark_mode {
                                                        egui::Color32::from_rgb(70, 75, 85)
                                                    } else {
                                                        egui::Color32::from_rgb(190, 195, 205)
                                                    }),
                                                );
                                                ui.add_space(6.0);
                                            }
                                        }

                                        // Handle active Drag-and-Drop state and drop insertion rendering
                                        if let Some(drag_from) = self.dragged_tab_index {
                                            if drag_from >= self.query_tabs.len() {
                                                self.dragged_tab_index = None;
                                            } else {
                                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                                                let mut candidate_insert_at = None;
                                                let mut is_within_tab_bar_y = false;

                                                if let Some(pos) = pointer_pos {
                                                    // Floating ghost badge following cursor
                                                    if let Some(drag_tab) = self.query_tabs.get(drag_from) {
                                                        let painter = ui.ctx().layer_painter(egui::LayerId::new(
                                                            egui::Order::Tooltip,
                                                            egui::Id::new("tab_drag_badge"),
                                                        ));
                                                        let ghost_title = format!("{} {}", if drag_tab.is_pinned { egui_icons::icons::ICON_PUSH_PIN.codepoint } else { egui_icons::icons::ICON_TAB.codepoint }, drag_tab.title);
                                                        let font_id = egui::FontId::proportional(12.0);
                                                        let text_w = painter.layout_no_wrap(ghost_title.clone(), font_id.clone(), egui::Color32::WHITE).size().x;
                                                        let badge_w = (text_w + 24.0).clamp(80.0, 220.0);
                                                        let badge_rect = egui::Rect::from_min_size(
                                                            pos + egui::vec2(14.0, 10.0),
                                                            egui::vec2(badge_w, 24.0),
                                                        );
                                                        painter.rect_filled(badge_rect, 4.0, egui::Color32::from_rgba_unmultiplied(28, 30, 38, 235));
                                                        painter.rect_stroke(badge_rect, 4.0, egui::Stroke::new(1.5, super::style::theme_accent(ui.ctx())), egui::StrokeKind::Outside);
                                                        painter.text(
                                                            badge_rect.center(),
                                                            egui::Align2::CENTER_CENTER,
                                                            ghost_title,
                                                            font_id,
                                                            egui::Color32::WHITE,
                                                        );
                                                    }

                                                    // Determine candidate drop slot with generous vertical tolerance (35px margin)
                                                    let margin = 35.0;
                                                    is_within_tab_bar_y = tab_rects.first().map(|r| {
                                                        pos.y >= r.top() - margin && pos.y <= r.bottom() + margin
                                                    }).unwrap_or(false);

                                                    if is_within_tab_bar_y {
                                                        for (idx, r) in tab_rects.iter().enumerate() {
                                                            if pos.x < r.center().x {
                                                                candidate_insert_at = Some(idx);
                                                                break;
                                                            }
                                                        }
                                                        if candidate_insert_at.is_none() && !tab_rects.is_empty() {
                                                            candidate_insert_at = Some(tab_rects.len());
                                                        }
                                                    }

                                                    // Render insertion indicator line
                                                    if let Some(target_idx) = candidate_insert_at {
                                                        if target_idx != drag_from && target_idx != drag_from + 1 {
                                                            let indicator_x = if target_idx < tab_rects.len() {
                                                                tab_rects[target_idx].left() - 1.0
                                                            } else {
                                                                tab_rects.last().map(|r| r.right() + 1.0).unwrap_or(0.0)
                                                            };
                                                            let indicator_top = tab_rects.first().map(|r| r.top()).unwrap_or(0.0);
                                                            let indicator_bottom = tab_rects.first().map(|r| r.bottom()).unwrap_or(34.0);
                                                            let accent_col = super::style::theme_accent(ui.ctx());

                                                            let ind_line_rect = egui::Rect::from_min_size(
                                                                egui::pos2(indicator_x - 1.5, indicator_top),
                                                                egui::vec2(3.0, indicator_bottom - indicator_top),
                                                            );
                                                            ui.painter().rect_filled(ind_line_rect, 1.5, accent_col);

                                                            let cap_top = egui::Rect::from_min_size(
                                                                egui::pos2(indicator_x - 3.5, indicator_top),
                                                                egui::vec2(7.0, 4.0),
                                                            );
                                                            ui.painter().rect_filled(cap_top, 2.0, accent_col);
                                                            let cap_bot = egui::Rect::from_min_size(
                                                                egui::pos2(indicator_x - 3.5, indicator_bottom - 4.0),
                                                                egui::vec2(7.0, 4.0),
                                                            );
                                                            ui.painter().rect_filled(cap_bot, 2.0, accent_col);
                                                        }
                                                    }
                                                }

                                                // Process drop on mouse release or cancel if primary pointer is released/lost
                                                let primary_down = ui.ctx().input(|inp| inp.pointer.primary_down());
                                                if mouse_released {
                                                    let from = self.dragged_tab_index.take();
                                                    eprintln!(
                                                        "[TabDrag] Mouse release detected: from={:?}, target_slot={:?}, pointer_pos={:?}, within_y={}",
                                                        from, candidate_insert_at, pointer_pos, is_within_tab_bar_y
                                                    );
                                                    log::info!(
                                                        "[TabDrag] Mouse release detected: from={:?}, target_slot={:?}, pointer_pos={:?}, within_y={}",
                                                        from, candidate_insert_at, pointer_pos, is_within_tab_bar_y
                                                    );

                                                    if let (Some(from_idx), Some(target_idx)) = (from, candidate_insert_at) {
                                                        if target_idx != from_idx && target_idx != from_idx + 1 {
                                                            let tab_title = self.query_tabs.get(from_idx).map(|t| t.title.as_str()).unwrap_or("");
                                                            eprintln!(
                                                                "[TabDrag] Executing reorder_tab: moving tab #{} ('{}') to insertion slot {}",
                                                                from_idx, tab_title, target_idx
                                                            );
                                                            log::info!(
                                                                "[TabDrag] Executing reorder_tab: moving tab #{} ('{}') to insertion slot {}",
                                                                from_idx, tab_title, target_idx
                                                            );
                                                            editor::reorder_tab(self, from_idx, target_idx);
                                                            eprintln!(
                                                                "[TabDrag] Reorder success: total tabs={}, active_tab_index is now {}",
                                                                self.query_tabs.len(), self.active_tab_index
                                                            );
                                                            log::info!(
                                                                "[TabDrag] Reorder success: total tabs={}, active_tab_index is now {}",
                                                                self.query_tabs.len(), self.active_tab_index
                                                            );
                                                        } else {
                                                            eprintln!(
                                                                "[TabDrag] Drop target slot ({}) is adjacent to drag position ({}), no move needed",
                                                                target_idx, from_idx
                                                            );
                                                            log::info!(
                                                                "[TabDrag] Drop target slot ({}) is adjacent to drag position ({}), no move needed",
                                                                target_idx, from_idx
                                                            );
                                                        }
                                                    } else {
                                                        eprintln!(
                                                            "[TabDrag] Drag cancelled: dropped outside valid tab bar area (within_y={}, pointer_pos={:?})",
                                                            is_within_tab_bar_y, pointer_pos
                                                        );
                                                        log::info!(
                                                            "[TabDrag] Drag cancelled: dropped outside valid tab bar area (within_y={}, pointer_pos={:?})",
                                                            is_within_tab_bar_y, pointer_pos
                                                        );
                                                    }
                                                    ui.ctx().request_repaint();
                                                } else if !primary_down {
                                                    if let Some(from) = self.dragged_tab_index.take() {
                                                        eprintln!(
                                                            "[TabDrag] Primary mouse button is no longer down without release event, cancelling drag for tab #{}",
                                                            from
                                                        );
                                                        log::info!(
                                                            "[TabDrag] Primary mouse button is no longer down without release event, cancelling drag for tab #{}",
                                                            from
                                                        );
                                                    }
                                                    ui.ctx().request_repaint();
                                                }
                                            }
                                        }

                                        self.scroll_to_active_tab = false;

                                        let is_http_active = self.selected_menu == "APIs"
                                            || self
                                                .current_connection_id
                                                .and_then(|id| self.connections.iter().find(|c| c.id == Some(id)))
                                                .map(|c| c.connection_type == models::enums::DatabaseType::ApiHttp)
                                                .unwrap_or(false)
                                            || self
                                                .query_tabs
                                                .get(self.active_tab_index)
                                                .map(|t| t.http_client_state.is_some())
                                                .unwrap_or(false);

                                        let hover_text = if is_http_active {
                                            "Add New Http"
                                        } else {
                                            "New query tab"
                                        };

                                        let plus_bg = if ui.visuals().dark_mode {
                                            egui::Color32::from_rgb(55, 55, 55)
                                        } else {
                                            egui::Color32::from_rgb(230, 230, 230)
                                        };
                                        let tab_button = top_bar_height - 4.0;
                                        let tab_button_radius = if super::style::glass_on() {
                                            super::style::tokens::RADIUS_LG
                                        } else {
                                            super::style::tokens::RADIUS_SM
                                        };
                                        if ui
                                            .add_sized(
                                                [tab_button, tab_button],
                                                egui::Button::new(egui_icons::icons::ICON_ADD.codepoint)
                                                    .fill(plus_bg)
                                                    .stroke(egui::Stroke::new(1.0, ui.visuals().widgets.inactive.bg_stroke.color))
                                                    .corner_radius(tab_button_radius),
                                            )
                                            .on_hover_text(hover_text)
                                            .clicked()
                                        {
                                            if is_http_active {
                                                let http_conn_id = self.current_connection_id.filter(|id| {
                                                    self.connections
                                                        .iter()
                                                        .any(|c| c.id == Some(*id) && c.connection_type == models::enums::DatabaseType::ApiHttp)
                                                });
                                                editor::create_new_http_tab(self, "New Request".to_string(), http_conn_id);
                                            } else {
                                                editor::create_new_tab(self, "Untitled Query".to_string(), String::new());
                                            }
                                        }

                                        if !is_http_active
                                            && ui
                                                .add_sized(
                                                    [tab_button, tab_button],
                                                    egui::Button::new(egui_icons::icons::ICON_FOLDER_OPEN.codepoint)
                                                        .fill(plus_bg)
                                                        .stroke(egui::Stroke::new(1.0, ui.visuals().widgets.inactive.bg_stroke.color))
                                                        .corner_radius(tab_button_radius),
                                                )
                                                .on_hover_text(format!("Open SQL File ({})", self.keymap.label(crate::keymap::Action::OpenFile)))
                                                .clicked()
                                        {
                                            sidebar_query::prompt_open_sql_file(self, None);
                                        }

                                        let mut any_tab_action = false;
                                        if let Some(i) = to_toggle_pin {
                                            eprintln!("[TabPin] Executing toggle_pin_tab for index {}", i);
                                            log::info!("[TabPin] Executing toggle_pin_tab for index {}", i);
                                            editor::toggle_pin_tab(self, i);
                                            any_tab_action = true;
                                        }
                                        if let Some((from, to)) = to_move {
                                            log::debug!("[TabAction] Executing move_tab from {} to {}", from, to);
                                            editor::move_tab(self, from, to);
                                            any_tab_action = true;
                                        }
                                        if let Some(i) = to_close {
                                            log::debug!("[TabAction] Executing close_tab for index {}", i);
                                            crate::session_restore::request_close_tab(self, i);
                                            any_tab_action = true;
                                        }
                                        if let Some(i) = to_close_others {
                                            log::debug!("[TabAction] Executing close_other_tabs keeping index {}", i);
                                            crate::session_restore::request_close_other_tabs(self, i);
                                            any_tab_action = true;
                                        }
                                        if let Some(i) = to_close_right {
                                            log::debug!("[TabAction] Executing close_tabs_to_the_right from index {}", i);
                                            crate::session_restore::request_close_tabs_to_the_right(self, i);
                                            any_tab_action = true;
                                        }
                                        if to_focus_secondary && self.split.is_some() {
                                            crate::window_egui::split_view::set_focus(
                                                self,
                                                crate::window_egui::split_view::SplitPane::Secondary,
                                            );
                                            any_tab_action = true;
                                        }
                                        if let Some(id) = to_open_side {
                                            crate::window_egui::split_view::open_to_side(self, id);
                                            any_tab_action = true;
                                        }
                                        if let Some(id) = to_open_window {
                                            crate::window_egui::tab_windows::detach(self, id);
                                            any_tab_action = true;
                                        }
                                        if to_close_split {
                                            self.split = None;
                                            any_tab_action = true;
                                        }
                                        if let Some(i) = to_switch {
                                            log::debug!("[TabAction] Executing switch_to_tab to index {}", i);
                                            editor::switch_to_tab(self, i);
                                            any_tab_action = true;
                                        }
                                        if any_tab_action {
                                            ui.ctx().request_repaint();
                                        }
                                    });
                                });
                        },
                    );
                    // Right side overlay for selectors
                    let selectors_rect = egui::Rect::from_min_size(
                        egui::pos2(bar_rect.right() - selectors_width, bar_rect.top()),
                        egui::vec2(selectors_width, top_bar_height),
                    );
                    let mut right_ui = ui.new_child(egui::UiBuilder::new().max_rect(selectors_rect));
                    right_ui.set_clip_rect(selectors_rect);
                    right_ui.allocate_ui_with_layout(
                        selectors_rect.size(),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.add_space(4.0);

                            ui.spacing_mut().item_spacing.x = if metrics.is_touch { 4.0 } else { 2.0 };
                            ui.spacing_mut().button_padding = if metrics.is_touch { egui::vec2(10.0, 6.0) } else { egui::vec2(8.0, 4.0) };
                            ui.spacing_mut().interact_size.y = if metrics.is_touch { 34.0 } else { 28.0 };

                            // Override child widget visuals for flat merged appearance with tabs
                            ui.style_mut().visuals.widgets.inactive.bg_fill = egui::Color32::TRANSPARENT;
                            ui.style_mut().visuals.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                            ui.style_mut().visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
                            ui.style_mut().visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(5);
                            ui.style_mut().visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(5);
                            ui.style_mut().visuals.widgets.active.corner_radius = egui::CornerRadius::same(5);
                            ui.style_mut().visuals.widgets.open.corner_radius = egui::CornerRadius::same(5);

                            let sep_color = if ui.visuals().dark_mode {
                                egui::Color32::from_rgb(55, 55, 60)
                            } else {
                                egui::Color32::from_rgb(210, 210, 215)
                            };

                            let add_divider = |ui: &mut egui::Ui| {
                                let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 20.0), egui::Sense::hover());
                                ui.painter().vline(rect.center().x, rect.y_range(), egui::Stroke::new(1.0, sep_color));
                            };

                            // 1. Tombol akun (avatar) / gear, paling kanan. Di macOS pindah ke header.
                            if !crate::window_chrome::integrated_title_bar() {
                                self.render_account_button(ui, &metrics);
                                // Security Audit dan Integration Testing di samping avatar.
                                if !narrow {
                                    self.render_project_tool_buttons(ui, &metrics);
                                }
                                add_divider(ui);
                            }

                            // 2. AI Assistant button
                            let ai_btn_bg = if self.show_ai_panel {
                                style::theme_accent(ui.ctx())
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            let ai_btn_size = if metrics.is_touch { [42.0, 38.0] } else { [28.0, 26.0] };
                            let ai_icon_size = if metrics.is_touch { 18.0 } else { 14.0 };
                            let ai_btn_label = egui_icons::icons::ICON_AUTO_AWESOME.rich_text()
                                .size(ai_icon_size)
                                .color(if self.show_ai_panel {
                                    egui::Color32::WHITE
                                } else {
                                    ui.visuals().text_color()
                                });
                            if ui
                                .add_sized(
                                    ai_btn_size,
                                    egui::Button::new(ai_btn_label)
                                        .fill(ai_btn_bg)
                                        .stroke(egui::Stroke::NONE)
                                        .corner_radius(egui::CornerRadius::same(5)),
                                )
                                .on_hover_text(if self.show_ai_panel {
                                    format!("Close AI Assistant ({})", self.keymap.label(crate::keymap::Action::ToggleAiPanel))
                                } else {
                                    format!("Open AI Assistant ({})", self.keymap.label(crate::keymap::Action::ToggleAiPanel))
                                })
                                .clicked()
                            {
                                self.show_ai_panel = !self.show_ai_panel;
                            }

                            // macOS: picker koneksi/database di samping tombol AI.
                            if crate::window_chrome::integrated_title_bar() {
                                crate::window_egui::db_context_bar::render_inline(self, ui, &metrics);
                            }

                            add_divider(ui);

                            // 3. Switcher project (paling kiri di grup kanan). Picker koneksi/database
                            // kini ada di kartu melayang pojok kanan atas editor (db_context_bar).
                            if !crate::window_chrome::integrated_title_bar() && !narrow {
                                crate::window_egui::project_ui::render_switcher(self, ui);
                            }

                        },
                    );
                    // Kartu melayang konteks database (koneksi/database/schema) di pojok
                    // kanan atas area editor, tepat di bawah tab bar.
                    // Dengan split, kartu dan panel History berhenti di tepi panel utama.
                    let body_right = ui.max_rect().right()
                        - crate::window_egui::split_view::main_pane_inset(
                            self,
                            ui.max_rect().width(),
                        );
                    let db_context_rect = egui::Rect::from_min_max(
                        egui::pos2(bar_rect.left(), bar_rect.bottom()),
                        egui::pos2(body_right, ui.max_rect().bottom()),
                    );
                    if !crate::window_chrome::integrated_title_bar() {
                        crate::window_egui::db_context_bar::render(self, ui, db_context_rect, &metrics);
                    }
                    crate::window_egui::history_panel::set_anchor(ui.ctx(), db_context_rect);

                    if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                        && tab.content != self.editor.text
                    {
                        tab.content = self.editor.text.clone();
                        tab.is_modified = true;
                    }

                    crate::window_egui::split_view::render_body(self, ui);

                    data_table::render_drop_index_confirmation(self, ui.ctx());
                    data_table::render_drop_column_confirmation(self, ui.ctx());

                    // Custom View Dialog
                    self.render_add_view_dialog(ui.ctx());

                    // Delete Connection confirmation dialog
                    self.render_delete_connection_confirmation(ui.ctx());
                    self.render_drop_database_confirmation(ui.ctx());
                    // Dialog aksi objek skema (rename, comment, maintenance, …)
                    self.render_schema_ui(ui.ctx());
                    // Dialog import/ekspor/transfer (bagian H)
                    self.render_transfer_ui(ui.ctx());
                    self.render_clear_history_confirmation(ui.ctx());
                    self.render_delete_http_request_confirmation(ui.ctx());
                    self.render_rename_http_request_dialog(ui.ctx());
                    self.render_delete_http_folder_confirmation(ui.ctx());
                    self.render_create_http_folder_dialog(ui.ctx());
                    self.render_rename_http_folder_dialog(ui.ctx());
                    super::http_oauth_jobs::tick_dialog(self);
                    if self.folder_oauth_flow.as_ref().is_some_and(|(_, _, j)| j.running()) {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    self.render_edit_http_auth_dialog(ui.ctx());
                    self.render_create_http_workspace_dialog(ui.ctx());
                    self.render_delete_http_workspace_confirmation(ui.ctx());
                    self.render_rename_http_workspace_dialog(ui.ctx());

                    self.poll_drop_collection_results();
                    // Render MongoDB drop collection confirmation dialog if pending
                    if let Some((conn_id, ref db, ref coll)) = self.pending_drop_collection.clone() {
                        let object = format!("{}.{}", db, coll);
                        let body = format!(
                            "Collection \"{}\" and all of its documents and indexes will be permanently deleted from database \"{}\".",
                            coll, db
                        );
                        let command = format!("db.getSiblingDB(\"{}\").{}.drop()", db, coll);
                        let choice = crate::window_egui::style::sql_confirm_dialog(
                            ui.ctx(),
                            "drop_coll",
                            &crate::window_egui::style::SqlConfirmSpec {
                                title: "Drop collection?",
                                object: &object,
                                body: &body,
                                command: &command,
                                action_label: "Drop Collection",
                            },
                        );
                        match choice {
                            crate::window_egui::style::ConfirmChoice::Confirmed => {
                                // Drop dijalankan di runtime latar; hasilnya
                                // diproses `poll_drop_collection_results`.
                                self.spawn_drop_collection(ui.ctx(), conn_id, db.clone(), coll.clone());
                                self.pending_drop_collection = None;
                            }
                            crate::window_egui::style::ConfirmChoice::Cancelled => {
                                self.pending_drop_collection = None;
                            }
                            crate::window_egui::style::ConfirmChoice::Pending => {}
                        }
                    }

                    // Render DROP TABLE confirmation dialog if pending
                    if let Some((conn_id, ref db, ref table, ref stmt)) = self.pending_drop_table.clone() {
                        let object = format!("{}.{}", db, table);
                        let body = format!(
                            "Table \"{}\" and all of its rows, indexes and triggers will be permanently deleted from database \"{}\".",
                            table, db
                        );
                        let choice = crate::window_egui::style::sql_confirm_dialog(
                            ui.ctx(),
                            "drop_table",
                            &crate::window_egui::style::SqlConfirmSpec {
                                title: "Drop table?",
                                object: &object,
                                body: &body,
                                command: stmt,
                                action_label: "Drop Table",
                            },
                        );
                        match choice {
                            crate::window_egui::style::ConfirmChoice::Confirmed => {
                                let stmt_str = stmt.clone();
                                debug!("[DROP] Executing DROP TABLE on conn {}: {}", conn_id, stmt_str);
                                let (db_name, table_name) = (db.clone(), table.clone());
                                self.run_query_with_callback(conn_id, stmt_str, move |tabular, message| {
                                    if message.success {
                                        debug!("[DROP] DROP TABLE succeeded for {}.{}", db_name, table_name);
                                        tabular.remove_table_from_tree(conn_id, &db_name, &table_name);
                                        tabular.clear_table_cache(conn_id, &db_name, &table_name);
                                        tabular.toasts.success(format!("Table '{}.{}' dropped", db_name, table_name));
                                    } else {
                                        let err = message.error.clone().unwrap_or_default();
                                        log::error!("[DROP] DROP TABLE failed for {}.{}: {}", db_name, table_name, err);
                                        tabular.toasts.error(format!("Failed to drop table '{}.{}': {}", db_name, table_name, err));
                                    }
                                });
                                self.pending_drop_table = None;
                            }
                            crate::window_egui::style::ConfirmChoice::Cancelled => {
                                self.pending_drop_table = None;
                            }
                            crate::window_egui::style::ConfirmChoice::Pending => {}
                        }
                    }

                    self.render_active_query_jobs_overlay(ctx);
                });
    }

    /// Handle Cmd/Ctrl+C copy for the data table / structure views.
    /// Extracted verbatim from `update()`; `copy_shortcut_detected` is the
    /// per-frame flag computed during keyboard handling.
    fn handle_table_copy_shortcut(&mut self, ctx: &egui::Context, copy_shortcut_detected: bool) {
        if copy_shortcut_detected {
            debug!("📋 CMD+C for table/structure - executing copy...");

            let has_structure_selection =
                self.structure_selected_cell.is_some() || self.structure_sel_anchor.is_some();
            let has_data_selection =
                self.selected_cell.is_some() || self.table_sel_anchor.is_some();

            let structure_focus = self.table_bottom_view
                == models::structs::TableBottomView::Structure
                && (self.table_recently_clicked || has_structure_selection);
            let data_focus = self.table_recently_clicked || has_data_selection;

            debug!(
                "📋 Table copy: table_flag={}, data_sel={:?}, struct_focus={}, data_focus={}",
                self.table_recently_clicked, self.selected_cell, structure_focus, data_focus
            );

            // Handle structure/data copy
            if structure_focus {
                // Structure multi-cell block
                if let (Some((ar, ac)), Some((br, bc))) =
                    (self.structure_sel_anchor, self.structure_selected_cell)
                {
                    let rmin = ar.min(br);
                    let rmax = ar.max(br);
                    let cmin = ac.min(bc);
                    let cmax = ac.max(bc);
                    let mut csv_out = String::new();

                    match self.structure_sub_view {
                        models::structs::StructureSubView::Columns => {
                            for r in rmin..=rmax {
                                if let Some(row) = self.structure_columns.get(r) {
                                    let rowvals = [
                                        (r + 1).to_string(),
                                        row.name.clone(),
                                        row.data_type.clone(),
                                        row.nullable
                                            .map(|b| if b { "YES" } else { "NO" })
                                            .unwrap_or("?")
                                            .to_string(),
                                        row.default_value.clone().unwrap_or_default(),
                                        row.extra.clone().unwrap_or_default(),
                                    ];
                                    let mut fields: Vec<String> = Vec::new();
                                    for c in cmin..=cmax {
                                        let v = rowvals.get(c).cloned().unwrap_or_default();
                                        fields.push(if v.contains(',') || v.contains('"') {
                                            format!("\"{}\"", v.replace('"', "\"\""))
                                        } else {
                                            v
                                        });
                                    }
                                    csv_out.push_str(&fields.join(","));
                                    csv_out.push('\n');
                                }
                            }
                        }
                        models::structs::StructureSubView::Indexes => {
                            for r in rmin..=rmax {
                                if let Some(row) = self.structure_indexes.get(r) {
                                    let rowvals = [
                                        (r + 1).to_string(),
                                        row.name.clone(),
                                        row.method.clone().unwrap_or_default(),
                                        if row.unique {
                                            "YES".to_string()
                                        } else {
                                            "NO".to_string()
                                        },
                                        if row.columns.is_empty() {
                                            String::new()
                                        } else {
                                            row.columns.join(",")
                                        },
                                    ];
                                    let mut fields: Vec<String> = Vec::new();
                                    for c in cmin..=cmax {
                                        let v = rowvals.get(c).cloned().unwrap_or_default();
                                        fields.push(if v.contains(',') || v.contains('"') {
                                            format!("\"{}\"", v.replace('"', "\"\""))
                                        } else {
                                            v
                                        });
                                    }
                                    csv_out.push_str(&fields.join(","));
                                    csv_out.push('\n');
                                }
                            }
                        }
                    }

                    if !csv_out.is_empty() {
                        ctx.copy_text(csv_out.clone());
                        debug!(
                            "📋 Copied Structure block {}x{} ({} chars)",
                            rmax - rmin + 1,
                            cmax - cmin + 1,
                            csv_out.len()
                        );
                    }
                }
                // Structure single cell
                else if let Some((r, c)) = self.structure_selected_cell {
                    let val = match self.structure_sub_view {
                        models::structs::StructureSubView::Columns => {
                            if let Some(row) = self.structure_columns.get(r) {
                                let rowvals = [
                                    (r + 1).to_string(),
                                    row.name.clone(),
                                    row.data_type.clone(),
                                    row.nullable
                                        .map(|b| if b { "YES" } else { "NO" })
                                        .unwrap_or("?")
                                        .to_string(),
                                    row.default_value.clone().unwrap_or_default(),
                                    row.extra.clone().unwrap_or_default(),
                                ];
                                rowvals.get(c).cloned().unwrap_or_default()
                            } else {
                                String::new()
                            }
                        }
                        models::structs::StructureSubView::Indexes => {
                            if let Some(row) = self.structure_indexes.get(r) {
                                let rowvals = [
                                    (r + 1).to_string(),
                                    row.name.clone(),
                                    row.method.clone().unwrap_or_default(),
                                    if row.unique {
                                        "YES".to_string()
                                    } else {
                                        "NO".to_string()
                                    },
                                    if row.columns.is_empty() {
                                        String::new()
                                    } else {
                                        row.columns.join(",")
                                    },
                                ];
                                rowvals.get(c).cloned().unwrap_or_default()
                            } else {
                                String::new()
                            }
                        }
                    };
                    ctx.copy_text(val.clone());
                    debug!(
                        "📋 Copied Structure cell ({},{}) len={} chars",
                        r,
                        c,
                        val.len()
                    );
                }
            }
            // Data table copy
            else if data_focus {
                // Multi-cell block
                if let (Some(a), Some(b)) = (self.table_sel_anchor, self.selected_cell) {
                    if let Some(csv) = crate::data_table::copy_selected_block_as_csv(self, a, b) {
                        ctx.copy_text(csv.clone());
                        debug!("📋 Copied Data block ({} chars)", csv.len());
                    }
                }
                // Single cell
                else if let Some((r, c)) = self.selected_cell {
                    if let Some(row) = self.current_table_data.get(r)
                        && let Some(val) = row.get(c)
                    {
                        // Penanda NULL/nilai mentah disalin sebagai teks tampilan.
                        let val = crate::data_table::grid_model::display_value(val);
                        ctx.copy_text(val.to_string());
                        debug!("📋 Copied cell ({},{}) len={} chars", r, c, val.len());
                    }
                }
                // Selected rows
                else if !self.selected_rows.is_empty() {
                    if let Some(csv) = data_table::copy_selected_rows_as_csv(self) {
                        ctx.copy_text(csv.clone());
                        debug!(
                            "📋 Copied {} row(s) ({} chars)",
                            self.selected_rows.len(),
                            csv.len()
                        );
                    }
                }
                // Selected columns
                else if !self.selected_columns.is_empty()
                    && let Some(csv) = data_table::copy_selected_columns_as_csv(self)
                {
                    ctx.copy_text(csv.clone());
                    debug!(
                        "📋 Copied {} col(s) ({} chars)",
                        self.selected_columns.len(),
                        csv.len()
                    );
                }
            } else {
                debug!(
                    "⚠️ CMD+C but no focus target (table_flag={}, data_sel={:?})",
                    self.table_recently_clicked, self.selected_cell
                );
            }
        }
    }

    /// Render the feature-gated "Query AST Debug" floating window (Phase F).
    /// Extracted verbatim from `update()`.
    #[cfg(feature = "query_ast")]
    fn render_query_ast_debug_window(&mut self, ctx: &egui::Context) {
        if self.show_query_ast_debug {
            egui::Window::new("Query AST Debug")
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .resizable(true)
                .default_size(egui::vec2(520.0, 320.0))
                .show_fit(ctx, |ui| {
                    let mut header_close = false;
                    crate::window_egui::style::render_modal_header(
                        ui,
                        "Query AST Debug",
                        &mut header_close,
                    );
                    if header_close {
                        self.show_query_ast_debug = false;
                    }

                    // Attempt to capture latest plan hash/cache key from thread-local store (pop once per frame)
                    if let Some((h, key, ctes)) = crate::query_ast::take_last_debug() {
                        self.last_plan_hash = Some(h);
                        self.last_plan_cache_key = Some(key);
                        self.last_ctes = ctes;
                    }
                    ui.label("Press F9 to toggle this panel.");
                    if ui.button("Refresh Stats").clicked() {
                        let (h, m) = crate::query_ast::cache_stats();
                        self.last_cache_hits = h;
                        self.last_cache_misses = m;
                        if let Some(sql) = &self.last_compiled_sql
                            && let Some(active_tab) = self.query_tabs.get(self.active_tab_index)
                            && let Some(conn_id) = active_tab.connection_id
                            && let Some(conn) =
                                self.connections.iter().find(|c| c.id == Some(conn_id))
                        {
                            if let Ok(plan_txt) =
                                crate::query_ast::debug_plan(sql, &conn.connection_type)
                            {
                                self.last_debug_plan = Some(plan_txt);
                            }
                            if let Ok((nodes, depth, subs_total, subs_corr, wins)) =
                                crate::query_ast::plan_metrics(sql)
                            {
                                ui.label(format!(
                                    "Plan: nodes={} depth={} subqueries={} (corr={}) windows={}",
                                    nodes, depth, subs_total, subs_corr, wins
                                ));
                            }
                        }
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "Cache: hits={} misses={} hit_rate={:.1}%",
                            self.last_cache_hits,
                            self.last_cache_misses,
                            if self.last_cache_hits + self.last_cache_misses > 0 {
                                (self.last_cache_hits as f64 * 100.0)
                                    / (self.last_cache_hits + self.last_cache_misses) as f64
                            } else {
                                0.0
                            }
                        ));
                    });
                    let rules = crate::query_ast::last_rewrite_rules();
                    if !rules.is_empty() {
                        ui.collapsing("Rewrite Rules Applied", |ui| {
                            ui.label(rules.join(", "));
                        });
                    }
                    if let Some(h) = self.last_plan_hash {
                        ui.label(format!("Plan Hash: {:x}", h));
                    }
                    if let Some(k) = &self.last_plan_cache_key {
                        ui.collapsing("Cache Key", |ui| {
                            ui.code(k);
                        });
                    }
                    if let Some(ctes) = &self.last_ctes
                        && !ctes.is_empty()
                    {
                        ui.collapsing("Remaining CTEs", |ui| {
                            ui.label(ctes.join(", "));
                        });
                    }
                    if let Some(sql) = &self.last_compiled_sql {
                        ui.collapsing("Last Emitted SQL", |ui| {
                            ui.code(sql);
                        });
                    }
                    if !self.last_compiled_headers.is_empty() {
                        ui.collapsing("Last Inferred Headers", |ui| {
                            ui.label(self.last_compiled_headers.join(", "));
                        });
                    }
                    if let Some(plan) = &self.last_debug_plan {
                        ui.collapsing("Logical Plan", |ui| {
                            ui.code(plan);
                        });
                    }
                    if self.last_compiled_sql.is_none() {
                        ui.label("(Run a SELECT query to populate data)");
                    }
                });
        }
    }

    /// Jalankan drop collection MongoDB di runtime latar supaya UI tidak
    /// membeku saat server lambat/tidak terjangkau.
    fn spawn_drop_collection(
        &mut self,
        ctx: &egui::Context,
        conn_id: i64,
        database: String,
        collection: String,
    ) {
        let direct_pool = self.connection_pools.get(&conn_id).cloned();
        if direct_pool.is_none() {
            crate::gui_glue::connection::ensure_background_pool_creation(self, conn_id);
        }
        let shared_pools = self.shared_connection_pools.clone();
        let sender = self.drop_collection_channel.0.clone();
        let ctx = ctx.clone();
        let rt = self.get_runtime();
        self.toasts.info(format!(
            "Dropping collection '{}.{}'...",
            database, collection
        ));
        rt.spawn(async move {
            let result = match wait_for_connection_pool(direct_pool, shared_pools, conn_id).await {
                Ok(models::enums::DatabasePool::MongoDB(client)) => {
                    let coll = client
                        .database(&database)
                        .collection::<mongodb::bson::Document>(&collection);
                    match tokio::time::timeout(DROP_COLLECTION_TIMEOUT, coll.drop()).await {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(e)) => Err(e.to_string()),
                        Err(_) => Err(format!(
                            "timed out after {}s",
                            DROP_COLLECTION_TIMEOUT.as_secs()
                        )),
                    }
                }
                Ok(_) => Err("connection is not a MongoDB connection".to_string()),
                Err(e) => Err(e),
            };
            if let Err(e) = &result {
                log::warn!(
                    "[MONGO] drop collection {}.{} gagal: {}",
                    database,
                    collection,
                    e
                );
            }
            let _ = sender.send(super::DropCollectionOutcome {
                connection_id: conn_id,
                database,
                collection,
                result,
            });
            ctx.request_repaint();
        });
    }

    /// Proses hasil drop collection yang sudah selesai di latar.
    fn poll_drop_collection_results(&mut self) {
        while let Ok(outcome) = self.drop_collection_channel.1.try_recv() {
            let super::DropCollectionOutcome {
                connection_id,
                database,
                collection,
                result,
            } = outcome;
            match result {
                Ok(()) => {
                    // Clear caches and refresh connection tree
                    self.clear_connection_cache(connection_id);
                    self.refresh_connection(connection_id);
                    self.toasts
                        .success(format!("Collection '{}.{}' dropped", database, collection));
                }
                Err(e) => self.toasts.error(format!(
                    "Failed to drop collection '{}.{}': {}",
                    database, collection, e
                )),
            }
        }
    }

    /// Tandai preferensi kotor bila tenggat debounce sudah lewat; bila belum,
    /// jadwalkan repaint tepat pada tenggatnya.
    fn flush_debounced_prefs(&mut self, ctx: &egui::Context) {
        let Some(due) = self.prefs_save_due else {
            return;
        };
        let now = std::time::Instant::now();
        if now >= due {
            self.prefs_save_due = None;
            self.prefs_dirty = true;
        } else {
            ctx.request_repaint_after(due - now);
        }
    }

    /// Simpan preferensi bila `prefs_dirty`, di latar (UI tidak menunggu disk).
    pub(crate) fn try_save_prefs(&mut self) {
        self.persist_prefs(false);
    }

    /// `blocking = true` hanya saat keluar aplikasi: proses berakhir setelah ini.
    fn persist_prefs(&mut self, blocking: bool) {
        if self.prefs_dirty {
            if let (Some(store), Some(rt)) = (self.config_store.clone(), self.runtime.clone()) {
                let prefs = crate::config::AppPreferences {
                    theme: self.app_theme,
                    link_editor_theme: self.link_editor_theme,
                    editor_theme: match self.advanced_editor.theme {
                        crate::models::structs::EditorColorTheme::GithubLight => {
                            "GITHUB_LIGHT".into()
                        }
                        crate::models::structs::EditorColorTheme::Gruvbox => "GRUVBOX".into(),
                        _ => "GITHUB_DARK".into(),
                    },
                    font_size: self.advanced_editor.font_size,
                    editor_font_path: self.advanced_editor.font_path.clone(),
                    word_wrap: self.advanced_editor.word_wrap,
                    data_directory: if self.data_directory
                        != crate::config::get_data_dir().to_string_lossy()
                    {
                        Some(self.data_directory.clone())
                    } else {
                        None
                    },
                    auto_check_updates: self.auto_check_updates,
                    use_server_pagination: self.use_server_pagination,
                    last_update_check_iso: self
                        .last_saved_prefs
                        .as_ref()
                        .and_then(|p| p.last_update_check_iso.clone()),
                    enable_debug_logging: self.enable_debug_logging,
                    ai_api_key: self.ai_api_key.clone(),
                    ai_model: self.ai_model.clone(),
                    ai_provider: self.ai_provider,
                    ai_base_url: self.ai_base_url.clone(),
                    ai_default_target: self.ai_default_target,
                    ai_chat_target: Some(self.ai_chat_target),
                    ai_cli_profiles: self.ai_cli_profiles.values().cloned().collect(),
                    ai_cli_auto_apply_edits: self.ai_cli_auto_apply_edits,
                    ai_obsidian_vault_path: self.ai_obsidian_vault_path.clone(),
                    ai_obsidian_enabled: self.ai_obsidian_enabled,
                    ai_obsidian_allow_write: self.ai_obsidian_allow_write,
                    ai_context_api: self.ai_context_api,
                    ai_context_git: self.ai_context_git,
                    ai_context_history: self.ai_context_history,
                    ai_inline_suggestions: self.ai_inline_suggestions,
                    live_diagnostics: self.live_diagnostics,
                    diagnostics_server_validation: self.diagnostics_server_mode.key().to_string(),
                    live_lints: self.live_lints,
                    disabled_diag_codes: {
                        let mut ids: Vec<&str> = self
                            .diagnostics_disabled_codes
                            .iter()
                            .map(String::as_str)
                            .collect();
                        ids.sort_unstable();
                        ids.join(",")
                    },
                    redis_browser_auto_refresh_seconds: self
                        .redis_browser_auto_refresh_default_seconds
                        .max(1),
                    sync_server_url: Some(self.sync_server_url.clone()),
                    ui_mode: self.ui_mode,
                    query_timeout_secs: self.query_timeout_secs,
                    max_result_rows: self.max_result_rows.max(1),
                    restore_session: self.restore_session,
                    show_system_objects: self.show_system_objects,
                    ai_panel_width: self.ai_panel_width,
                    #[cfg(not(any(target_os = "ios", target_os = "android")))]
                    terminal_height: self.terminal.height,
                    #[cfg(any(target_os = "ios", target_os = "android"))]
                    terminal_height: self
                        .last_saved_prefs
                        .as_ref()
                        .map_or(260.0, |p| p.terminal_height),
                    notify_long_queries: self.notify_long_queries,
                    notify_threshold_secs: self.notify_threshold_secs,
                    auto_hide_menu_bar: self.auto_hide_menu_bar,
                    show_status_bar: self.show_status_bar,
                    follow_system_theme: self.follow_system_theme,
                    system_light_theme: self.system_light_theme,
                    ui_scale: self.ui_scale,
                    show_welcome_on_startup: self.show_welcome_on_startup,
                    last_seen_version: self.last_seen_version.clone(),
                    touch_key_row: self.touch_key_row,
                    liquid_glass: self.liquid_glass,
                    custom_theme: self.custom_theme.clone(),
                    hidden_activity_items: self.hidden_activity_items.clone(),
                    vim_mode: self.vim_mode,
                    perf_overlay: self.show_perf_overlay,
                    sidebar_menu: self.selected_menu.clone(),
                    sidebar_visible: self.intended_sidebar_visible(),
                };
                // Simpan beruntun: tulis yang lebih lama dilewati bila sudah ada
                // permintaan yang lebih baru, sehingga urutan selesai task tidak
                // bisa menimpa preferensi baru dengan yang lama.
                static LATEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
                let seq = LATEST.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                let to_save = prefs.clone();
                let write = async move {
                    let _guard = WRITE_LOCK.lock().await;
                    if LATEST.load(std::sync::atomic::Ordering::SeqCst) != seq {
                        return;
                    }
                    match store.save(&to_save).await {
                        Ok(()) => log::debug!(
                            "Preferences saved successfully to: {}",
                            crate::config::get_data_dir().display()
                        ),
                        // Sekali per sesi: flush berjalan otomatis setiap perubahan.
                        Err(e) => crate::persist_notice::report(
                            "prefs-save",
                            crate::persist_notice::Level::Error,
                            format!("Settings could not be saved and will be lost on restart: {e}"),
                        ),
                    }
                };
                if blocking {
                    rt.block_on(write);
                } else {
                    rt.spawn(write);
                }
                self.last_saved_prefs = Some(prefs);
                self.prefs_dirty = false;
                // Simpan ini sudah memuat nilai yang sedang di-debounce.
                self.prefs_save_due = None;
            } else {
                log::error!("Cannot save preferences: config store or runtime not initialized");
            }
        }
    }
}

impl App for Tabular {
    fn ui(&mut self, root_ui: &mut egui::Ui, frame: &mut Frame) {
        let frame_started = std::time::Instant::now();
        static FIRST_FRAME: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(true);
        let is_first = FIRST_FRAME.swap(false, std::sync::atomic::Ordering::SeqCst);
        if is_first {
            crate::log_startup_step("FIRST egui frame render started");
        }
        // egui 0.34: App::update(ctx) became App::ui(ui); the body below is
        // ctx-based (panels via ctx), so rebind ctx from the root Ui.
        let ctx = &root_ui.ctx().clone();
        if self.egui_ctx.is_none() {
            self.egui_ctx = Some(ctx.clone());
        }
        // Terminal tersemat: konteks untuk repaint dari thread pembaca, dan
        // event keyboard milik terminal yang fokus diambil sebelum handler
        // global mana pun (Esc, Alt, grid, editor) melihatnya.
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            self.terminal.set_ctx(ctx);
            super::terminal_ui::capture_input(self, ctx);
            // Mock server tanpa tab lagi dihentikan.
            super::mock_server_ui::reap_orphans(self);
        }
        // Event Pub/Sub ke tab-nya; langganan tanpa tab dilepas.
        super::redis_pubsub_ui::pump(self);
        self.window_focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        super::sql_file_watch::tick(self);

        // Track user interaction for idle detection (> 3 min)
        let has_user_input = ctx.input(|i| {
            !i.raw.events.is_empty()
                || i.pointer.delta() != egui::Vec2::ZERO
                || i.pointer.any_pressed()
                || i.pointer.any_down()
                || i.pointer.any_released()
        });
        if has_user_input {
            self.last_user_interaction = std::time::Instant::now();
        }

        // Periodically evaluate idle auto-sync (> 3 minutes idle, 1x daily per connection)
        self.check_idle_and_auto_sync();

        // Compute adaptive device UI metrics (touch vs desktop) based on preferences and platform
        let metrics =
            crate::window_egui::device_profile::DeviceUiMetrics::compute(ctx, self.ui_mode);
        super::device_profile::publish_touch_first(
            ctx,
            super::device_profile::is_touch_first(self.ui_mode),
        );
        // Ensure theme/style is applied for current `app_theme` and `ui_mode` each frame (idempotent)
        self.sync_system_theme(ctx);
        // Tema buatan user dimuat di latar; `apply_theme` membacanya dari style.
        super::user_theme_ui::tick(self);
        // Latar kaca OS lebih dulu: tema membaca `glass_translucent()`.
        crate::window_chrome::sync_glass(
            frame,
            ctx,
            self.liquid_glass,
            crate::window_egui::style::effective_dark(self.app_theme),
        );
        crate::window_egui::style::apply_theme(
            ctx,
            self.app_theme,
            &metrics,
            self.follow_system_theme,
            self.liquid_glass,
        );
        crate::window_egui::ui_scale::tick(self, ctx);

        // If Cmd+A was pressed, set a short-lived flag or state?
        // Actually, we need to know if "Select All" happened recently.
        // Let's store a timestamp or frame counter?
        // Simpler: Just store the bool for this frame.
        // But the user sequence is Cmd+A (frame X), Release keys, Backspace (frame Y).
        // So checking "is Cmd+A pressed NOW" won't work for backspace.

        // Wait, if the user holds Cmd+A and presses Backspace, that's one thing.
        // But usually they press Cmd+A, release, then Backspace.
        // The TextEdit "selection" state persists.
        // So we really need to know "Is the whole text selected?".

        // Since we can't easily query that from outside without `TextEdit::load_state`,
        // let's try to load state in the dialog render function instead.
        // So here we just track backspace.

        // Simple state machine: if Cmd+A pressed, remember it for a short time?
        // Actually, TextEdit handles selection internally.
        // If we want to support "Select All -> Delete", we need to know if everything is selected.
        // But we can't easily.

        // Alternative Heuristic:
        // If Backspace is pressed, checking if modifiers.command is also held? No, that deletes word usually.
        // The user sequence is: Press Cmd+A (release). Press Backspace.

        // Let's rely on `TextEditState`.
        // We can get `TextEditState` from memory using the ID.
        // `if let Some(state) = egui::TextEdit::load_state(ctx, query_id)`
        // `state.cursor.range()` tells us the selection!
        // Drain background Database & Connection initialization receiver
        let db_init_state = self.db_init_receiver.as_ref().map(|rx| rx.try_recv());
        // Thread latar berhenti tanpa hasil (mis. connections.db terkunci atau
        // korup): jalur sinkron tahu cara menangani keduanya dan memberi tahu user.
        if matches!(
            db_init_state,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected))
        ) {
            self.db_init_receiver = None;
            if self.db_pool.is_none() {
                log::warn!("[DB] background init produced no pool; running the synchronous init");
                let _ = crate::sidebar_database::initialize_database(self);
            }
        }
        if let Some(Ok(res)) = db_init_state {
            {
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
                self.db_init_receiver = None;
                crate::log_startup_step("async background database & connections init completed");
            }
        }

        // Drain background HTTP collection loading receiver
        if let Some(ref rx) = self.workspaces_load_receiver {
            if let Ok(ws) = rx.try_recv() {
                self.yaak_workspaces = ws;
                self.workspaces_load_receiver = None;
                super::http_history_jobs::sweep_at_startup(self);
                crate::log_startup_step("async background loading of yaak_workspaces completed");
            }
        }

        // Drain background queries tree loading receiver
        if let Some(ref rx) = self.queries_load_receiver {
            if let Ok(tree) = rx.try_recv() {
                self.queries_tree = tree;
                self.queries_load_receiver = None;
                if !self.database_search_text.trim().is_empty() {
                    sidebar_query::filter_queries_tree(self);
                }
                crate::log_startup_step("async background loading of queries_tree completed");
            }
        }

        // Drain background DB icon textures receiver
        if let Some(ref rx) = self.db_icons_receiver {
            let mut count = 0;
            while let Ok((key, color_image)) = rx.try_recv() {
                let handle = ctx.load_texture(&key, color_image, Default::default());
                self.db_icon_textures.insert(key, handle);
                count += 1;
            }
            if self.db_icon_textures.len() >= 7 {
                self.db_icons_receiver = None;
                crate::log_startup_step("async background loading of db_icons completed");
            } else if count > 0 {
                ctx.request_repaint();
            }
        }

        // Drain background autocomplete metadata warming results
        if crate::editor_autocomplete::poll_warm_results(self) {
            ctx.request_repaint();
        }

        // Drive sync & collaboration tick
        self.tick_sync(ctx);
        // Keyboard shortcut to toggle Query AST debug panel (Phase F)
        #[cfg(feature = "query_ast")]
        if ctx.input(|i| i.key_pressed(egui::Key::F9)) {
            self.show_query_ast_debug = !self.show_query_ast_debug;
        }
        // Periodic cleanup of stuck connection pools to prevent infinite loops.
        // Age-based: only attempts that have gone silent past their own timeout
        // are released. The previous rule dropped *all* pending ids once more
        // than ten piled up, which also cancelled connections that were still
        // legitimately in flight.
        crate::gui_glue::connection::cleanup_completed_background_pools(self);
        crate::gui_glue::connection::cleanup_stuck_pending_connections(self);

        // egui only repaints on input, so without this the "Connecting… (Ns)"
        // counter would sit frozen and look exactly like the hang it is meant to
        // rule out. Also keeps the watchdog above ticking while the app is idle.
        if !self.pending_connection_pools.is_empty()
            || self.db_init_receiver.is_some()
            || self.workspaces_load_receiver.is_some()
            || self.queries_load_receiver.is_some()
            || self.db_icons_receiver.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        } else if !self.jobs.active.is_empty() {
            // Hasil query membangunkan UI lewat `ResultWakeHook`; ini hanya
            // jaring pengaman lambat (dan penyegar penghitung waktu berjalan).
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        // Handle forced refresh flag
        if self.needs_refresh {
            self.needs_refresh = false;

            // Force refresh of query tree
            sidebar_query::load_queries_from_directory(self);

            // Request UI repaint
            ctx.request_repaint();
        }

        // Handle pending Auto Refresh request coming from History context menu
        ctx.data_mut(|data| {
            if let Some(conn_id) =
                data.get_persisted::<i64>(egui::Id::new("auto_refresh_request_conn_id"))
                && let Some(query) =
                    data.get_persisted::<String>(egui::Id::new("auto_refresh_request_query"))
            {
                // Initialize auto-refresh parameters but wait for user to confirm interval
                self.auto_refresh_connection_id = Some(conn_id);
                self.auto_refresh_query = Some(query);
                // Show global auto-refresh dialog for interval input
                self.auto_refresh_active = false;
                self.auto_refresh_last_run = None;
                self.show_auto_refresh_dialog = true;
                self.auto_refresh_interval_input = self.auto_refresh_interval_seconds.to_string();
                // Clear request markers to avoid repeated dialogs
                data.remove::<i64>(egui::Id::new("auto_refresh_request_conn_id"));
                data.remove::<String>(egui::Id::new("auto_refresh_request_query"));
            }
        });

        // Render Auto Refresh interval popup dialog if requested
        self.render_auto_refresh_dialog(ctx);

        // Auto Refresh execution loop: run query when interval elapsed
        if self.auto_refresh_active {
            // Ensure UI updates regularly so countdown label stays smooth
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            if let (Some(query), Some(conn_id)) = (
                self.auto_refresh_query.clone(),
                self.auto_refresh_connection_id,
            ) {
                // Do not start new run while previous execution still in progress
                if !self.query_execution_in_progress {
                    let now = std::time::Instant::now();
                    let should_run = match self.auto_refresh_last_run {
                        None => true,
                        Some(last) => {
                            let interval = std::time::Duration::from_secs(
                                self.auto_refresh_interval_seconds.max(1) as u64,
                            );
                            now.duration_since(last) >= interval
                        }
                    };

                    // Selama koneksi masih dibuat, lewati putaran ini supaya query yang
                    // sama tidak menumpuk di antrean.
                    if should_run && !self.pending_connection_pools.contains(&conn_id) {
                        debug!(
                            "[auto-refresh] firing run: conn_id={:?}, len(query)={}, active_tab_index={}",
                            conn_id,
                            query.len(),
                            self.active_tab_index
                        );
                        // Ensure active tab has the right connection
                        if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
                            active_tab.connection_id = Some(conn_id);
                            active_tab.has_executed_query = true;
                            active_tab.base_query = query.clone();
                        }
                        self.current_connection_id = Some(conn_id);
                        self.is_table_browse_mode = false;
                        // Put query into editor
                        self.editor.set_text(query.clone());
                        self.editor.mark_text_modified();
                        // Execute using existing flow (button Execute behavior)
                        self.execute_paginated_query();
                        self.auto_refresh_last_run = Some(now);
                    }
                }
            } else {
                // Missing data: stop auto refresh to avoid looping
                self.stop_auto_refresh();
            }
        }

        if let Some(active_tab) = self.query_tabs.get(self.active_tab_index)
            && let Some(redis_state) = active_tab.redis_browser_state.as_ref()
            && redis_state.auto_refresh_enabled
        {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            if let Some(conn_id) = active_tab.connection_id
                && !self.fetching_redis_browser.contains(&conn_id)
            {
                let now = std::time::Instant::now();
                let should_run = match redis_state.auto_refresh_last_run {
                    None => true,
                    Some(last) => {
                        let interval = std::time::Duration::from_secs(
                            redis_state.auto_refresh_interval_seconds.max(1) as u64,
                        );
                        now.duration_since(last) >= interval
                    }
                };

                if should_run {
                    let selected_keyspace = self
                        .query_tabs
                        .get(self.active_tab_index)
                        .and_then(|tab| tab.redis_browser_state.as_ref())
                        .map(|state| state.keyspace_label.clone());
                    if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                        && let Some(state) = &mut tab.redis_browser_state
                    {
                        state.auto_refresh_last_run = Some(now);
                        state.status_text = format!(
                            "Auto-refreshing Redis browser every {}s...",
                            state.auto_refresh_interval_seconds.max(1)
                        );
                    }
                    if self.fetching_redis_browser.insert(conn_id)
                        && let Some(sender) = &self.background_sender
                    {
                        let _ =
                            sender.send(models::enums::BackgroundTask::FetchRedisBrowserState {
                                connection_id: conn_id,
                                database_name: selected_keyspace,
                            });
                    }
                }
            }
        }

        // Lazy load preferences once (before applying visuals)
        if self.config_store.is_none()
            && !self.prefs_loaded
            && let Some(rt) = self.runtime.clone()
        {
            match rt.block_on(crate::config::ConfigStore::new()) {
                Ok(store) => {
                    let prefs = rt.block_on(store.load());
                    // Semua field (termasuk pengaturan AI) disalin lewat satu jalur
                    // supaya tidak ada yang terlewat lalu tertimpa default saat save.
                    self.set_initial_prefs(prefs.clone());
                    // Terapkan data directory kustom bila ada
                    if let Some(custom_dir) = &prefs.data_directory
                        && let Err(e) = crate::config::set_data_dir(custom_dir)
                    {
                        log::error!(
                            "Failed to set custom data directory '{}': {}",
                            custom_dir,
                            e
                        );
                        // Fallback ke direktori default
                        self.data_directory =
                            crate::config::get_data_dir().to_string_lossy().to_string();
                    }

                    self.config_store = Some(store);
                    log::debug!("Preferences loaded successfully on startup");

                    // Check for updates on startup if enabled, but only once per day.
                    // Never on iOS — see self_update::SELF_UPDATE_SUPPORTED.
                    if prefs.auto_check_updates && crate::self_update::SELF_UPDATE_SUPPORTED {
                        let mut should_check = true;
                        if let Some(store_ref) = self.config_store.as_ref()
                            && let Some(last_iso) = rt.block_on(store_ref.get_last_update_check())
                            && let Ok(parsed) = DateTime::parse_from_rfc3339(&last_iso)
                        {
                            let last_utc = parsed.with_timezone(&Utc);
                            let now = Utc::now();
                            if now.signed_duration_since(last_utc) < Duration::days(1) {
                                should_check = false;
                                debug!(
                                    "⏱️ Skipping auto update check; last check at {} (< 24h)",
                                    last_iso
                                );
                            }
                        }
                        if should_check
                            && let (Some(sender), Some(store_ref)) =
                                (&self.background_sender, self.config_store.as_ref())
                        {
                            // Persist timestamp immediately to prevent repeated checks this session
                            rt.block_on(store_ref.set_last_update_check_now());
                            let _ = sender.send(models::enums::BackgroundTask::CheckForUpdates);
                        }
                    }
                }
                Err(e) => {
                    log::error!("Failed to initialize config store: {}", e);
                    self.prefs_loaded = true; // Don't retry every frame
                }
            }
        }

        self.process_deferred_callback_queries();

        // If waiting for pool, check readiness and auto-run queued query
        if self.pool_wait_in_progress {
            let mut ready = false;
            if let Some(conn_id) = self.pool_wait_connection_id {
                if self.connection_pools.contains_key(&conn_id) {
                    ready = true;
                } else if let Some(pool) =
                    crate::connection::pool::lock_or_recover(&self.shared_connection_pools)
                        .get(&conn_id)
                        .cloned()
                {
                    // Move to local cache for speed
                    self.connection_pools.insert(conn_id, pool);
                    ready = true;
                }
            }

            if ready {
                if let Some(conn_id) = self.pool_wait_connection_id {
                    let queued = self.pool_wait_query.clone();

                    // Execute asynchronously to avoid freezing if connection is still slow
                    let job_id = self.jobs.allocate_id();

                    match crate::gui_glue::connection::prepare_query_job(
                        self,
                        conn_id,
                        queued.clone(),
                        job_id,
                    ) {
                        Ok(job) => {
                            match crate::gui_glue::connection::spawn_query_job(
                                self,
                                job.clone(),
                                self.query_result_sender.clone(),
                            ) {
                                Ok(handle) => {
                                    self.jobs.active.insert(
                                        job_id,
                                        crate::connection::QueryJobStatus {
                                            job_id,
                                            connection_id: conn_id,
                                            query_preview: queued.chars().take(50).collect(),
                                            started_at: std::time::Instant::now(),
                                            completed: false,
                                        },
                                    );
                                    self.jobs.handles.insert(job_id, handle);
                                    log::debug!(
                                        "🚀 Asynchronously queued pool-wait query (Job {})",
                                        job_id
                                    );
                                }
                                Err(e) => {
                                    log::error!("Failed to spawn queued query: {:?}", e);
                                    self.toasts
                                        .error(format!("Failed to spawn queued query: {:?}", e));
                                }
                            }
                        }
                        Err(e) => {
                            log::error!("Failed to prepare queued query: {:?}", e);
                            self.toasts
                                .error(format!("Failed to prepare queued query: {:?}", e));
                        }
                    }
                }
                // Clear wait state
                self.pool_wait_in_progress = false;
                self.pool_wait_connection_id = None;
                self.pool_wait_query.clear();
                self.pool_wait_started_at = None;
            } else {
                // Check if the connection has failed with an error
                let failed_error = self
                    .pool_wait_connection_id
                    .and_then(|cid| self.connection_errors.get(&cid).cloned());
                let elapsed = self
                    .pool_wait_started_at
                    .map(|t| t.elapsed())
                    .unwrap_or_default();

                if let Some(err) = failed_error {
                    self.pool_wait_in_progress = false;
                    self.pool_wait_connection_id = None;
                    self.pool_wait_query.clear();
                    self.pool_wait_started_at = None;
                    self.query_execution_in_progress = false;
                    self.toasts.error(format!("Connection failed: {}", err));
                    if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                        tab.query_message = format!("Connection error: {}", err);
                        tab.query_message_is_error = true;
                    }
                } else if elapsed.as_secs() >= 30 {
                    self.pool_wait_in_progress = false;
                    if let Some(cid) = self.pool_wait_connection_id {
                        crate::gui_glue::connection::cancel_connection_attempt(self, cid);
                    }
                    self.pool_wait_connection_id = None;
                    self.pool_wait_query.clear();
                    self.pool_wait_started_at = None;
                    self.query_execution_in_progress = false;
                    self.toasts
                        .error("Connection attempt timed out after 30 seconds.".to_string());
                    if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                        tab.query_message =
                            "Connection attempt timed out after 30 seconds.".to_string();
                        tab.query_message_is_error = true;
                    }
                } else {
                    // Keep UI updated while waiting with 50ms throttle (smooth spinner without 100% CPU burn)
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
            }
        }
        // Sync editor theme only if linking enabled
        if self.link_editor_theme {
            let desired_editor_theme = if self.app_theme.is_dark() {
                crate::models::structs::EditorColorTheme::GithubDark
            } else {
                crate::models::structs::EditorColorTheme::GithubLight
            };
            if self.advanced_editor.theme != desired_editor_theme {
                self.advanced_editor.theme = desired_editor_theme;
            }
        }

        // Periodic cleanup of stale connection pools (every 10 minutes to reduce overhead)
        if self.last_cleanup_time.elapsed().as_secs() > 600 {
            // 10 minutes instead of 5
            debug!("Performing periodic connection pool cleanup");

            // Clean up connections that might be stale
            let mut connections_to_refresh: Vec<i64> =
                self.connection_pools.keys().copied().collect();

            // Limit cleanup to avoid blocking UI
            if connections_to_refresh.len() > 5 {
                connections_to_refresh.truncate(5);
            }

            for connection_id in connections_to_refresh {
                crate::gui_glue::connection::cleanup_connection_pool(self, connection_id);
            }

            self.last_cleanup_time = std::time::Instant::now();
        }

        // Handle deferred theme selector request
        if self.request_theme_selector {
            self.request_theme_selector = false;
            self.show_theme_selector = true;
        }

        // --- Query AST Debug floating window (Phase F) ---
        #[cfg(feature = "query_ast")]
        self.render_query_ast_debug_window(ctx);

        // Detect Copy shortcut ONLY for table/structure - rely on table_recently_clicked flag
        // which is set when user clicks table cell and reset when clicking editor.
        // This avoids timing issues with egui focus state which updates AFTER render.
        let mut copy_shortcut_detected = false;
        // Split view: grid di panel utama hanya menerima shortcut bila panel utama fokus.
        let grid_keys = crate::window_egui::split_view::grid_has_keys(self);

        ctx.input(|i| {
            // Check for Copy event OR CMD+C key combo
            let copy_event = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            let key_c_pressed = i.key_pressed(egui::Key::C);
            let cmd_held = i.modifiers.mac_cmd || i.modifiers.ctrl;

            if copy_event || (cmd_held && key_c_pressed) {
                // Only handle copy for table/structure based on recent click flag
                // If table_recently_clicked=false, user is in editor, so let editor handle copy
                if self.table_recently_clicked && grid_keys {
                    copy_shortcut_detected = true;
                    debug!("📋 Copy shortcut detected for table! copy_event={}, cmd_held={}, key_c={}", 
                        copy_event, cmd_held, key_c_pressed);
                } else {
                    debug!("📋 Copy event but not handling - table_recently_clicked=false (user in editor/elsewhere)");
                }
            }
        });

        // Detect Save shortcut using consume_key so it works reliably on macOS/Windows/Linux
        let mut save_shortcut = false;

        // Check if current tab is a diagram tab. If so, let diagram handle save.
        // Panel yang fokus (bisa panel kanan split view) menerima Cmd+S / Cmd+W.
        let focused_idx = crate::window_egui::split_view::focused_tab_index(self);
        let is_diagram_active = if let Some(tab) = self.query_tabs.get(focused_idx) {
            tab.diagram_state.is_some()
        } else {
            false
        };

        {
            use crate::keymap::{Action, consume};
            // Shortcut global dari registry keymap. Setiap shortcut dikonsumsi
            // agar tidak diproses dua kali oleh widget atau handler lain.
            // Saat terminal fokus (status frame sebelumnya), Ctrl+huruf milik
            // shell di Windows/Linux: hanya Quick Open dan Toggle Terminal yang
            // tetap global. Di macOS shortcut Cmd tetap jalan (D4).
            let term_focus = self.terminal_focused();
            let is_mac = cfg!(target_os = "macos");
            let consume = |ctx: &egui::Context, keymap: &crate::keymap::Keymap, a: Action| {
                crate::keymap::gate_allows(a, term_focus, is_mac) && consume(ctx, keymap, a)
            };
            if !is_diagram_active && consume(ctx, &self.keymap, Action::SaveTab) {
                save_shortcut = true;
            }
            let overlay_open = self.show_command_palette || self.quick_open_state.is_open;
            if consume(ctx, &self.keymap, Action::CloseTab) && !self.query_tabs.is_empty() {
                crate::session_restore::request_close_tab(self, focused_idx);
            }
            if consume(ctx, &self.keymap, Action::Quit) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if !self.show_command_palette && consume(ctx, &self.keymap, Action::QuickOpen) {
                if self.quick_open_state.is_open {
                    self.quick_open_state.close();
                } else {
                    crate::quick_open::open_quick_open(self);
                }
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::GoToDefinition) {
                editor::go_to_definition(self);
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::RenameSymbol) {
                editor::begin_rename_symbol(self);
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::NextProblem) {
                super::diagnostics_jobs::goto_problem(self, true);
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::PrevProblem) {
                super::diagnostics_jobs::goto_problem(self, false);
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::QuickFix) {
                super::diagnostics_jobs::quick_fix_at_cursor(self);
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::StopQuery) {
                self.stop_active_tab_jobs();
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::ShowHover) {
                editor::show_hover_info(self);
            }
            if grid_keys && consume(ctx, &self.keymap, Action::Refresh) {
                match self.table_bottom_view {
                    models::structs::TableBottomView::Structure => {
                        self.request_structure_refresh = true;
                        data_table::load_structure_info_for_current_table(self);
                    }
                    _ => {
                        data_table::refresh_current_table_data(self);
                    }
                }
            }
            if consume(ctx, &self.keymap, Action::NewTab) {
                editor::create_new_tab(self, "Untitled Query".to_string(), String::new());
            }
            if consume(ctx, &self.keymap, Action::ReopenClosedTab) {
                editor::reopen_closed_tab(self);
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::ToggleSplit) {
                if self.split.is_some() {
                    self.split = None;
                } else {
                    crate::window_egui::split_view::split_right(self);
                }
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::FocusOtherPane) {
                crate::window_egui::split_view::focus_other_pane(self);
            }
            if consume(ctx, &self.keymap, Action::ToggleTerminal) {
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                super::terminal_ui::toggle(self);
                #[cfg(any(target_os = "ios", target_os = "android"))]
                self.toasts
                    .info("The terminal is available in the desktop app");
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::NextTab) {
                editor::cycle_tab(self, true);
            }
            if !overlay_open && consume(ctx, &self.keymap, Action::PrevTab) {
                editor::cycle_tab(self, false);
            }
            // Ctrl+Tab memakai Control fisik juga di macOS. Dikonsumsi sebelum
            // editor dirender supaya tidak menyisipkan karakter tab.
            if !overlay_open && !term_focus {
                let ctrl_tab = ctx.input_mut(|i| {
                    let pressed = i.events.iter().any(|e| {
                        matches!(e, egui::Event::Key { key: egui::Key::Tab, pressed: true, modifiers, .. }
                            if modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd)
                    });
                    if pressed {
                        i.events.retain(|e| {
                            !matches!(e, egui::Event::Key { key: egui::Key::Tab, modifiers, .. }
                                if modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd)
                        });
                    }
                    pressed
                });
                if ctrl_tab {
                    editor::switch_to_previous_tab(self);
                }
            }
            if consume(ctx, &self.keymap, Action::OpenFile) {
                sidebar_query::prompt_open_sql_file(self, None);
            }
            if consume(ctx, &self.keymap, Action::OpenSettings) {
                self.show_settings_window = true;
            }
            if consume(ctx, &self.keymap, Action::ShowShortcuts) {
                self.show_shortcuts_window = !self.show_shortcuts_window;
            }
            if consume(ctx, &self.keymap, Action::ToggleTransactionMode) {
                editor::execute_command(self, "Transaction: Begin / Toggle");
                let enabled = self
                    .query_tabs
                    .get(self.active_tab_index)
                    .is_some_and(|t| t.tx_mode);
                self.toasts.info(if enabled {
                    "Manual-commit mode on: statements run in a transaction until you commit or roll back."
                } else {
                    "Manual-commit mode off."
                });
            }
        }

        // Enter pertama pada Quick Open / command palette menjalankan pencarian yang masih
        // di draft; baru Enter berikutnya memilih item. Dihitung di luar `ctx.input`.
        let quick_open_search_pending = self.quick_open_state.is_open
            && style::search_draft_pending(
                ctx,
                crate::quick_open::search_field_id(),
                &self.quick_open_state.query,
            );
        let command_palette_search_pending = self.show_command_palette
            && style::search_draft_pending(
                ctx,
                editor::command_palette_search_id(),
                &self.command_palette_input,
            );

        // Handle keyboard shortcuts
        ctx.input(|i| {
            // Handle table cell navigation with arrow keys
            // Only allow table navigation when table was recently clicked
            if !self.show_command_palette
                && !self.show_theme_selector
                && self.selected_cell.is_some()
                && self.table_recently_clicked
                && grid_keys
            {
                let mut cell_changed = false;
                let mut consumed_arrow = false; // track if we handled an arrow key so we can suppress editor reaction
                if let Some((row, col)) = self.selected_cell {
                    let max_rows = self.current_table_data.len();
                    let shift = i.modifiers.shift;
                    if shift && self.table_sel_anchor.is_none() {
                        self.table_sel_anchor = Some((row, col));
                    }

                    if i.key_pressed(egui::Key::ArrowRight) {
                        // Check the current row's column count for bounds
                        if let Some(current_row) = self.current_table_data.get(row)
                            && col + 1 < current_row.len()
                        {
                            self.selected_cell = Some((row, col + 1));
                            cell_changed = true;
                            self.scroll_to_selected_cell = true;
                            log::debug!("➡️ Arrow Right: Moving to ({}, {})", row, col + 1);
                            consumed_arrow = true;
                        }
                    } else if i.key_pressed(egui::Key::ArrowLeft) && col > 0 {
                        self.selected_cell = Some((row, col - 1));
                        cell_changed = true;
                        self.scroll_to_selected_cell = true;
                        log::debug!("⬅️ Arrow Left: Moving to ({}, {})", row, col - 1);
                        consumed_arrow = true;
                    } else if i.key_pressed(egui::Key::ArrowDown) && row + 1 < max_rows {
                        // Check if the target row has enough columns
                        if let Some(target_row) = self.current_table_data.get(row + 1) {
                            let target_col = col.min(target_row.len().saturating_sub(1));
                            self.selected_cell = Some((row + 1, target_col));
                            cell_changed = true;
                            self.scroll_to_selected_cell = true;
                            log::debug!("⬇️ Arrow Down: Moving to ({}, {})", row + 1, target_col);
                            consumed_arrow = true;
                        }
                    } else if i.key_pressed(egui::Key::ArrowUp) && row > 0 {
                        // Check if the target row has enough columns
                        if let Some(target_row) = self.current_table_data.get(row - 1) {
                            let target_col = col.min(target_row.len().saturating_sub(1));
                            self.selected_cell = Some((row - 1, target_col));
                            cell_changed = true;
                            self.scroll_to_selected_cell = true;
                            log::debug!("⬆️ Arrow Up: Moving to ({}, {})", row - 1, target_col);
                            consumed_arrow = true;
                        }
                    }

                    // Update selected_row when cell changes
                    if cell_changed && let Some((new_row, _)) = self.selected_cell {
                        self.selected_row = Some(new_row);
                        if !shift {
                            self.table_sel_anchor = None;
                        }
                    }
                }
                if consumed_arrow {
                    self.suppress_editor_arrow_once = true;
                }
            }

            // Handle Structure (Columns/Indexes) cell navigation with arrow keys
            if !self.show_command_palette
                && !self.show_theme_selector
                && self.table_bottom_view == models::structs::TableBottomView::Structure
                && self.structure_selected_cell.is_some()
            {
                let mut cell_changed = false;
                let mut consumed_arrow = false;
                if let Some((row, col)) = self.structure_selected_cell {
                    let shift = i.modifiers.shift;
                    // Determine grid dimensions for current Structure subview
                    let (max_rows, max_cols) = match self.structure_sub_view {
                        models::structs::StructureSubView::Columns => {
                            let cols = if self.structure_col_widths.is_empty() {
                                8
                            } else {
                                self.structure_col_widths.len()
                            };
                            (self.structure_columns.len(), cols)
                        }
                        models::structs::StructureSubView::Indexes => {
                            let cols = if self.structure_idx_col_widths.is_empty() {
                                6
                            } else {
                                self.structure_idx_col_widths.len()
                            };
                            (self.structure_indexes.len(), cols)
                        }
                    };
                    // If extending selection with Shift, latch anchor at the starting cell
                    if shift && self.structure_sel_anchor.is_none() {
                        self.structure_sel_anchor = Some((row, col));
                    }
                    if i.key_pressed(egui::Key::ArrowRight) {
                        if col + 1 < max_cols {
                            self.structure_selected_cell = Some((row, col + 1));
                            cell_changed = true;
                            consumed_arrow = true;
                            log::debug!(
                                "➡️ Arrow Right (Structure): Moving to ({}, {})",
                                row,
                                col + 1
                            );
                        }
                    } else if i.key_pressed(egui::Key::ArrowLeft) {
                        if col > 0 {
                            self.structure_selected_cell = Some((row, col - 1));
                            cell_changed = true;
                            consumed_arrow = true;
                            log::debug!(
                                "⬅️ Arrow Left (Structure): Moving to ({}, {})",
                                row,
                                col - 1
                            );
                        }
                    } else if i.key_pressed(egui::Key::ArrowDown) {
                        if row + 1 < max_rows {
                            let target_col = col.min(max_cols.saturating_sub(1));
                            self.structure_selected_cell = Some((row + 1, target_col));
                            cell_changed = true;
                            consumed_arrow = true;
                            log::debug!(
                                "⬇️ Arrow Down (Structure): Moving to ({}, {})",
                                row + 1,
                                target_col
                            );
                        }
                    } else if i.key_pressed(egui::Key::ArrowUp) && row > 0 {
                        let target_col = col.min(max_cols.saturating_sub(1));
                        self.structure_selected_cell = Some((row - 1, target_col));
                        cell_changed = true;
                        consumed_arrow = true;
                        log::debug!(
                            "⬆️ Arrow Up (Structure): Moving to ({}, {})",
                            row - 1,
                            target_col
                        );
                    }

                    if cell_changed {
                        // On non-Shift navigation, collapse selection (clear anchor)
                        if !shift {
                            self.structure_sel_anchor = None;
                        }
                        if let Some((r, _)) = self.structure_selected_cell {
                            self.structure_selected_row = Some(r);
                        }
                    }
                }
                if consumed_arrow {
                    self.suppress_editor_arrow_once = true;
                }
            }

            // Handle quick open navigation
            if self.quick_open_state.is_open {
                if i.key_pressed(egui::Key::ArrowDown) {
                    crate::quick_open::navigate_quick_open(self, 1);
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    crate::quick_open::navigate_quick_open(self, -1);
                } else if i.key_pressed(egui::Key::PageDown) {
                    crate::quick_open::navigate_quick_open(self, 8);
                } else if i.key_pressed(egui::Key::PageUp) {
                    crate::quick_open::navigate_quick_open(self, -8);
                } else if i.key_pressed(egui::Key::Tab) {
                    crate::quick_open::cycle_filter_category(self);
                } else if i.key_pressed(egui::Key::Enter)
                    && i.modifiers.shift
                    && !quick_open_search_pending
                {
                    crate::quick_open::focus_selected_quick_open(self);
                } else if i.key_pressed(egui::Key::Enter) && !quick_open_search_pending {
                    crate::quick_open::execute_selected_quick_open(self);
                }
            }

            // Handle command palette navigation
            if self.show_command_palette {
                // Arrow key navigation
                if i.key_pressed(egui::Key::ArrowDown) {
                    editor::navigate_command_palette(self, 1);
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    editor::navigate_command_palette(self, -1);
                }
                // Enter to execute selected command (only when command palette is visible)
                else if i.key_pressed(egui::Key::Enter)
                    && self.show_command_palette
                    && !command_palette_search_pending
                {
                    log::debug!("🔥 GLOBAL DEBUG: Command palette Enter consumed");
                    editor::execute_selected_command(self);
                }
            }

            // Handle theme selector navigation
            if self.show_theme_selector {
                // Arrow key navigation
                if i.key_pressed(egui::Key::ArrowDown) {
                    editor::navigate_theme_selector(self, 1);
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    editor::navigate_theme_selector(self, -1);
                }
                // Enter to select theme (only when theme selector is visible)
                else if i.key_pressed(egui::Key::Enter) && self.show_theme_selector {
                    editor::select_current_theme(self);
                }
            }

            // Escape to close overlays, cancel edits, or discard unsaved spreadsheet changes
            if i.key_pressed(egui::Key::Escape) {
                if self.quick_open_state.is_open {
                    self.quick_open_state.close();
                } else if self.show_settings_window {
                    self.show_settings_window = false;
                } else if self.show_theme_selector {
                    self.show_theme_selector = false;
                } else if self.rename_symbol_active {
                    self.rename_symbol_active = false;
                    self.rename_symbol_old.clear();
                    self.rename_symbol_new.clear();
                } else if self.show_command_palette {
                    self.show_command_palette = false;
                    self.command_palette_input.clear();
                    self.command_palette_selected_index = 0;
                } else if !grid_keys {
                    // Esc milik panel kanan (diagram/HTTP); grid panel utama tidak disentuh.
                } else if self.grid_ext.close_topmost_overlay() {
                    // Dialog/overlay grid (review SQL, find, jump, picker) ditutup dulu.
                } else if self.spreadsheet_state.editing_cell.is_some() {
                    // If currently editing a cell, cancel the in-progress edit only
                    self.spreadsheet_finish_cell_edit(false);
                } else if !self.spreadsheet_state.pending_operations.is_empty()
                    || self.spreadsheet_state.is_dirty
                {
                    // Discard all pending spreadsheet changes and refresh data
                    debug!(
                        "⎋ ESC: Discarding {} pending ops (is_dirty={})",
                        self.spreadsheet_state.pending_operations.len(),
                        self.spreadsheet_state.is_dirty
                    );
                    // Data dikembalikan lewat undo stack lalu tabel dimuat ulang.
                    data_table::grid_state::discard_pending_changes(self);
                } else {
                    // Clear selections in table
                    self.selected_rows.clear();
                    self.selected_columns.clear();
                    self.selected_row = None;
                    self.selected_cell = None;
                    self.table_sel_anchor = None;
                    self.table_dragging = false;
                    self.last_clicked_row = None;
                    self.last_clicked_column = None;
                }
            }
        });

        // Execute Save action if shortcut was pressed
        if save_shortcut && focused_idx != self.active_tab_index {
            // Tab panel kanan: HTTP atau File Viewer.
            if let Err(error) = editor::save_tab_at(self, focused_idx) {
                self.toasts.error(format!("Save failed: {}", error));
            }
        } else if save_shortcut {
            debug!(
                "🔥 Save shortcut pressed! pending_operations: {}, is_dirty: {}",
                self.spreadsheet_state.pending_operations.len(),
                self.spreadsheet_state.is_dirty
            );

            // If a cell is being edited, commit it first so its change is included in save
            if self.spreadsheet_state.editing_cell.is_some() {
                debug!("🔥 Committing active cell edit");
                self.spreadsheet_finish_cell_edit(true);
            }
            // Prefer saving pending spreadsheet changes if any are queued
            if !self.spreadsheet_state.pending_operations.is_empty() {
                let op_count = self.spreadsheet_state.pending_operations.len();
                debug!(
                    "🔥 Calling spreadsheet_save_changes with {} operations",
                    op_count
                );
                // Hasil simpan (sukses/gagal) dilaporkan oleh callback job di
                // execute_spreadsheet_sql karena penyimpanan berjalan di latar belakang.
                // Tampilkan review SQL dulu (B1); commit terjadi dari dialog.
                data_table::grid_state::request_save_review(self);
            } else if !self.query_tabs.is_empty() {
                debug!("🔥 No spreadsheet operations, saving query tab instead");

                if let Err(error) = editor::save_current_tab(self) {
                    self.toasts.error(format!("Save failed: {}", error));
                }
            }
        }

        // Render universal quick open if open
        if self.quick_open_state.is_open {
            crate::quick_open::render_quick_open(self, ctx);
        }

        // Render command palette if open
        if self.show_command_palette {
            editor::render_command_palette(self, ctx);
        }

        // Render theme selector if open
        if self.show_theme_selector {
            editor::render_theme_selector(self, ctx);
        }

        // Render rename symbol dialog if active
        if self.rename_symbol_active {
            editor::render_rename_symbol_dialog(self, ctx);
        }

        // Flush pending clipboard text (set during sidebar processing, not render)
        if let Some(text) = self.pending_clipboard_text.take() {
            ctx.copy_text(text);
        }

        // Dialog Git (konfirmasi buang/hapus, clone): sekali per frame.
        crate::window_egui::git_sidebar::render_dialogs(self, ctx);

        // Database Backup dialog
        if self.show_backup_dialog {
            crate::dialog_backup_restore::render_backup_dialog(self, ctx);
        }

        // Database Restore dialog
        if self.show_restore_dialog {
            crate::dialog_backup_restore::render_restore_dialog(self, ctx);
        }

        // Copy Database dialog
        if self.show_copy_database_dialog {
            crate::dialog_copy_database::render_copy_database_dialog(self, ctx);
        }

        // Export All Data (ZIP) dialog
        if self.show_export_all_dialog {
            crate::dialog_export_import_all::render_export_all_dialog(self, ctx);
        }

        // Import All Data (ZIP) dialog
        if self.show_import_all_dialog {
            crate::dialog_export_import_all::render_import_all_dialog(self, ctx);
        }

        // Table Group settings dialog
        crate::window_egui::table_group_dialog::render_table_group_dialog(self, ctx);

        // Show cache miss dialog (topmost)
        self.poll_diagram_schema_jobs(ctx);
        self.poll_diagram_repo_scan_jobs(ctx);
        self.poll_diagram_db_jobs(ctx);
        self.poll_diagram_flow_jobs(ctx);
        self.sync_diagram_background_tasks();
        crate::http_repo::render(self, ctx);
        self.render_cache_miss_dialog(ctx);
        self.render_link_database_dialog(ctx);
        self.render_diagram_merge_dialog(ctx);

        // Settings window with higher z-order
        self.render_settings_dialog(ctx);
        self.render_platform_dialogs(ctx);

        // Centered loading overlay when waiting for connection pool
        self.render_connecting_overlay(ctx);
        self.render_ssh_host_key_dialog(ctx);

        // Drain any native file/directory picker channels into state.
        self.process_file_picker_results();

        // Check for background task results
        self.process_background_results(ctx);

        // Deep link, Handoff, font bahasa (M1/M5/M6)
        self.platform_tick(ctx);

        // Kick off deferred auto download if flagged (done outside borrow loops)
        if self.update_download_started && !self.update_download_in_progress {
            self.start_update_download();
        }

        // Poll for update stage updates from background auto-updater thread
        if let Some(rx) = &self.update_stage_receiver {
            let mut latest_stage = None;
            while let Ok(stage) = rx.try_recv() {
                latest_stage = Some(stage);
            }
            if let Some(stage) = latest_stage {
                match &stage {
                    crate::auto_updater::UpdateStage::Completed(staged_script) => {
                        self.update_download_in_progress = false;
                        self.update_download_started = false;
                        self.update_installed = true;
                        self.show_update_notification = true;
                        // Store the macOS staged helper script path for use on restart
                        self.staged_update_script = staged_script.clone();
                    }
                    crate::auto_updater::UpdateStage::Failed(err) => {
                        self.update_download_in_progress = false;
                        self.update_download_started = false;
                        self.update_check_error = Some(err.clone());
                        self.show_update_dialog = true;
                    }
                    _ => {}
                }
                self.update_stage = stage;
                ctx.request_repaint();
            }
        }

        // Render mini notification (toast) for update events
        if self.show_update_notification {
            // Clone minimal info to avoid borrow issues in closure
            let info_clone = self.update_info.clone();
            let downloading = self.update_download_in_progress;
            let installed = self.update_installed;
            let download_started = self.update_download_started;
            let mut keep_open = true;
            egui::Window::new("Update Notification")
                .anchor(
                    egui::Align2::RIGHT_BOTTOM,
                    egui::vec2(-16.0, -16.0 - super::device_profile::bottom_inset(ctx)),
                )
                .collapsible(false)
                .resizable(false)
                .title_bar(false)
                .frame(egui::Frame::window(&ctx.global_style()))
                .show_fit(ctx, |ui| {
                    if let Some(info) = &info_clone {
                        if downloading {
                            ui.vertical(|ui| match &self.update_stage {
                                crate::auto_updater::UpdateStage::Downloading {
                                    progress, ..
                                } => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(format!(
                                            "Downloading Tabular {} ({:.0}%)...",
                                            info.latest_version,
                                            progress * 100.0
                                        ));
                                    });
                                }
                                crate::auto_updater::UpdateStage::Extracting => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label("Extracting update archive...");
                                    });
                                }
                                crate::auto_updater::UpdateStage::Applying => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label("Applying update...");
                                    });
                                }
                                _ => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(format!(
                                            "Downloading update {}...",
                                            info.latest_version
                                        ));
                                    });
                                }
                            });
                        } else if installed {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new("✅ Update installed successfully!")
                                        .strong(),
                                );
                                // M8: bila "Install when quitting" aktif, cukup beri tahu.
                                let hint = if crate::platform_prefs::effective_install_on_quit() {
                                    crate::i18n::tr(
                                        "Update ready. It will be installed when you quit.",
                                    )
                                } else {
                                    crate::i18n::tr("Restart Tabular to apply the update.")
                                };
                                ui.label(egui::RichText::new(hint).size(12.0));

                                ui.horizontal(|ui| {
                                    if ui.button(crate::i18n::tr("Restart Now")).clicked() {
                                        let staged = self.staged_update_script.as_ref();
                                        let _ =
                                            crate::auto_updater::AutoUpdater::restart_app(staged);
                                    }
                                    if ui.button(crate::i18n::tr("Dismiss")).clicked() {
                                        self.show_update_notification = false;
                                    }
                                });
                            });
                        } else if info.update_available {
                            ui.horizontal(|ui| {
                                ui.label(crate::i18n::trf(
                                    "Update {} available",
                                    &[&info.latest_version],
                                ));
                                if ui.button(crate::i18n::tr("Skip This Version")).clicked() {
                                    let version = info.latest_version.clone();
                                    crate::platform_prefs::update(|p| {
                                        p.update_skipped_version = Some(version)
                                    });
                                    crate::platform_prefs::persist();
                                    keep_open = false;
                                }
                                if ui.button(crate::i18n::tr("Details")).clicked() {
                                    ui.ctx().data_mut(|d| {
                                        d.insert_temp(
                                            egui::Id::new("trigger_update_details"),
                                            true,
                                        );
                                    });
                                }
                                if !download_started
                                    && ui.button(crate::i18n::tr("Download")).clicked()
                                {
                                    ui.ctx().data_mut(|d| {
                                        d.insert_temp(
                                            egui::Id::new("trigger_manual_download"),
                                            true,
                                        );
                                    });
                                }
                            });
                        } else {
                            keep_open = false;
                        }
                    } else {
                        keep_open = false;
                    }
                });
            if !keep_open {
                self.show_update_notification = false;
            }
            // Check for manual download trigger flag set inside closure
            if ctx.data(|d| {
                d.get_temp::<bool>(egui::Id::new("trigger_manual_download"))
                    .unwrap_or(false)
            }) {
                ctx.data_mut(|d| {
                    d.remove::<bool>(egui::Id::new("trigger_manual_download"));
                });
                if !self.update_download_started && !self.update_download_in_progress {
                    self.update_download_started = true; // Start next frame (handled by deferred block above)
                }
            }
            if ctx.data(|d| {
                d.get_temp::<bool>(egui::Id::new("trigger_update_details"))
                    .unwrap_or(false)
            }) {
                ctx.data_mut(|d| {
                    d.remove::<bool>(egui::Id::new("trigger_update_details"));
                });
                self.show_update_dialog = true;
            }
        }

        // Check if we need to refresh the UI after a connection removal
        if self.needs_refresh {
            self.needs_refresh = false;
            ctx.request_repaint();
        }

        sidebar_database::render_add_connection_dialog(self, ctx);
        sidebar_database::render_edit_connection_dialog(self, ctx);
        sidebar_database::render_create_subfolder_dialog(self, ctx);
        sidebar_database::render_rename_connection_folder_dialog(self, ctx);
        if let Some(rx) = &self.replication_setup_receiver
            && let Ok(result) = rx.try_recv()
        {
            match result {
                Ok(msg) => {
                    // Extract IDs before mutable borrows
                    let (target_id_opt, source_id_opt) =
                        if let Some(dialog_state) = &self.replication_dialog {
                            (
                                Some(dialog_state.target_connection_id),
                                dialog_state.source_connection_id,
                            )
                        } else {
                            (None, None)
                        };

                    // Save replication_master_id to the target connection
                    if let (Some(target_id), Some(source_id)) = (target_id_opt, source_id_opt) {
                        // Simpan dulu, baru ubah memori; bila gagal toast sudah tampil
                        // dan relasi replikasi tidak dianggap tersimpan.
                        if let Some(mut conn) = self
                            .connections
                            .iter()
                            .find(|c| c.id == Some(target_id))
                            .cloned()
                        {
                            conn.replication_master_id = Some(source_id);
                            if crate::gui_glue::connection::update_connection_in_database(
                                self, &conn,
                            ) && let Some(existing) = self
                                .connections
                                .iter_mut()
                                .find(|c| c.id == Some(target_id))
                            {
                                *existing = conn;
                            }
                        }
                    }

                    self.show_add_replication_dialog = false;
                    self.replication_dialog = None;
                    self.replication_setup_receiver = None;
                    self.query_message = msg;
                    self.show_message_panel = true;
                    self.query_message_is_error = false;
                    self.request_structure_refresh = true;
                }
                Err(err_msg) => {
                    if let Some(state) = &mut self.replication_dialog {
                        state.is_executing = false;
                        state.error = Some(err_msg);
                    }
                }
            }
        }

        if let Some(rx) = &self.custom_view_save_receiver
            && let Ok(result) = rx.try_recv()
        {
            self.custom_view_save_receiver = None;
            match result {
                Ok(()) => self.toasts.success("Custom view saved"),
                Err(e) => {
                    // Roll back the optimistic in-memory update to disk state.
                    sidebar_database::load_connections(self);
                    sidebar_database::refresh_connections_tree(self);
                    self.toasts
                        .error(format!("Failed to save custom view: {e}"));
                }
            }
        }

        self.render_replication_dialog(ctx);
        dialog::render_save_dialog(self, ctx);
        crate::window_egui::connection_selector::render_connection_selector(self, ctx);
        dialog::render_error_dialog(self, ctx);
        dialog::render_about_dialog(self, ctx);
        crate::sync::ui_login::render_account_dialog(self, ctx);
        crate::sync::ui_vault_setup::render_vault_unlock_dialog(self, ctx);
        // Rendered after (and outside) the account dialog so closing that one
        // does not take the deletion confirmation down with it.
        crate::sync::ui_login::render_delete_account_dialog(self, ctx);
        // Index create/edit dialog
        dialog::render_index_dialog(self, ctx);
        dialog::render_create_table_dialog(self, ctx);
        dialog::render_csv_import_dialog(self, ctx);
        dialog::render_parameter_dialog(self, ctx);
        dialog::render_unsafe_dml_dialog(self, ctx);
        dialog::render_close_tx_tab_dialog(self, ctx);
        crate::data_table::render_cell_inspector(self, ctx);
        crate::data_table::grid_ui::render_grid_windows(self, ctx);
        sidebar_query::render_create_folder_dialog(self, ctx);
        sidebar_query::render_rename_query_folder_dialog(self, ctx);
        sidebar_query::render_move_to_folder_dialog(self, ctx);
        // Plugin Extensibility & Wasm Automation Modal
        self.render_plugin_extensibility_modal(ctx);
        // Update dialog
        self.render_update_dialog(ctx);

        // Persist preferences if dirty and config store ready (outside of window render to avoid borrow issues)
        // Final attempt (in case any change slipped through)
        crate::window_egui::ui_scale::handle_zoom_keys(self, ctx);
        self.flush_debounced_prefs(ctx);
        self.try_save_prefs();

        #[cfg(target_os = "ios")]
        self.handle_memory_warning(ctx);
        // M11: Split View / Slide Over iPad — sembunyikan panel samping saat sempit.
        self.apply_adaptive_layout(root_ui.ctx());
        // Menu bar di atas semua panel: pintu masuk tunggal untuk setiap fitur.
        // macOS: tengahkan traffic lights di header (title bar terintegrasi).
        crate::window_chrome::align_traffic_lights(
            frame,
            ctx,
            crate::window_chrome::header_height(ctx),
        );
        // iPad: panel tidak boleh masuk ke bawah bar status, home indicator, atau
        // keyboard layar. Di desktop kedua rect sama dan `root_ui` dipakai langsung.
        let mut safe_ui;
        let root_ui = if ctx.content_rect() == root_ui.max_rect() {
            root_ui
        } else {
            let fill = ctx.global_style().visuals.panel_fill;
            root_ui
                .painter()
                .rect_filled(ctx.viewport_rect(), egui::CornerRadius::ZERO, fill);
            safe_ui = root_ui.new_child(egui::UiBuilder::new().max_rect(ctx.content_rect()));
            &mut safe_ui
        };
        if super::touch_keys::show(self, root_ui) {
            crate::editor::execute_command(self, "Query: Run");
        }
        self.render_app_menu_bar(root_ui);
        crate::window_egui::status_bar::render_status_bar(self, root_ui);
        self.render_left_sidebar(root_ui);

        // File yang di-drop di atas jendela Files (SFTP) diunggah, bukan dibuka.
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        crate::window_egui::sftp_ui::take_drops(self, ctx);
        // Tangani file .sql yang di-drop ke jendela Tabular
        sidebar_query::handle_dropped_sql_files(self, ctx);

        // ─── AI Assistant Right Panel ───────────────────────────────────────────────
        self.render_ai_right_panel(root_ui);

        // Panel terminal di bawah editor (desktop saja), sebelum panel tengah
        // supaya event keyboard yang ditanganinya tidak sampai ke editor.
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        super::terminal_ui::render_panel(self, root_ui);

        // Central panel (main editor / data / structure)
        self.render_central_panel(root_ui);
        // Panel geser Query History (overlay kanan), setelah editor agar Esc
        // milik editor diproses lebih dulu.
        crate::window_egui::history_panel::render(self, ctx);

        // Handle copy operations AFTER UI render (state already updated)
        // Note: We only reach here if table/structure has potential focus (not editor/message)
        self.handle_table_copy_shortcut(ctx, copy_shortcut_detected);

        crate::keymap::render_shortcuts_window(self, ctx);

        // Pemulihan sesi dijalankan sekali setelah preferensi dimuat (blok
        // lazy-load preferensi di atas), lalu sesi disimpan berkala.
        crate::session_restore::restore_on_startup(self, ctx);
        crate::window_egui::welcome_ui::startup_tick(self);
        crate::session_restore::handle_close_request(self, ctx);
        crate::session_restore::render_close_tab_dialog(self, ctx);
        crate::session_restore::render_quit_dialog(self, ctx);
        crate::session_restore::tick(self, ctx);
        crate::window_egui::git_jobs::poll(self, ctx);
        crate::window_egui::shell_command_ui::tick(self, ctx);
        crate::window_egui::repo_setup_jobs::tick(self, ctx);
        crate::window_egui::multi_compare_jobs::tick(self, ctx);
        crate::window_egui::schema_compare_jobs::tick(self);
        crate::window_egui::integration_test_jobs::tick(self, ctx);
        crate::window_egui::data_health_ui::render(self, ctx);
        crate::window_egui::trail_ui::render(self, ctx);
        crate::window_egui::api_docs_ui::render(self, ctx);
        crate::window_egui::profiles_ui::render(self, ctx);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        crate::window_egui::sftp_ui::render(self, ctx);
        crate::window_egui::test_data_ui::render(self, ctx);
        crate::window_egui::security_audit_ui::poll(self, ctx);
        crate::window_egui::security_audit_schedule::tick(self, ctx);

        self.render_query_insights(ctx);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        self.render_agent_access(ctx);
        super::ai_fix::render_ai_fix_window(self, ctx);
        super::history_harness_ui::render(self, ctx);
        super::http_cookies_ui::render(self, ctx);
        super::http_diff_ui::render(self, ctx);
        super::http_import_ui::render(self, ctx);

        // Centralized, non-blocking toast notifications. Rendered last so they
        // stack above all panels and dialogs.
        self.surface_secret_notices();
        self.toasts.show(ctx);
        if is_first {
            crate::log_startup_step(
                "FIRST egui frame render COMPLETED — window is ready and interactive!",
            );
        }
        super::dev_commands::tick(self, ctx);
        super::result_windows::render(self, ctx);
        super::tab_windows::render(self, ctx);
        super::perf_overlay::render(self, ctx);
        super::perf_overlay::record_frame(self, frame_started);
    } // end update

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        // Latar kaca OS hanya terlihat bila backbuffer kosong (alpha nol).
        if crate::window_chrome::glass_translucent() {
            return [0.0; 4];
        }
        visuals.window_fill.to_normalized_gamma_f32()
    }

    // Fitur `glow` (renderer cadangan desktop) menambah parameter GL di trait.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.on_exit_impl();
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn on_exit(&mut self) {
        self.on_exit_impl();
    }
}

impl Tabular {
    fn on_exit_impl(&mut self) {
        // Simpan sesi terakhir (jaring pengaman jika close_requested terlewat,
        // misalnya saat OS mematikan aplikasi).
        crate::session_restore::save_now(self, None);
        // Simpan preferensi yang masih menunggu debounce (mis. lebar panel AI).
        if self.prefs_save_due.take().is_some() {
            self.prefs_dirty = true;
        }
        self.persist_prefs(true);
        // Unwind connects that are still mid-handshake so their SSH child
        // processes are killed rather than orphaned when the app goes away.
        crate::gui_glue::connection::cancel_all_connection_attempts(self);
        // Matikan semua proses `ssh` tunnel secara sinkron; thread detached
        // tidak dijamin sempat berjalan setelah proses mulai keluar.
        // Proses git jaringan (beserta ssh dan klien askpass-nya) ikut dimatikan.
        let killed_git = crate::git::cli::shutdown_network();
        if killed_git > 0 {
            log::info!("[GIT] killed {killed_git} git process(es) at exit");
        }
        let closed_tunnels = crate::ssh_tunnel::shutdown_all();
        if closed_tunnels > 0 {
            log::info!("[SSH] closed {} tunnel(s) at exit", closed_tunnels);
        }
        // Mock server berhenti saat keluar (drop handle menutup listener).
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if !self.mock_servers.is_empty() {
            log::info!(
                "[MOCK] stopping {} mock server(s) at exit",
                self.mock_servers.len()
            );
            self.mock_servers.clear();
        }
        // Shell terminal tersemat dimatikan dan di-reap sebelum keluar (tanpa zombie).
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            let closed_terminals = crate::terminal::session::shutdown_all();
            if closed_terminals > 0 {
                log::info!("[TERMINAL] killed {} shell(s) at exit", closed_terminals);
            }
        }
        self.platform_on_exit();
    }
}

impl Tabular {
    /// Terminal tersemat terlihat dan memegang fokus keyboard (status frame
    /// sebelumnya). Selalu `false` di mobile.
    pub(crate) fn terminal_focused(&self) -> bool {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            self.terminal.visible && self.terminal.has_focus
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            false
        }
    }
}

pub(crate) async fn wait_for_connection_pool(
    direct_pool: Option<models::enums::DatabasePool>,
    shared_pools: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<i64, models::enums::DatabasePool>>,
    >,
    conn_id: i64,
) -> Result<models::enums::DatabasePool, String> {
    if let Some(p) = direct_pool {
        log::debug!("[POOL-WAIT] Direct pool available for conn_id={}", conn_id);
        return Ok(p);
    }
    log::debug!(
        "[POOL-WAIT] Waiting for background pool for conn_id={}...",
        conn_id
    );
    for attempt in 0..100 {
        // Guard dilepas sebelum `await` di bawah.
        let found = crate::connection::pool::lock_or_recover(&shared_pools)
            .get(&conn_id)
            .cloned();
        if let Some(p) = found {
            log::debug!(
                "[POOL-WAIT] Background pool acquired on attempt {} for conn_id={}",
                attempt,
                conn_id
            );
            return Ok(p);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let err = format!(
        "Connecting to database (id={}) timed out after 10s. Please check that the database server is reachable.",
        conn_id
    );
    log::error!("[POOL-WAIT] {}", err);
    Err(err)
}
