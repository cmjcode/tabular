use log::debug;
use sqlx::{Row, SqlitePool};

use crate::{models, window_egui};

pub async fn fetch_data(connection_id: i64, pool: &SqlitePool, cache_pool: &SqlitePool) -> bool {
    use crate::connection::metadata::staging::{
        ColumnMetaStaging, MetadataStaging, TableMetaStaging,
    };

    let mut staging = MetadataStaging::new(connection_id);

    if let Ok(rows) = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(pool)
    .await
    {
        let db_name = "main";
        let staged_db = staging.add_database(db_name);

        for row in rows {
            if let Ok(table_name) = row.try_get::<String, _>(0) {
                let mut staged_table = TableMetaStaging {
                    table_name: table_name.clone(),
                    table_type: "table".to_string(),
                    columns: Vec::new(),
                    indexes: Vec::new(),
                };

                let col_query = format!(
                    "PRAGMA table_info(\"{}\")",
                    table_name.replace('\"', "\"\"")
                );
                if let Ok(col_rows) = sqlx::query(sqlx::AssertSqlSafe(col_query.as_str()))
                    .fetch_all(pool)
                    .await
                {
                    for (idx, col_row) in col_rows.into_iter().enumerate() {
                        if let (Ok(col_name), Ok(col_type)) = (
                            col_row.try_get::<String, _>("name"),
                            col_row.try_get::<String, _>("type"),
                        ) {
                            staged_table.columns.push(ColumnMetaStaging {
                                column_name: col_name,
                                data_type: col_type,
                                ordinal_position: idx as i64,
                            });
                        }
                    }
                }

                staged_db.tables.push(staged_table);
            }
        }
        staging.commit_to_sqlite(cache_pool).await.is_ok()
    } else {
        false
    }
}

// Helper function to convert SQLite rows to Vec<Vec<String>> with proper type checking
pub(crate) fn convert_sqlite_rows_to_table_data(
    rows: Vec<sqlx::sqlite::SqliteRow>,
) -> Vec<Vec<String>> {
    convert_sqlite_rows_ref(&rows)
}

/// Seperti [`convert_sqlite_rows_to_table_data`], dari slice (baris pertama
/// yang dikirim lebih awal saat result set masih dibaca).
pub(crate) fn convert_sqlite_rows_ref(rows: &[sqlx::sqlite::SqliteRow]) -> Vec<Vec<String>> {
    use sqlx::{Column, Row, TypeInfo};

    let mut table_data = Vec::new();

    for row in rows {
        let mut row_data = Vec::new();
        let columns = row.columns();

        for (col_idx, column) in columns.iter().enumerate() {
            let column_name = column.name();
            let type_info = column.type_info();
            let type_name = type_info.name();

            // Convert value based on SQLite type
            let value_str = match type_name {
                // SQLite INTEGER type
                "INTEGER" => {
                    // Try different integer sizes
                    if let Ok(Some(val)) = row.try_get::<Option<i64>, _>(col_idx) {
                        val.to_string()
                    } else if let Ok(None) = row.try_get::<Option<i64>, _>(col_idx) {
                        crate::models::structs::NULL_CELL.to_string()
                    } else if let Ok(Some(val)) = row.try_get::<Option<i32>, _>(col_idx) {
                        val.to_string()
                    } else if let Ok(None) = row.try_get::<Option<i32>, _>(col_idx) {
                        crate::models::structs::NULL_CELL.to_string()
                    } else {
                        // Fallback to string
                        match row.try_get::<Option<String>, _>(col_idx) {
                            Ok(Some(val)) => val,
                            Ok(None) => crate::models::structs::NULL_CELL.to_string(),
                            Err(_) => format!("Error reading INTEGER from column {}", column_name),
                        }
                    }
                }
                // SQLite REAL type
                "REAL" => {
                    if let Ok(Some(val)) = row.try_get::<Option<f64>, _>(col_idx) {
                        val.to_string()
                    } else if let Ok(None) = row.try_get::<Option<f64>, _>(col_idx) {
                        crate::models::structs::NULL_CELL.to_string()
                    } else {
                        // Fallback to string
                        match row.try_get::<Option<String>, _>(col_idx) {
                            Ok(Some(val)) => val,
                            Ok(None) => crate::models::structs::NULL_CELL.to_string(),
                            Err(_) => format!("Error reading REAL from column {}", column_name),
                        }
                    }
                }
                // SQLite TEXT type
                "TEXT" => match row.try_get::<Option<String>, _>(col_idx) {
                    Ok(Some(val)) => val,
                    Ok(None) => crate::models::structs::NULL_CELL.to_string(),
                    Err(_) => format!("Error reading TEXT from column {}", column_name),
                },
                // SQLite BLOB type
                "BLOB" => {
                    match row.try_get::<Option<Vec<u8>>, _>(col_idx) {
                        Ok(Some(val)) => format!("<BLOB {} bytes>", val.len()),
                        Ok(None) => crate::models::structs::NULL_CELL.to_string(),
                        Err(_) => {
                            // Try as string fallback
                            match row.try_get::<Option<String>, _>(col_idx) {
                                Ok(Some(val)) => val,
                                Ok(None) => crate::models::structs::NULL_CELL.to_string(),
                                Err(_) => format!("Error reading BLOB from column {}", column_name),
                            }
                        }
                    }
                }
                // SQLite NUMERIC/DECIMAL (stored as TEXT, INTEGER, or REAL)
                "NUMERIC" | "DECIMAL" => {
                    // Decode sesuai storage class nilai sebenarnya. INTEGER besar
                    // (> 2^53) yang dibaca lewat f64 berubah nilainya, lalu WHERE
                    // simpan grid tidak cocok atau nilai ditulis balik salah.
                    use sqlx::ValueRef;
                    let storage = row
                        .try_get_raw(col_idx)
                        .map(|raw| {
                            if raw.is_null() {
                                "NULL".to_string()
                            } else {
                                raw.type_info().name().to_ascii_uppercase()
                            }
                        })
                        .unwrap_or_default();
                    match storage.as_str() {
                        "NULL" => crate::models::structs::NULL_CELL.to_string(),
                        "INTEGER" => row
                            .try_get::<i64, _>(col_idx)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|_| {
                                format!("Error reading NUMERIC from column {}", column_name)
                            }),
                        "REAL" => row
                            .try_get::<f64, _>(col_idx)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|_| {
                                format!("Error reading NUMERIC from column {}", column_name)
                            }),
                        _ => row.try_get::<String, _>(col_idx).unwrap_or_else(|_| {
                            format!("Error reading NUMERIC from column {}", column_name)
                        }),
                    }
                }
                // Boolean type (stored as INTEGER 0/1)
                "BOOLEAN" => {
                    if let Ok(Some(val)) = row.try_get::<Option<bool>, _>(col_idx) {
                        val.to_string()
                    } else if let Ok(None) = row.try_get::<Option<bool>, _>(col_idx) {
                        crate::models::structs::NULL_CELL.to_string()
                    } else if let Ok(Some(val)) = row.try_get::<Option<i64>, _>(col_idx) {
                        // Convert 0/1 to boolean
                        match val {
                            0 => "false".to_string(),
                            1 => "true".to_string(),
                            _ => val.to_string(),
                        }
                    } else {
                        // Fallback to string
                        match row.try_get::<Option<String>, _>(col_idx) {
                            Ok(Some(val)) => val,
                            Ok(None) => crate::models::structs::NULL_CELL.to_string(),
                            Err(_) => format!("Error reading BOOLEAN from column {}", column_name),
                        }
                    }
                }
                // Date and time types in SQLite (stored as TEXT, REAL, or INTEGER)
                "DATE" | "DATETIME" | "TIMESTAMP" => {
                    // SQLite doesn't have native date types, try string first
                    match row.try_get::<Option<String>, _>(col_idx) {
                        Ok(Some(val)) => val,
                        Ok(None) => crate::models::structs::NULL_CELL.to_string(),
                        Err(_) => {
                            // Try as integer (Unix timestamp)
                            if let Ok(Some(val)) = row.try_get::<Option<i64>, _>(col_idx) {
                                val.to_string()
                            } else {
                                format!("Error reading DATE/TIME from column {}", column_name)
                            }
                        }
                    }
                }
                // Default case: try different types in order of preference
                _ => {
                    // Try string first
                    if let Ok(Some(val)) = row.try_get::<Option<String>, _>(col_idx) {
                        val
                    } else if let Ok(None) = row.try_get::<Option<String>, _>(col_idx) {
                        crate::models::structs::NULL_CELL.to_string()
                    } else if let Ok(Some(val)) = row.try_get::<Option<i64>, _>(col_idx) {
                        val.to_string()
                    } else if let Ok(Some(val)) = row.try_get::<Option<f64>, _>(col_idx) {
                        val.to_string()
                    } else if let Ok(Some(val)) = row.try_get::<Option<bool>, _>(col_idx) {
                        val.to_string()
                    } else {
                        format!("Unsupported type '{}' in column {}", type_name, column_name)
                    }
                }
            };

            row_data.push(value_str);
        }
        table_data.push(row_data);
    }

    table_data
}

pub(crate) fn load_sqlite_structure(
    connection_id: i64,
    _connection: &models::structs::ConnectionConfig,
    node: &mut models::structs::TreeNode,
) {
    // Create basic structure for SQLite
    let mut main_children = Vec::new();

    // Tables folder
    let mut tables_folder =
        models::structs::TreeNode::new("Tables".to_string(), models::enums::NodeType::TablesFolder);
    tables_folder.connection_id = Some(connection_id);
    tables_folder.database_name = Some("main".to_string());
    tables_folder.is_loaded = false;

    // Add a loading indicator
    let loading_node = models::structs::TreeNode::new(
        "Loading tables...".to_string(),
        models::enums::NodeType::Table,
    );
    tables_folder.children.push(loading_node);

    main_children.push(tables_folder);

    // Views folder
    let mut views_folder =
        models::structs::TreeNode::new("Views".to_string(), models::enums::NodeType::ViewsFolder);
    views_folder.connection_id = Some(connection_id);
    views_folder.database_name = Some("main".to_string());
    views_folder.is_loaded = false;
    main_children.push(views_folder);

    node.children = main_children;
}

/// Fetch FK constraints across all user tables via PRAGMA foreign_key_list.
pub(crate) async fn fetch_sqlite_foreign_keys(
    pool: &SqlitePool,
) -> Result<Vec<models::structs::ForeignKey>, sqlx::Error> {
    let tables: Vec<String> = sqlx::query_as::<_, (String,)>(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(n,)| n)
    .collect();

    let mut keys = Vec::new();
    for table in tables {
        let pragma = format!("PRAGMA foreign_key_list('{}')", table.replace('\'', "''"));
        if let Ok(rows) = sqlx::query(sqlx::AssertSqlSafe(pragma.as_str()))
            .fetch_all(pool)
            .await
        {
            for row in rows {
                let referenced_table: String = row.try_get("table").unwrap_or_default();
                let from_col: String = row.try_get("from").unwrap_or_default();
                let to_col: String = row.try_get("to").unwrap_or_default();
                let id: i64 = row.try_get("id").unwrap_or(0);
                keys.push(models::structs::ForeignKey {
                    constraint_name: format!("fk_{}_{}", table, id),
                    table_name: table.clone(),
                    column_name: from_col,
                    referenced_table_name: referenced_table,
                    referenced_column_name: to_col,
                });
            }
        }
    }
    Ok(keys)
}

/// Fetch all columns for every user table: table_name → [kolom + tipe/PK/nullable]
pub(crate) async fn fetch_sqlite_columns(
    pool: &SqlitePool,
) -> Result<std::collections::HashMap<String, Vec<models::structs::DiagramColumn>>, sqlx::Error> {
    let tables: Vec<String> = sqlx::query_as::<_, (String,)>(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(n,)| n)
    .collect();

    let mut map: std::collections::HashMap<String, Vec<models::structs::DiagramColumn>> =
        std::collections::HashMap::new();
    for table in tables {
        let pragma = format!("PRAGMA table_info('{}')", table.replace('\'', "''"));
        if let Ok(rows) = sqlx::query(sqlx::AssertSqlSafe(pragma.as_str()))
            .fetch_all(pool)
            .await
        {
            for row in rows {
                // `pk` bernilai posisi kolom di primary key (0 = bukan PK).
                let pk: i64 = row.try_get("pk").unwrap_or(0);
                let notnull: i64 = row.try_get("notnull").unwrap_or(0);
                map.entry(table.clone())
                    .or_default()
                    .push(models::structs::DiagramColumn {
                        name: row.try_get("name").unwrap_or_default(),
                        type_name: row.try_get("type").unwrap_or_default(),
                        is_pk: pk > 0,
                        nullable: Some(notnull == 0 && pk == 0),
                    });
            }
        }
    }
    Ok(map)
}

pub(crate) fn fetch_tables_from_sqlite_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    table_type: &str,
) -> Option<Vec<String>> {
    // Runtime aplikasi yang berumur panjang: pool yang dibuat lalu di-cache di
    // dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();

    rt.block_on(async {
        // Get or create connection pool
        let pool =
            crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id)
                .await?;

        match pool {
            models::enums::DatabasePool::SQLite(sqlite_pool) => {
                list_sqlite_tables(&sqlite_pool, table_type).await
            }
            _ => {
                debug!("Wrong pool type for SQLite connection");
                None
            }
        }
    })
}

/// Daftar tabel / view SQLite lewat pool yang sudah ada. Aman dipanggil dari
/// task async (tanpa runtime baru).
pub(crate) async fn list_sqlite_tables(
    sqlite_pool: &SqlitePool,
    table_type: &str,
) -> Option<Vec<String>> {
    let query = match table_type {
        "table" => "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        "view" => "SELECT name FROM sqlite_master WHERE type='view'",
        _ => {
            debug!("Unsupported table type for SQLite: {}", table_type);
            return None;
        }
    };

    match sqlx::query_as::<_, (String,)>(query)
        .fetch_all(sqlite_pool)
        .await
    {
        Ok(rows) => Some(rows.into_iter().map(|(name,)| name).collect()),
        Err(e) => {
            debug!("Error querying SQLite {} from database: {}", table_type, e);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn numeric_columns_keep_exact_values() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query("CREATE TABLE t (n NUMERIC)")
            .execute(&pool)
            .await
            .unwrap();
        // INTEGER di atas 2^53 dulu dibaca lewat f64 dan berubah nilainya;
        // teks non-angka tetap TEXT.
        for v in ["9007199254740993", "'n/a'", "1.5", "NULL"] {
            sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO t VALUES ({v})")))
                .execute(&pool)
                .await
                .unwrap();
        }
        let rows = sqlx::query("SELECT n FROM t")
            .fetch_all(&pool)
            .await
            .unwrap();
        let data = convert_sqlite_rows_to_table_data(rows);
        let values: Vec<&str> = data.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(values[0], "9007199254740993");
        assert_eq!(values[1], "n/a");
        assert_eq!(values[2], "1.5");
        assert_eq!(values[3], crate::models::structs::NULL_CELL);
    }
}
