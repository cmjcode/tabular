//! Lem antara state GUI (`Tabular`) dan lapisan koneksi headless (`crate::connection`).
//! Fungsi di sini membaca/menulis field `Tabular` (pool, pending, tab), jadi tidak
//! boleh berada di crate headless.

use crate::connection::crud::*;
use crate::connection::execute::*;
use crate::connection::pool::*;
use crate::connection::session::*;
use crate::connection::types::*;
use crate::window_egui::{self, Tabular};
use crate::{models, ssh_tunnel};
use log::{debug, warn};
use std::sync::atomic::Ordering;
use std::time::Instant;

// Helper function to clean up completed background pools
pub(crate) fn cleanup_completed_background_pools(tabular: &mut Tabular) {
    let settled: Vec<i64> = {
        let succeeded = lock_or_recover(&tabular.shared_connection_pools)
            .keys()
            .copied()
            .collect::<Vec<_>>();
        let failed = tabular.connection_errors.keys().copied();
        succeeded.into_iter().chain(failed).collect()
    };

    for connection_id in settled {
        // The attempt reported back one way or the other, so its cancellation
        // flag has nothing left to cancel.
        clear_pending_state(tabular, connection_id);
        end_connect_attempt(connection_id);
        tabular.refreshing_connections.remove(&connection_id);
    }
}

/// Drop every trace of a connection's pending status.
pub(crate) fn clear_pending_state(tabular: &mut Tabular, connection_id: i64) {
    tabular.pending_connection_pools.remove(&connection_id);
    tabular.pending_started_at.remove(&connection_id);
    tabular.pending_pool_log_last.remove(&connection_id);
}

// Force cleanup of stuck pending connections (safety net)
pub(crate) fn cleanup_stuck_pending_connections(tabular: &mut Tabular) {
    // Forget timestamps for connections that are no longer pending.
    tabular
        .pending_started_at
        .retain(|id, _| tabular.pending_connection_pools.contains(id));

    if tabular.pending_connection_pools.is_empty() {
        return;
    }

    let now = std::time::Instant::now();
    let stuck_connections: Vec<i64> = tabular.pending_connection_pools.iter().copied().collect();

    for connection_id in stuck_connections {
        let has_pool = tabular.connection_pools.contains_key(&connection_id)
            || lock_or_recover(&tabular.shared_connection_pools).contains_key(&connection_id);

        if has_pool {
            debug!(
                "Removing stuck pending status for connection {} (pool exists)",
                connection_id
            );
            clear_pending_state(tabular, connection_id);
            continue;
        }

        // Watchdog. A pool creation can die without ever reporting back: a
        // panicking worker thread, an aborted task, or a driver that outlives
        // its own timeout. The id would then sit in `pending_connection_pools`
        // forever, and because `get_or_create_connection_pool` short-circuits on
        // pending ids, the connection would stay dead until the app restarts.
        //
        // The start time is recorded lazily rather than at every insertion site,
        // so an id added through any path — now or in future code — is covered.
        let started = *tabular
            .pending_started_at
            .entry(connection_id)
            .or_insert(now);

        if now.duration_since(started) > PENDING_POOL_MAX_AGE {
            debug!(
                "⏰ Pool creation for connection {} exceeded {}s without reporting — releasing it",
                connection_id,
                PENDING_POOL_MAX_AGE.as_secs()
            );
            clear_pending_state(tabular, connection_id);
            tabular.refreshing_connections.remove(&connection_id);
            // Don't mask a more specific error the background task already reported.
            tabular
                .connection_errors
                .entry(connection_id)
                .or_insert_with(|| {
                    format!(
                        "The connection did not respond within {} seconds and was stopped. Please try connecting again.",
                        PENDING_POOL_MAX_AGE.as_secs()
                    )
                });
        }
    }
}

/// Buang pool yang sudah tidak bisa dipakai supaya pemakaian berikutnya
/// membangun ulang tunnel + pool, alih-alih terus gagal sampai aplikasi
/// di-restart. Pool dianggap tidak bisa dipakai bila:
///
/// - pool-nya sudah ditutup, atau
/// - koneksinya lewat tunnel SSH dan proses `ssh`-nya sudah mati/hilang: pool
///   masih menunjuk ke port lokal lama yang tidak lagi didengarkan siapa pun.
///
/// Mengembalikan `true` bila ada pool yang dibuang. Tidak pernah memblokir,
/// jadi aman dipanggil dari thread UI.
pub(crate) fn evict_unusable_pool(tabular: &mut Tabular, connection_id: i64) -> bool {
    // Selama connect masih berjalan belum ada pool untuk dinilai, dan tunnel
    // barunya tidak boleh ikut dimatikan.
    if tabular.pending_connection_pools.contains(&connection_id) {
        return false;
    }
    let pool = tabular
        .connection_pools
        .get(&connection_id)
        .cloned()
        .or_else(|| {
            lock_or_recover(&tabular.shared_connection_pools)
                .get(&connection_id)
                .cloned()
        });
    let Some(pool) = pool else {
        return false;
    };

    let reason = if pool_is_closed(&pool) {
        Some("the pool is closed")
    } else if pool_uses_ssh_tunnel(tabular, connection_id)
        && matches!(
            ssh_tunnel::tunnel_state_by_id(connection_id),
            ssh_tunnel::TunnelState::Dead | ssh_tunnel::TunnelState::Missing
        )
    {
        Some("its SSH tunnel is no longer running")
    } else {
        None
    };
    let Some(reason) = reason else {
        return false;
    };

    log::warn!(
        "[POOL] Dropping the pool of connection {} because {}; it will be rebuilt on next use",
        connection_id,
        reason
    );
    tabular.connection_pools.remove(&connection_id);
    lock_or_recover(&tabular.shared_connection_pools).remove(&connection_id);
    evict_redis_db_managers(connection_id);
    ssh_tunnel::shutdown_by_id(connection_id);
    true
}

/// True jika pool koneksi ini dibangun di atas tunnel SSH milik aplikasi
/// (engine builtin yang lewat `resolve_connection_target*`).
pub(crate) fn pool_uses_ssh_tunnel(tabular: &Tabular, connection_id: i64) -> bool {
    tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .is_some_and(|c| {
            c.ssh_enabled
                && matches!(
                    c.connection_type,
                    models::enums::DatabaseType::MySQL
                        | models::enums::DatabaseType::PostgreSQL
                        | models::enums::DatabaseType::Redis
                        | models::enums::DatabaseType::MongoDB
                        | models::enums::DatabaseType::MsSQL
                )
        })
}

/// Try to create pool quickly (with short timeout); returns None if it times out.
pub(crate) async fn try_quick_pool_creation(
    tabular: &mut Tabular,
    connection_id: i64,
) -> Option<models::enums::DatabasePool> {
    let connection = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))?
        .clone();

    let result = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        create_connection_pool_for_config(&connection),
    )
    .await;

    match result {
        Ok(res) => res.ok(),
        Err(_) => {
            debug!(
                "⚡ Quick creation timed out for connection {}, will try in background",
                connection_id
            );
            None
        }
    }
}

/// Start background pool creation without blocking the UI thread.
pub(crate) fn start_background_pool_creation(tabular: &mut Tabular, connection_id: i64) {
    tabular.pending_connection_pools.insert(connection_id);
    tabular
        .pending_started_at
        .insert(connection_id, std::time::Instant::now());
    // Arm cancellation before dispatch, so a cancel arriving while the task is
    // still queued is still seen by it.
    let cancel_flag = begin_connect_attempt(connection_id);

    if let Some(sender) = &tabular.background_sender {
        let _ = sender.send(models::enums::BackgroundTask::EnsureConnectionPool { connection_id });
        return;
    }

    let connection = match tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
    {
        Some(conn) => conn.clone(),
        None => {
            debug!(
                "❌ Connection {} not found for background creation",
                connection_id
            );
            tabular.pending_connection_pools.remove(&connection_id);
            return;
        }
    };

    if let Some(runtime) = &tabular.runtime {
        let rt = runtime.clone();
        let shared_pools = tabular.shared_connection_pools.clone();

        rt.spawn(async move {
            debug!(
                "🔄 Background: Creating pool for connection {}",
                connection_id
            );

            match create_connection_pool_for_config(&connection).await {
                Ok(pool) => {
                    // Flag milik attempt INI (bukan flag terbaru di registry):
                    // disconnect saat connect berjalan tidak boleh berakhir
                    // dengan pool yang dimasukkan kembali.
                    if cancel_flag.load(Ordering::SeqCst) {
                        debug!(
                            "🚫 Background: discarding pool for connection {} (attempt cancelled)",
                            connection_id
                        );
                        drop(pool);
                        ssh_tunnel::shutdown_by_id(connection_id);
                        return;
                    }
                    debug!(
                        "✅ Background: Successfully created pool for connection {}",
                        connection_id
                    );
                    lock_or_recover(&shared_pools).insert(connection_id, pool);
                }
                Err(err) => {
                    debug!(
                        "❌ Background: Failed to create pool for connection {}: {}",
                        connection_id, err
                    );
                }
            }
        });
    }
}

/// Ensure a background pool creation is in progress. No-op if pool already exists or pending.
pub(crate) fn ensure_background_pool_creation(tabular: &mut Tabular, connection_id: i64) {
    let has_pool = tabular.connection_pools.contains_key(&connection_id)
        || lock_or_recover(&tabular.shared_connection_pools).contains_key(&connection_id);
    if has_pool {
        return;
    }
    if tabular.pending_connection_pools.contains(&connection_id) {
        return;
    }
    tabular.pending_connection_pools.insert(connection_id);
    start_background_pool_creation(tabular, connection_id);
}

/// Get or create a connection pool, using cache, background tasks, or quick creation.
pub(crate) async fn get_or_create_connection_pool(
    tabular: &mut Tabular,
    connection_id: i64,
) -> Option<models::enums::DatabasePool> {
    cleanup_completed_background_pools(tabular);
    cleanup_stuck_pending_connections(tabular);
    evict_unusable_pool(tabular, connection_id);

    if let Some(cached_pool) = tabular.connection_pools.get(&connection_id) {
        debug!(
            "✅ Using cached connection pool for connection {}",
            connection_id
        );
        return Some(cached_pool.clone());
    }

    let shared_pool = lock_or_recover(&tabular.shared_connection_pools)
        .get(&connection_id)
        .cloned();
    if let Some(pool) = shared_pool {
        debug!(
            "✅ Using background-created connection pool for connection {}",
            connection_id
        );
        tabular.connection_pools.insert(connection_id, pool.clone());
        tabular.pending_connection_pools.remove(&connection_id);
        return Some(pool);
    }

    if tabular.pending_connection_pools.contains(&connection_id) {
        let now = std::time::Instant::now();
        let should_log = match tabular.pending_pool_log_last.get(&connection_id) {
            Some(last) => now.duration_since(*last) > std::time::Duration::from_secs(1),
            None => true,
        };
        if should_log {
            debug!(
                "⏳ Connection pool creation already in progress for connection {}",
                connection_id
            );
            tabular.pending_pool_log_last.insert(connection_id, now);
        }
        return None;
    }

    debug!(
        "🔄 Creating new connection pool for connection {}",
        connection_id
    );

    tabular.pending_connection_pools.insert(connection_id);
    tabular
        .pending_started_at
        .insert(connection_id, std::time::Instant::now());
    begin_connect_attempt(connection_id);

    match try_quick_pool_creation(tabular, connection_id).await {
        Some(pool) => {
            tabular.connection_pools.insert(connection_id, pool.clone());
            clear_pending_state(tabular, connection_id);
            end_connect_attempt(connection_id);
            debug!(
                "✅ Quickly created connection pool for connection {}",
                connection_id
            );
            Some(pool)
        }
        // A cancel that landed during the quick attempt must not be undone by
        // immediately queueing the same connect in the background.
        None if connect_was_cancelled(connection_id) => {
            debug!(
                "🚫 Quick attempt for connection {} was cancelled; not escalating to background",
                connection_id
            );
            clear_pending_state(tabular, connection_id);
            None
        }
        None => {
            start_background_pool_creation(tabular, connection_id);
            None
        }
    }
}

/// Pool lookup for callers running on the UI thread.
///
/// Returns a pool only if one is already established. It never performs a
/// connect itself — unlike [`get_or_create_connection_pool`], which can spend up
/// to the quick-attempt budget dialling the server — so it is safe to call while
/// painting a frame. When no pool is ready it starts background creation and
/// returns `None`; the caller should render a placeholder and pick the data up
/// on a later frame.
///
/// Declared `async` purely so it drops into the existing `block_on` call sites
/// unchanged; it never awaits.
pub(crate) async fn pool_if_connected_or_start(
    tabular: &mut Tabular,
    connection_id: i64,
) -> Option<models::enums::DatabasePool> {
    cleanup_completed_background_pools(tabular);
    cleanup_stuck_pending_connections(tabular);
    evict_unusable_pool(tabular, connection_id);

    if let Some(pool) = tabular.connection_pools.get(&connection_id) {
        return Some(pool.clone());
    }

    let shared = lock_or_recover(&tabular.shared_connection_pools)
        .get(&connection_id)
        .cloned();

    if let Some(pool) = shared {
        debug!(
            "✅ Promoting background-created pool for connection {}",
            connection_id
        );
        tabular.connection_pools.insert(connection_id, pool.clone());
        clear_pending_state(tabular, connection_id);
        end_connect_attempt(connection_id);
        return Some(pool);
    }

    // Don't re-dial a connection that already failed. Callers here are render
    // paths, so without this a dead server would be retried on every frame. The
    // error is cleared by an explicit Reconnect, which is what re-arms this.
    if tabular.connection_errors.contains_key(&connection_id) {
        return None;
    }

    ensure_background_pool_creation(tabular, connection_id);
    None
}

/// Remove and clean up a connection pool (local cache, shared cache, SSH tunnels).
pub(crate) fn cleanup_connection_pool(tabular: &mut Tabular, connection_id: i64) {
    debug!(
        "Cleaning up connection pool for connection {}",
        connection_id
    );
    // Batalkan dulu connect yang masih berjalan. Tanpa sinyal ini attempt
    // tersebut tetap selesai dan memasukkan pool-nya ke
    // `shared_connection_pools`, sehingga koneksi yang baru diputus hidup lagi.
    let attempt_outstanding = tabular.pending_connection_pools.contains(&connection_id);
    signal_connect_cancel(connection_id);

    tabular.connection_pools.remove(&connection_id);
    clear_pending_state(tabular, connection_id);
    if !attempt_outstanding {
        // Tidak ada attempt yang perlu melihat flag batal. Bila ADA, flag
        // dibiarkan: attempt yang masih antre di worker harus tetap bisa
        // membacanya (lihat `create_connection_pool_by_id`), dan flag itu
        // kedaluwarsa sendiri (lihat `CancelEntry`).
        end_connect_attempt(connection_id);
    }

    lock_or_recover(&tabular.shared_connection_pools).remove(&connection_id);
    evict_redis_db_managers(connection_id);

    ssh_tunnel::shutdown_by_id(connection_id);
}

/// Cancel an in-flight connect attempt for `connection_id`.
///
/// Returns `true` if there was something to cancel. The UI state is released
/// immediately; the background task itself unwinds within
/// [`CANCEL_POLL_INTERVAL`], when the cancel watcher wins its race and the
/// half-open connect future is dropped.
pub(crate) fn cancel_connection_attempt(tabular: &mut Tabular, connection_id: i64) -> bool {
    let was_pending = tabular.pending_connection_pools.contains(&connection_id);
    if !was_pending {
        return false;
    }

    debug!(
        "🚫 Cancelling connect attempt for connection {}",
        connection_id
    );

    signal_connect_cancel(connection_id);
    clear_pending_state(tabular, connection_id);
    tabular.refreshing_connections.remove(&connection_id);
    tabular.connection_errors.insert(
        connection_id,
        "Connection attempt cancelled by the user.".to_string(),
    );

    // Tear down a tunnel the attempt may already have opened. Non-blocking, so
    // this is safe to call from the UI thread.
    ssh_tunnel::shutdown_by_id(connection_id);

    true
}

/// Cancel every in-flight connect attempt, e.g. on shutdown.
pub(crate) fn cancel_all_connection_attempts(tabular: &mut Tabular) {
    let pending: Vec<i64> = tabular.pending_connection_pools.iter().copied().collect();
    for connection_id in pending {
        cancel_connection_attempt(tabular, connection_id);
    }
}

/// Spawn a session task for the active tab's connection. Returns `None`
/// when the engine is unsupported, the pool is missing, or no runtime.
pub fn spawn_session(
    tabular: &mut Tabular,
    connection_id: i64,
    database_name: Option<String>,
) -> Option<SessionHandle> {
    let connection_type = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .map(|c| c.connection_type.clone())?;
    if !supports_transactions(&connection_type) {
        return None;
    }

    // Pool yang tunnel SSH-nya mati tidak bisa membuka koneksi sesi; buang
    // supaya connect berikutnya membangun ulang tunnel + pool.
    if evict_unusable_pool(tabular, connection_id) {
        ensure_background_pool_creation(tabular, connection_id);
        return None;
    }

    let pool = if let Some(p) = tabular.connection_pools.get(&connection_id) {
        p.clone()
    } else {
        crate::connection::pool::lock_or_recover(&tabular.shared_connection_pools)
            .get(&connection_id)
            .cloned()?
    };

    let tab_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| t.id);
    let runtime = tabular.runtime.clone()?;
    let result_sender = tabular.query_result_sender.clone();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    // Sama dengan `prepare_query_job`: tanpa ini mode manual-commit membaca
    // seluruh result set ke memori dan tidak pernah timeout.
    let limits = SessionLimits {
        max_rows: tabular.max_result_rows.max(1) as usize,
        timeout: (tabular.query_timeout_secs > 0)
            .then(|| std::time::Duration::from_secs(tabular.query_timeout_secs as u64)),
    };

    let backend_pid = std::sync::Arc::new(std::sync::Mutex::new(None));
    let tx_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let handle = runtime.spawn(run_session(
        pool,
        connection_type,
        tab_id,
        connection_id,
        database_name,
        limits,
        rx,
        result_sender,
        tabular.result_wake_hook(),
        backend_pid.clone(),
        tx_flag.clone(),
    ));

    Some(SessionHandle {
        connection_id,
        sender: tx,
        abort: handle.abort_handle(),
        backend_pid,
        tx_open: tx_flag,
    })
}

/// Satu-satunya jalur simpan untuk edit koneksi (dialog Edit Connection,
/// tree, repo setup): rahasia milik profil dibuang dulu, id profil SSH dan
/// kredensial ikut ditulis, lalu pool lama dibuang bila endpoint berubah.
pub(crate) fn update_connection_in_database(
    tabular: &mut window_egui::Tabular,
    connection: &models::structs::ConnectionConfig,
) -> bool {
    let Some(pool) = tabular.db_pool.clone() else {
        log::error!(
            "[CONN] cannot update connection '{}': local database not open",
            connection.name
        );
        tabular.toasts.error(format!(
            "Could not update connection \"{}\": the local database is not available.",
            connection.name
        ));
        return false;
    };
    let Some(id) = connection.id else {
        log::error!(
            "[CONN] cannot update connection '{}': no ID",
            connection.name
        );
        tabular
            .toasts
            .error("Could not update connection: it has no saved ID.");
        return false;
    };
    // Runtime aplikasi; tidak membuat runtime baru di setiap simpan.
    let rt = tabular.get_runtime();
    // Bandingkan dengan konfigurasi yang masih ada di memori (belum
    // dimuat ulang): ganti nama/folder saja tidak perlu memutus pool.
    let endpoint_changed = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(id))
        .is_none_or(|previous| connection_endpoint_changed(previous, connection));

    // Rahasia ke secret store; kolom berisi sentinel (atau plaintext bila tidak
    // ada backend). Rahasia milik profil tidak ikut disimpan.
    let (password_stored, ssh_key_stored, ssh_password_stored) =
        crate::sidebar_database::externalize_credentials_for_update(connection);

    let result = rt.block_on(crate::sidebar_database::exec_update_connection(
        pool.as_ref(),
        connection.clone(),
        password_stored,
        ssh_key_stored,
        ssh_password_stored,
    ));

    if let Err(e) = &result {
        log::error!("[CONN] failed to update connection {id}: {e}");
        tabular.toasts.error(format!(
            "Could not update connection \"{}\": {e}",
            connection.name
        ));
        return false;
    }
    debug!("[CONN] connection {id} updated");

    if endpoint_changed {
        // Pool lama dibangun dari host/kredensial/SSL sebelum diedit.
        // Buang (cache lokal, cache bersama, tunnel) supaya pemakaian
        // berikutnya konek dengan pengaturan baru. Tunnel SSH lama
        // ikut dimatikan di sini.
        cleanup_connection_pool(tabular, id);
        // Daftar database/tabel lama berasal dari pengaturan sebelumnya
        // (bisa juga daftar dari percobaan yang gagal): muat ulang.
        rt.block_on(clear_connection_cache_sqlite(id, pool.as_ref()));
        tabular.database_cache.remove(&id);
        tabular.database_cache_time.remove(&id);
    }
    true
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
    cleanup_connection_pool(tabular, connection_id);

    crate::sidebar_database::remove_connection_from_tree(tabular, connection_id);

    tabular.needs_refresh = true;
}

pub(crate) fn prepare_query_job(
    tabular: &mut Tabular,
    connection_id: i64,
    query: String,
    job_id: u64,
) -> Result<QueryJob, QueryPreparationError> {
    let connection = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .cloned()
        .ok_or(QueryPreparationError::ConnectionNotFound)?;

    // `{{KEY}}` sudah diganti pemanggil (`editor::resolve_env_vars`) sebelum
    // dinilai mode keamanan; mengganti lagi di sini akan mengubah nilai yang
    // kebetulan berisi `{{`.

    let selected_database = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.database_name.clone())
        .filter(|s| !s.trim().is_empty());

    let dba_special_mode = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.dba_special_mode.clone());

    // Pool yang tunnel SSH-nya sudah mati (atau yang sudah ditutup) tidak akan
    // pernah berhasil lagi: buang dan mulai connect ulang di latar belakang,
    // supaya "try again in a moment" benar-benar berhasil pada percobaan
    // berikutnya.
    if evict_unusable_pool(tabular, connection_id) {
        ensure_background_pool_creation(tabular, connection_id);
        return Err(QueryPreparationError::PoolUnavailable);
    }

    let connection_pool = if let Some(pool) = tabular.connection_pools.get(&connection_id) {
        pool.clone()
    } else {
        crate::connection::pool::lock_or_recover(&tabular.shared_connection_pools)
            .get(&connection_id)
            .cloned()
            .ok_or(QueryPreparationError::PoolUnavailable)?
    };

    let base_query = if tabular.current_base_query.trim().is_empty() {
        None
    } else {
        Some(tabular.current_base_query.clone())
    };

    let options = QueryExecutionOptions {
        connection_id,
        connection,
        query,
        selected_database,
        schema_name: tabular
            .query_tabs
            .get(tabular.active_tab_index)
            .and_then(|t| t.schema_name.clone())
            .filter(|s| !s.trim().is_empty()),
        use_server_pagination: tabular.use_server_pagination,
        current_page: tabular.current_page,
        page_size: tabular.page_size,
        base_query,
        dba_special_mode,
        save_to_history: true,
        split_result_sets: true,
        ast_enabled: cfg!(feature = "query_ast"),
        job_id,
        query_timeout: (tabular.query_timeout_secs > 0)
            .then(|| std::time::Duration::from_secs(tabular.query_timeout_secs as u64)),
        max_rows: tabular.max_result_rows.max(1) as usize,
        backend_pids: tabular.jobs.backend_pids.clone(),
        read_only: false,
        stop: Default::default(),
        early_rows: None,
        params: Vec::new(),
    };

    let tab_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| t.id);

    Ok(QueryJob {
        job_id,
        tab_id,
        options,
        connection_pool,
        started_at: Instant::now(),
        on_result: tabular.result_wake_hook(),
    })
}

pub(crate) fn spawn_query_job(
    tabular: &mut Tabular,
    mut job: QueryJob,
    sender: std::sync::mpsc::Sender<QueryResultMessage>,
) -> Result<tokio::task::JoinHandle<()>, QueryPreparationError> {
    let runtime = tabular
        .runtime
        .clone()
        .ok_or(QueryPreparationError::RuntimeUnavailable)?;
    register_stop_and_early_rows(tabular, &mut job, &sender);

    let wake = job.on_result.clone();
    let handle = runtime.spawn(async move {
        for result in execute_query_job_all(job).await {
            send_and_wake(&sender, result, wake.as_ref());
        }
    });

    Ok(handle)
}

/// Run a batch of statements **sequentially** on one task so script-like
/// input (`CREATE …; INSERT …; SELECT …`) executes in order instead of
/// racing on separate pool connections. Each statement reports its own
/// `QueryResultMessage`; after the first failure the remaining statements
/// are skipped (reported as errors) rather than executed.
pub(crate) fn spawn_query_job_batch(
    tabular: &mut Tabular,
    jobs: Vec<QueryJob>,
    sender: std::sync::mpsc::Sender<QueryResultMessage>,
) -> Result<tokio::task::JoinHandle<()>, QueryPreparationError> {
    let runtime = tabular
        .runtime
        .clone()
        .ok_or(QueryPreparationError::RuntimeUnavailable)?;
    let mut jobs = jobs;
    for job in &mut jobs {
        register_stop_and_early_rows(tabular, job, &sender);
    }

    let handle = runtime.spawn(async move {
        let mut previous_failed = false;
        // Satu koneksi untuk seluruh batch: transaksi, `USE`/`SET` dan tabel
        // temporer berlaku sampai statement terakhir.
        let mut batch_connection = BatchConnection::default();
        for mut job in jobs {
            let wake = job.on_result.clone();
            if previous_failed {
                send_and_wake(&sender, skipped_statement_message(&job), wake.as_ref());
                continue;
            }
            // Reset the clock so each statement reports its own duration,
            // not the time spent waiting behind earlier statements.
            job.started_at = Instant::now();
            for result in execute_query_job_all_in(job, &mut batch_connection).await {
                previous_failed |= !result.success;
                send_and_wake(&sender, result, wake.as_ref());
            }
        }
    });

    Ok(handle)
}

/// Catat `StopFlag` job (tombol Stop) dan arahkan baris pertamanya ke UI.
pub(crate) fn register_stop_and_early_rows(
    tabular: &mut Tabular,
    job: &mut QueryJob,
    sender: &std::sync::mpsc::Sender<QueryResultMessage>,
) {
    tabular
        .jobs
        .stop_flags
        .insert(job.job_id, job.options.stop.clone());
    job.options.early_rows = Some(crate::connection::types::EarlyRows {
        sender: sender.clone(),
        wake: job.on_result.clone(),
        tab_id: job.tab_id,
    });
}

#[deprecated(note = "Use fetch_databases_from_connection_async or background task instead")]
pub(crate) fn fetch_databases_from_connection_blocking(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
) -> Option<Vec<String>> {
    let _connection = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))?
        .clone();

    // Runtime aplikasi yang berumur panjang: pool yang dibuat lalu di-cache di
    // dalam runtime sekali pakai rusak begitu runtime itu di-drop.
    let rt = tabular.get_runtime();

    rt.block_on(async {
        let pool = get_or_create_connection_pool(tabular, connection_id).await?;

        match pool {
            models::enums::DatabasePool::MySQL(mysql_pool) => {
                let result = sqlx::query_as::<_, (String,)>(
                    "SELECT CONVERT(SCHEMA_NAME USING utf8mb4) AS schema_name FROM INFORMATION_SCHEMA.SCHEMATA"
                )
                .fetch_all(mysql_pool.as_ref())
                .await;

                match result {
                    Ok(rows) => {
                        let databases: Vec<String> = rows
                            .into_iter()
                            .map(|(db_name,)| db_name)
                            .filter(|db| {
                                !crate::schema_objects::hide_database(
                                    &models::enums::DatabaseType::MySQL,
                                    db,
                                )
                            })
                            .collect();
                        Some(databases)
                    }
                    Err(e) => {
                        debug!("Error querying MySQL databases via INFORMATION_SCHEMA: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabasePool::PostgreSQL(pg_pool) => {
                let result = sqlx::query_as::<_, (String,)>(crate::schema_objects::pg_database_list_sql())
                .fetch_all(pg_pool.as_ref())
                .await;

                match result {
                    Ok(rows) => {
                        let databases: Vec<String> =
                            rows.into_iter().map(|(db_name,)| db_name).collect();
                        Some(databases)
                    }
                    Err(e) => {
                        debug!("Error querying PostgreSQL databases: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabasePool::SQLite(sqlite_pool) => {
                let result = sqlx::query_as::<_, (String,)>(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
                )
                .fetch_all(sqlite_pool.as_ref())
                .await;

                match result {
                    Ok(rows) => {
                        let table_count = rows.len();
                        if table_count > 0 {
                            Some(vec!["main".to_string()])
                        } else {
                            debug!("No tables found in SQLite database, returning 'main' database anyway");
                            Some(vec!["main".to_string()])
                        }
                    }
                    Err(e) => {
                        debug!("Error querying SQLite tables: {}", e);
                        Some(vec!["main".to_string()])
                    }
                }
            }
            models::enums::DatabasePool::Redis(redis_manager) => {
                let mut conn = redis_manager.as_ref().clone();

                // Detect cluster mode — clusters have only a single keyspace.
                let is_cluster = match redis::cmd("INFO")
                    .arg("server")
                    .query_async::<String>(&mut conn)
                    .await
                {
                    Ok(info) => info
                        .lines()
                        .any(|l| l.trim().eq_ignore_ascii_case("redis_mode:cluster")),
                    Err(_) => false,
                };

                if is_cluster {
                    debug!("🔀 Redis Cluster detected — single keyspace");
                    return Some(vec![crate::driver_redis::REDIS_CLUSTER_KEYSPACE.to_string()]);
                }

                let max_databases = match redis::cmd("CONFIG")
                    .arg("GET")
                    .arg("databases")
                    .query_async::<Vec<String>>(&mut conn)
                    .await
                {
                    Ok(config_result) if config_result.len() >= 2 => {
                        config_result[1].parse::<i32>().unwrap_or(16)
                    }
                    _ => 16,
                };

                debug!("Redis max databases: {}", max_databases);

                let mut databases = Vec::new();
                for db_num in 0..max_databases {
                    databases.push(format!("db{}", db_num));
                }

                debug!("Generated Redis databases: {:?}", databases);
                Some(databases)
            }
            models::enums::DatabasePool::MsSQL(pool) => {
                match crate::driver_mssql::list_mssql_databases(&pool).await {
                    Ok(list) => Some(list),
                    Err(e) => {
                        // Jangan isi daftar palsu: daftar itu akan tersimpan di cache dan
                        // menutupi database asli.
                        warn!("[MSSQL] failed to list databases: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabasePool::Plugin(plugin_pool) => {
                crate::driver_api::cache::list_databases(&plugin_pool, &_connection.database).await
            }
            models::enums::DatabasePool::MongoDB(client) => {
                match client.list_database_names().await {
                    Ok(dbs) => Some(dbs),
                    Err(e) => {
                        debug!("MongoDB list databases error: {}", e);
                        None
                    }
                }
            }
        }
    })
}
