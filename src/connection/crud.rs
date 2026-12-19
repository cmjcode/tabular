use crate::{models, modules, window_egui};
use log::{debug, warn};
use mongodb::Client as MongoClient;
use redis::Client;
use sqlx::{
    SqlitePool, mysql::MySqlPoolOptions, postgres::PgPoolOptions, sqlite::SqlitePoolOptions,
};
use std::sync::Arc;

use super::metadata::fetch_and_cache_all_data;
use super::pool::{create_database_pool, resolve_connection_target};

pub(crate) fn update_connection_in_database(
    tabular: &mut window_egui::Tabular,
    connection: &models::structs::ConnectionConfig,
) -> bool {
    if let Some(ref pool) = tabular.db_pool {
        if let Some(id) = connection.id {
            let pool_clone = pool.clone();
            let connection = connection.clone();
            let with_options = connection.clone();
            // Runtime aplikasi; tidak membuat runtime baru di setiap simpan.
            let rt = tabular.get_runtime();
            // Bandingkan dengan konfigurasi yang masih ada di memori (belum
            // dimuat ulang): ganti nama/folder saja tidak perlu memutus pool.
            let endpoint_changed = tabular
                .connections
                .iter()
                .find(|c| c.id == Some(id))
                .is_none_or(|previous| connection_endpoint_changed(previous, &with_options));

            // Externalize credentials to the secret store; columns get the
            // sentinel (or plaintext when no backend is available).
            let password_stored = crate::secrets::store_or_keep(
                &crate::secrets::connection_secret_name(id, "password"),
                &connection.password,
            );
            let ssh_key_stored = crate::secrets::store_or_keep(
                &crate::secrets::connection_secret_name(id, "ssh_private_key"),
                &connection.ssh_private_key,
            );
            let ssh_password_stored = crate::secrets::store_or_keep(
                &crate::secrets::connection_secret_name(id, "ssh_password"),
                &connection.ssh_password,
            );

            let result = rt.block_on(async {
                sqlx::query(
                    "UPDATE connections SET name = ?, host = ?, port = ?, username = ?, password = ?, database_name = ?, connection_type = ?, folder = ?, ssh_enabled = ?, ssh_host = ?, ssh_port = ?, ssh_username = ?, ssh_auth_method = ?, ssh_private_key = ?, ssh_password = ?, ssh_accept_unknown_host_keys = ?, ssh_jump_host = ?, ssl_enabled = ?, ssl_ca_cert = ?, ssl_client_cert = ?, ssl_client_key = ?, ssl_key_passphrase = ?, ssl_verify_server = ? WHERE id = ?"
                )
                .bind(connection.name)
                .bind(connection.host)
                .bind(connection.port)
                .bind(connection.username)
                .bind(password_stored)
                .bind(connection.database)
                .bind(connection.connection_type.as_db_str().into_owned())
                .bind(connection.folder)
                .bind(if connection.ssh_enabled { 1 } else { 0 })
                .bind(connection.ssh_host)
                .bind(connection.ssh_port)
                .bind(connection.ssh_username)
                .bind(connection.ssh_auth_method.as_db_value())
                .bind(ssh_key_stored)
                .bind(ssh_password_stored)
                .bind(if connection.ssh_accept_unknown_host_keys { 1 } else { 0 })
                .bind(connection.ssh_jump_host)
                .bind(if connection.ssl_enabled { 1 } else { 0 })
                .bind(connection.ssl_ca_cert)
                .bind(connection.ssl_client_cert)
                .bind(connection.ssl_client_key)
                .bind(connection.ssl_key_passphrase)
                .bind(if connection.ssl_verify_server { 1 } else { 0 })
                .bind(id)
                .execute(pool_clone.as_ref())
                .await
            });

            match &result {
                Ok(query_result) => {
                    debug!(
                        "Update successful: {} rows affected",
                        query_result.rows_affected()
                    );
                    if let Err(e) = rt.block_on(crate::driver_api::connect::save_plugin_options(
                        pool_clone.as_ref(),
                        &with_options,
                        id,
                    )) {
                        warn!("[DRIVER-PLUGIN] Failed to save plugin options: {e}");
                    }
                }
                Err(e) => {
                    log::error!("[CONN] failed to update connection {id}: {e}");
                    tabular.toasts.error(format!(
                        "Could not update connection \"{}\": {e}",
                        with_options.name
                    ));
                }
            }

            if result.is_ok() && endpoint_changed {
                // Pool lama dibangun dari host/kredensial/SSL sebelum diedit.
                // Buang (cache lokal, cache bersama, tunnel) supaya pemakaian
                // berikutnya konek dengan pengaturan baru. Tunnel SSH lama
                // ikut dimatikan di sini.
                super::pool::cleanup_connection_pool(tabular, id);
                // Daftar database/tabel lama berasal dari pengaturan sebelumnya
                // (bisa juga daftar dari percobaan yang gagal): muat ulang.
                rt.block_on(clear_connection_cache_sqlite(id, pool_clone.as_ref()));
                tabular.database_cache.remove(&id);
                tabular.database_cache_time.remove(&id);
            }

            result.is_ok()
        } else {
            log::error!(
                "[CONN] cannot update connection '{}': no ID",
                connection.name
            );
            tabular
                .toasts
                .error("Could not update connection: it has no saved ID.");
            false
        }
    } else {
        log::error!("[CONN] cannot update connection: local database not open");
        tabular.toasts.error(format!(
            "Could not update connection \"{}\": the local database is not available.",
            connection.name
        ));
        false
    }
}

/// True jika perubahan konfigurasi membuat pool yang sudah ada tidak valid lagi
/// (alamat, kredensial, database, SSH, SSL, atau opsi plugin).
fn connection_endpoint_changed(
    previous: &models::structs::ConnectionConfig,
    updated: &models::structs::ConnectionConfig,
) -> bool {
    previous.connection_type != updated.connection_type
        || previous.host != updated.host
        || previous.port != updated.port
        || previous.username != updated.username
        || previous.password != updated.password
        || previous.database != updated.database
        || previous.ssh_enabled != updated.ssh_enabled
        || previous.ssh_host != updated.ssh_host
        || previous.ssh_port != updated.ssh_port
        || previous.ssh_username != updated.ssh_username
        || previous.ssh_auth_method.as_db_value() != updated.ssh_auth_method.as_db_value()
        || previous.ssh_private_key != updated.ssh_private_key
        || previous.ssh_password != updated.ssh_password
        || previous.ssh_accept_unknown_host_keys != updated.ssh_accept_unknown_host_keys
        || previous.ssh_jump_host != updated.ssh_jump_host
        || previous.ssl_enabled != updated.ssl_enabled
        || previous.ssl_ca_cert != updated.ssl_ca_cert
        || previous.ssl_client_cert != updated.ssl_client_cert
        || previous.ssl_client_key != updated.ssl_client_key
        || previous.ssl_key_passphrase != updated.ssl_key_passphrase
        || previous.ssl_verify_server != updated.ssl_verify_server
        || previous.plugin_options != updated.plugin_options
}

/// Gagal menghapus baris cache metadata: tree bisa menampilkan objek basi,
/// sehingga refresh tampak tidak bekerja. Dicatat ke log dan ditampilkan sekali.
pub(crate) fn note_cache_clear_failure(table: &str, connection_id: i64, error: &sqlx::Error) {
    warn!("[CACHE] failed to clear {table} for connection {connection_id}: {error}");
    crate::persist_notice::report(
        "cache-clear",
        crate::persist_notice::Level::Warning,
        format!(
            "Part of the metadata cache could not be cleared ({table}: {error}). The sidebar may show outdated tables until you refresh again."
        ),
    );
}

pub(crate) fn remove_connection(tabular: &mut window_egui::Tabular, connection_id: i64) {
    if let Some(ref pool) = tabular.db_pool {
        let pool_clone = pool.clone();
        let rt = tabular.get_runtime();

        let result: Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error> = rt.block_on(async {
            let mut tx = pool_clone.begin().await?;

            if let Err(e) = sqlx::query("DELETE FROM database_cache WHERE connection_id = ?")
                .bind(connection_id)
                .execute(&mut *tx)
                .await
            {
                crate::connection::note_cache_clear_failure("database_cache", connection_id, &e);
            }

            if let Err(e) = sqlx::query("DELETE FROM table_cache WHERE connection_id = ?")
                .bind(connection_id)
                .execute(&mut *tx)
                .await
            {
                crate::connection::note_cache_clear_failure("table_cache", connection_id, &e);
            }

            if let Err(e) = sqlx::query("DELETE FROM column_cache WHERE connection_id = ?")
                .bind(connection_id)
                .execute(&mut *tx)
                .await
            {
                crate::connection::note_cache_clear_failure("column_cache", connection_id, &e);
            }

            let delete_result = sqlx::query("DELETE FROM connections WHERE id = ?")
                .bind(connection_id)
                .execute(&mut *tx)
                .await?;

            tx.commit().await?;

            Ok(delete_result)
        });

        match result {
            Ok(delete_result) => {
                if delete_result.rows_affected() == 0 {
                    debug!("Warning: No rows were deleted from database!");
                    return;
                }
            }
            Err(e) => {
                debug!("Failed to delete from database: {}", e);
                return;
            }
        }
    }

    crate::secrets::delete_connection_secrets(connection_id);
    if let Some(conn) = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
    {
        crate::driver_api::connect::delete_secret_options(connection_id, &conn.plugin_options);
        tabular.engram_connection("Deleted", conn);
    }

    tabular.connections.retain(|c| c.id != Some(connection_id));
    // Membuang pool di cache lokal DAN cache bersama, membatalkan connect yang
    // masih berjalan, dan mematikan tunnel. Versi lama meninggalkan pool di
    // `shared_connection_pools`, sehingga koneksi yang sudah dihapus tetap hidup.
    super::pool::cleanup_connection_pool(tabular, connection_id);

    crate::sidebar_database::remove_connection_from_tree(tabular, connection_id);

    tabular.needs_refresh = true;
}

pub(crate) fn test_database_connection(
    connection: &models::structs::ConnectionConfig,
) -> (bool, String) {
    let Some(rt) = crate::runtime::shared() else {
        return (false, "Failed to prepare the runtime".to_string());
    };

    rt.block_on(async {
        // The per-driver `acquire_timeout`s cover neither DNS nor the SSH
        // tunnel, so bound the whole test the way a real connect is bounded.
        let probe = async {
            match connection.connection_type {
                models::enums::DatabaseType::MySQL => {
                    let (target_host, target_port) = match resolve_connection_target(connection) {
                        Ok(tuple) => tuple,
                        Err(err) => return (false, err),
                    };
                    // Opsi yang sama dengan pool utama, supaya tes ikut
                    // menguji pengaturan SSL yang akan dipakai sungguhan.
                    let connect_opts = super::pool::mysql_connect_options(
                        connection,
                        &target_host,
                        &target_port,
                        None,
                    );

                    match MySqlPoolOptions::new()
                        .max_connections(1)
                        .acquire_timeout(std::time::Duration::from_secs(5))
                        .connect_with(connect_opts)
                        .await
                    {
                        Ok(pool) => {
                            let outcome = match sqlx::query("SELECT 1").execute(&pool).await {
                                Ok(_) => (true, "MySQL connection successful!".to_string()),
                                Err(e) => (false, format!("MySQL query failed: {}", e)),
                            };
                            pool.close().await;
                            outcome
                        }
                        Err(e) => (false, format!("MySQL connection failed: {}", e)),
                    }
                }
                models::enums::DatabaseType::PostgreSQL => {
                    let (target_host, target_port) = match resolve_connection_target(connection) {
                        Ok(tuple) => tuple,
                        Err(err) => return (false, err),
                    };
                    // Opsi yang sama dengan pool utama: SSL ikut diuji dan
                    // kredensial tidak perlu di-URL-encode.
                    let connect_opts = super::pool::pg_connect_options(
                        connection,
                        &target_host,
                        &target_port,
                        &connection.database,
                    );

                    match PgPoolOptions::new()
                        .max_connections(1)
                        .acquire_timeout(std::time::Duration::from_secs(5))
                        .connect_with(connect_opts)
                        .await
                    {
                        Ok(pool) => {
                            let outcome = match sqlx::query("SELECT 1").execute(&pool).await {
                                Ok(_) => (true, "PostgreSQL connection successful!".to_string()),
                                Err(e) => (false, format!("PostgreSQL query failed: {}", e)),
                            };
                            pool.close().await;
                            outcome
                        }
                        Err(e) => (false, format!("PostgreSQL connection failed: {}", e)),
                    }
                }
                models::enums::DatabaseType::SQLite => {
                    let raw = if connection.database.starts_with("sqlite:") {
                        connection.database.clone()
                    } else if !connection.host.is_empty() && connection.host.starts_with("sqlite:")
                    {
                        connection.host.clone()
                    } else if !connection.host.is_empty() {
                        format!("sqlite:{}", connection.host)
                    } else {
                        format!("sqlite:{}", connection.database)
                    };

                    if let Some(path_str) = raw.strip_prefix("sqlite:") {
                        let path = std::path::PathBuf::from(path_str);
                        if let Some(parent) = path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        if !path.exists()
                            && let Ok(_file) = std::fs::File::create(&path)
                        {
                            // file created successfully
                        }
                    }

                    match SqlitePoolOptions::new()
                        .max_connections(1)
                        .acquire_timeout(std::time::Duration::from_secs(5))
                        .connect(&raw)
                        .await
                    {
                        Ok(pool) => match sqlx::query("SELECT 1").execute(&pool).await {
                            Ok(_) => (true, "SQLite connection successful!".to_string()),
                            Err(e) => (false, format!("SQLite query failed: {}", e)),
                        },
                        Err(e) => (false, format!("SQLite connection failed: {}", e)),
                    }
                }
                models::enums::DatabaseType::MongoDB => {
                    let (target_host, target_port) = match resolve_connection_target(connection) {
                        Ok(tuple) => tuple,
                        Err(err) => return (false, err),
                    };
                    let uri = if connection.username.is_empty() {
                        format!("mongodb://{}:{}", target_host, target_port)
                    } else if connection.password.is_empty() {
                        format!(
                            "mongodb://{}@{}:{}",
                            connection.username, target_host, target_port
                        )
                    } else {
                        let enc_user = modules::url_encode(&connection.username);
                        let enc_pass = modules::url_encode(&connection.password);
                        format!(
                            "mongodb://{}:{}@{}:{}",
                            enc_user, enc_pass, target_host, target_port
                        )
                    };
                    match MongoClient::with_uri_str(uri).await {
                        Ok(client) => {
                            let admin = client.database("admin");
                            match admin.run_command(mongodb::bson::doc!("ping": 1)).await {
                                Ok(_) => (true, "MongoDB connection successful!".to_string()),
                                Err(e) => (false, format!("MongoDB ping failed: {}", e)),
                            }
                        }
                        Err(e) => (false, format!("MongoDB client error: {}", e)),
                    }
                }
                models::enums::DatabaseType::Redis => {
                    let (target_host, target_port) = match resolve_connection_target(connection) {
                        Ok(tuple) => tuple,
                        Err(err) => return (false, err),
                    };
                    let connection_string = if connection.password.is_empty() {
                        format!("redis://{}:{}", target_host, target_port)
                    } else {
                        format!(
                            "redis://{}:{}@{}:{}",
                            connection.username, connection.password, target_host, target_port
                        )
                    };

                    match Client::open(connection_string) {
                        Ok(client) => match client.get_connection() {
                            Ok(mut conn) => match redis::cmd("PING").query::<String>(&mut conn) {
                                Ok(response) => {
                                    if response == "PONG" {
                                        (true, "Redis connection successful!".to_string())
                                    } else {
                                        (
                                            false,
                                            "Redis PING returned unexpected response".to_string(),
                                        )
                                    }
                                }
                                Err(e) => (false, format!("Redis PING failed: {}", e)),
                            },
                            Err(e) => (false, format!("Redis connection failed: {}", e)),
                        },
                        Err(e) => (false, format!("Redis client creation failed: {}", e)),
                    }
                }
                models::enums::DatabaseType::MsSQL => {
                    let (target_host, target_port) = match resolve_connection_target(connection) {
                        Ok(tuple) => tuple,
                        Err(err) => return (false, err),
                    };
                    let host = target_host.clone();
                    let port: u16 = target_port.parse().unwrap_or(1433);
                    let db = connection.database.clone();
                    let user = connection.username.clone();
                    let pass = connection.password.clone();
                    let res = async {
                        let mut client = crate::driver_mssql::connect_mssql(
                            &host,
                            port,
                            &user,
                            &pass,
                            Some(&db),
                            crate::driver_mssql::MssqlOptions::from_connection(connection),
                        )
                        .await?;
                        client
                            .simple_query("SELECT 1")
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok::<_, String>(())
                    }
                    .await;
                    match res {
                        Ok(_) => (true, "MsSQL connection successful!".to_string()),
                        Err(e) => (false, format!("MsSQL connection failed: {}", e)),
                    }
                }
                models::enums::DatabaseType::ApiHttp => (
                    false,
                    "API-HTTP connections do not support database testing".to_string(),
                ),
                models::enums::DatabaseType::Plugin(ref engine_id) => {
                    match crate::driver_api::connect::create_plugin_pool(connection, engine_id)
                        .await
                    {
                        Ok(_) => (true, "Connection successful!".to_string()),
                        Err(e) => (false, e),
                    }
                }
            }
        };

        match tokio::time::timeout(super::pool::CONNECT_TIMEOUT, probe).await {
            Ok(result) => result,
            Err(_) => (
                false,
                format!(
                    "The connection did not respond within {} seconds.",
                    super::pool::CONNECT_TIMEOUT.as_secs()
                ),
            ),
        }
    })
}

/// Returns true if the error is a SQLite database corruption error (SQLITE_CORRUPT, code 11).
fn is_sqlite_corrupt(e: &sqlx::Error) -> bool {
    // Satu penggolong untuk seluruh aplikasi (termasuk SQLITE_NOTADB dan kode extended).
    crate::sidebar_database::is_sqlite_corrupt(e)
}

/// When the SQLite cache is corrupt, attempts recovery by recreating only the cache tables
/// while preserving the `connections` table.  Returns true if recovery succeeded.
async fn recover_corrupt_cache(cache_pool: &SqlitePool) -> bool {
    warn!("[cache_recovery] SQLite cache corruption detected — attempting recovery");

    // Try VACUUM first; it can fix WAL/journal corruption without touching data
    if sqlx::query("VACUUM").execute(cache_pool).await.is_ok() {
        let check = sqlx::query_scalar::<_, String>("PRAGMA integrity_check(1)")
            .fetch_one(cache_pool)
            .await;
        if matches!(check, Ok(ref s) if s == "ok") {
            debug!("[cache_recovery] VACUUM resolved the corruption");
            return true;
        }
    }

    // VACUUM insufficient — drop and recreate all cache tables (connections table is untouched)
    warn!("[cache_recovery] VACUUM insufficient, recreating cache tables...");
    let drops = [
        "DROP TABLE IF EXISTS partition_cache",
        "DROP TABLE IF EXISTS index_cache",
        "DROP TABLE IF EXISTS row_cache",
        "DROP TABLE IF EXISTS column_cache",
        "DROP TABLE IF EXISTS table_cache",
        "DROP TABLE IF EXISTS database_cache",
    ];
    for stmt in &drops {
        if let Err(e) = sqlx::query(*stmt).execute(cache_pool).await {
            warn!("[cache_recovery] failed to drop cache table: {}", e);
            // Continue — we still try to recreate below
        }
    }

    let creates = [
        "CREATE TABLE IF NOT EXISTS database_cache (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            connection_id INTEGER NOT NULL,\
            database_name TEXT NOT NULL,\
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(connection_id, database_name))",
        "CREATE TABLE IF NOT EXISTS table_cache (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            connection_id INTEGER NOT NULL,\
            database_name TEXT NOT NULL,\
            table_name TEXT NOT NULL,\
            table_type TEXT NOT NULL,\
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(connection_id, database_name, table_name, table_type))",
        "CREATE TABLE IF NOT EXISTS column_cache (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            connection_id INTEGER NOT NULL,\
            database_name TEXT NOT NULL,\
            table_name TEXT NOT NULL,\
            column_name TEXT NOT NULL,\
            data_type TEXT NOT NULL,\
            ordinal_position INTEGER NOT NULL,\
            is_primary_key INTEGER NOT NULL DEFAULT 0,\
            is_indexed INTEGER NOT NULL DEFAULT 0,\
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(connection_id, database_name, table_name, column_name))",
        "CREATE TABLE IF NOT EXISTS row_cache (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            connection_id INTEGER NOT NULL,\
            database_name TEXT NOT NULL,\
            table_name TEXT NOT NULL,\
            headers_json TEXT NOT NULL,\
            rows_json TEXT NOT NULL,\
            updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(connection_id, database_name, table_name))",
        "CREATE TABLE IF NOT EXISTS index_cache (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            connection_id INTEGER NOT NULL,\
            database_name TEXT NOT NULL,\
            table_name TEXT NOT NULL,\
            index_name TEXT NOT NULL,\
            method TEXT NULL,\
            is_unique INTEGER NOT NULL DEFAULT 0,\
            columns_json TEXT NOT NULL DEFAULT '[]',\
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(connection_id, database_name, table_name, index_name))",
        "CREATE TABLE IF NOT EXISTS partition_cache (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            connection_id INTEGER NOT NULL,\
            database_name TEXT NOT NULL,\
            table_name TEXT NOT NULL,\
            partition_name TEXT NOT NULL,\
            partition_type TEXT NULL,\
            partition_expression TEXT NULL,\
            subpartition_type TEXT NULL,\
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(connection_id, database_name, table_name, partition_name))",
        "CREATE TABLE IF NOT EXISTS foreign_key_cache (\
            id INTEGER PRIMARY KEY AUTOINCREMENT,\
            connection_id INTEGER NOT NULL,\
            database_name TEXT NOT NULL,\
            table_name TEXT NOT NULL,\
            column_name TEXT NOT NULL,\
            referenced_table_name TEXT NOT NULL,\
            referenced_column_name TEXT NOT NULL,\
            constraint_name TEXT NOT NULL DEFAULT '',\
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,\
            UNIQUE(connection_id, database_name, table_name, column_name, referenced_table_name, referenced_column_name))",
        "CREATE TABLE IF NOT EXISTS connection_sync_cache (\
            connection_id INTEGER PRIMARY KEY,\
            last_synced_at DATETIME NOT NULL,\
            FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE)",
    ];
    let mut all_ok = true;
    for stmt in &creates {
        if let Err(e) = sqlx::query(*stmt).execute(cache_pool).await {
            warn!("[cache_recovery] failed to recreate cache table: {}", e);
            all_ok = false;
        }
    }
    if all_ok {
        debug!("[cache_recovery] Cache tables successfully recreated");
    } else {
        warn!(
            "[cache_recovery] Some cache tables could not be recreated; cache may be unavailable until app restart"
        );
    }
    all_ok
}

pub(crate) async fn refresh_connection_background_async(
    connection_id: i64,
    db_pool: &Option<Arc<SqlitePool>>,
    shared_pools: &std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<i64, models::enums::DatabasePool>>,
    >,
) -> (bool, Vec<String>) {
    debug!(
        "[refresh_connection] starting background refresh for connection {}",
        connection_id
    );

    if let Some(cache_pool_arc) = db_pool {
        let connection_result = sqlx::query(
            "SELECT id, name, host, port, username, password, database_name, connection_type, folder, \
                    COALESCE(ssh_enabled, 0) AS ssh_enabled, \
                    COALESCE(ssh_host, '') AS ssh_host, \
                    COALESCE(ssh_port, '22') AS ssh_port, \
                    COALESCE(ssh_username, '') AS ssh_username, \
                    COALESCE(ssh_auth_method, 'key') AS ssh_auth_method, \
                    COALESCE(ssh_private_key, '') AS ssh_private_key, \
                    COALESCE(ssh_password, '') AS ssh_password, \
                    COALESCE(ssh_accept_unknown_host_keys, 0) AS ssh_accept_unknown_host_keys, \
                    COALESCE(ssh_jump_host, '') AS ssh_jump_host, \
                    COALESCE(ssl_enabled, 0) AS ssl_enabled, \
                    COALESCE(ssl_ca_cert, '') AS ssl_ca_cert, \
                    COALESCE(ssl_client_cert, '') AS ssl_client_cert, \
                    COALESCE(ssl_client_key, '') AS ssl_client_key, \
                    COALESCE(ssl_key_passphrase, '') AS ssl_key_passphrase, \
                    COALESCE(ssl_verify_server, 1) AS ssl_verify_server \
             FROM connections WHERE id = ?"
        )
        .bind(connection_id)
        .fetch_optional(cache_pool_arc.as_ref())
        .await;

        if let Ok(Some(row)) = connection_result {
            use sqlx::Row;
            let id = row.try_get::<i64, _>("id").unwrap_or(connection_id);
            let name = row.try_get::<String, _>("name").unwrap_or_default();
            let host = row.try_get::<String, _>("host").unwrap_or_default();
            let port = row
                .try_get::<String, _>("port")
                .unwrap_or_else(|_| "3306".to_string());
            let username = row.try_get::<String, _>("username").unwrap_or_default();
            let password = row.try_get::<String, _>("password").unwrap_or_default();
            let database_name = row
                .try_get::<String, _>("database_name")
                .unwrap_or_default();
            let connection_type = row
                .try_get::<String, _>("connection_type")
                .unwrap_or_else(|_| "SQLite".to_string());
            let folder = row.try_get::<Option<String>, _>("folder").unwrap_or(None);
            let ssh_enabled = row.try_get::<i64, _>("ssh_enabled").unwrap_or(0);
            let ssh_host = row.try_get::<String, _>("ssh_host").unwrap_or_default();
            let ssh_port = row
                .try_get::<String, _>("ssh_port")
                .unwrap_or_else(|_| "22".to_string());
            let ssh_username = row.try_get::<String, _>("ssh_username").unwrap_or_default();
            let ssh_auth_method = row
                .try_get::<String, _>("ssh_auth_method")
                .unwrap_or_else(|_| "key".to_string());
            let ssh_private_key = row
                .try_get::<String, _>("ssh_private_key")
                .unwrap_or_default();
            let ssh_password = row.try_get::<String, _>("ssh_password").unwrap_or_default();
            let ssh_accept_unknown_host_keys = row
                .try_get::<i64, _>("ssh_accept_unknown_host_keys")
                .unwrap_or(0);
            let ssh_jump_host = row
                .try_get::<String, _>("ssh_jump_host")
                .unwrap_or_default();
            let ssl_enabled = row.try_get::<i64, _>("ssl_enabled").unwrap_or(0);
            let ssl_ca_cert = row.try_get::<String, _>("ssl_ca_cert").unwrap_or_default();
            let ssl_client_cert = row
                .try_get::<String, _>("ssl_client_cert")
                .unwrap_or_default();
            let ssl_client_key = row
                .try_get::<String, _>("ssl_client_key")
                .unwrap_or_default();
            let ssl_key_passphrase = row
                .try_get::<String, _>("ssl_key_passphrase")
                .unwrap_or_default();
            let ssl_verify_server = row.try_get::<i64, _>("ssl_verify_server").unwrap_or(1);

            // Hydrate credentials from the secret store (read-only; the main
            // loader in sidebar_database.rs owns legacy plaintext migration).
            let password = crate::secrets::resolve_readonly(
                &crate::secrets::connection_secret_name(id, "password"),
                &password,
            );
            let ssh_private_key = crate::secrets::resolve_readonly(
                &crate::secrets::connection_secret_name(id, "ssh_private_key"),
                &ssh_private_key,
            );
            let ssh_password = crate::secrets::resolve_readonly(
                &crate::secrets::connection_secret_name(id, "ssh_password"),
                &ssh_password,
            );

            let mut connection = models::structs::ConnectionConfig {
                id: Some(id),
                plugin_options: Default::default(),
                name,
                host,
                port,
                username,
                password,
                database: database_name,
                connection_type: match models::enums::DatabaseType::from_db_str(&connection_type) {
                    Some(ty) => ty,
                    None => {
                        log::warn!(
                            "[refresh_connection] connection {} has unknown type '{}' — keeping existing cache intact",
                            id,
                            connection_type
                        );
                        return (false, vec![]);
                    }
                },
                folder,
                ssh_enabled: ssh_enabled != 0,
                ssh_host,
                ssh_port,
                ssh_username,
                ssh_auth_method: models::enums::SshAuthMethod::from_db_value(&ssh_auth_method),
                ssh_private_key,
                ssh_password,
                ssh_accept_unknown_host_keys: ssh_accept_unknown_host_keys != 0,
                ssh_jump_host,
                ssl_enabled: ssl_enabled != 0,
                ssl_ca_cert,
                ssl_client_cert,
                ssl_client_key,
                ssl_key_passphrase,
                ssl_verify_server: ssl_verify_server != 0,
                custom_views: Vec::new(),
                replication_master_id: None,
                ssh_profile_id: None,
                credential_profile_id: None,
            };
            if connection.connection_type.has_stored_options() {
                connection.plugin_options =
                    crate::driver_api::connect::load_plugin_options(cache_pool_arc.as_ref(), id)
                        .await;
            }
            crate::connection_profiles::apply_linked(cache_pool_arc.as_ref(), &mut connection)
                .await;

            let existing_pool = crate::connection::pool::lock_or_recover(shared_pools)
                .get(&connection_id)
                .cloned();

            let pool = match existing_pool {
                Some(p) => p,
                None => {
                    match tokio::time::timeout(
                        std::time::Duration::from_secs(20),
                        create_database_pool(&connection),
                    )
                    .await
                    {
                        Ok(Some(new_pool)) => {
                            crate::connection::pool::lock_or_recover(shared_pools)
                                .insert(connection_id, new_pool.clone());
                            new_pool
                        }
                        Ok(None) => {
                            warn!(
                                "[refresh_connection] failed to create pool for connection {} — keeping existing cache intact",
                                connection_id
                            );
                            return (false, vec![]);
                        }
                        Err(error) => {
                            warn!(
                                "[refresh_connection] timed out creating pool for connection {}: {} — keeping existing cache intact",
                                connection_id, error
                            );
                            return (false, vec![]);
                        }
                    }
                }
            };

            debug!(
                "[refresh_connection] executing metadata fetch for connection {} ({:?})",
                connection_id, connection.connection_type
            );

            let fetch_ok = fetch_and_cache_all_data(
                connection_id,
                &connection,
                &pool,
                cache_pool_arc.as_ref(),
            )
            .await;
            debug!(
                "[refresh_connection] cache reload finished for connection {} => {}",
                connection_id, fetch_ok
            );

            // After a successful write to SQLite, read back the database list inline
            // so RefreshComplete can carry it — avoids a race-prone UI-thread re-read.
            let databases: Vec<String> = if fetch_ok {
                match sqlx::query_as::<_, (String,)>(
                    "SELECT database_name FROM database_cache WHERE connection_id = ? ORDER BY database_name",
                )
                .bind(connection_id)
                .fetch_all(cache_pool_arc.as_ref())
                .await
                {
                    Ok(rows) => rows.into_iter().map(|(n,)| n).collect(),
                    Err(e) => {
                        warn!("[refresh_connection] could not read back databases: {}", e);
                        vec![]
                    }
                }
            } else {
                vec![]
            };
            debug!(
                "[refresh_connection] inline databases read-back: {} dbs",
                databases.len()
            );
            (fetch_ok, databases)
        } else {
            warn!(
                "[refresh_connection] connection {} not found in sqlite metadata store",
                connection_id
            );
            (false, vec![])
        }
    } else {
        warn!(
            "[refresh_connection] sqlite cache pool unavailable for connection {}",
            connection_id
        );
        (false, vec![])
    }
}

pub(crate) async fn clear_connection_cache_sqlite(connection_id: i64, cache_pool: &SqlitePool) {
    debug!(
        "[refresh_connection] clearing SQLite cache rows for connection {} after successful pool creation",
        connection_id
    );

    let first_del = sqlx::query("DELETE FROM database_cache WHERE connection_id = ?")
        .bind(connection_id)
        .execute(cache_pool)
        .await;

    match &first_del {
        Ok(r) => debug!(
            "[refresh_connection] database_cache cleared: {} rows",
            r.rows_affected()
        ),
        Err(e) if is_sqlite_corrupt(e) => {
            warn!(
                "[refresh_connection] cache is corrupt for connection {}: {} — attempting recovery",
                connection_id, e
            );
            recover_corrupt_cache(cache_pool).await;
            return;
        }
        Err(e) => warn!(
            "[refresh_connection] failed clearing database_cache for {}: {}",
            connection_id, e
        ),
    }

    if let Err(e) = sqlx::query("DELETE FROM table_cache WHERE connection_id = ?")
        .bind(connection_id)
        .execute(cache_pool)
        .await
    {
        crate::connection::note_cache_clear_failure("table_cache", connection_id, &e);
    }
    if let Err(e) = sqlx::query("DELETE FROM column_cache WHERE connection_id = ?")
        .bind(connection_id)
        .execute(cache_pool)
        .await
    {
        crate::connection::note_cache_clear_failure("column_cache", connection_id, &e);
    }
    if let Err(e) = sqlx::query("DELETE FROM row_cache WHERE connection_id = ?")
        .bind(connection_id)
        .execute(cache_pool)
        .await
    {
        crate::connection::note_cache_clear_failure("row_cache", connection_id, &e);
    }
    if let Err(e) = sqlx::query("DELETE FROM index_cache WHERE connection_id = ?")
        .bind(connection_id)
        .execute(cache_pool)
        .await
    {
        crate::connection::note_cache_clear_failure("index_cache", connection_id, &e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_endpoint_changes_invalidate_the_pool() {
        let base = models::structs::ConnectionConfig {
            id: Some(1),
            name: "prod".to_string(),
            host: "db.example.com".to_string(),
            port: "5432".to_string(),
            password: "secret".to_string(),
            ..Default::default()
        };

        // Ganti nama / folder: pool tetap sah.
        let mut renamed = base.clone();
        renamed.name = "production".to_string();
        renamed.folder = Some("Work".to_string());
        assert!(!connection_endpoint_changed(&base, &renamed));

        let mut new_password = base.clone();
        new_password.password = "rotated".to_string();
        assert!(connection_endpoint_changed(&base, &new_password));

        let mut new_host = base.clone();
        new_host.host = "replica.example.com".to_string();
        assert!(connection_endpoint_changed(&base, &new_host));

        let mut via_ssh = base.clone();
        via_ssh.ssh_enabled = true;
        assert!(connection_endpoint_changed(&base, &via_ssh));

        let mut with_tls = base.clone();
        with_tls.ssl_enabled = true;
        assert!(connection_endpoint_changed(&base, &with_tls));
    }
}
