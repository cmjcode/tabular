//! Lem per driver: memuat tabel/objek ke pohon sidebar lewat state `Tabular`.
//! Logika query driver sendiri tetap di `crate::driver_*` (headless).

use crate::driver_mssql::*;
use crate::driver_mysql::*;
use crate::driver_postgres::*;
use crate::driver_redis::*;
use crate::driver_sqlite::*;
use crate::window_egui::{self, Tabular};
use crate::{cache_data, models};
use log::debug;

pub fn fetch_collections_from_mongodb_connection(
    tabular: &mut Tabular,
    connection_id: i64,
    database_name: &str,
) -> Option<Vec<String>> {
    // Runtime aplikasi yang berumur panjang: pool yang dibuat lalu di-cache di
    // dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();
    rt.block_on(async {
        if let Some(models::enums::DatabasePool::MongoDB(client)) =
            crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id).await
        {
            match tokio::time::timeout(
                std::time::Duration::from_secs(10),
                client.database(database_name).list_collection_names(),
            )
            .await
            .map_err(|_| {
                mongodb::error::Error::from(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timeout",
                ))
            })
            .and_then(|r| r)
            {
                Ok(cols) => Some(cols),
                Err(e) => {
                    debug!("MongoDB list_collection_names error: {}", e);
                    None
                }
            }
        } else {
            None
        }
    })
}

// Drop a MongoDB collection, returning true on success
pub async fn drop_collection(
    tabular: &mut Tabular,
    connection_id: i64,
    database_name: &str,
    collection_name: &str,
) -> bool {
    if let Some(models::enums::DatabasePool::MongoDB(client)) =
        crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id).await
    {
        let coll = client
            .database(database_name)
            .collection::<mongodb::bson::Document>(collection_name);
        match tokio::time::timeout(std::time::Duration::from_secs(10), coll.drop())
            .await
            .map_err(|_| {
                mongodb::error::Error::from(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timeout",
                ))
            })
            .and_then(|r| r)
        {
            Ok(_) => true,
            Err(e) => {
                debug!(
                    "MongoDB drop_collection error for {}.{}: {}",
                    database_name, collection_name, e
                );
                false
            }
        }
    } else {
        false
    }
}

/// Fetch MsSQL tables or views for a specific database (synchronous wrapper like other drivers)
pub(crate) fn fetch_tables_from_mssql_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<String>> {
    // Pakai runtime aplikasi yang berumur panjang: pool yang dibuat (dan
    // di-cache) di dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();
    rt.block_on(async {
        // Get or create pool
        let pool_enum =
            crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id)
                .await?;
        let pool = match pool_enum {
            crate::models::enums::DatabasePool::MsSQL(p) => p,
            _ => return None,
        };
        list_mssql_tables(&pool, database_name, table_type).await
    })
}

/// Fetch MsSQL objects for a specific database by type: procedure | function | trigger
pub(crate) fn fetch_objects_from_mssql_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    database_name: &str,
    object_type: &str,
) -> Option<Vec<String>> {
    // Runtime aplikasi, bukan runtime sekali pakai (lihat fungsi di atas).
    let rt = tabular.get_runtime();
    rt.block_on(async {
        // Get or create pool
        let pool_enum =
            crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id)
                .await?;
        let pool = match pool_enum {
            crate::models::enums::DatabasePool::MsSQL(p) => p,
            _ => return None,
        };
        list_mssql_objects(&pool, database_name, object_type).await
    })
}

pub(crate) fn fetch_tables_from_mysql_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<String>> {
    // Runtime aplikasi yang berumur panjang: pool yang dibuat lalu di-cache di
    // dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();
    rt.block_on(async {
        let pool =
            crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id)
                .await?;
        match pool {
            models::enums::DatabasePool::MySQL(mysql_pool) => {
                list_mysql_tables(&mysql_pool, database_name, table_type).await
            }
            _ => None,
        }
    })
}

pub(crate) fn fetch_tables_with_comments_from_mysql_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<(String, Option<String>)>> {
    // Runtime aplikasi yang berumur panjang: pool yang dibuat lalu di-cache di
    // dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();
    rt.block_on(async {
        let pool =
            crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id)
                .await?;
        match pool {
            models::enums::DatabasePool::MySQL(mysql_pool) => {
                list_mysql_tables_with_comments(&mysql_pool, database_name, table_type).await
            }
            _ => None,
        }
    })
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

pub(crate) fn load_cached_redis_browser_state(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
) -> Option<models::structs::RedisBrowserState> {
    let connection = tabular
        .connections
        .iter()
        .find(|candidate| candidate.id == Some(connection_id))?
        .clone();

    let cached_databases =
        cache_data::get_databases_from_cache(tabular, connection_id).unwrap_or_default();
    let keyspace_label = if cached_databases
        .iter()
        .any(|name| name == REDIS_CLUSTER_KEYSPACE)
    {
        REDIS_CLUSTER_KEYSPACE.to_string()
    } else {
        default_redis_keyspace(&connection)
    };

    let key_pairs =
        cache_data::get_redis_browser_keys_from_cache(tabular, connection_id, &keyspace_label)?;
    let key_count = key_pairs.len();
    let is_cluster = keyspace_label == REDIS_CLUSTER_KEYSPACE;

    Some(models::structs::RedisBrowserState {
        available_keyspaces: cached_databases.clone(),
        keyspace_label: keyspace_label.clone(),
        keys: key_pairs
            .into_iter()
            .map(
                |(key_name, key_type)| models::structs::RedisBrowserKeyEntry {
                    key_name,
                    key_type,
                    ttl_label: if is_cluster {
                        "Cluster".to_string()
                    } else {
                        keyspace_label.clone()
                    },
                    size_label: "-".to_string(),
                },
            )
            .collect(),
        status_text: format!("Cached Redis browser · {} keys", key_count),
        ..Default::default()
    })
}

pub(crate) fn load_redis_structure(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    _connection: &models::structs::ConnectionConfig,
    node: &mut models::structs::TreeNode,
) {
    // Always do a live fetch of the database list so that cluster/standalone mode is
    // re-detected on every connection open. This clears any stale db0-db15 entries that
    // may have been cached from a previous standalone session.
    debug!("🔄 Fetching fresh Redis database list (cluster detection)...");
    #[allow(deprecated)]
    if let Some(databases) = crate::gui_glue::connection::fetch_databases_from_connection_blocking(
        tabular,
        connection_id,
    ) {
        cache_data::save_databases_to_cache(tabular, connection_id, &databases);
        if !databases.is_empty() {
            cache_data::build_redis_structure_from_cache(tabular, connection_id, node, &databases);
            node.is_loaded = true;
            return;
        }
    }

    // Fallback: use whatever is in cache (e.g., when connection is temporarily unreachable).
    debug!("⚠️  Live Redis db fetch failed — falling back to cache");
    if let Some(databases) = cache_data::get_databases_from_cache(tabular, connection_id)
        && !databases.is_empty()
    {
        cache_data::build_redis_structure_from_cache(tabular, connection_id, node, &databases);
        node.is_loaded = true;
        return;
    }

    // Create basic structure for Redis with databases as fallback
    let mut main_children = Vec::new();

    // Add databases folder for Redis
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

    node.children = main_children;
}

pub(crate) fn fetch_tables_from_redis_connection(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    database_name: &str,
    table_type: &str,
) -> Option<Vec<String>> {
    // Runtime aplikasi: pool (dan manager per-db) yang dibuat di sini di-cache
    // dan harus tetap hidup setelah fungsi ini selesai.
    let rt = tabular.get_runtime();

    rt.block_on(async {
        // Get or create connection pool
        let pool =
            crate::gui_glue::connection::get_or_create_connection_pool(tabular, connection_id)
                .await?;

        match pool {
            models::enums::DatabasePool::Redis(redis_manager) => {
                let mut conn = redis_manager.as_ref().clone();
                match table_type {
                    "info_section" => {
                        // Return the info sections we cached
                        if database_name == "info" {
                            // Get Redis INFO sections (5s timeout)
                            match tokio::time::timeout(
                                std::time::Duration::from_secs(10),
                                redis::cmd("INFO").query_async::<String>(&mut conn),
                            )
                            .await
                            {
                                Ok(Ok(info_result)) => {
                                    let sections: Vec<String> = info_result
                                        .lines()
                                        .filter(|line| line.starts_with('#') && !line.is_empty())
                                        .map(|line| line.trim_start_matches('#').trim().to_string())
                                        .filter(|section| !section.is_empty())
                                        .collect();
                                    Some(sections)
                                }
                                _ => {
                                    debug!("Error or timeout getting Redis INFO");
                                    None
                                }
                            }
                        } else {
                            None
                        }
                    }
                    "redis_keys" => {
                        // Get sample keys from Redis
                        let is_standard_db = database_name.starts_with("db");
                        let is_cluster_keyspace = database_name == REDIS_CLUSTER_KEYSPACE;

                        if !is_standard_db && !is_cluster_keyspace {
                            return None;
                        }

                        if is_cluster_keyspace {
                            let connection = tabular
                                .connections
                                .iter()
                                .find(|candidate| candidate.id == Some(connection_id))
                                .cloned()?;
                            let keys = fetch_cluster_keys_with_types(
                                &connection,
                                redis_manager.as_ref(),
                                100,
                            )
                            .await
                            .into_iter()
                            .map(|(key, _)| key)
                            .collect();
                            return Some(keys);
                        }

                        // Hanya penanda bahwa keyspace ini punya entri di
                        // `table_cache`. Daftar key yang sebenarnya dimuat
                        // browser Redis lewat jalur lain (baris bertipe
                        // `redis_browser_key::*`, lihat
                        // `tree_loader::load_redis_keys_for_database`), dan
                        // tidak ada yang membaca baris bertipe `redis_keys`.
                        // Dulu di sini ada `SCAN` yang hasilnya didekode
                        // sebagai `Vec<String>`; balasan SCAN berbentuk
                        // `(cursor, keys)` sehingga selalu gagal dan jatuh ke
                        // penanda ini juga.
                        Some(vec!["keys".to_string()])
                    }
                    _ => {
                        debug!("Unsupported Redis table type: {}", table_type);
                        None
                    }
                }
            }
            _ => {
                debug!("Wrong pool type for Redis connection");
                None
            }
        }
    })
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
