use crate::models;
use eframe::egui;
use log::debug;

/// Batas waktu satu pencarian key Redis (SCAN) di latar.
const REDIS_SEARCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Hasil satu pencarian key Redis di latar.
pub(crate) struct RedisKeySearchDone {
    connection_id: i64,
    search_text: String,
    keys: Vec<String>,
}

/// Kanal hasil pencarian key Redis (lihat `Tabular::search_redis_keys`).
pub(crate) struct RedisKeySearch {
    tx: std::sync::mpsc::Sender<RedisKeySearchDone>,
    rx: std::sync::mpsc::Receiver<RedisKeySearchDone>,
}

impl Default for RedisKeySearch {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { tx, rx }
    }
}

impl super::Tabular {
    pub fn update_all_database_search_results(&mut self) {
        self.update_search_results();
        crate::sidebar_query::filter_queries_tree(self);
    }

    pub fn update_search_results(&mut self) {
        // Clone search text to avoid borrowing issues
        let search_text = self.database_search_text.trim().to_string();

        if search_text.is_empty() {
            self.show_search_results = false;
            self.filtered_items_tree.clear();
            return;
        }

        self.show_search_results = true;
        self.filtered_items_tree.clear();

        // Search through the main items_tree with instant in-memory LIKE functionality
        for node in &self.items_tree {
            if let Some(filtered_node) = self.filter_node_with_like_search(node, &search_text) {
                self.filtered_items_tree.push(filtered_node);
            }
        }

        // Search in cached connection data (only when search text length >= 2)
        if search_text.len() >= 2 {
            let connection_ids: Vec<i64> = self.connections.iter().filter_map(|c| c.id).collect();

            for connection_id in connection_ids {
                self.search_in_connection_data(connection_id, &search_text);
            }
        }
    }
    pub fn filter_node_with_like_search(
        &self,
        node: &models::structs::TreeNode,
        search_text: &str,
    ) -> Option<models::structs::TreeNode> {
        // Substring (case-insensitive) atau kemiripan isi — lihat search_match.
        let self_matches = crate::search_match::SearchQuery::new(search_text).matches(&node.name);

        // If this node is a folder and matches the search text, preserve all of its contents (children)
        // and recursively expand all nested subfolders.
        if self_matches && node.node_type.is_folder() {
            let mut filtered_node = node.clone();
            filtered_node.expand_all_folders();
            return Some(filtered_node);
        }

        let mut matches = self_matches;
        let mut filtered_children = Vec::new();

        // Check children recursively
        for child in &node.children {
            if let Some(filtered_child) = self.filter_node_with_like_search(child, search_text) {
                filtered_children.push(filtered_child);
                matches = true;
            }
        }

        if matches {
            let mut filtered_node = node.clone();

            // For table nodes, preserve loaded state and children from main tree
            if (filtered_node.node_type == models::enums::NodeType::Table
                || filtered_node.node_type == models::enums::NodeType::View)
                && let Some(connection_id) = filtered_node.connection_id
            {
                if let Some(main_tree_node) =
                    self.find_table_node_in_main_tree(&filtered_node.name, connection_id)
                {
                    filtered_node.is_loaded = main_tree_node.is_loaded;
                    filtered_node.is_expanded = main_tree_node.is_expanded;
                    if main_tree_node.is_loaded {
                        filtered_node.children = main_tree_node.children.clone();
                    } else {
                        filtered_node.children = filtered_children;
                    }
                } else {
                    filtered_node.children = filtered_children;
                    filtered_node.is_expanded = true; // Auto-expand search results
                }
            } else {
                filtered_node.children = filtered_children;
                filtered_node.is_expanded = true; // Auto-expand search results
            }

            Some(filtered_node)
        } else {
            None
        }
    }
    pub fn search_in_connection_data(&mut self, connection_id: i64, search_text: &str) {
        // Find the connection to determine its type
        let connection_type = self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .map(|c| c.connection_type.clone());

        if let Some(conn_type) = connection_type {
            match conn_type {
                models::enums::DatabaseType::Redis => {
                    self.search_redis_keys(connection_id, search_text);
                }
                models::enums::DatabaseType::MySQL
                | models::enums::DatabaseType::PostgreSQL
                | models::enums::DatabaseType::SQLite
                | models::enums::DatabaseType::Plugin(_) => {
                    self.search_sql_tables(connection_id, search_text, &conn_type);
                }
                models::enums::DatabaseType::MsSQL => {
                    // Basic table search (reuse SQL logic)
                    self.search_sql_tables(connection_id, search_text, &conn_type);
                }
                models::enums::DatabaseType::MongoDB => {
                    // Reuse SQL table cache search; collections are stored in table_cache with table_type='collection'
                    self.search_sql_tables(connection_id, search_text, &conn_type);
                }
                models::enums::DatabaseType::ApiHttp => {}
            }
        }
    }
    /// Cari key Redis di latar (SCAN lewat jaringan). Dulu dijalankan
    /// `block_on` di thread UI setiap ketikan tanpa batas waktu, sehingga
    /// server lambat membekukan jendela. Hasil masuk lewat
    /// [`Self::poll_redis_key_search`] dan hanya dipakai bila teks pencarian
    /// belum berubah.
    pub fn search_redis_keys(&mut self, connection_id: i64, search_text: &str) {
        // Only search connected Redis instances to avoid network connection timeouts on typing
        let redis_manager = match self.connection_pools.get(&connection_id) {
            Some(models::enums::DatabasePool::Redis(m)) => m.clone(),
            _ => return,
        };
        let tx = self.redis_key_search.tx.clone();
        let text = search_text.to_string();
        let spawned = crate::runtime::spawn(async move {
            let scan = async {
                let mut conn = redis_manager.as_ref().clone();
                let pattern = format!("*{}*", text);
                let mut cursor = 0u64;
                let mut found_keys = Vec::new();
                for _iteration in 0..3 {
                    let scan_result: Result<(u64, Vec<String>), _> = redis::cmd("SCAN")
                        .arg(cursor)
                        .arg("MATCH")
                        .arg(&pattern)
                        .arg("COUNT")
                        .arg(100)
                        .query_async(&mut conn)
                        .await;
                    let Ok((new_cursor, keys)) = scan_result else {
                        break;
                    };
                    found_keys.extend(keys.into_iter().filter(|k| k.contains(text.as_str())));
                    cursor = new_cursor;
                    if cursor == 0 || found_keys.len() >= 50 {
                        break;
                    }
                }
                found_keys
            };
            let keys = tokio::time::timeout(REDIS_SEARCH_TIMEOUT, scan)
                .await
                .unwrap_or_else(|_| {
                    log::warn!("[SEARCH] Redis key search timed out on connection {connection_id}");
                    Vec::new()
                });
            let _ = tx.send(RedisKeySearchDone {
                connection_id,
                search_text: text,
                keys,
            });
        });
        if !spawned {
            log::warn!("[SEARCH] no runtime; Redis key search skipped");
        }
    }

    /// Masukkan hasil pencarian key Redis yang sudah selesai ke tree hasil.
    pub(crate) fn poll_redis_key_search(&mut self) {
        while let Ok(done) = self.redis_key_search.rx.try_recv() {
            let current = self.database_search_text.trim();
            if !self.show_search_results || current != done.search_text || done.keys.is_empty() {
                continue;
            }
            let connection_name = self
                .connections
                .iter()
                .find(|c| c.id == Some(done.connection_id))
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "Unknown Connection".to_string());

            let mut search_result_node = models::structs::TreeNode::new(
                format!(
                    "Search Results in {} ({} keys)",
                    connection_name,
                    done.keys.len()
                ),
                models::enums::NodeType::CustomFolder,
            );
            search_result_node.connection_id = Some(done.connection_id);
            search_result_node.is_expanded = true;
            for key in done.keys {
                let mut key_node =
                    models::structs::TreeNode::new(key, models::enums::NodeType::Table);
                key_node.connection_id = Some(done.connection_id);
                search_result_node.children.push(key_node);
            }
            self.filtered_items_tree.push(search_result_node);
        }
    }
    pub fn search_sql_tables(
        &mut self,
        connection_id: i64,
        search_text: &str,
        _db_type: &models::enums::DatabaseType,
    ) {
        // Search through cached table data and column data
        if let Some(ref pool) = self.db_pool {
            let pool_clone = pool.clone();
            let rt = self.get_runtime();
            let query = crate::search_match::SearchQuery::new(search_text);

            // Ambil semua nama dari cache lalu cocokkan di memori (substring atau
            // kemiripan isi), diurutkan dari skor tertinggi.
            let (all_tables, all_columns) = rt.block_on(async {
                let tables = sqlx::query_as::<_, (String, String, String)>(
                    "SELECT table_name, database_name, table_type FROM table_cache WHERE connection_id = ? ORDER BY database_name, table_name",
                )
                .bind(connection_id)
                .fetch_all(pool_clone.as_ref())
                .await
                .unwrap_or_default();
                let columns = sqlx::query_as::<_, (String, String, String, String)>(
                    "SELECT DISTINCT table_name, database_name, column_name, data_type FROM column_cache WHERE connection_id = ? ORDER BY database_name, table_name",
                )
                .bind(connection_id)
                .fetch_all(pool_clone.as_ref())
                .await
                .unwrap_or_default();
                (tables, columns)
            });

            let mut table_search_results: Vec<(f32, (String, String, String))> = all_tables
                .into_iter()
                .filter_map(|row| query.score(&row.0).map(|score| (score, row)))
                .collect();
            table_search_results.sort_by(|a, b| b.0.total_cmp(&a.0));
            let table_search_results = table_search_results.into_iter().map(|(_, row)| row);

            let mut column_search_results: Vec<(f32, (String, String, String, String))> =
                all_columns
                    .into_iter()
                    .filter_map(|row| query.score(&row.2).map(|score| (score, row)))
                    .collect();
            column_search_results.sort_by(|a, b| b.0.total_cmp(&a.0));
            let column_search_results = column_search_results.into_iter().map(|(_, row)| row);

            // Group table results by database
            let mut table_results_by_db: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            for (table_name, database_name, _table_type) in table_search_results {
                table_results_by_db
                    .entry(database_name)
                    .or_default()
                    .push(table_name);
            }

            // Group column results by database and table
            let mut column_results_by_db: std::collections::HashMap<
                String,
                std::collections::HashMap<String, Vec<(String, String)>>,
            > = std::collections::HashMap::new();
            for (table_name, database_name, column_name, data_type) in column_search_results {
                column_results_by_db
                    .entry(database_name)
                    .or_default()
                    .entry(table_name)
                    .or_default()
                    .push((column_name, data_type));
            }

            // Add search results to filtered tree
            if !table_results_by_db.is_empty() || !column_results_by_db.is_empty() {
                let connection_name = self
                    .connections
                    .iter()
                    .find(|c| c.id == Some(connection_id))
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "Unknown Connection".to_string());

                let total_tables: usize = table_results_by_db.values().map(|v| v.len()).sum();
                let total_columns: usize = column_results_by_db
                    .values()
                    .flat_map(|db| db.values())
                    .map(|cols| cols.len())
                    .sum();

                let mut search_result_node = models::structs::TreeNode::new(
                    format!(
                        "🔍 Search Results in {} ({} tables, {} columns)",
                        connection_name, total_tables, total_columns
                    ),
                    models::enums::NodeType::CustomFolder,
                );
                search_result_node.connection_id = Some(connection_id);
                search_result_node.is_expanded = true;

                // Combine all databases from both searches
                let mut all_databases: std::collections::HashSet<String> =
                    std::collections::HashSet::new();
                all_databases.extend(table_results_by_db.keys().cloned());
                all_databases.extend(column_results_by_db.keys().cloned());

                // Add databases and their tables/columns
                for database_name in all_databases {
                    let tables = table_results_by_db
                        .get(&database_name)
                        .cloned()
                        .unwrap_or_default();
                    let column_tables = column_results_by_db
                        .get(&database_name)
                        .cloned()
                        .unwrap_or_default();

                    let mut db_node = models::structs::TreeNode::new(
                        format!(
                            "📁 {} ({} tables, {} column matches)",
                            database_name,
                            tables.len(),
                            column_tables.values().map(|cols| cols.len()).sum::<usize>()
                        ),
                        models::enums::NodeType::Database,
                    );
                    db_node.connection_id = Some(connection_id);
                    db_node.database_name = Some(database_name.clone());
                    db_node.is_expanded = true;

                    // Add tables found by table name search
                    for table_name in tables {
                        let mut table_node = models::structs::TreeNode::new(
                            format!("📋 {} (table name match)", table_name),
                            models::enums::NodeType::Table,
                        );
                        table_node.connection_id = Some(connection_id);
                        table_node.database_name = Some(database_name.clone());
                        // Store the actual table name without icon for query generation
                        table_node.table_name = Some(table_name);
                        db_node.children.push(table_node);
                    }

                    // Add tables found by column name search
                    for (table_name, columns) in column_tables {
                        let mut table_node = models::structs::TreeNode::new(
                            format!("📋 {} ({} column matches)", table_name, columns.len()),
                            models::enums::NodeType::Table,
                        );
                        table_node.connection_id = Some(connection_id);
                        table_node.database_name = Some(database_name.clone());
                        // Store the actual table name without icon for query generation
                        table_node.table_name = Some(table_name.clone());

                        // Add matching columns as children
                        for (column_name, data_type) in columns {
                            let mut column_node = models::structs::TreeNode::new(
                                format!("🔧 {} ({})", column_name, data_type),
                                models::enums::NodeType::Column,
                            );
                            column_node.connection_id = Some(connection_id);
                            column_node.database_name = Some(database_name.clone());
                            // For columns, we can store the table name in table_name field
                            // The actual column name is already in the display name without icon
                            column_node.table_name = Some(table_name.clone());
                            table_node.children.push(column_node);
                        }

                        db_node.children.push(table_node);
                    }

                    search_result_node.children.push(db_node);
                }

                self.filtered_items_tree.push(search_result_node);
            }
        }
    }
    pub fn find_redis_key_info(
        node: &models::structs::TreeNode,
        key_name: &str,
    ) -> Option<(String, String)> {
        // Check if this node is a type folder (like "Strings (5)")
        if node.node_type == models::enums::NodeType::TablesFolder {
            // Extract the type from folder name
            let folder_type = if node.name.starts_with("Strings") {
                "string"
            } else if node.name.starts_with("Hashes") {
                "hash"
            } else if node.name.starts_with("Lists") {
                "list"
            } else if node.name.starts_with("Sets") {
                "set"
            } else if node.name.starts_with("Sorted Sets") {
                "zset"
            } else if node.name.starts_with("Streams") {
                "stream"
            } else {
                // Continue searching instead of returning None
                "unknown"
            };

            // Search for the key in this folder's children
            for child in &node.children {
                debug!(
                    "🔍 Checking child: '{}' (type: {:?})",
                    child.name, child.node_type
                );
                if child.node_type == models::enums::NodeType::Table
                    && child.name == key_name
                    && let Some(db_name) = &child.database_name
                {
                    return Some((db_name.clone(), folder_type.to_string()));
                }
            }
        }

        // Recursively search in children
        for child in &node.children {
            if let Some((db_name, key_type)) = Self::find_redis_key_info(child, key_name) {
                return Some((db_name, key_type));
            }
        }

        None
    }
    pub fn find_database_name_for_table(
        node: &models::structs::TreeNode,
        connection_id: i64,
        table_name: &str,
    ) -> Option<String> {
        // Look for the table in the tree structure to find its database context

        // Check if this node is a table with the matching name and connection
        // Use table_name field if available (for search results), otherwise use node.name
        let actual_table_name = node.table_name.as_ref().unwrap_or(&node.name);
        if (node.node_type == models::enums::NodeType::Table
            || node.node_type == models::enums::NodeType::View)
            && actual_table_name == table_name
            && node.connection_id == Some(connection_id)
        {
            return node.database_name.clone();
        }

        // Recursively search in children
        for child in &node.children {
            if let Some(db_name) =
                Self::find_database_name_for_table(child, connection_id, table_name)
            {
                return Some(db_name);
            }
        }

        None
    }

    pub fn highlight_sql_syntax(ui: &egui::Ui, text: &str) -> egui::text::LayoutJob {
        let mut job = egui::text::LayoutJob {
            text: text.to_owned(),
            ..Default::default()
        };

        // If text is empty, return empty job
        if text.is_empty() {
            return job;
        }

        // SQL keywords for highlighting
        let keywords = [
            "SELECT",
            "FROM",
            "WHERE",
            "INSERT",
            "UPDATE",
            "DELETE",
            "CREATE",
            "DROP",
            "ALTER",
            "TABLE",
            "INDEX",
            "VIEW",
            "TRIGGER",
            "PROCEDURE",
            "FUNCTION",
            "JOIN",
            "INNER",
            "LEFT",
            "RIGHT",
            "OUTER",
            "ON",
            "AS",
            "AND",
            "OR",
            "NOT",
            "NULL",
            "TRUE",
            "FALSE",
            "CASE",
            "WHEN",
            "THEN",
            "ELSE",
            "END",
            "IF",
            "EXISTS",
            "IN",
            "LIKE",
            "BETWEEN",
            "GROUP BY",
            "ORDER BY",
            "HAVING",
            "LIMIT",
            "OFFSET",
            "UNION",
            "ALL",
            "DISTINCT",
            "COUNT",
            "SUM",
            "AVG",
            "MIN",
            "MAX",
            "ASC",
            "DESC",
            "PRIMARY",
            "KEY",
            "FOREIGN",
            "REFERENCES",
            "CONSTRAINT",
            "UNIQUE",
            "DEFAULT",
            "AUTO_INCREMENT",
            "SERIAL",
            "INT",
            "INTEGER",
            "VARCHAR",
            "TEXT",
            "CHAR",
            "DECIMAL",
            "FLOAT",
            "DOUBLE",
            "DATE",
            "TIME",
            "DATETIME",
            "TIMESTAMP",
            "BOOLEAN",
            "BOOL",
            "USE",
        ];

        // Define colors for different themes
        let text_color = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(220, 220, 220) // Light text for dark mode
        } else {
            egui::Color32::from_rgb(40, 40, 40) // Dark text for light mode
        };

        let keyword_color = egui::Color32::from_rgb(86, 156, 214); // Blue - SQL keywords
        let string_color = egui::Color32::from_rgb(255, 0, 0); // Orange - strings
        let comment_color = egui::Color32::from_rgb(106, 153, 85); // Green - comments
        let number_color = egui::Color32::from_rgb(181, 206, 168); // Light green - numbers
        let function_color = egui::Color32::from_rgb(255, 0, 0); // Red - functions
        let operator_color = egui::Color32::from_rgb(212, 212, 212); // Light gray - operators

        // Process line by line to handle comments properly
        let lines: Vec<&str> = text.lines().collect();
        let mut byte_offset = 0;

        for (line_idx, line) in lines.iter().enumerate() {
            let line_start_offset = byte_offset;

            // Check if this line is a comment
            if line.trim_start().starts_with("--") {
                // Entire line is a comment
                job.sections.push(egui::text::LayoutSection {
                    leading_space: 0.0,
                    byte_range: egui::text::ByteIndex(line_start_offset)
                        ..egui::text::ByteIndex(line_start_offset + line.len()),
                    format: egui::TextFormat {
                        color: comment_color,
                        font_id: egui::FontId::monospace(14.0),
                        ..Default::default()
                    },
                });
            } else {
                // Process words in the line
                let words: Vec<&str> = line.split_whitespace().collect();
                let mut line_pos = line_start_offset;
                let mut word_search_start = 0;

                for word in words {
                    // Find the word position in the line
                    if let Some(word_start_in_line) = line[word_search_start..].find(word) {
                        let absolute_word_start =
                            line_start_offset + word_search_start + word_start_in_line;
                        let absolute_word_end = absolute_word_start + word.len();

                        // Add whitespace before word if any
                        if absolute_word_start > line_pos {
                            job.sections.push(egui::text::LayoutSection {
                                leading_space: 0.0,
                                byte_range: egui::text::ByteIndex(line_pos)
                                    ..egui::text::ByteIndex(absolute_word_start),
                                format: egui::TextFormat {
                                    color: text_color,
                                    font_id: egui::FontId::monospace(14.0),
                                    ..Default::default()
                                },
                            });
                        }

                        // Determine word color
                        let word_color = if word.starts_with('\'') || word.starts_with('"') {
                            // String
                            string_color
                        } else if word.chars().all(|c| c.is_ascii_digit() || c == '.')
                            && !word.is_empty()
                        {
                            // Number
                            number_color
                        } else if keywords.contains(&word.to_uppercase().as_str()) {
                            // SQL keyword
                            keyword_color
                        } else if word.contains('(') {
                            // Function call
                            function_color
                        } else if "(){}[]<>=!+-*/%,;".contains(word.chars().next().unwrap_or(' ')) {
                            // Operator
                            operator_color
                        } else {
                            // Default text
                            text_color
                        };

                        // Add the word with appropriate color
                        job.sections.push(egui::text::LayoutSection {
                            leading_space: 0.0,
                            byte_range: egui::text::ByteIndex(absolute_word_start)
                                ..egui::text::ByteIndex(absolute_word_end),
                            format: egui::TextFormat {
                                color: word_color,
                                font_id: egui::FontId::monospace(14.0),
                                ..Default::default()
                            },
                        });

                        // Update positions
                        word_search_start = word_search_start + word_start_in_line + word.len();
                        line_pos = absolute_word_end;
                    }
                }

                // Add any remaining text in the line
                if line_pos < line_start_offset + line.len() {
                    job.sections.push(egui::text::LayoutSection {
                        leading_space: 0.0,
                        byte_range: egui::text::ByteIndex(line_pos)
                            ..egui::text::ByteIndex(line_start_offset + line.len()),
                        format: egui::TextFormat {
                            color: text_color,
                            font_id: egui::FontId::monospace(14.0),
                            ..Default::default()
                        },
                    });
                }
            }

            // Add newline character if not the last line
            byte_offset += line.len();
            if line_idx < lines.len() - 1 {
                // Add the newline character
                job.sections.push(egui::text::LayoutSection {
                    leading_space: 0.0,
                    byte_range: egui::text::ByteIndex(byte_offset)
                        ..egui::text::ByteIndex(byte_offset + 1),
                    format: egui::TextFormat {
                        color: text_color,
                        font_id: egui::FontId::monospace(14.0),
                        ..Default::default()
                    },
                });
                byte_offset += 1; // for the \n character
            }
        }

        job
    }
}

#[cfg(test)]
mod tests {
    use crate::models::enums::NodeType;
    use crate::models::structs::TreeNode;
    use crate::window_egui::Tabular;

    #[test]
    fn test_filter_node_with_like_search_folder_preserves_children() {
        let tabular = Tabular::default();

        let mut conn1 = TreeNode::new("postgres_db".to_string(), NodeType::Connection);
        conn1.connection_id = Some(1);

        let mut conn2 = TreeNode::new("mysql_db".to_string(), NodeType::Connection);
        conn2.connection_id = Some(2);

        let mut folder = TreeNode::new("Production".to_string(), NodeType::CustomFolder);
        folder.children = vec![conn1, conn2];

        // 1. Search for child "postgres" -> only postgres_db is preserved
        let res = tabular.filter_node_with_like_search(&folder, "postgres");
        assert!(res.is_some());
        let filtered = res.unwrap();
        assert_eq!(filtered.name, "Production");
        assert_eq!(filtered.children.len(), 1);
        assert_eq!(filtered.children[0].name, "postgres_db");

        // 2. Search for folder name "Production" -> all contents must be displayed!
        let res_folder = tabular.filter_node_with_like_search(&folder, "production");
        assert!(res_folder.is_some());
        let filtered_folder = res_folder.unwrap();
        assert_eq!(filtered_folder.name, "Production");
        assert!(filtered_folder.is_expanded);
        assert_eq!(filtered_folder.children.len(), 2);
        assert_eq!(filtered_folder.children[0].name, "postgres_db");
        assert_eq!(filtered_folder.children[1].name, "mysql_db");

        // 3. Search for non-existent text -> None
        let res_none = tabular.filter_node_with_like_search(&folder, "nonexistent");
        assert!(res_none.is_none());
    }

    #[test]
    fn test_filter_node_database_preserves_tables_and_expands_folders() {
        let tabular = Tabular::default();

        let table1 = TreeNode::new("users".to_string(), NodeType::Table);
        let table2 = TreeNode::new("orders".to_string(), NodeType::Table);

        let mut tables_folder = TreeNode::new("Tables".to_string(), NodeType::TablesFolder);
        tables_folder.children = vec![table1, table2];
        assert!(!tables_folder.is_expanded);

        let mut views_folder = TreeNode::new("Views".to_string(), NodeType::ViewsFolder);
        let view1 = TreeNode::new("active_users".to_string(), NodeType::View);
        views_folder.children = vec![view1];
        assert!(!views_folder.is_expanded);

        let mut db_node = TreeNode::new("ecommerce_db".to_string(), NodeType::Database);
        db_node.children = vec![tables_folder, views_folder];
        assert!(!db_node.is_expanded);

        // When database node matches search, ALL tables & views are preserved and subfolders are auto-expanded!
        let res = tabular.filter_node_with_like_search(&db_node, "ecommerce");
        assert!(res.is_some(), "Database node must match 'ecommerce'");
        let filtered = res.unwrap();
        assert_eq!(filtered.name, "ecommerce_db");
        assert!(filtered.is_expanded, "Database node must be auto-expanded");
        assert_eq!(
            filtered.children.len(),
            2,
            "Tables and Views folders must be preserved!"
        );

        let tables = &filtered.children[0];
        assert_eq!(tables.name, "Tables");
        assert!(
            tables.is_expanded,
            "Nested TablesFolder must be auto-expanded!"
        );
        assert_eq!(tables.children.len(), 2);
        assert_eq!(tables.children[0].name, "users");
        assert_eq!(tables.children[1].name, "orders");

        let views = &filtered.children[1];
        assert_eq!(views.name, "Views");
        assert!(
            views.is_expanded,
            "Nested ViewsFolder must be auto-expanded!"
        );
        assert_eq!(views.children.len(), 1);
        assert_eq!(views.children[0].name, "active_users");
    }

    #[test]
    fn test_filter_node_nested_subfolders_recursive_expand() {
        let tabular = Tabular::default();

        let conn = TreeNode::new("prod_db".to_string(), NodeType::Connection);

        let mut sub_sub_folder = TreeNode::new("Europe".to_string(), NodeType::CustomFolder);
        sub_sub_folder.children = vec![conn];
        assert!(!sub_sub_folder.is_expanded);

        let mut sub_folder = TreeNode::new("Regional".to_string(), NodeType::CustomFolder);
        sub_folder.children = vec![sub_sub_folder];
        assert!(!sub_folder.is_expanded);

        let mut root_folder = TreeNode::new("Servers".to_string(), NodeType::CustomFolder);
        root_folder.children = vec![sub_folder];
        assert!(!root_folder.is_expanded);

        // Search for root folder "Servers"
        let res = tabular.filter_node_with_like_search(&root_folder, "servers");
        assert!(res.is_some());
        let filtered = res.unwrap();
        assert_eq!(filtered.name, "Servers");
        assert!(filtered.is_expanded, "Root folder must be auto-expanded");

        let f1 = &filtered.children[0];
        assert_eq!(f1.name, "Regional");
        assert!(
            f1.is_expanded,
            "Subfolder must be auto-expanded recursively"
        );

        let f2 = &f1.children[0];
        assert_eq!(f2.name, "Europe");
        assert!(
            f2.is_expanded,
            "Nested subfolder must be auto-expanded recursively"
        );
        assert_eq!(f2.children.len(), 1);
        assert_eq!(f2.children[0].name, "prod_db");
    }
}
