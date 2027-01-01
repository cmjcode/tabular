use crate::window_egui::style::WindowFit as _;
use eframe::egui;
use log::debug;

use crate::{directory, editor, models, sidebar_query, window_egui};

// Lightweight metadata parsed from .sql files
#[derive(Debug, Default, Clone)]
struct QueryMetadata {
    connection_id: Option<i64>,
    connection_name: Option<String>,
    database: Option<String>,
}

fn parse_query_metadata(content: &str) -> QueryMetadata {
    let mut meta = QueryMetadata::default();
    // Scan first N lines for comment metadata
    for line in content.lines().take(50) {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("--") {
            continue;
        }
        if let Some(idx) = trimmed.find("tabular:") {
            let rest = trimmed[idx + "tabular:".len()..].trim();
            // Support one key per line: e.g., "connection_id=123", "database=mydb"
            if let Some(val) = rest.strip_prefix("connection_id=") {
                if let Ok(id) = val.trim().parse::<i64>() {
                    meta.connection_id = Some(id);
                }
            } else if let Some(val) = rest.strip_prefix("connection_name=") {
                meta.connection_name = Some(val.trim().to_string());
            } else if let Some(val) = rest.strip_prefix("database=") {
                meta.database = Some(val.trim().to_string());
            }
        }
    }
    meta
}

pub(crate) fn load_queries_tree() -> Vec<models::structs::TreeNode> {
    let query_dir = directory::get_query_dir();
    let mut tree = directory::load_directory_recursive(&query_dir);

    // Sort folders and files alphabetically
    tree.sort_by(|a, b| {
        match (&a.node_type, &b.node_type) {
            (models::enums::NodeType::QueryFolder, models::enums::NodeType::Query) => {
                std::cmp::Ordering::Less
            } // Folders first
            (models::enums::NodeType::Query, models::enums::NodeType::QueryFolder) => {
                std::cmp::Ordering::Greater
            } // Files after folders
            _ => a.name.cmp(&b.name), // Alphabetical within same type
        }
    });

    tree
}

pub(crate) fn load_queries_from_directory(tabular: &mut window_egui::Tabular) {
    tabular.queries_tree = load_queries_tree();

    if !tabular.database_search_text.trim().is_empty() {
        filter_queries_tree(tabular);
    }
}

/// Filter queries tree based on database_search_text
pub(crate) fn filter_queries_tree(tabular: &mut window_egui::Tabular) {
    let search_text = crate::search_match::SearchQuery::new(&tabular.database_search_text);
    if search_text.is_empty() {
        tabular.filtered_queries_tree.clear();
        return;
    }

    fn filter_node(
        node: &models::structs::TreeNode,
        search_text: &crate::search_match::SearchQuery,
    ) -> Option<models::structs::TreeNode> {
        let matches = search_text.matches(&node.name);

        // If this node is a folder and matches the search text, preserve all of its contents (children)
        // and recursively expand all nested subfolders.
        if matches && node.node_type.is_folder() {
            let mut filtered_node = node.clone();
            filtered_node.expand_all_folders();
            return Some(filtered_node);
        }

        let mut filtered_children = Vec::new();
        for child in &node.children {
            if let Some(filtered_child) = filter_node(child, search_text) {
                filtered_children.push(filtered_child);
            }
        }

        if matches || !filtered_children.is_empty() {
            let mut filtered_node = node.clone();
            if !filtered_children.is_empty() {
                filtered_node.children = filtered_children;
            }
            filtered_node.is_expanded = true;
            Some(filtered_node)
        } else {
            None
        }
    }

    tabular.filtered_queries_tree = tabular
        .queries_tree
        .iter()
        .filter_map(|node| filter_node(node, &search_text))
        .collect();
}

pub(crate) fn create_query_folder(
    tabular: &mut window_egui::Tabular,
    folder_name: &str,
) -> Result<(), String> {
    if folder_name.trim().is_empty() {
        return Err("Folder name cannot be empty".to_string());
    }

    let query_dir = directory::get_query_dir();
    let folder_path = query_dir.join(folder_name);

    if folder_path.exists() {
        return Err("Folder already exists".to_string());
    }

    std::fs::create_dir_all(&folder_path).map_err(|e| format!("Failed to create folder: {}", e))?;

    // Refresh the queries tree
    load_queries_from_directory(tabular);

    Ok(())
}

pub(crate) fn create_query_folder_in_parent(
    tabular: &mut window_egui::Tabular,
    folder_name: &str,
    parent_folder: &str,
) -> Result<(), String> {
    if folder_name.trim().is_empty() {
        return Err("Folder name cannot be empty".to_string());
    }

    let query_dir = directory::get_query_dir();
    let parent_path = query_dir.join(parent_folder);

    if !parent_path.exists() || !parent_path.is_dir() {
        return Err(format!("Parent folder '{}' does not exist", parent_folder));
    }

    let folder_path = parent_path.join(folder_name);

    if folder_path.exists() {
        return Err(format!(
            "Folder '{}' already exists in '{}'",
            folder_name, parent_folder
        ));
    }

    std::fs::create_dir_all(&folder_path).map_err(|e| format!("Failed to create folder: {}", e))?;

    // Refresh the queries tree
    load_queries_from_directory(tabular);

    Ok(())
}

pub(crate) fn move_query_to_folder(
    tabular: &mut window_egui::Tabular,
    query_file_path: &str,
    target_folder: &str,
) -> Result<(), String> {
    let source_path = std::path::Path::new(query_file_path);
    let file_name = source_path.file_name().ok_or("Invalid file path")?;

    let query_dir = directory::get_query_dir();
    let target_folder_path = query_dir.join(target_folder);
    let target_file_path = target_folder_path.join(file_name);

    // Create target folder if it doesn't exist
    std::fs::create_dir_all(&target_folder_path)
        .map_err(|e| format!("Failed to create target folder: {}", e))?;

    // Move the file
    std::fs::rename(source_path, &target_file_path)
        .map_err(|e| format!("Failed to move file: {}", e))?;

    // Close any open tabs for this file and update with new path
    editor::close_tabs_for_file(tabular, query_file_path);

    // Refresh the queries tree
    load_queries_from_directory(tabular);

    Ok(())
}

pub(crate) fn move_query_to_root(
    tabular: &mut window_egui::Tabular,
    query_file_path: &str,
) -> Result<(), String> {
    let source_path = std::path::Path::new(query_file_path);
    let file_name = source_path.file_name().ok_or("Invalid file path")?;

    let query_dir = directory::get_query_dir();
    let target_file_path = query_dir.join(file_name);

    // Move the file to root
    std::fs::rename(source_path, &target_file_path)
        .map_err(|e| format!("Failed to move file: {}", e))?;

    // Close any open tabs for this file and update with new path
    editor::close_tabs_for_file(tabular, query_file_path);

    // Refresh the queries tree
    load_queries_from_directory(tabular);

    Ok(())
}

pub(crate) fn render_create_folder_dialog(tabular: &mut window_egui::Tabular, ctx: &egui::Context) {
    if tabular.show_create_folder_dialog {
        let window_title = if let Some(ref parent) = tabular.parent_folder_for_creation {
            format!("Create Folder in '{}'", parent)
        } else {
            "Create Query Folder".to_string()
        };

        egui::Window::new(window_title.as_str())
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show_fit(ctx, |ui| {
                let mut header_close = false;
                crate::window_egui::style::render_modal_header(
                    ui,
                    window_title.as_str(),
                    &mut header_close,
                );
                if header_close {
                    tabular.show_create_folder_dialog = false;
                    tabular.new_folder_name.clear();
                    tabular.parent_folder_for_creation = None;
                }

                if let Some(ref parent) = tabular.parent_folder_for_creation {
                    ui.label(format!("Creating folder inside: {}", parent));
                    ui.separator();
                }

                ui.label("Folder name:");
                ui.text_edit_singleline(&mut tabular.new_folder_name);
                ui.separator();

                ui.horizontal(|ui| {
                    if ui.button("Create").clicked() {
                        let folder_name = tabular.new_folder_name.clone();
                        let parent_folder = tabular.parent_folder_for_creation.clone();

                        let result = if let Some(parent) = parent_folder {
                            sidebar_query::create_query_folder_in_parent(
                                tabular,
                                &folder_name,
                                &parent,
                            )
                        } else {
                            sidebar_query::create_query_folder(tabular, &folder_name)
                        };

                        if let Err(err) = result {
                            tabular.toasts.error(err);
                        } else {
                            // Force immediate UI repaint after successful folder creation
                            ui.ctx().request_repaint();
                        }

                        tabular.show_create_folder_dialog = false;
                        tabular.new_folder_name.clear();
                        tabular.parent_folder_for_creation = None;
                    }

                    if ui.button("Cancel").clicked() {
                        tabular.show_create_folder_dialog = false;
                        tabular.new_folder_name.clear();
                        tabular.parent_folder_for_creation = None;
                    }
                });
            });
    }
}

pub(crate) fn rename_query_folder(
    tabular: &mut window_egui::Tabular,
    relative_path: &str,
    new_name: &str,
) -> Result<(), String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Folder name cannot be empty".to_string());
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return Err("Folder name cannot contain path separators".to_string());
    }

    let query_dir = directory::get_query_dir();
    let source_path = query_dir.join(relative_path);

    if !source_path.exists() || !source_path.is_dir() {
        return Err(format!("Folder '{}' does not exist", relative_path));
    }

    let parent_path = source_path.parent().unwrap_or(&query_dir);
    let target_path = parent_path.join(trimmed);

    if target_path == source_path {
        return Ok(());
    }

    if target_path.exists() {
        return Err(format!("Folder '{}' already exists", trimmed));
    }

    std::fs::rename(&source_path, &target_path)
        .map_err(|e| format!("Failed to rename folder: {}", e))?;

    // Update any open tabs whose file path was within the renamed folder
    let source_str = source_path.to_string_lossy().to_string();
    let target_str = target_path.to_string_lossy().to_string();
    let source_prefix = if source_str.ends_with(std::path::MAIN_SEPARATOR) {
        source_str.clone()
    } else {
        format!("{}{}", source_str, std::path::MAIN_SEPARATOR)
    };
    let target_prefix = if target_str.ends_with(std::path::MAIN_SEPARATOR) {
        target_str.clone()
    } else {
        format!("{}{}", target_str, std::path::MAIN_SEPARATOR)
    };

    for tab in &mut tabular.query_tabs {
        if let Some(ref file_path) = tab.file_path {
            if file_path.starts_with(&source_prefix) {
                let rest = &file_path[source_prefix.len()..];
                tab.file_path = Some(format!("{}{}", target_prefix, rest));
            }
        }
    }

    // Refresh query tree
    load_queries_from_directory(tabular);
    tabular
        .toasts
        .success(format!("Renamed folder to '{}'", trimmed));
    Ok(())
}

pub(crate) fn render_rename_query_folder_dialog(
    tabular: &mut window_egui::Tabular,
    ctx: &egui::Context,
) {
    let Some((relative_path, current_name, mut edit_name)) =
        tabular.pending_rename_query_folder.clone()
    else {
        return;
    };

    let mut close_dialog = false;
    let mut confirm_rename = false;

    egui::Window::new("Rename Query Folder")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .default_width(320.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                "Rename Query Folder",
                &mut header_close,
            );
            if header_close {
                close_dialog = true;
            }

            ui.label(format!("Current folder: {}", current_name));
            ui.add_space(4.0);

            ui.label("New folder name:");
            let resp = ui.text_edit_singleline(&mut edit_name);
            resp.request_focus();

            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                confirm_rename = true;
                close_dialog = true;
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let trimmed = edit_name.trim();
                let valid = !trimmed.is_empty()
                    && trimmed != current_name
                    && !trimmed.contains('/')
                    && !trimmed.contains('\\');
                ui.add_enabled_ui(valid, |ui| {
                    if ui.button("Rename").clicked() {
                        confirm_rename = true;
                        close_dialog = true;
                    }
                });
                if ui.button("Cancel").clicked() {
                    close_dialog = true;
                }
            });
        });

    if confirm_rename {
        let trimmed = edit_name.trim().to_string();
        if !trimmed.is_empty() && trimmed != current_name {
            if let Err(err) = rename_query_folder(tabular, &relative_path, &trimmed) {
                tabular.toasts.error(err);
            } else {
                ctx.request_repaint();
            }
        }
        tabular.pending_rename_query_folder = None;
    } else if close_dialog {
        tabular.pending_rename_query_folder = None;
    } else {
        tabular.pending_rename_query_folder = Some((relative_path, current_name, edit_name));
    }
}

pub(crate) fn render_move_to_folder_dialog(
    tabular: &mut window_egui::Tabular,
    ctx: &egui::Context,
) {
    if tabular.show_move_to_folder_dialog {
        egui::Window::new("Move Query to Folder")
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show_fit(ctx, |ui| {
                let mut header_close = false;
                crate::window_egui::style::render_modal_header(
                    ui,
                    "Move Query to Folder",
                    &mut header_close,
                );
                if header_close {
                    tabular.show_move_to_folder_dialog = false;
                    tabular.selected_query_for_move = None;
                    tabular.target_folder_name.clear();
                }

                if let Some(query_path) = &tabular.selected_query_for_move {
                    let file_name = std::path::Path::new(query_path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("Unknown");
                    ui.label(format!("Moving: {}", file_name));
                    ui.separator();
                }

                ui.label("Target folder:");
                ui.text_edit_singleline(&mut tabular.target_folder_name);
                ui.small("(Leave empty to move to root, or enter folder name)");
                ui.separator();

                ui.horizontal(|ui| {
                    if ui.button("Move").clicked() {
                        if let Some(query_path) = tabular.selected_query_for_move.clone() {
                            if tabular.target_folder_name.trim().is_empty() {
                                // Move to root
                                if let Err(err) =
                                    sidebar_query::move_query_to_root(tabular, &query_path)
                                {
                                    tabular.toasts.error(err);
                                }
                            } else if let Err(err) = sidebar_query::move_query_to_folder(
                                tabular,
                                &query_path,
                                &tabular.target_folder_name.clone(),
                            ) {
                                tabular.toasts.error(err);
                            }
                        }
                        tabular.show_move_to_folder_dialog = false;
                        tabular.selected_query_for_move = None;
                        tabular.target_folder_name.clear();
                    }

                    if ui.button("Cancel").clicked() {
                        tabular.show_move_to_folder_dialog = false;
                        tabular.selected_query_for_move = None;
                        tabular.target_folder_name.clear();
                    }
                });
            });
    }
}

pub(crate) fn open_query_file(
    tabular: &mut window_egui::Tabular,
    file_path: &str,
) -> Result<(), String> {
    let content = match std::fs::read_to_string(file_path) {
        Ok(s) => s,
        Err(_) => {
            let bytes =
                std::fs::read(file_path).map_err(|e| format!("Failed to read file: {}", e))?;
            String::from_utf8_lossy(&bytes).to_string()
        }
    };

    // Parse optional connection metadata from file content
    let file_meta = parse_query_metadata(&content);
    // Try resolve connection_id: prefer explicit ID, but validate it exists; fallback to name
    let mut resolved_connection_id = file_meta.connection_id;
    // If an ID is present but no longer exists in current connections, treat as None
    if let Some(cid) = resolved_connection_id {
        let still_exists = tabular.connections.iter().any(|c| c.id == Some(cid));
        if !still_exists {
            resolved_connection_id = None;
        }
    }
    if resolved_connection_id.is_none() {
        resolved_connection_id = file_meta.connection_name.as_ref().and_then(|name| {
            tabular
                .connections
                .iter()
                .find(|c| &c.name == name)
                .and_then(|c| c.id)
        });
    }
    let resolved_database = file_meta.database.clone();

    let filename = std::path::Path::new(file_path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Unknown")
        .to_string();

    // Check if file is already open
    for (index, tab) in tabular.query_tabs.iter().enumerate() {
        if tab.file_path.as_deref() == Some(file_path) {
            editor::switch_to_tab(tabular, index);
            return Ok(());
        }
    }

    // Create new tab for the file (with parsed connection metadata if any)
    // Fallback: if no connection metadata and exactly one connection exists, attach it
    let auto_single_connection =
        if resolved_connection_id.is_none() && tabular.connections.len() == 1 {
            tabular.connections[0].id
        } else {
            None
        };
    let effective_connection_id = resolved_connection_id.or(auto_single_connection);

    let tab_id = tabular.next_tab_id;
    tabular.next_tab_id += 1;
    let new_tab = crate::ui_models::QueryTab {
        mongo_find: None,
        id: tab_id,
        title: filename,
        content: content.clone(),
        file_path: Some(file_path.to_string()),
        is_saved: true,
        is_modified: false,
        connection_id: effective_connection_id,
        database_name: resolved_database.clone(),
        schema_name: None,
        has_executed_query: false, // New tab hasn't executed any query yet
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
        page_size: 0,
        total_rows: 0,
        base_query: String::new(), // Empty base query for file queries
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
        pinned_columns: std::collections::HashSet::new(),
        is_pinned: false,
        last_executed_sql: String::new(),
        last_statement_type: models::structs::StatementType::Select,
        last_affected_rows: None,
        sql_filter_text: String::new(),
        visual_filter: models::structs::VisualFilterState::default(),
    };

    // Filter tab sebelumnya dititipkan ke tab itu sendiri; tab baru mulai tanpa filter.
    crate::editor::stash_active_tab_filter(tabular);
    // Job yang baru dimulai dicatat ke tab asalnya sebelum tab aktif berganti.
    tabular.sync_job_tabs();
    // Hasil tab sebelumnya disimpan ke tab itu; tab file baru mulai bersih.
    crate::editor::store_view_into_active_tab(tabular);
    tabular.query_tabs.push(new_tab);
    let new_index = tabular.query_tabs.len() - 1;
    tabular.active_tab_index = new_index;
    tabular.editor.set_text(content);
    tabular.highlight_cache.clear();
    tabular.last_highlight_hash = None;
    tabular.sql_semantic_snapshot = None;
    crate::editor::clear_result_view(tabular);

    // If the file specified a connection, set it for active tab and eagerly create the pool
    if let Some(conn_id) = effective_connection_id {
        tabular.set_active_tab_connection_with_database(Some(conn_id), resolved_database);
        tabular.current_connection_id = Some(conn_id);

        // Pool creation is already kicked off in the background by
        // `set_active_tab_connection_with_database` above. This used to
        // `block_on` the connect here as well — despite the comment claiming it
        // was non-blocking — which froze the UI when opening a saved query
        // bound to a slow connection.
    }

    Ok(())
}

pub(crate) fn handle_query_edit_request(tabular: &mut window_egui::Tabular, hash: i64) {
    // Find the query file by hash
    if let Some(query_file_path) = find_query_file_by_hash(hash) {
        // Open the query file in a new tab for editing
        if let Err(err) = sidebar_query::open_query_file(tabular, &query_file_path) {
            debug!("Failed to open query file for editing: {}", err);
        }
    } else {
        debug!("Query file not found for hash: {}", hash);
    }
}

pub(crate) fn handle_query_move_request(tabular: &mut window_egui::Tabular, hash: i64) {
    // Find the query file by hash
    if let Some(query_file_path) = find_query_file_by_hash(hash) {
        // Set up the move dialog
        tabular.selected_query_for_move = Some(query_file_path);
        tabular.show_move_to_folder_dialog = true;
    } else {
        debug!("Query file not found for hash: {}", hash);
    }
}

pub(crate) fn handle_query_remove_request_by_hash(
    tabular: &mut window_egui::Tabular,
    hash: i64,
) -> bool {
    // Find the query file by hash using recursive search
    if let Some(file_path) = find_query_file_by_hash(hash) {
        // Close any open tabs for this file first
        editor::close_tabs_for_file(tabular, &file_path);

        // Remove the file from filesystem
        match std::fs::remove_file(&file_path) {
            Ok(()) => {
                // Set needs_refresh flag for next update cycle
                tabular.needs_refresh = true;

                return true;
            }
            Err(e) => {
                debug!("❌ Failed to remove query file: {}", e);
                return false;
            }
        }
    }

    debug!("❌ Query file not found for hash: {}", hash);
    false
}

pub(crate) fn find_query_file_by_hash(hash: i64) -> Option<String> {
    let query_dir = directory::get_query_dir();

    // Function to search recursively in directories
    fn search_in_dir(dir: &std::path::Path, target_hash: i64) -> Option<String> {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Ok(metadata) = entry.metadata() {
                    if metadata.is_file() {
                        if let Some(filename) = entry.file_name().to_str()
                            && filename.ends_with(".sql")
                        {
                            let file_path = entry.path().to_string_lossy().to_string();

                            // Use same hash calculation as in context menu: file_path.len() % 1000
                            let file_hash = (file_path.len() as i64) % 1000;

                            if file_hash == target_hash {
                                return Some(file_path);
                            }
                        }
                    } else if metadata.is_dir() {
                        // Recursively search in subdirectories
                        if let Some(found) = search_in_dir(&entry.path(), target_hash) {
                            return Some(found);
                        }
                    }
                }
            }
        }
        None
    }

    search_in_dir(&query_dir, hash)
}

/// Cari path file target yang unik jika file dengan nama sama sudah ada dengan konten berbeda.
/// Jika file dengan nama sama sudah ada dan isinya identik, gunakan file tersebut langsung tanpa duplikasi.
pub(crate) fn resolve_target_file_path(
    target_dir: &std::path::Path,
    clean_name: &str,
    source_content: &[u8],
) -> std::path::PathBuf {
    let candidate = target_dir.join(clean_name);
    if !candidate.exists() {
        return candidate;
    }

    // Jika file sudah ada dan isinya persis sama, gunakan file yang ada
    if let Ok(existing_bytes) = std::fs::read(&candidate) {
        if existing_bytes == source_content {
            return candidate;
        }
    }

    let p = std::path::Path::new(clean_name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("query");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("sql");

    for counter in 1..=9999 {
        let unique_name = format!("{} ({}).{}", stem, counter, ext);
        let unique_candidate = target_dir.join(&unique_name);
        if !unique_candidate.exists() {
            return unique_candidate;
        }
        if let Ok(existing_bytes) = std::fs::read(&unique_candidate) {
            if existing_bytes == source_content {
                return unique_candidate;
            }
        }
    }

    candidate
}

/// Salin direktori secara rekursif ke direktori tujuan.
fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Import file .sql ke direktori queries (root atau subfolder tertentu) dan langsung buka di tab editor.
/// Jika file sumber sudah berada di direktori target, langsung buka tanpa menduplikasi.
pub(crate) fn import_and_open_sql_file(
    tabular: &mut window_egui::Tabular,
    source_path: &std::path::Path,
    target_subfolder: Option<&str>,
) -> Result<String, String> {
    if !source_path.exists() {
        return Err(format!("File does not exist: {}", source_path.display()));
    }

    let query_dir = directory::get_query_dir();
    let target_dir = match target_subfolder {
        Some(sub) if !sub.trim().is_empty() => {
            let trimmed = sub.trim().trim_start_matches('/').trim_start_matches('\\');
            query_dir.join(trimmed)
        }
        _ => query_dir.clone(),
    };

    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Failed to create target directory: {}", e))?;

    // Periksa apakah file sumber sudah berada di direktori target
    let is_already_in_target = if let (Ok(canon_src), Ok(canon_target_dir)) =
        (source_path.canonicalize(), target_dir.canonicalize())
    {
        canon_src.parent() == Some(canon_target_dir.as_path())
    } else {
        source_path.parent() == Some(target_dir.as_path())
    };

    if is_already_in_target {
        let file_path_str = source_path.to_string_lossy().to_string();
        load_queries_from_directory(tabular);
        tabular.needs_refresh = true;
        open_query_file(tabular, &file_path_str)?;
        return Ok(file_path_str);
    }

    // Baca isi file sumber
    let content_bytes = std::fs::read(source_path).map_err(|e| {
        format!(
            "Failed to read source file '{}': {}",
            source_path.display(),
            e
        )
    })?;

    let raw_name = source_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("query.sql");

    let clean_name = if !raw_name.ends_with(".sql") && !raw_name.ends_with(".SQL") {
        format!("{}.sql", raw_name)
    } else {
        raw_name.to_string()
    };

    let target_file_path = resolve_target_file_path(&target_dir, &clean_name, &content_bytes);

    if target_file_path != source_path {
        std::fs::write(&target_file_path, &content_bytes).map_err(|e| {
            format!(
                "Failed to save query file to '{}': {}",
                target_file_path.display(),
                e
            )
        })?;
    }

    // Muat ulang daftar queries di sidebar agar file baru langsung muncul
    load_queries_from_directory(tabular);
    tabular.needs_refresh = true;

    // Langsung buka file query di tab editor
    let file_path_str = target_file_path.to_string_lossy().to_string();
    open_query_file(tabular, &file_path_str)?;

    Ok(file_path_str)
}

/// Buka dialog pemilihan file .sql untuk di-import ke queries dan dibuka.
pub(crate) fn prompt_open_sql_file(
    tabular: &mut window_egui::Tabular,
    target_subfolder: Option<String>,
) {
    let mut dialog = crate::rfd::FileDialog::new()
        .set_title("Open SQL File")
        .add_filter("SQL Files (*.sql)", &["sql"])
        .add_filter("All Files (*.*)", &["*"]);

    let query_dir = directory::get_query_dir();
    dialog = dialog.set_directory(&query_dir);

    if let Some(paths) = dialog.pick_files() {
        if paths.is_empty() {
            return;
        }
        let mut opened_count = 0;
        let mut last_name = String::new();
        let mut last_err = None;

        for path in &paths {
            match import_and_open_sql_file(tabular, path, target_subfolder.as_deref()) {
                Ok(_) => {
                    opened_count += 1;
                    last_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("query.sql")
                        .to_string();
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }

        if opened_count > 0 {
            tabular.selected_menu = "Database".to_string();
            tabular.selected_database_sub_menu = "Queries".to_string();
            if opened_count == 1 {
                tabular
                    .toasts
                    .info(format!("Saved to Queries & opened '{}'", last_name));
            } else {
                tabular
                    .toasts
                    .info(format!("Saved & opened {} query files", opened_count));
            }
        } else if let Some(err) = last_err {
            tabular.toasts.error(err);
        }
    }
}

/// Tangani file .sql yang di-drop ke jendela Tabular.
/// Otomatis simpan ke direktori queries (atau folder target) lalu langsung buka.
pub(crate) fn handle_dropped_sql_files(tabular: &mut window_egui::Tabular, ctx: &egui::Context) {
    // File lain (gambar, PDF, Markdown, source code, ...) dibuka di File Viewer.
    // File data (CSV/XLSX/JSON/...) tetap ditangani dialog Data Files di transfer_ui.
    let viewer_paths: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| {
                p.is_file()
                    && !p
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("sql"))
                    && !window_egui::transfer_ui::is_data_file(p)
            })
            .collect()
    });
    window_egui::file_viewer_ui::open_paths(tabular, &viewer_paths);

    let dropped_paths: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| {
                let is_sql = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("sql"))
                    .unwrap_or(false);
                let is_dir = p.is_dir();
                is_sql || is_dir
            })
            .collect()
    });

    if dropped_paths.is_empty() {
        return;
    }

    // Ambil target folder jika sebelumnya pointer berada di atas folder query saat drop
    let target_subfolder = tabular.query_drop_target_folder.take().or_else(|| {
        ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new("query_drop_folder_active")))
    });

    let mut opened_count = 0;
    let mut last_name = String::new();
    let mut last_err = None;

    for path in dropped_paths {
        if path.is_dir() {
            let query_dir = directory::get_query_dir();
            let folder_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Imported Queries");
            let dest = query_dir.join(folder_name);
            if let Err(e) = copy_dir_recursive(&path, &dest) {
                last_err = Some(format!("Failed to copy folder: {}", e));
            } else {
                opened_count += 1;
                last_name = folder_name.to_string();
            }
        } else {
            match import_and_open_sql_file(tabular, &path, target_subfolder.as_deref()) {
                Ok(_) => {
                    opened_count += 1;
                    last_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("query.sql")
                        .to_string();
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }
    }

    if opened_count > 0 {
        tabular.selected_menu = "Database".to_string();
        tabular.selected_database_sub_menu = "Queries".to_string();
        load_queries_from_directory(tabular);
        tabular.needs_refresh = true;

        if opened_count == 1 {
            tabular
                .toasts
                .info(format!("Saved to Queries & opened '{}'", last_name));
        } else {
            tabular
                .toasts
                .info(format!("Saved & opened {} query files", opened_count));
        }
        ctx.request_repaint();
    } else if let Some(err) = last_err {
        tabular.toasts.error(err);
    }
}

/// Gambar overlay visual area drop pada panel Queries sidebar saat file di-hover.
pub(crate) fn render_queries_drop_zone(ui: &mut egui::Ui) {
    let avail = ui.available_rect_before_wrap();
    if avail.height() < 24.0 {
        return;
    }
    let accent = crate::window_egui::style::theme_accent(ui.ctx());
    let fill = if ui.visuals().dark_mode {
        egui::Color32::from_rgba_unmultiplied(30, 65, 110, 80)
    } else {
        egui::Color32::from_rgba_unmultiplied(210, 230, 255, 120)
    };
    ui.painter().rect_filled(avail, 6.0, fill);
    ui.painter().rect_stroke(
        avail,
        6.0,
        egui::Stroke::new(2.0, accent),
        egui::StrokeKind::Inside,
    );
    let center = avail.center();
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        "📥 Drop .sql to save in Queries & open",
        egui::FontId::proportional(12.5),
        accent,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::enums::NodeType;
    use crate::models::structs::TreeNode;

    #[test]
    fn test_resolve_target_file_path() {
        let temp_dir = std::env::temp_dir().join(format!(
            "tabular_test_{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        // 1. File baru yang belum ada
        let candidate1 = resolve_target_file_path(&temp_dir, "my_query.sql", b"SELECT 1;");
        assert_eq!(candidate1, temp_dir.join("my_query.sql"));

        // Buat file candidate1
        std::fs::write(&candidate1, b"SELECT 1;").unwrap();

        // 2. File sudah ada dengan konten persis sama -> tetap gunakan path yang sama (tidak diduplikasi)
        let candidate2 = resolve_target_file_path(&temp_dir, "my_query.sql", b"SELECT 1;");
        assert_eq!(candidate2, candidate1);

        // 3. File sudah ada dengan konten berbeda -> buat nama unik "my_query (1).sql"
        let candidate3 = resolve_target_file_path(&temp_dir, "my_query.sql", b"SELECT 2;");
        assert_eq!(candidate3, temp_dir.join("my_query (1).sql"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_import_and_open_sql_file() {
        let temp_dir = std::env::temp_dir().join(format!(
            "tabular_import_test_{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let source_file = temp_dir.join("sample.sql");
        std::fs::write(&source_file, b"SELECT * FROM test_users;").unwrap();

        let mut tabular = window_egui::Tabular::default();
        let result = import_and_open_sql_file(&mut tabular, &source_file, None);
        assert!(result.is_ok());

        let opened_path = result.unwrap();
        assert!(std::path::Path::new(&opened_path).exists());
        assert!(!tabular.query_tabs.is_empty());

        let active_tab = &tabular.query_tabs[tabular.active_tab_index];
        assert_eq!(active_tab.content, "SELECT * FROM test_users;");
        assert_eq!(tabular.editor.text, "SELECT * FROM test_users;");
        assert!(active_tab.is_saved);

        // Bersihkan file yang di-import
        let _ = std::fs::remove_file(opened_path);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_filter_queries_tree() {
        let mut tabular = window_egui::Tabular::default();

        let mut child1 = TreeNode::new("Select Users.sql".to_string(), NodeType::Query);
        child1.file_path = Some("/queries/Select Users.sql".to_string());

        let mut child2 = TreeNode::new("Insert Products.sql".to_string(), NodeType::Query);
        child2.file_path = Some("/queries/Insert Products.sql".to_string());

        let mut folder = TreeNode::new("Admin Queries".to_string(), NodeType::QueryFolder);
        folder.children = vec![child1, child2];

        tabular.queries_tree = vec![folder];

        // 1. Search for "users"
        tabular.database_search_text = "users".to_string();
        filter_queries_tree(&mut tabular);

        assert_eq!(tabular.filtered_queries_tree.len(), 1);
        assert_eq!(tabular.filtered_queries_tree[0].name, "Admin Queries");
        assert_eq!(tabular.filtered_queries_tree[0].children.len(), 1);
        assert_eq!(
            tabular.filtered_queries_tree[0].children[0].name,
            "Select Users.sql"
        );

        // 2. Search for non-existent text
        tabular.database_search_text = "nonexistent".to_string();
        filter_queries_tree(&mut tabular);
        assert!(tabular.filtered_queries_tree.is_empty());

        // 3. Clear search
        tabular.database_search_text = "".to_string();
        filter_queries_tree(&mut tabular);
        assert!(tabular.filtered_queries_tree.is_empty());

        // 4. Search for folder name "admin" -> folder matches, so all children should be displayed!
        tabular.database_search_text = "admin".to_string();
        filter_queries_tree(&mut tabular);
        assert_eq!(tabular.filtered_queries_tree.len(), 1);
        assert_eq!(tabular.filtered_queries_tree[0].name, "Admin Queries");
        assert!(tabular.filtered_queries_tree[0].is_expanded);
        assert_eq!(tabular.filtered_queries_tree[0].children.len(), 2);
        assert_eq!(
            tabular.filtered_queries_tree[0].children[0].name,
            "Select Users.sql"
        );
        assert_eq!(
            tabular.filtered_queries_tree[0].children[1].name,
            "Insert Products.sql"
        );
    }

    #[test]
    fn test_filter_queries_tree_nested_subfolders_recursive_expand() {
        let mut tabular = window_egui::Tabular::default();

        let q1 = TreeNode::new("Monthly Report.sql".to_string(), NodeType::Query);
        let mut sub_folder = TreeNode::new("2026 Reports".to_string(), NodeType::QueryFolder);
        sub_folder.children = vec![q1];
        assert!(!sub_folder.is_expanded);

        let mut root_folder = TreeNode::new("Finance".to_string(), NodeType::QueryFolder);
        root_folder.children = vec![sub_folder];
        assert!(!root_folder.is_expanded);

        tabular.queries_tree = vec![root_folder];

        // Search for root folder "Finance"
        tabular.database_search_text = "finance".to_string();
        filter_queries_tree(&mut tabular);

        assert_eq!(tabular.filtered_queries_tree.len(), 1);
        let root = &tabular.filtered_queries_tree[0];
        assert_eq!(root.name, "Finance");
        assert!(root.is_expanded, "Root folder must be auto-expanded");

        assert_eq!(root.children.len(), 1);
        let nested = &root.children[0];
        assert_eq!(nested.name, "2026 Reports");
        assert!(
            nested.is_expanded,
            "Nested subfolder must be recursively auto-expanded!"
        );
        assert_eq!(nested.children.len(), 1);
        assert_eq!(nested.children[0].name, "Monthly Report.sql");
    }
}
