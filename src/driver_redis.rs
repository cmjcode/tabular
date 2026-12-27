use std::collections::HashSet;

use log::{debug, warn};
use redis::{Client, aio::ConnectionManager};
use serde_json::{Map, Value, json};
use sqlx::Row;
use sqlx::SqlitePool;

use crate::{cache_data, models, window_egui};

pub(crate) const REDIS_CLUSTER_KEYSPACE: &str = "__redis_cluster__";

fn default_redis_keyspace(connection: &models::structs::ConnectionConfig) -> String {
    if connection.database.trim().is_empty() {
        "db0".to_string()
    } else if connection.database.starts_with("db") {
        connection.database.clone()
    } else if connection.database.parse::<u8>().is_ok() {
        format!("db{}", connection.database.trim())
    } else {
        "db0".to_string()
    }
}

fn format_ttl_label(ttl: i64) -> String {
    match ttl {
        -2 => "Expired".to_string(),
        -1 => "No limit".to_string(),
        value if value >= 0 => format!("{} s", value),
        _ => "Unknown".to_string(),
    }
}

fn format_size_label(size: Option<usize>) -> String {
    match size {
        Some(size) if size >= 1024 * 1024 => format!("{:.1} MB", size as f64 / 1024.0 / 1024.0),
        Some(size) if size >= 1024 => format!("{:.1} KB", size as f64 / 1024.0),
        Some(size) => format!("{} B", size),
        None => "-".to_string(),
    }
}

async fn retry_on_moved_i64_command(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    key_name: &str,
    command: &str,
    extra_args: &[&str],
) -> Result<i64, String> {
    let mut conn = create_redis_manager_for_target(connection, database_name, None).await?;
    let mut cmd = redis::cmd(command);
    cmd.arg(key_name);
    for arg in extra_args {
        cmd.arg(arg);
    }

    match cmd.query_async::<i64>(&mut conn).await {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Some((host, port)) = parse_moved_target(&error.to_string()) {
                let mut redirected = create_redis_manager_for_target(
                    connection,
                    database_name,
                    Some((&host, &port)),
                )
                .await?;
                let mut redirected_cmd = redis::cmd(command);
                redirected_cmd.arg(key_name);
                for arg in extra_args {
                    redirected_cmd.arg(arg);
                }
                redirected_cmd
                    .query_async::<i64>(&mut redirected)
                    .await
                    .map_err(|redirect_error| {
                        format!(
                            "Redis {} failed after MOVED redirect to {}:{}: {}",
                            command, host, port, redirect_error
                        )
                    })
            } else {
                Err(format!("Redis {} failed: {}", command, error))
            }
        }
    }
}

async fn retry_on_moved_optional_usize_command(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    key_name: &str,
    command: &str,
    extra_args: &[&str],
) -> Result<Option<usize>, String> {
    let mut conn = create_redis_manager_for_target(connection, database_name, None).await?;
    let mut cmd = redis::cmd(command);
    for arg in extra_args {
        cmd.arg(arg);
    }
    cmd.arg(key_name);

    match cmd.query_async::<Option<usize>>(&mut conn).await {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Some((host, port)) = parse_moved_target(&error.to_string()) {
                let mut redirected = create_redis_manager_for_target(
                    connection,
                    database_name,
                    Some((&host, &port)),
                )
                .await?;
                let mut redirected_cmd = redis::cmd(command);
                for arg in extra_args {
                    redirected_cmd.arg(arg);
                }
                redirected_cmd.arg(key_name);
                redirected_cmd
                    .query_async::<Option<usize>>(&mut redirected)
                    .await
                    .map_err(|redirect_error| {
                        format!(
                            "Redis {} failed after MOVED redirect to {}:{}: {}",
                            command, host, port, redirect_error
                        )
                    })
            } else {
                Err(format!("Redis {} failed: {}", command, error))
            }
        }
    }
}

fn parse_moved_target(error: &str) -> Option<(String, String)> {
    let address = error
        .split_whitespace()
        .rev()
        .find(|part| part.contains(':'))?
        .trim_matches(|ch: char| matches!(ch, ')' | ']' | ','));

    let (host, port) = address.rsplit_once(':')?;
    Some((host.to_string(), port.to_string()))
}

fn parse_string_as_json(value: String) -> Value {
    serde_json::from_str(&value).unwrap_or(Value::String(value))
}

/// Indeks db dari nama keyspace (`db3` / `DB3` / `3`). `None` untuk nama
/// yang bukan keyspace bernomor (mis. keyspace cluster).
pub(crate) fn parse_redis_db_index(database_name: &str) -> Option<i64> {
    let trimmed = database_name.trim();
    let digits = trimmed
        .strip_prefix("db")
        .or_else(|| trimmed.strip_prefix("DB"))
        .unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<i64>().ok()
}

/// Bangun `Client` Redis. Kredensial dan indeks db diisi lewat
/// `RedisConnectionInfo` (bukan disisipkan ke URL), jadi karakter khusus di
/// password aman dan `db` ikut dipakai setiap kali koneksi dibuka ulang —
/// `SELECT` manual hilang saat `ConnectionManager` reconnect.
pub(crate) fn redis_client(
    host: &str,
    port: &str,
    username: &str,
    password: &str,
    db: Option<i64>,
) -> Result<Client, String> {
    use redis::IntoConnectionInfo;

    let info = format!("redis://{}:{}", host, port)
        .into_connection_info()
        .map_err(|error| format!("Invalid Redis address {}:{}: {}", host, port, error))?;

    let mut settings = info.redis_settings().clone();
    if !password.is_empty() {
        settings = settings.set_password(password);
        if !username.is_empty() {
            settings = settings.set_username(username);
        }
    }
    if let Some(db) = db {
        settings = settings.set_db(db);
    }

    Client::open(info.set_redis_settings(settings)).map_err(|error| {
        format!(
            "Failed to open Redis client for {}:{}: {}",
            host, port, error
        )
    })
}

/// Buka `ConnectionManager` dengan batas waktu. `ConnectionManager::new`
/// mencoba ulang secara internal dan tidak punya timeout sendiri, sehingga
/// server yang tidak menjawab menggantung pemanggilnya tanpa batas.
pub(crate) async fn open_redis_manager(
    host: &str,
    port: &str,
    username: &str,
    password: &str,
    db: Option<i64>,
) -> Result<ConnectionManager, String> {
    let client = redis_client(host, port, username, password, db)?;
    let timeout = crate::connection::pool::DRIVER_TIMEOUT;
    match tokio::time::timeout(timeout, ConnectionManager::new(client)).await {
        Ok(Ok(manager)) => Ok(manager),
        Ok(Err(error)) => Err(format!(
            "Failed to create Redis connection manager for {}:{}: {}",
            host, port, error
        )),
        Err(_) => Err(format!(
            "Redis connection to {}:{} timed out after {}s",
            host,
            port,
            timeout.as_secs()
        )),
    }
}

/// Indeks db dari nama keyspace (`db3`), `None` untuk keyspace cluster.
fn keyspace_db_index(database_name: &str) -> Result<Option<i64>, String> {
    if database_name.starts_with("db") {
        parse_redis_db_index(database_name)
            .map(Some)
            .ok_or_else(|| format!("Invalid Redis database '{}'", database_name))
    } else {
        Ok(None)
    }
}

/// `Client` Redis untuk koneksi tersimpan (target SSH ikut di-resolve),
/// dipakai Pub/Sub Monitor yang butuh koneksi langganan sendiri.
pub(crate) async fn open_redis_client(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
) -> Result<Client, String> {
    let (host, port) = crate::connection::pool::resolve_connection_target_async(connection).await?;
    let db = keyspace_db_index(database_name)?;
    redis_client(&host, &port, &connection.username, &connection.password, db)
}

async fn create_redis_manager_for_target(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    target: Option<(&str, &str)>,
) -> Result<ConnectionManager, String> {
    let (host, port) = match target {
        Some((host, port)) => (host.to_string(), port.to_string()),
        None => crate::connection::pool::resolve_connection_target_async(connection).await?,
    };

    // Indeks db masuk ke info koneksi, bukan lewat `SELECT` setelah konek:
    // reconnect otomatis manager tetap berada di db yang benar.
    let db = keyspace_db_index(database_name)?;

    open_redis_manager(&host, &port, &connection.username, &connection.password, db).await
}

/// Jalankan satu argv pada key-nya, mengikuti satu redirect `MOVED` di
/// cluster (pola yang sama dengan `retry_on_moved_*_command` lain).
async fn retry_on_moved_value_command(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    argv: &[String],
) -> Result<redis::Value, String> {
    let build = || {
        let mut cmd = redis::cmd(&argv[0]);
        for arg in &argv[1..] {
            cmd.arg(arg.as_bytes());
        }
        cmd
    };
    let command = argv[0].to_ascii_uppercase();
    let mut conn = create_redis_manager_for_target(connection, database_name, None).await?;
    match build().query_async::<redis::Value>(&mut conn).await {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Some((host, port)) = parse_moved_target(&error.to_string()) {
                let mut redirected = create_redis_manager_for_target(
                    connection,
                    database_name,
                    Some((&host, &port)),
                )
                .await?;
                build()
                    .query_async::<redis::Value>(&mut redirected)
                    .await
                    .map_err(|redirect_error| {
                        format!(
                            "Redis {} failed after MOVED redirect to {}:{}: {}",
                            command, host, port, redirect_error
                        )
                    })
            } else {
                Err(format!("Redis {} failed: {}", command, error))
            }
        }
    }
}

/// Terapkan satu perubahan dari browser. Urutan: nilai Safety mode lebih
/// dulu (Block selalu ditolak; Confirm atau perubahan destruktif butuh
/// `confirmed`), baru kemudian koneksi dibuka. Kontrak sama dengan
/// `apply_statements` Wave 3A: UI menampilkan `confirm_dialog` saat error
/// [`crate::redis_ops::NEEDS_CONFIRMATION`] lalu memanggil ulang.
pub(crate) async fn apply_redis_edit(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    edit: &crate::redis_ops::RedisEdit,
    mode: crate::connection_safety::SafetyMode,
    confirmed: bool,
) -> Result<crate::redis_ops::EditOutcome, String> {
    use crate::connection_safety::{Verdict, assess};
    use crate::redis_ops::{EditOutcome, NEEDS_CONFIRMATION, RedisEdit, render_command};

    let argv = edit.argv();
    match assess(
        &models::enums::DatabaseType::Redis,
        &render_command(&argv),
        mode,
    ) {
        Verdict::Block { reason } => return Err(reason),
        Verdict::Confirm { .. } if !confirmed => return Err(NEEDS_CONFIRMATION.to_string()),
        _ => {}
    }
    if edit.is_destructive() && !confirmed {
        return Err(NEEDS_CONFIRMATION.to_string());
    }
    let result = retry_on_moved_value_command(connection, database_name, &argv).await;
    let no_such_key = |e: &str| e.to_ascii_lowercase().contains("no such key");
    match (edit, result) {
        (RedisEdit::Rename { .. }, Ok(redis::Value::Int(0))) => Ok(EditOutcome::RenameTargetExists),
        (RedisEdit::Expire { .. }, Ok(redis::Value::Int(0))) => Ok(EditOutcome::KeyMissing),
        (RedisEdit::ListSet { .. } | RedisEdit::Rename { .. }, Err(e)) if no_such_key(&e) => {
            Ok(EditOutcome::KeyMissing)
        }
        (_, Ok(redis::Value::ServerError(e))) => Err(format!("Redis {} failed: {e:?}", argv[0])),
        (_, Ok(_)) => Ok(EditOutcome::Done),
        (_, Err(e)) => Err(e),
    }
}

/// `PUBLISH channel message` lewat koneksi biasa (bukan koneksi langganan),
/// dengan kontrak Safety mode yang sama seperti [`apply_redis_edit`].
/// Mengembalikan jumlah penerima.
pub(crate) async fn publish_redis_message(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    channel: &str,
    message: &str,
    mode: crate::connection_safety::SafetyMode,
    confirmed: bool,
) -> Result<i64, String> {
    use crate::connection_safety::{Verdict, assess};
    let argv = ["PUBLISH", channel, message].map(str::to_string);
    match assess(
        &models::enums::DatabaseType::Redis,
        &crate::redis_ops::render_command(&argv),
        mode,
    ) {
        Verdict::Block { reason } => return Err(reason),
        Verdict::Confirm { .. } if !confirmed => {
            return Err(crate::redis_ops::NEEDS_CONFIRMATION.to_string());
        }
        _ => {}
    }
    match retry_on_moved_value_command(connection, database_name, &argv).await? {
        redis::Value::Int(receivers) => Ok(receivers),
        other => Err(format!("Unexpected PUBLISH reply: {other:?}")),
    }
}

async fn retry_on_moved_string_command(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    key_name: &str,
    command: &str,
    extra_args: &[&str],
) -> Result<Option<String>, String> {
    let mut conn = create_redis_manager_for_target(connection, database_name, None).await?;
    let mut cmd = redis::cmd(command);
    cmd.arg(key_name);
    for arg in extra_args {
        cmd.arg(arg);
    }

    match cmd.query_async::<Option<String>>(&mut conn).await {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Some((host, port)) = parse_moved_target(&error.to_string()) {
                let mut redirected = create_redis_manager_for_target(
                    connection,
                    database_name,
                    Some((&host, &port)),
                )
                .await?;
                let mut redirected_cmd = redis::cmd(command);
                redirected_cmd.arg(key_name);
                for arg in extra_args {
                    redirected_cmd.arg(arg);
                }
                redirected_cmd
                    .query_async::<Option<String>>(&mut redirected)
                    .await
                    .map_err(|redirect_error| {
                        format!(
                            "Redis {} failed after MOVED redirect to {}:{}: {}",
                            command, host, port, redirect_error
                        )
                    })
            } else {
                Err(format!("Redis {} failed: {}", command, error))
            }
        }
    }
}

async fn retry_on_moved_required_string_command(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    key_name: &str,
    command: &str,
    extra_args: &[&str],
) -> Result<String, String> {
    let mut conn = create_redis_manager_for_target(connection, database_name, None).await?;
    let mut cmd = redis::cmd(command);
    cmd.arg(key_name);
    for arg in extra_args {
        cmd.arg(arg);
    }

    match cmd.query_async::<String>(&mut conn).await {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Some((host, port)) = parse_moved_target(&error.to_string()) {
                let mut redirected = create_redis_manager_for_target(
                    connection,
                    database_name,
                    Some((&host, &port)),
                )
                .await?;
                let mut redirected_cmd = redis::cmd(command);
                redirected_cmd.arg(key_name);
                for arg in extra_args {
                    redirected_cmd.arg(arg);
                }
                redirected_cmd
                    .query_async::<String>(&mut redirected)
                    .await
                    .map_err(|redirect_error| {
                        format!(
                            "Redis {} failed after MOVED redirect to {}:{}: {}",
                            command, host, port, redirect_error
                        )
                    })
            } else {
                Err(format!("Redis {} failed: {}", command, error))
            }
        }
    }
}

async fn retry_on_moved_vec_command(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    key_name: &str,
    command: &str,
    extra_args: &[&str],
) -> Result<Vec<String>, String> {
    let mut conn = create_redis_manager_for_target(connection, database_name, None).await?;
    let mut cmd = redis::cmd(command);
    cmd.arg(key_name);
    for arg in extra_args {
        cmd.arg(arg);
    }

    match cmd.query_async::<Vec<String>>(&mut conn).await {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Some((host, port)) = parse_moved_target(&error.to_string()) {
                let mut redirected = create_redis_manager_for_target(
                    connection,
                    database_name,
                    Some((&host, &port)),
                )
                .await?;
                let mut redirected_cmd = redis::cmd(command);
                redirected_cmd.arg(key_name);
                for arg in extra_args {
                    redirected_cmd.arg(arg);
                }
                redirected_cmd
                    .query_async::<Vec<String>>(&mut redirected)
                    .await
                    .map_err(|redirect_error| {
                        format!(
                            "Redis {} failed after MOVED redirect to {}:{}: {}",
                            command, host, port, redirect_error
                        )
                    })
            } else {
                Err(format!("Redis {} failed: {}", command, error))
            }
        }
    }
}

fn redis_key_preview_filename(key_name: &str) -> String {
    let mut sanitized = key_name
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect::<String>();
    if sanitized.is_empty() {
        sanitized = "preview".to_string();
    }
    if sanitized.len() > 48 {
        sanitized.truncate(48);
    }
    format!("redis_{}.json", sanitized)
}

pub(crate) fn fetch_redis_key_preview_filename(key_name: &str) -> String {
    redis_key_preview_filename(key_name)
}

/// Preview key untuk Redis browser (tipe, TTL, ukuran, panjang, nilai).
/// Async dan tanpa `Tabular`; cache dibaca/ditulis pemanggil di thread UI.
pub(crate) async fn redis_browser_preview_async(
    connection: models::structs::ConnectionConfig,
    database_name: String,
    key_name: String,
    key_type: String,
) -> Result<models::structs::RedisBrowserPreview, String> {
    let (database_name, key_name, key_type) =
        (database_name.as_str(), key_name.as_str(), key_type.as_str());
    let resolved_key_type = if key_type.trim().is_empty()
        || key_type.eq_ignore_ascii_case("unknown")
    {
        retry_on_moved_required_string_command(&connection, database_name, key_name, "TYPE", &[])
            .await?
    } else {
        key_type.to_string()
    };

    let page = redis_key_page_async(
        &connection,
        database_name,
        key_name,
        &resolved_key_type,
        None,
    )
    .await?;
    // JSON lengkap ("Copy JSON") hanya untuk nilai yang muat dalam satu
    // halaman; koleksi besar tidak pernah dibaca utuh.
    let json_text = if page.cursor.is_none() {
        redis_key_pretty_json_async(
            connection.clone(),
            database_name.to_string(),
            key_name.to_string(),
            resolved_key_type.clone(),
        )
        .await?
    } else {
        serde_json::to_string_pretty(&json!({
            "key": key_name,
            "type": resolved_key_type,
            "database": database_name,
            "message": format!(
                "Value is larger than {} elements; the table shows it page by page",
                crate::redis_ops::PREVIEW_PAGE
            ),
        }))
        .map_err(|error| format!("Failed to format Redis key preview as JSON: {}", error))?
    };

    let resolved_key_type_for_length = resolved_key_type.clone();
    let (ttl_label, size_label, length_label) = async {
        let ttl = retry_on_moved_i64_command(&connection, database_name, key_name, "TTL", &[])
            .await
            .unwrap_or(-1);
        let size = retry_on_moved_optional_usize_command(
            &connection,
            database_name,
            key_name,
            "MEMORY",
            &["USAGE"],
        )
        .await
        .ok()
        .flatten();
        let length = match resolved_key_type_for_length.to_ascii_lowercase().as_str() {
            "string" => {
                retry_on_moved_i64_command(&connection, database_name, key_name, "STRLEN", &[])
                    .await
                    .ok()
            }
            "hash" => retry_on_moved_i64_command(&connection, database_name, key_name, "HLEN", &[])
                .await
                .ok(),
            "list" => retry_on_moved_i64_command(&connection, database_name, key_name, "LLEN", &[])
                .await
                .ok(),
            "set" => retry_on_moved_i64_command(&connection, database_name, key_name, "SCARD", &[])
                .await
                .ok(),
            "zset" | "sorted_set" => {
                retry_on_moved_i64_command(&connection, database_name, key_name, "ZCARD", &[])
                    .await
                    .ok()
            }
            "stream" => {
                retry_on_moved_i64_command(&connection, database_name, key_name, "XLEN", &[])
                    .await
                    .ok()
            }
            _ => None,
        };
        // Stream: ringkasan `XINFO STREAM` (jumlah entri, grup, ID terakhir).
        let stream_label = if resolved_key_type_for_length.eq_ignore_ascii_case("stream") {
            let argv = ["XINFO", "STREAM", key_name].map(str::to_string);
            retry_on_moved_value_command(&connection, database_name, &argv)
                .await
                .ok()
                .and_then(|v| crate::redis_ops::stream_info_label(&v))
        } else {
            None
        };
        (
            format_ttl_label(ttl),
            format_size_label(size),
            stream_label.unwrap_or_else(|| {
                length
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "-".to_string())
            }),
        )
    }
    .await;

    let preview = models::structs::RedisBrowserPreview {
        key_name: key_name.to_string(),
        key_type: resolved_key_type.clone(),
        database_name: database_name.to_string(),
        ttl_label,
        size_label,
        length_label,
        json_text,
        page: Some(page),
    };

    Ok(preview)
}

pub(crate) async fn load_redis_browser_state_for_keyspace(
    connection: &models::structs::ConnectionConfig,
    redis_manager: &ConnectionManager,
    requested_keyspace: Option<&str>,
) -> Result<(Vec<String>, String, Vec<(String, String)>, bool), String> {
    let mut detect_conn = redis_manager.clone();
    let is_cluster = detect_cluster_mode(&mut detect_conn).await;
    let available_keyspaces = if is_cluster {
        vec![REDIS_CLUSTER_KEYSPACE.to_string()]
    } else {
        let max_databases = match redis::cmd("CONFIG")
            .arg("GET")
            .arg("databases")
            .query_async::<Vec<String>>(&mut detect_conn)
            .await
        {
            Ok(config_result) if config_result.len() >= 2 => {
                config_result[1].parse::<i32>().unwrap_or(16)
            }
            _ => 16,
        };
        (0..max_databases)
            .map(|db_num| format!("db{}", db_num))
            .collect()
    };

    let detected_keyspace = if is_cluster {
        REDIS_CLUSTER_KEYSPACE.to_string()
    } else {
        default_redis_keyspace(connection)
    };

    let keyspace_label = if is_cluster {
        REDIS_CLUSTER_KEYSPACE.to_string()
    } else if let Some(requested_keyspace) = requested_keyspace {
        if available_keyspaces
            .iter()
            .any(|candidate| candidate == requested_keyspace)
        {
            requested_keyspace.to_string()
        } else {
            detected_keyspace
        }
    } else {
        detected_keyspace
    };

    let key_pairs = if is_cluster {
        fetch_cluster_key_names(connection, redis_manager, 500)
            .await
            .into_iter()
            .map(|key_name| (key_name, "unknown".to_string()))
            .collect()
    } else {
        fetch_standalone_keys_with_types(connection, &keyspace_label, 500).await
    };

    Ok((available_keyspaces, keyspace_label, key_pairs, is_cluster))
}

pub(crate) fn redis_browser_loading_state(status_text: &str) -> models::structs::RedisBrowserState {
    models::structs::RedisBrowserState {
        status_text: status_text.to_string(),
        ..Default::default()
    }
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

/// Nilai key Redis sebagai JSON rapi. Async dan tanpa `Tabular`, jadi aman
/// dijalankan di task latar.
/// Satu halaman nilai key untuk preview browser. `cursor` dari halaman
/// sebelumnya (`RedisValuePage::cursor`), `None` untuk halaman pertama.
/// Tidak pernah membaca koleksi utuh (`LRANGE 0 -1`/`HGETALL`).
pub(crate) async fn redis_key_page_async(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    key: &str,
    key_type: &str,
    cursor: Option<String>,
) -> Result<crate::redis_ops::RedisValuePage, String> {
    use crate::redis_ops::{PREVIEW_PAGE, RedisValuePage};
    let run = |argv: Vec<String>| async move {
        retry_on_moved_value_command(connection, database_name, &argv).await
    };
    let argv = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let count = |cmd: &'static str| async move {
        retry_on_moved_i64_command(connection, database_name, key, cmd, &[])
            .await
            .ok()
            .and_then(|n| u64::try_from(n).ok())
    };
    let start = cursor
        .as_deref()
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(0);
    let scan_cursor = cursor.clone().unwrap_or_else(|| "0".to_string());
    let page_size = PREVIEW_PAGE.to_string();
    let end = (start + PREVIEW_PAGE - 1).to_string();
    let start_text = start.to_string();
    let index_cursor = |len: usize| (len >= PREVIEW_PAGE).then(|| (start + len).to_string());

    match key_type.to_ascii_lowercase().as_str() {
        "string" => {
            let value = run(argv(&["GETRANGE", key, "0", "65535"])).await?;
            Ok(RedisValuePage {
                columns: vec!["Value".to_string()],
                rows: vec![vec![crate::redis_ops::value_text(&value)]],
                cursor: None,
                total: count("STRLEN").await,
            })
        }
        "list" => {
            let value = run(argv(&["LRANGE", key, &start_text, &end])).await?;
            let redis::Value::Array(items) = value else {
                return Err("Unexpected LRANGE reply".to_string());
            };
            Ok(RedisValuePage {
                columns: vec!["Index".to_string(), "Value".to_string()],
                rows: items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| vec![(start + i).to_string(), crate::redis_ops::value_text(v)])
                    .collect(),
                cursor: index_cursor(items.len()),
                total: count("LLEN").await,
            })
        }
        "hash" => {
            let value = run(argv(&["HSCAN", key, &scan_cursor, "COUNT", &page_size])).await?;
            let mut page = crate::redis_ops::parse_hscan_reply(&value)?;
            page.total = count("HLEN").await;
            Ok(page)
        }
        "set" => {
            let value = run(argv(&["SSCAN", key, &scan_cursor, "COUNT", &page_size])).await?;
            let mut page = crate::redis_ops::parse_sscan_reply(&value)?;
            page.total = count("SCARD").await;
            Ok(page)
        }
        "zset" | "sorted_set" => {
            let value = run(argv(&["ZRANGE", key, &start_text, &end, "WITHSCORES"])).await?;
            let pairs = crate::redis_ops::parse_zrange_reply(&value);
            Ok(RedisValuePage {
                columns: vec!["Member".to_string(), "Score".to_string()],
                cursor: index_cursor(pairs.len()),
                rows: pairs.into_iter().map(|(m, s)| vec![m, s]).collect(),
                total: count("ZCARD").await,
            })
        }
        "stream" => {
            // Halaman berikutnya mulai setelah ID terakhir (eksklusif).
            let after = cursor
                .as_deref()
                .map(|id| format!("({id}"))
                .unwrap_or_else(|| "-".to_string());
            let value = run(argv(&["XRANGE", key, &after, "+", "COUNT", &page_size])).await?;
            let mut page =
                crate::redis_ops::stream_page(crate::redis_ops::parse_xrange_reply(&value)?);
            page.total = count("XLEN").await;
            Ok(page)
        }
        other => Ok(RedisValuePage {
            columns: vec!["Value".to_string()],
            rows: vec![vec![format!(
                "Preview is not implemented for Redis type {other}"
            )]],
            cursor: None,
            total: None,
        }),
    }
}

pub(crate) async fn redis_key_pretty_json_async(
    connection: models::structs::ConnectionConfig,
    database_name: String,
    key_name: String,
    key_type: String,
) -> Result<String, String> {
    let (database_name, key_name, key_type) =
        (database_name.as_str(), key_name.as_str(), key_type.as_str());
    let value = match key_type.to_lowercase().as_str() {
        "string" => {
            let value =
                retry_on_moved_string_command(&connection, database_name, key_name, "GET", &[])
                    .await?;
            value.map(parse_string_as_json).unwrap_or(Value::Null)
        }
        "hash" => {
            let hash_data =
                retry_on_moved_vec_command(&connection, database_name, key_name, "HGETALL", &[])
                    .await?;
            let mut object = Map::new();
            for chunk in hash_data.chunks(2) {
                if chunk.len() == 2 {
                    object.insert(chunk[0].clone(), parse_string_as_json(chunk[1].clone()));
                }
            }
            Value::Object(object)
        }
        "list" => {
            let items = retry_on_moved_vec_command(
                &connection,
                database_name,
                key_name,
                "LRANGE",
                &["0", "-1"],
            )
            .await?;
            Value::Array(items.into_iter().map(parse_string_as_json).collect())
        }
        "set" => {
            let items =
                retry_on_moved_vec_command(&connection, database_name, key_name, "SMEMBERS", &[])
                    .await?;
            Value::Array(items.into_iter().map(parse_string_as_json).collect())
        }
        "zset" | "sorted_set" => {
            let items = retry_on_moved_vec_command(
                &connection,
                database_name,
                key_name,
                "ZRANGE",
                &["0", "-1", "WITHSCORES"],
            )
            .await?;
            let entries = items
                .chunks(2)
                .filter(|chunk| chunk.len() == 2)
                .map(|chunk| {
                    json!({
                        "member": parse_string_as_json(chunk[0].clone()),
                        "score": chunk[1].parse::<f64>().map(Value::from).unwrap_or(Value::String(chunk[1].clone())),
                    })
                })
                .collect();
            Value::Array(entries)
        }
        "stream" => {
            let argv = ["XRANGE", key_name, "-", "+", "COUNT"]
                .map(str::to_string)
                .into_iter()
                .chain([crate::redis_ops::PREVIEW_PAGE.to_string()])
                .collect::<Vec<_>>();
            let reply = retry_on_moved_value_command(&connection, database_name, &argv).await?;
            let entries = crate::redis_ops::parse_xrange_reply(&reply)?;
            Value::Array(
                entries
                    .into_iter()
                    .map(|(id, fields)| {
                        let mut object = Map::new();
                        for (field, value) in fields {
                            object.insert(field, parse_string_as_json(value));
                        }
                        json!({ "id": id, "fields": Value::Object(object) })
                    })
                    .collect(),
            )
        }
        other => json!({
            "message": format!("Preview is not implemented for Redis type {}", other),
        }),
    };

    serde_json::to_string_pretty(&json!({
        "key": key_name,
        "type": key_type,
        "database": database_name,
        "value": value,
    }))
    .map_err(|error| format!("Failed to format Redis key preview as JSON: {}", error))
}

fn parse_cluster_master_addresses(cluster_nodes: &str) -> Vec<(String, String)> {
    let mut addresses = Vec::new();
    let mut seen = HashSet::new();

    for line in cluster_nodes.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 8 {
            continue;
        }

        let flags = parts[2];
        let link_state = parts[7];
        if !flags.contains("master") || flags.contains("fail") || flags.contains("handshake") {
            continue;
        }
        if link_state != "connected" {
            continue;
        }

        let address = parts[1].split('@').next().unwrap_or(parts[1]);
        let address = address.split(',').next().unwrap_or(address);
        if let Some((host, port)) = address.rsplit_once(':') {
            let host = host.to_string();
            let port = port.to_string();
            if seen.insert((host.clone(), port.clone())) {
                addresses.push((host, port));
            }
        }
    }

    addresses
}

async fn scan_keys_and_types_on_node(
    conn: &mut ConnectionManager,
    max_keys: usize,
) -> Vec<(String, String)> {
    let mut all_keys = Vec::new();
    let mut cursor = 0u64;

    loop {
        match redis::cmd("SCAN")
            .arg(cursor)
            .arg("COUNT")
            .arg(100)
            .query_async::<(u64, Vec<String>)>(conn)
            .await
        {
            Ok((next_cursor, keys)) => {
                for key in keys {
                    if all_keys.len() >= max_keys {
                        break;
                    }

                    let key_type = match redis::cmd("TYPE")
                        .arg(&key)
                        .query_async::<String>(conn)
                        .await
                    {
                        Ok(key_type) => key_type,
                        Err(error) => {
                            warn!("[redis_cluster] TYPE failed for key {}: {}", key, error);
                            continue;
                        }
                    };

                    all_keys.push((key, key_type));
                }

                cursor = next_cursor;
                if cursor == 0 || all_keys.len() >= max_keys {
                    break;
                }
            }
            Err(error) => {
                warn!("[redis_cluster] SCAN failed on node: {}", error);
                break;
            }
        }
    }

    all_keys
}

async fn scan_key_names_on_node(conn: &mut ConnectionManager, max_keys: usize) -> Vec<String> {
    let mut all_keys = Vec::new();
    let mut cursor = 0u64;

    loop {
        match redis::cmd("SCAN")
            .arg(cursor)
            .arg("COUNT")
            .arg(100)
            .query_async::<(u64, Vec<String>)>(conn)
            .await
        {
            Ok((next_cursor, keys)) => {
                for key in keys {
                    if all_keys.len() >= max_keys {
                        break;
                    }
                    all_keys.push(key);
                }

                cursor = next_cursor;
                if cursor == 0 || all_keys.len() >= max_keys {
                    break;
                }
            }
            Err(error) => {
                warn!("[redis_cluster] SCAN failed on node: {}", error);
                break;
            }
        }
    }

    all_keys
}

async fn search_keys_and_types_on_node(
    conn: &mut ConnectionManager,
    search_text: &str,
    max_keys: usize,
) -> Vec<(String, String)> {
    let mut all_keys = Vec::new();
    let mut cursor = 0u64;
    let pattern = format!("*{}*", search_text);

    loop {
        match redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(&pattern)
            .arg("COUNT")
            .arg(100)
            .query_async::<(u64, Vec<String>)>(conn)
            .await
        {
            Ok((next_cursor, keys)) => {
                for key in keys {
                    if all_keys.len() >= max_keys {
                        break;
                    }
                    if !key.contains(search_text) {
                        continue;
                    }

                    let key_type = match redis::cmd("TYPE")
                        .arg(&key)
                        .query_async::<String>(conn)
                        .await
                    {
                        Ok(key_type) => key_type,
                        Err(error) => {
                            warn!("[redis_search] TYPE failed for key {}: {}", key, error);
                            "unknown".to_string()
                        }
                    };

                    all_keys.push((key, key_type));
                }

                cursor = next_cursor;
                if cursor == 0 || all_keys.len() >= max_keys {
                    break;
                }
            }
            Err(error) => {
                warn!("[redis_search] SCAN MATCH failed on node: {}", error);
                break;
            }
        }
    }

    all_keys
}

pub(crate) async fn fetch_standalone_keys_with_types(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    max_keys: usize,
) -> Vec<(String, String)> {
    let mut conn = match create_redis_manager_for_target(connection, database_name, None).await {
        Ok(conn) => conn,
        Err(error) => {
            warn!(
                "[redis_standalone] failed creating dedicated manager for connection {:?} keyspace {}: {}",
                connection.id, database_name, error
            );
            return Vec::new();
        }
    };

    scan_keys_and_types_on_node(&mut conn, max_keys).await
}

pub(crate) async fn search_standalone_keys_with_types(
    connection: &models::structs::ConnectionConfig,
    database_name: &str,
    search_text: &str,
    max_keys: usize,
) -> Vec<(String, String)> {
    let mut conn = match create_redis_manager_for_target(connection, database_name, None).await {
        Ok(conn) => conn,
        Err(error) => {
            warn!(
                "[redis_standalone] failed creating dedicated search manager for connection {:?} keyspace {}: {}",
                connection.id, database_name, error
            );
            return Vec::new();
        }
    };

    search_keys_and_types_on_node(&mut conn, search_text, max_keys).await
}

pub(crate) async fn load_redis_connection_config(
    cache_pool: &SqlitePool,
    connection_id: i64,
) -> Option<models::structs::ConnectionConfig> {
    let row = sqlx::query(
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
         FROM connections WHERE id = ?",
    )
    .bind(connection_id)
    .fetch_optional(cache_pool)
    .await
    .ok()??;

    let id = row.try_get::<i64, _>("id").ok()?;

    let mut cfg = models::structs::ConnectionConfig {
        id: Some(id),
        plugin_options: Default::default(),
        name: row.try_get::<String, _>("name").unwrap_or_default(),
        host: row.try_get::<String, _>("host").unwrap_or_default(),
        port: row
            .try_get::<String, _>("port")
            .unwrap_or_else(|_| "6379".to_string()),
        username: row.try_get::<String, _>("username").unwrap_or_default(),
        password: crate::secrets::resolve_readonly(
            &crate::secrets::connection_secret_name(id, "password"),
            &row.try_get::<String, _>("password").unwrap_or_default(),
        ),
        database: row
            .try_get::<String, _>("database_name")
            .unwrap_or_default(),
        connection_type: models::enums::DatabaseType::Redis,
        folder: row.try_get::<Option<String>, _>("folder").unwrap_or(None),
        ssh_enabled: row.try_get::<i64, _>("ssh_enabled").unwrap_or(0) != 0,
        ssh_host: row.try_get::<String, _>("ssh_host").unwrap_or_default(),
        ssh_port: row
            .try_get::<String, _>("ssh_port")
            .unwrap_or_else(|_| "22".to_string()),
        ssh_username: row.try_get::<String, _>("ssh_username").unwrap_or_default(),
        ssh_auth_method: models::enums::SshAuthMethod::from_db_value(
            &row.try_get::<String, _>("ssh_auth_method")
                .unwrap_or_else(|_| "key".to_string()),
        ),
        ssh_private_key: crate::secrets::resolve_readonly(
            &crate::secrets::connection_secret_name(id, "ssh_private_key"),
            &row.try_get::<String, _>("ssh_private_key")
                .unwrap_or_default(),
        ),
        ssh_password: crate::secrets::resolve_readonly(
            &crate::secrets::connection_secret_name(id, "ssh_password"),
            &row.try_get::<String, _>("ssh_password").unwrap_or_default(),
        ),
        ssh_accept_unknown_host_keys: row
            .try_get::<i64, _>("ssh_accept_unknown_host_keys")
            .unwrap_or(0)
            != 0,
        ssh_jump_host: row
            .try_get::<String, _>("ssh_jump_host")
            .unwrap_or_default(),
        ssl_enabled: row.try_get::<i64, _>("ssl_enabled").unwrap_or(0) != 0,
        ssl_ca_cert: row.try_get::<String, _>("ssl_ca_cert").unwrap_or_default(),
        ssl_client_cert: row
            .try_get::<String, _>("ssl_client_cert")
            .unwrap_or_default(),
        ssl_client_key: row
            .try_get::<String, _>("ssl_client_key")
            .unwrap_or_default(),
        ssl_key_passphrase: row
            .try_get::<String, _>("ssl_key_passphrase")
            .unwrap_or_default(),
        ssl_verify_server: row.try_get::<i64, _>("ssl_verify_server").unwrap_or(1) != 0,
        custom_views: Vec::new(),
        replication_master_id: None,
        ssh_profile_id: None,
        credential_profile_id: None,
    };
    crate::connection_profiles::apply_linked(cache_pool, &mut cfg).await;
    Some(cfg)
}

pub(crate) async fn fetch_cluster_keys_with_types(
    connection: &models::structs::ConnectionConfig,
    seed_manager: &ConnectionManager,
    max_keys: usize,
) -> Vec<(String, String)> {
    let mut seed_conn = seed_manager.clone();
    let cluster_nodes = match redis::cmd("CLUSTER")
        .arg("NODES")
        .query_async::<String>(&mut seed_conn)
        .await
    {
        Ok(cluster_nodes) => cluster_nodes,
        Err(error) => {
            warn!(
                "[redis_cluster] CLUSTER NODES failed for connection {:?}: {}",
                connection.id, error
            );
            return Vec::new();
        }
    };

    let master_addresses = parse_cluster_master_addresses(&cluster_nodes);
    debug!(
        "[redis_cluster] discovered {} master nodes for connection {:?}",
        master_addresses.len(),
        connection.id
    );

    let mut all_keys = Vec::new();
    let mut seen_keys = HashSet::new();

    for (host, port) in master_addresses {
        if all_keys.len() >= max_keys {
            break;
        }

        debug!("[redis_cluster] scanning master node {}:{}", host, port);
        let mut node_conn = match open_redis_manager(
            &host,
            &port,
            &connection.username,
            &connection.password,
            None,
        )
        .await
        {
            Ok(conn) => conn,
            Err(error) => {
                warn!("[redis_cluster] skipping node {}:{}: {}", host, port, error);
                continue;
            }
        };

        for (key, key_type) in
            scan_keys_and_types_on_node(&mut node_conn, max_keys - all_keys.len()).await
        {
            if seen_keys.insert(key.clone()) {
                all_keys.push((key, key_type));
            }
            if all_keys.len() >= max_keys {
                break;
            }
        }
    }

    debug!(
        "[redis_cluster] collected {} keys across cluster for connection {:?}",
        all_keys.len(),
        connection.id
    );
    all_keys
}

pub(crate) async fn fetch_cluster_key_names(
    connection: &models::structs::ConnectionConfig,
    seed_manager: &ConnectionManager,
    max_keys: usize,
) -> Vec<String> {
    let mut seed_conn = seed_manager.clone();
    let cluster_nodes = match redis::cmd("CLUSTER")
        .arg("NODES")
        .query_async::<String>(&mut seed_conn)
        .await
    {
        Ok(cluster_nodes) => cluster_nodes,
        Err(error) => {
            warn!(
                "[redis_cluster] CLUSTER NODES failed for lightweight browser load on connection {:?}: {}",
                connection.id, error
            );
            return Vec::new();
        }
    };

    let master_addresses = parse_cluster_master_addresses(&cluster_nodes);
    let mut all_keys = Vec::new();
    let mut seen_keys = HashSet::new();

    for (host, port) in master_addresses {
        if all_keys.len() >= max_keys {
            break;
        }

        let mut node_conn = match open_redis_manager(
            &host,
            &port,
            &connection.username,
            &connection.password,
            None,
        )
        .await
        {
            Ok(conn) => conn,
            Err(error) => {
                warn!("[redis_cluster] skipping node {}:{}: {}", host, port, error);
                continue;
            }
        };

        for key in scan_key_names_on_node(&mut node_conn, max_keys - all_keys.len()).await {
            if seen_keys.insert(key.clone()) {
                all_keys.push(key);
            }
            if all_keys.len() >= max_keys {
                break;
            }
        }
    }

    debug!(
        "[redis_cluster] lightweight browser load collected {} keys for connection {:?}",
        all_keys.len(),
        connection.id
    );

    all_keys
}

pub(crate) async fn search_redis_browser_keys_from_connection(
    connection: &models::structs::ConnectionConfig,
    redis_manager: &ConnectionManager,
    database_name: &str,
    search_text: &str,
    max_keys: usize,
) -> Vec<(String, String)> {
    if search_text.trim().is_empty() {
        return Vec::new();
    }

    let mut detect_conn = redis_manager.clone();
    let is_cluster =
        database_name == REDIS_CLUSTER_KEYSPACE || detect_cluster_mode(&mut detect_conn).await;

    if is_cluster {
        let mut seed_conn = redis_manager.clone();
        let cluster_nodes = match redis::cmd("CLUSTER")
            .arg("NODES")
            .query_async::<String>(&mut seed_conn)
            .await
        {
            Ok(cluster_nodes) => cluster_nodes,
            Err(error) => {
                warn!(
                    "[redis_search] CLUSTER NODES failed for connection {:?}: {}",
                    connection.id, error
                );
                return Vec::new();
            }
        };

        let master_addresses = parse_cluster_master_addresses(&cluster_nodes);
        let mut all_keys = Vec::new();
        let mut seen_keys = HashSet::new();

        for (host, port) in master_addresses {
            if all_keys.len() >= max_keys {
                break;
            }

            let mut node_conn = match open_redis_manager(
                &host,
                &port,
                &connection.username,
                &connection.password,
                None,
            )
            .await
            {
                Ok(conn) => conn,
                Err(error) => {
                    warn!("[redis_search] skipping node {}:{}: {}", host, port, error);
                    continue;
                }
            };

            for (key, key_type) in search_keys_and_types_on_node(
                &mut node_conn,
                search_text,
                max_keys - all_keys.len(),
            )
            .await
            {
                if seen_keys.insert(key.clone()) {
                    all_keys.push((key, key_type));
                }
                if all_keys.len() >= max_keys {
                    break;
                }
            }
        }

        return all_keys;
    }

    search_standalone_keys_with_types(connection, database_name, search_text, max_keys).await
}

/// Detect Redis Cluster mode by inspecting `INFO server`.
/// Returns true when `redis_mode:cluster` is present.
async fn detect_cluster_mode(conn: &mut ConnectionManager) -> bool {
    match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        redis::cmd("INFO").arg("server").query_async::<String>(conn),
    )
    .await
    {
        Ok(Ok(info)) => info
            .lines()
            .any(|l| l.trim().eq_ignore_ascii_case("redis_mode:cluster")),
        _ => false,
    }
}

pub(crate) async fn fetch_redis_data(
    connection_id: i64,
    redis_manager: &ConnectionManager,
    cache_pool: &SqlitePool,
) -> bool {
    use crate::connection::metadata::staging::{MetadataStaging, TableMetaStaging};

    let mut staging = MetadataStaging::new(connection_id);

    let mut conn = redis_manager.clone();
    match tokio::time::timeout(
        std::time::Duration::from_secs(10),
        redis::cmd("PING").query_async::<String>(&mut conn),
    )
    .await
    {
        Ok(Ok(_)) => {
            let is_cluster = detect_cluster_mode(&mut conn).await;

            if is_cluster {
                debug!("🔀 Redis Cluster detected — using single keyspace");
                let staged_db = staging.add_database(REDIS_CLUSTER_KEYSPACE);
                staged_db.tables.push(TableMetaStaging {
                    table_name: "_has_keys".to_string(),
                    table_type: "redis_marker".to_string(),
                    columns: Vec::new(),
                    indexes: Vec::new(),
                });
            } else {
                let max_databases = match tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    redis::cmd("CONFIG")
                        .arg("GET")
                        .arg("databases")
                        .query_async::<Vec<String>>(&mut conn),
                )
                .await
                {
                    Ok(Ok(config_result)) if config_result.len() >= 2 => {
                        config_result[1].parse::<i32>().unwrap_or(16)
                    }
                    _ => 16,
                };

                for db_num in 0..max_databases {
                    let db_name = format!("db{}", db_num);
                    staging.add_database(&db_name);
                }

                if let Ok(Ok(keyspace_result)) = tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    redis::cmd("INFO")
                        .arg("keyspace")
                        .query_async::<String>(&mut conn),
                )
                .await
                {
                    for line in keyspace_result.lines() {
                        if line.starts_with("db")
                            && let Some(db_part) = line.split(':').next()
                        {
                            let staged_db = staging.add_database(db_part);
                            staged_db.tables.push(TableMetaStaging {
                                table_name: "_has_keys".to_string(),
                                table_type: "redis_marker".to_string(),
                                columns: Vec::new(),
                                indexes: Vec::new(),
                            });
                        }
                    }
                }
            }

            staging.commit_to_sqlite(cache_pool).await.is_ok()
        }
        _ => false,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_index_is_parsed_from_keyspace_names() {
        assert_eq!(parse_redis_db_index("db0"), Some(0));
        assert_eq!(parse_redis_db_index(" DB12 "), Some(12));
        assert_eq!(parse_redis_db_index("7"), Some(7));
        assert_eq!(parse_redis_db_index(REDIS_CLUSTER_KEYSPACE), None);
        assert_eq!(parse_redis_db_index("db"), None);
        assert_eq!(parse_redis_db_index("db-1"), None);
        assert_eq!(parse_redis_db_index("dbx"), None);
        assert_eq!(parse_redis_db_index(""), None);
    }

    #[test]
    fn client_carries_db_and_credentials_in_connection_info() {
        // Password berisi karakter yang akan merusak URL bila disisipkan mentah.
        let client =
            redis_client("127.0.0.1", "6379", "app", "p@ss:w/rd#1", Some(3)).expect("client");
        let settings = client.get_connection_info().redis_settings();
        assert_eq!(settings.db(), 3);
        assert_eq!(settings.username(), Some("app"));
        assert_eq!(settings.password(), Some("p@ss:w/rd#1"));

        let anonymous = redis_client("127.0.0.1", "6379", "ignored", "", None).expect("client");
        let settings = anonymous.get_connection_info().redis_settings();
        assert_eq!(settings.db(), 0);
        assert_eq!(settings.username(), None);
        assert_eq!(settings.password(), None);

        assert!(redis_client("127.0.0.1", "not-a-port", "", "", None).is_err());
    }

    #[tokio::test]
    async fn manager_creation_is_bounded_when_nothing_listens() {
        // Port yang baru saja dilepas: tidak ada yang mendengarkan.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);

        let started = std::time::Instant::now();
        let result = open_redis_manager("127.0.0.1", &port.to_string(), "", "", Some(1)).await;
        assert!(result.is_err());
        assert!(
            started.elapsed()
                < crate::connection::pool::DRIVER_TIMEOUT + std::time::Duration::from_secs(5)
        );
    }

    /// Koneksi read-only menolak perubahan sebelum membuka koneksi apa pun:
    /// port 1 tidak didengarkan, jadi error koneksi berarti Safety dilewati.
    #[tokio::test]
    async fn edit_is_blocked_on_read_only() {
        use crate::connection_safety::SafetyMode;
        use crate::redis_ops::RedisEdit;
        let connection = models::structs::ConnectionConfig {
            host: "127.0.0.1".to_string(),
            port: "1".to_string(),
            connection_type: models::enums::DatabaseType::Redis,
            ..Default::default()
        };
        for edit in [
            RedisEdit::SetString {
                key: "k".into(),
                value: "a b".into(),
                keep_ttl: false,
            },
            RedisEdit::Delete { key: "k".into() },
            RedisEdit::Rename {
                key: "k".into(),
                new_key: "n".into(),
            },
        ] {
            let err = apply_redis_edit(&connection, "db0", &edit, SafetyMode::ReadOnly, true)
                .await
                .expect_err("read-only blocks");
            assert!(err.contains("read-only"), "{edit:?}: {err}");
        }
        // Confirm-all-writes tanpa konfirmasi: ditolak sebelum konek juga.
        let err = apply_redis_edit(
            &connection,
            "db0",
            &RedisEdit::Persist { key: "k".into() },
            SafetyMode::ConfirmWrites,
            false,
        )
        .await
        .expect_err("needs confirmation");
        assert_eq!(err, crate::redis_ops::NEEDS_CONFIRMATION);
        // Hapus key selalu butuh konfirmasi, juga di mode Standard.
        let err = apply_redis_edit(
            &connection,
            "db0",
            &RedisEdit::Delete { key: "k".into() },
            SafetyMode::Standard,
            false,
        )
        .await
        .expect_err("delete needs confirmation");
        assert_eq!(err, crate::redis_ops::NEEDS_CONFIRMATION);
    }
}
