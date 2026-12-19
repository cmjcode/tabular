use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row, SqlitePool};

use crate::{models, window_egui};

// Daftar objek PostgreSQL mencakup semua schema pengguna, bukan hanya `public`.
// Nama objek di `public` ditulis polos, di schema lain `schema.nama` (konvensi
// yang sama dengan `data_transfer::catalog`); downstream memecahnya lewat
// `split_once('.')` / `schema_objects::sql::split_qualified`.

/// Ekspresi SQL nama tampilan dari information_schema (`table_schema`, `table_name`).
const PG_INFO_SCHEMA_NAME: &str = "CASE WHEN table_schema = 'public' THEN table_name \
     ELSE table_schema || '.' || table_name END";
/// Filter schema pengguna pada information_schema (tanpa schema sistem/toast/temp).
const PG_INFO_SCHEMA_USER: &str = "table_schema NOT IN ('pg_catalog', 'information_schema') \
     AND table_schema NOT LIKE 'pg\\_toast%' AND table_schema NOT LIKE 'pg\\_temp\\_%'";

/// SQL daftar tabel (`table`) atau view (`view`) PostgreSQL, semua schema pengguna.
pub(crate) fn pg_object_list_sql(table_type: &str) -> Option<String> {
    let (source, kind) = match table_type {
        "table" => (
            "information_schema.tables",
            " AND table_type = 'BASE TABLE'",
        ),
        "view" => ("information_schema.views", ""),
        _ => return None,
    };
    Some(format!(
        "SELECT {PG_INFO_SCHEMA_NAME} FROM {source} WHERE {PG_INFO_SCHEMA_USER}{kind} ORDER BY 1"
    ))
}

/// SQL kolom semua tabel/view schema pengguna untuk cache metadata:
/// (nama tampilan, kolom, tipe, posisi).
fn pg_all_columns_sql() -> String {
    format!(
        "SELECT {PG_INFO_SCHEMA_NAME}, column_name, data_type, ordinal_position \
         FROM information_schema.columns WHERE {PG_INFO_SCHEMA_USER} \
         ORDER BY 1, ordinal_position"
    )
}

pub(crate) async fn fetch_postgres_data(
    connection_id: i64,
    pool: &PgPool,
    cache_pool: &SqlitePool,
) -> bool {
    use crate::connection::metadata::staging::{
        ColumnMetaStaging, MetadataStaging, TableMetaStaging,
    };

    let mut staging = MetadataStaging::new(connection_id);

    // 1) Cache database names
    let db_rows = match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        sqlx::query("SELECT datname FROM pg_database WHERE datistemplate = false").fetch_all(pool),
    )
    .await
    .map_err(|_| sqlx::Error::PoolTimedOut)
    .and_then(|r| r)
    {
        Ok(r) => r,
        Err(_) => return false,
    };

    for row in db_rows {
        if let Ok(db_name) = row.try_get::<String, _>(0) {
            staging.add_database(&db_name);
        }
    }

    // 2) Cache tables/views for the CURRENT database only
    let current_db: Option<String> = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        sqlx::query_scalar("SELECT current_database()").fetch_one(pool),
    )
    .await
    .ok()
    .and_then(|r| r.ok());

    if let Some(db_name) = current_db {
        let staged_db = staging.add_database(&db_name);

        // Pre-fetch all columns for public schema in one batch query to eliminate N+1 latency
        let mut columns_by_table: std::collections::HashMap<String, Vec<ColumnMetaStaging>> =
            std::collections::HashMap::new();

        if let Ok(col_rows) = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            sqlx::query(sqlx::AssertSqlSafe(pg_all_columns_sql())).fetch_all(pool),
        )
        .await
        .map_err(|_| sqlx::Error::PoolTimedOut)
        .and_then(|r| r)
        {
            for col_row in col_rows {
                if let (Ok(tbl_name), Ok(col_name), Ok(col_type), Ok(ordinal_pos)) = (
                    col_row.try_get::<String, _>(0),
                    col_row.try_get::<String, _>(1),
                    col_row.try_get::<String, _>(2),
                    col_row.try_get::<i32, _>(3),
                ) {
                    columns_by_table
                        .entry(tbl_name)
                        .or_default()
                        .push(ColumnMetaStaging {
                            column_name: col_name,
                            data_type: col_type,
                            ordinal_position: ordinal_pos as i64,
                        });
                }
            }
        }

        // Tables (public)
        if let Ok(table_rows) = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            sqlx::query(sqlx::AssertSqlSafe(
                pg_object_list_sql("table").unwrap_or_default(),
            ))
            .fetch_all(pool),
        )
        .await
        .map_err(|_| sqlx::Error::PoolTimedOut)
        .and_then(|r| r)
        {
            for table_row in table_rows {
                if let Ok(table_name) = table_row.try_get::<String, _>(0) {
                    let staged_table = TableMetaStaging {
                        columns: columns_by_table.remove(&table_name).unwrap_or_default(),
                        indexes: Vec::new(),
                        table_name,
                        table_type: "table".to_string(),
                    };

                    staged_db.tables.push(staged_table);
                }
            }
        }

        // Views (public)
        if let Ok(view_rows) = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            sqlx::query(sqlx::AssertSqlSafe(
                pg_object_list_sql("view").unwrap_or_default(),
            ))
            .fetch_all(pool),
        )
        .await
        .map_err(|_| sqlx::Error::PoolTimedOut)
        .and_then(|r| r)
        {
            for view_row in view_rows {
                if let Ok(view_name) = view_row.try_get::<String, _>(0) {
                    staged_db.tables.push(TableMetaStaging {
                        columns: columns_by_table.remove(&view_name).unwrap_or_default(),
                        indexes: Vec::new(),
                        table_name: view_name,
                        table_type: "view".to_string(),
                    });
                }
            }
        }
    }

    staging.commit_to_sqlite(cache_pool).await.is_ok()
}

pub(crate) fn load_postgresql_structure(
    connection_id: i64,
    connection: &models::structs::ConnectionConfig,
    node: &mut models::structs::TreeNode,
) {
    // Create basic structure for PostgreSQL
    let mut main_children = Vec::new();

    // Databases folder
    let mut databases_folder = models::structs::TreeNode::new(
        "Databases".to_string(),
        models::enums::NodeType::DatabasesFolder,
    );
    databases_folder.connection_id = Some(connection_id);
    databases_folder.is_loaded = false;

    // Add a loading indicator
    let loading_node = models::structs::TreeNode::new(
        "Loading databases...".to_string(),
        models::enums::NodeType::Database,
    );
    databases_folder.children.push(loading_node);

    main_children.push(databases_folder);

    // DBA Views folder similar to other drivers
    let mut dba_folder = models::structs::TreeNode::new(
        "DBA Views".to_string(),
        models::enums::NodeType::DBAViewsFolder,
    );
    dba_folder.connection_id = Some(connection_id);

    let mut dba_children = Vec::new();

    for (name, node_type, query) in
        crate::sidebar_database::get_default_dba_views(&models::enums::DatabaseType::PostgreSQL)
    {
        let mut dba_node = models::structs::TreeNode::new(name.to_string(), node_type);
        dba_node.connection_id = Some(connection_id);
        dba_node.is_loaded = false;
        dba_node.query = Some(query.to_string());
        dba_children.push(dba_node);
    }

    // Render Custom Views
    log::debug!(
        "Rendering custom views for connection {}: found {}",
        connection_id,
        connection.custom_views.len()
    );
    for view in connection.custom_views.iter() {
        log::debug!("Adding custom view node: {}", view.name);
        let mut view_node =
            models::structs::TreeNode::new(view.name.clone(), models::enums::NodeType::CustomView);
        view_node.connection_id = Some(connection_id);
        // Store index in generic_id or similar if needed, or just use name for query lookup
        view_node.query = Some(view.query.clone());
        view_node.is_loaded = true;
        dba_children.push(view_node);
    }

    dba_folder.children = dba_children;
    main_children.push(dba_folder);

    node.children = main_children;
}

/// Fetch all FK constraints across all non-system schemas.
pub(crate) async fn fetch_postgres_foreign_keys(
    pool: &PgPool,
) -> Result<Vec<models::structs::ForeignKey>, sqlx::Error> {
    let query = r#"
        SELECT
            tc.constraint_name,
            kcu.table_name,
            kcu.column_name,
            ccu.table_name  AS referenced_table_name,
            ccu.column_name AS referenced_column_name
        FROM information_schema.table_constraints AS tc
        JOIN information_schema.key_column_usage AS kcu
            ON tc.constraint_name = kcu.constraint_name
           AND tc.table_schema   = kcu.table_schema
        JOIN information_schema.constraint_column_usage AS ccu
            ON ccu.constraint_name = tc.constraint_name
           AND ccu.table_schema    = tc.table_schema
        WHERE tc.constraint_type = 'FOREIGN KEY'
          AND tc.table_schema NOT IN ('pg_catalog','information_schema')
        ORDER BY kcu.table_name, kcu.column_name
    "#;

    let rows = sqlx::query(query).fetch_all(pool).await?;
    let mut keys = Vec::new();
    for row in rows {
        keys.push(models::structs::ForeignKey {
            constraint_name: row
                .try_get::<String, _>("constraint_name")
                .unwrap_or_default(),
            table_name: row.try_get::<String, _>("table_name").unwrap_or_default(),
            column_name: row.try_get::<String, _>("column_name").unwrap_or_default(),
            referenced_table_name: row
                .try_get::<String, _>("referenced_table_name")
                .unwrap_or_default(),
            referenced_column_name: row
                .try_get::<String, _>("referenced_column_name")
                .unwrap_or_default(),
        });
    }
    Ok(keys)
}

/// Fetch all columns for every user table: table_name → [kolom + tipe/PK/nullable]
pub(crate) async fn fetch_postgres_columns(
    pool: &PgPool,
) -> Result<std::collections::HashMap<String, Vec<models::structs::DiagramColumn>>, sqlx::Error> {
    let query = r#"
        SELECT c.table_name::text AS table_name,
               c.column_name::text AS column_name,
               c.udt_name::text AS type_name,
               (c.is_nullable = 'YES') AS nullable,
               EXISTS (
                   SELECT 1
                   FROM information_schema.table_constraints tc
                   JOIN information_schema.key_column_usage k
                     ON k.constraint_name = tc.constraint_name
                    AND k.table_schema = tc.table_schema
                    AND k.table_name = tc.table_name
                   WHERE tc.constraint_type = 'PRIMARY KEY'
                     AND tc.table_schema = c.table_schema
                     AND tc.table_name = c.table_name
                     AND k.column_name = c.column_name
               ) AS is_pk
        FROM information_schema.columns c
        WHERE c.table_schema NOT IN ('pg_catalog','information_schema')
        ORDER BY c.table_name, c.ordinal_position
    "#;
    let rows = sqlx::query(query).fetch_all(pool).await?;
    let mut map: std::collections::HashMap<String, Vec<models::structs::DiagramColumn>> =
        std::collections::HashMap::new();
    for row in rows {
        let tbl: String = row.try_get("table_name").unwrap_or_default();
        map.entry(tbl)
            .or_default()
            .push(models::structs::DiagramColumn {
                name: row.try_get("column_name").unwrap_or_default(),
                type_name: row.try_get("type_name").unwrap_or_default(),
                nullable: Some(row.try_get("nullable").unwrap_or(true)),
                is_pk: row.try_get("is_pk").unwrap_or(false),
            });
    }
    Ok(map)
}

// Fetch tables/views from a PostgreSQL database (schema: public)
pub(crate) fn fetch_tables_from_postgres_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<String>> {
    // Runtime aplikasi yang berumur panjang: pool yang dibuat lalu di-cache di
    // dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();
    let conn = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))?
        .clone();
    rt.block_on(list_postgres_tables(&conn, database_name, table_type))
}

/// Daftar tabel / view semua schema pengguna satu database PostgreSQL. Memakai
/// koneksi sekali pakai ke database tersebut karena pool koneksi utama terikat
/// ke database default. Aman dipanggil dari task async.
pub(crate) async fn list_postgres_tables(
    conn: &models::structs::ConnectionConfig,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<String>> {
    let sql = pg_object_list_sql(table_type)?;
    // Helper bersama: lewat tunnel SSH bila aktif, opsi SSL sama dengan pool
    // utama, dan kredensial tidak disisipkan mentah ke URL.
    let pool = match crate::connection::pool::connect_postgres_once(
        conn,
        database_name,
        std::time::Duration::from_secs(10),
    )
    .await
    {
        Ok(pool) => pool,
        Err(e) => {
            log::warn!("[DRIVER-PG] Cannot list {}s: {}", table_type, e);
            return None;
        }
    };

    let rows = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        sqlx::query_as::<_, (String,)>(sqlx::AssertSqlSafe(sql)).fetch_all(&pool),
    )
    .await;
    pool.close().await;
    match rows {
        Ok(Ok(rows)) => Some(rows.into_iter().map(|(n,)| n).collect()),
        Ok(Err(e)) => {
            log::warn!(
                "[DRIVER-PG] Listing {}s of database '{}' failed: {}",
                table_type,
                database_name,
                e
            );
            None
        }
        Err(_) => {
            log::warn!(
                "[DRIVER-PG] Listing {}s of database '{}' timed out",
                table_type,
                database_name
            );
            None
        }
    }
}

pub(crate) fn fetch_tables_with_comments_from_postgres_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<(String, Option<String>)>> {
    // Runtime aplikasi yang berumur panjang: pool yang dibuat lalu di-cache di
    // dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();
    let conn = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))?
        .clone();
    rt.block_on(list_postgres_tables_with_comments(
        &conn,
        database_name,
        table_type,
    ))
}

pub(crate) async fn list_postgres_tables_with_comments(
    conn: &models::structs::ConnectionConfig,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<(String, Option<String>)>> {
    if table_type == "table" {
        let sql = "SELECT CASE WHEN n.nspname = 'public' THEN c.relname \
                          ELSE n.nspname || '.' || c.relname END, \
                          COALESCE(pg_catalog.obj_description(c.oid, 'pg_class'), '') \
                   FROM pg_catalog.pg_class c \
                   JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                   WHERE c.relkind IN ('r', 'p') \
                     AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
                     AND n.nspname NOT LIKE 'pg\\_toast%' AND n.nspname NOT LIKE 'pg\\_temp\\_%' \
                   ORDER BY 1";
        let pool = match crate::connection::pool::connect_postgres_once(
            conn,
            database_name,
            std::time::Duration::from_secs(10),
        )
        .await
        {
            Ok(pool) => pool,
            Err(e) => {
                log::warn!("[DRIVER-PG] Cannot list tables with comments: {}", e);
                return None;
            }
        };
        let rows = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            sqlx::query_as::<_, (String, String)>(sql).fetch_all(&pool),
        )
        .await;
        // Tutup pool di semua cabang (versi lama membocorkannya saat error).
        pool.close().await;
        let rows = match rows {
            Ok(Ok(rows)) => rows,
            Ok(Err(e)) => {
                log::warn!(
                    "[DRIVER-PG] Listing tables with comments of database '{}' failed: {}",
                    database_name,
                    e
                );
                return None;
            }
            Err(_) => {
                log::warn!(
                    "[DRIVER-PG] Listing tables with comments of database '{}' timed out",
                    database_name
                );
                return None;
            }
        };

        Some(
            rows.into_iter()
                .map(|(name, comment)| {
                    let c = if comment.trim().is_empty() {
                        None
                    } else {
                        Some(comment)
                    };
                    (name, c)
                })
                .collect(),
        )
    } else {
        let list = list_postgres_tables(conn, database_name, table_type).await?;
        Some(list.into_iter().map(|n| (n, None)).collect())
    }
}

/// Literal array PostgreSQL (`{a,"b c",NULL}`) yang bisa ditulis balik apa adanya:
/// elemen NULL menjadi `NULL` (bukan sentinel sel), elemen yang mengandung
/// karakter khusus dikutip dan di-escape.
pub(crate) fn pg_array_literal(items: &[Option<String>]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|item| match item {
            None => "NULL".to_string(),
            Some(text) => {
                let needs_quotes = text.is_empty()
                    || text.eq_ignore_ascii_case("null")
                    || text
                        .chars()
                        .any(|c| matches!(c, ',' | '{' | '}' | '"' | '\\') || c.is_whitespace());
                if needs_quotes {
                    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
                } else {
                    text.clone()
                }
            }
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// Mengubah satu nilai PostgreSQL menjadi teks tampilan.
///
/// sqlx mengecek kompatibilitas tipe secara ketat (kolom `INT4` tidak bisa dibaca
/// sebagai `i64`, `NUMERIC` tidak bisa sebagai `String`), jadi setiap keluarga tipe
/// di-decode dengan tipe Rust yang sesuai. Tipe yang tidak dikenal memakai byte
/// mentah dari protokol.
fn pg_value_to_string(row: &sqlx::postgres::PgRow, idx: usize) -> String {
    use sqlx::{Column, TypeInfo, ValueRef};

    fn show<T: ToString>(v: Result<Option<T>, sqlx::Error>) -> Option<String> {
        v.ok().map(|o| {
            o.map(|x| x.to_string())
                .unwrap_or_else(|| crate::models::structs::NULL_CELL.to_string())
        })
    }
    fn show_array<T: ToString>(v: Result<Option<Vec<Option<T>>>, sqlx::Error>) -> Option<String> {
        v.ok().map(|o| match o {
            None => crate::models::structs::NULL_CELL.to_string(),
            Some(items) => pg_array_literal(
                items
                    .iter()
                    .map(|i| i.as_ref().map(|x| x.to_string()))
                    .collect::<Vec<_>>()
                    .as_slice(),
            ),
        })
    }

    match row.try_get_raw(idx) {
        Ok(raw) if raw.is_null() => return crate::models::structs::NULL_CELL.to_string(),
        Err(e) => return format!("[error: {}]", e),
        Ok(_) => {}
    }

    let type_name = row.columns()[idx].type_info().name().to_ascii_uppercase();
    let decoded = match type_name.as_str() {
        "BOOL" => show(row.try_get::<Option<bool>, _>(idx)),
        "INT2" | "SMALLINT" | "SMALLSERIAL" => show(row.try_get::<Option<i16>, _>(idx)),
        "INT4" | "INT" | "SERIAL" => show(row.try_get::<Option<i32>, _>(idx)),
        "INT8" | "BIGINT" | "BIGSERIAL" => show(row.try_get::<Option<i64>, _>(idx)),
        "OID" => show(
            row.try_get::<Option<sqlx::postgres::types::Oid>, _>(idx)
                .map(|o| o.map(|v| v.0)),
        ),
        "FLOAT4" | "REAL" => show(row.try_get::<Option<f32>, _>(idx)),
        "FLOAT8" | "DOUBLE PRECISION" => show(row.try_get::<Option<f64>, _>(idx)),
        "NUMERIC" => show(row.try_get::<Option<rust_decimal::Decimal>, _>(idx)),
        "TIMESTAMP" => show(row.try_get::<Option<chrono::NaiveDateTime>, _>(idx)),
        "TIMESTAMPTZ" => show(row.try_get::<Option<chrono::DateTime<chrono::Utc>>, _>(idx)),
        "DATE" => show(row.try_get::<Option<chrono::NaiveDate>, _>(idx)),
        "TIME" => show(row.try_get::<Option<chrono::NaiveTime>, _>(idx)),
        "JSON" | "JSONB" => show(row.try_get::<Option<sqlx::types::JsonValue>, _>(idx)),
        "BYTEA" => row
            .try_get::<Option<Vec<u8>>, _>(idx)
            .ok()
            .map(|o| match o {
                None => crate::models::structs::NULL_CELL.to_string(),
                Some(b) => format!("\\x{}", hex::encode(b)),
            }),
        "UUID" => row.try_get_raw(idx).ok().and_then(|raw| {
            let bytes = raw.as_bytes().ok()?;
            (bytes.len() == 16).then(|| {
                let h = hex::encode(bytes);
                format!(
                    "{}-{}-{}-{}-{}",
                    &h[0..8],
                    &h[8..12],
                    &h[12..16],
                    &h[16..20],
                    &h[20..32]
                )
            })
        }),
        "INT2[]" => show_array(row.try_get::<Option<Vec<Option<i16>>>, _>(idx)),
        "INT4[]" => show_array(row.try_get::<Option<Vec<Option<i32>>>, _>(idx)),
        "INT8[]" => show_array(row.try_get::<Option<Vec<Option<i64>>>, _>(idx)),
        "FLOAT8[]" => show_array(row.try_get::<Option<Vec<Option<f64>>>, _>(idx)),
        "BOOL[]" => show_array(row.try_get::<Option<Vec<Option<bool>>>, _>(idx)),
        "TEXT[]" | "VARCHAR[]" | "NAME[]" | "BPCHAR[]" => {
            show_array(row.try_get::<Option<Vec<Option<String>>>, _>(idx))
        }
        _ => None,
    };
    if let Some(text) = decoded {
        return text;
    }

    // Tipe mirip teks (TEXT, VARCHAR, NAME, CITEXT, enum, …) di-decode sebagai String.
    if let Ok(v) = row.try_get_unchecked::<Option<String>, _>(idx)
        && let Some(s) = v
    {
        return s;
    }
    match row
        .try_get_raw(idx)
        .ok()
        .and_then(|raw| raw.as_bytes().ok())
    {
        Some(bytes) => match std::str::from_utf8(bytes) {
            Ok(s) if s.chars().all(|c| !c.is_control() || c.is_whitespace()) => s.to_string(),
            _ => format!("\\x{}", hex::encode(bytes)),
        },
        None => format!("[unsupported {}]", type_name),
    }
}

/// Mengubah baris PostgreSQL menjadi string tampilan, dengan men-decode setiap
/// kolom memakai tipe aslinya (lihat [`pg_value_to_string`]).
pub(crate) fn convert_postgres_rows_to_table_data(
    rows: Vec<sqlx::postgres::PgRow>,
) -> Vec<Vec<String>> {
    convert_postgres_rows_ref(&rows)
}

/// Seperti [`convert_postgres_rows_to_table_data`], dari slice.
pub(crate) fn convert_postgres_rows_ref(rows: &[sqlx::postgres::PgRow]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| {
            (0..row.len())
                .map(|idx| pg_value_to_string(row, idx))
                .collect()
        })
        .collect()
}

/// Drop a PostgreSQL database by connecting to a maintenance database (postgres or template1),
/// terminating existing connections to the target database, and executing DROP DATABASE.
pub async fn drop_database(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
) -> Result<(), String> {
    use sqlx::postgres::PgConnectOptions;

    let (target_host, target_port) =
        match crate::connection::pool::resolve_connection_target_async(connection).await {
            Ok(t) => t,
            Err(e) => return Err(format!("Cannot resolve target host: {}", e)),
        };
    let port_num = target_port.parse::<u16>().unwrap_or(5432);

    // Never connect to the database being dropped
    let conn_db = if database_name.eq_ignore_ascii_case("postgres") {
        "template1"
    } else {
        "postgres"
    };

    let mut connect_opts = PgConnectOptions::new()
        .host(&target_host)
        .port(port_num)
        .username(&connection.username)
        .password(&connection.password)
        .database(conn_db);

    if connection.ssl_enabled {
        let ssl_mode = if !connection.ssl_verify_server {
            sqlx::postgres::PgSslMode::Require
        } else if !connection.ssl_ca_cert.trim().is_empty() {
            sqlx::postgres::PgSslMode::VerifyCa
        } else {
            sqlx::postgres::PgSslMode::Require
        };
        connect_opts = connect_opts.ssl_mode(ssl_mode);

        if !connection.ssl_ca_cert.trim().is_empty() {
            connect_opts = connect_opts.ssl_root_cert(connection.ssl_ca_cert.trim());
        }
        if !connection.ssl_client_cert.trim().is_empty() {
            connect_opts = connect_opts.ssl_client_cert(connection.ssl_client_cert.trim());
        }
        if !connection.ssl_client_key.trim().is_empty() {
            connect_opts = connect_opts.ssl_client_key(connection.ssl_client_key.trim());
        }
    } else {
        connect_opts = connect_opts.ssl_mode(sqlx::postgres::PgSslMode::Prefer);
    }

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .connect_with(connect_opts)
        .await
        .map_err(|e| {
            format!(
                "PostgreSQL connect failed (to maintenance db '{}'): {}",
                conn_db, e
            )
        })?;

    // Terminate existing connections to target database
    let term_query = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()";
    let _ = sqlx::query(term_query)
        .bind(database_name)
        .execute(&pool)
        .await;

    // Drop database with FORCE (PG 13+)
    let safe_name = database_name.replace('"', "\"\"");
    let drop_query_force = format!("DROP DATABASE IF EXISTS \"{}\" WITH (FORCE);", safe_name);
    let res = sqlx::query(sqlx::AssertSqlSafe(drop_query_force.as_str()))
        .execute(&pool)
        .await;

    match res {
        Ok(_) => Ok(()),
        Err(err) => {
            let err_msg = err.to_string();
            // Fallback for PostgreSQL < 13
            if err_msg.to_lowercase().contains("syntax error") || err_msg.contains("42601") {
                let drop_query = format!("DROP DATABASE IF EXISTS \"{}\";", safe_name);
                sqlx::query(sqlx::AssertSqlSafe(drop_query.as_str()))
                    .execute(&pool)
                    .await
                    .map(|_| ())
                    .map_err(|e| format!("PostgreSQL drop database error: {}", e))
            } else {
                Err(format!("PostgreSQL drop database error: {}", err))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pg_array_literal_writes_null_and_quotes_special_elements() {
        let items = vec![
            Some("1".to_string()),
            None,
            Some("a,b".to_string()),
            Some("say \"hi\"".to_string()),
            Some("NULL".to_string()),
            Some(String::new()),
        ];
        assert_eq!(
            pg_array_literal(&items),
            r#"{1,NULL,"a,b","say \"hi\"","NULL",""}"#
        );
        assert!(!pg_array_literal(&items).contains('\0'));
    }
}
