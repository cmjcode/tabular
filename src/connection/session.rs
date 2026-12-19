//! Dedicated session connection for manual-commit (transaction) mode.
//!
//! See docs/adr/0001-transaction-mode-session-connection.md. A query tab
//! with manual commit enabled routes its statements to one tokio task that
//! holds a single pooled connection, so `BEGIN`/`COMMIT`, `SET @var` and
//! `USE db` persist across executions. Results flow through the regular
//! `QueryResultMessage` pipeline.

use futures_util::TryStreamExt;
use log::{debug, warn};
use sqlx::{Column, Row};
use std::time::Instant;

use super::execute::{
    SqliteInterruptHandle, SqliteStatementGuard, fetch_rows_limited, run_mysql_statement,
};
use super::types::{QueryResultMessage, StopFlag};
use crate::models;
use crate::window_egui::Tabular;

#[derive(Debug)]
pub enum SessionCommand {
    Execute {
        job_id: u64,
        sql: String,
    },
    /// Simpan grid di dalam transaksi sesi yang terbuka: dibungkus savepoint,
    /// gagal/jumlah baris tidak cocok → kembali ke savepoint. Tidak pernah
    /// commit; satu `QueryResultMessage` dengan total baris terdampak.
    ExecuteBatch {
        job_id: u64,
        statements: Vec<super::atomic::TransactionalStatement>,
    },
    Commit {
        job_id: u64,
    },
    Rollback {
        job_id: u64,
    },
    Close,
}

/// UI-side handle to a running session task. Stored on the query tab.
#[derive(Clone, Debug)]
pub struct SessionHandle {
    pub connection_id: i64,
    pub sender: tokio::sync::mpsc::UnboundedSender<SessionCommand>,
    pub abort: tokio::task::AbortHandle,
    /// Backend pid / connection id koneksi sesi (PostgreSQL, MySQL) supaya
    /// Cancel bisa menghentikan statement yang sedang berjalan di server.
    pub backend_pid: std::sync::Arc<std::sync::Mutex<Option<i64>>>,
    /// Status transaksi yang sebenarnya di koneksi sesi, ditulis oleh task sesi
    /// setiap selesai memproses perintah (BEGIN gagal, timeout, COMMIT, dst.).
    pub tx_open: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SessionHandle {
    pub fn backend_pid(&self) -> Option<i64> {
        *super::pool::lock_or_recover(&self.backend_pid)
    }

    /// True bila sesi sedang memegang transaksi terbuka.
    pub fn tx_open(&self) -> bool {
        self.tx_open.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl SessionHandle {
    pub fn send(&self, command: SessionCommand) -> bool {
        self.sender.send(command).is_ok()
    }

    /// Best-effort shutdown: ask the task to close (implicit rollback);
    /// if the channel is already gone, abort the task outright.
    pub fn close(&self) {
        if !self.send(SessionCommand::Close) {
            self.abort.abort();
        }
    }
}

/// Engines the session task supports.
pub fn supports_transactions(db: &models::enums::DatabaseType) -> bool {
    matches!(
        db,
        models::enums::DatabaseType::MySQL
            | models::enums::DatabaseType::PostgreSQL
            | models::enums::DatabaseType::SQLite
            | models::enums::DatabaseType::MsSQL
    )
}

/// Batas yang sama dengan job query biasa: jumlah baris maksimum per result set
/// dan batas waktu per statement.
#[derive(Clone, Copy, Debug)]
struct SessionLimits {
    max_rows: usize,
    timeout: Option<std::time::Duration>,
}

enum SessionConn {
    MySql(sqlx::pool::PoolConnection<sqlx::MySql>),
    Postgres(sqlx::pool::PoolConnection<sqlx::Postgres>),
    Sqlite(sqlx::pool::PoolConnection<sqlx::Sqlite>),
    MsSQL(Box<mssql_driver_pool::PooledConnection>),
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
    if super::pool::evict_unusable_pool(tabular, connection_id) {
        super::pool::ensure_background_pool_creation(tabular, connection_id);
        return None;
    }

    let pool = if let Some(p) = tabular.connection_pools.get(&connection_id) {
        p.clone()
    } else {
        super::pool::lock_or_recover(&tabular.shared_connection_pools)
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

async fn run_session(
    pool: models::enums::DatabasePool,
    connection_type: models::enums::DatabaseType,
    tab_id: Option<usize>,
    connection_id: i64,
    database_name: Option<String>,
    limits: SessionLimits,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<SessionCommand>,
    result_sender: std::sync::mpsc::Sender<QueryResultMessage>,
    wake: Option<super::types::ResultWakeHook>,
    backend_pid: std::sync::Arc<std::sync::Mutex<Option<i64>>>,
    tx_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    // Setiap hasil juga membangunkan UI (lihat `ResultWakeHook`).
    let send = |message: QueryResultMessage| {
        super::execute::send_and_wake(&result_sender, message, wake.as_ref());
    };
    let set_pid = |pid: Option<i64>| {
        *super::pool::lock_or_recover(&backend_pid) = pid;
    };
    // URUTAN DEKLARASI PENTING: `conn` dideklarasikan sebelum
    // `SqliteStatementGuard` mana pun (lihat invarian di guard tersebut).
    let mut conn: Option<SessionConn> = None;
    let mut tx_open = false;
    // PostgreSQL: setelah satu statement gagal, transaksi berstatus aborted
    // dan setiap statement berikutnya hanya menghasilkan error yang sama.
    // Statement yang masih antre dilewati sampai COMMIT/ROLLBACK.
    let mut tx_aborted = false;

    loop {
        // Pantulkan status transaksi setelah perintah sebelumnya selesai
        // (semua `continue` di bawah kembali ke sini).
        tx_flag.store(tx_open, std::sync::atomic::Ordering::Release);
        let Some(command) = rx.recv().await else {
            break;
        };
        match command {
            SessionCommand::Execute { job_id, sql } => {
                // Acquire lazily so connect errors land on a real job id.
                if conn.is_none() {
                    match acquire(&pool, &connection_type, database_name.as_deref()).await {
                        Ok((c, pid)) => {
                            conn = Some(c);
                            set_pid(pid);
                        }
                        Err(e) => {
                            send(session_message(
                                job_id,
                                tab_id,
                                connection_id,
                                &sql,
                                Err(format!("Cannot open session connection: {}", e)),
                                Instant::now(),
                            ));
                            continue;
                        }
                    }
                }
                let c = conn.as_mut().expect("session connection acquired");
                let started = Instant::now();

                // BEGIN/COMMIT/ROLLBACK yang diketik user disinkronkan dengan
                // status transaksi sesi, bukan dikirim mentah (yang membuat
                // `tx_open` tidak lagi cocok dengan keadaan server).
                match super::sql::transaction_verb(&sql) {
                    Some(super::sql::TxVerb::Begin) => {
                        let outcome = if tx_open {
                            Ok(status_output("Transaction is already open"))
                        } else {
                            let begin = match connection_type {
                                models::enums::DatabaseType::MySQL => "START TRANSACTION",
                                models::enums::DatabaseType::MsSQL => "BEGIN TRANSACTION",
                                _ => "BEGIN",
                            };
                            match run_simple(c, begin).await {
                                Ok(()) => {
                                    tx_open = true;
                                    tx_aborted = false;
                                    Ok(status_output("Transaction started"))
                                }
                                Err(e) => Err(format!("BEGIN failed: {}", e)),
                            }
                        };
                        send(session_message(
                            job_id,
                            tab_id,
                            connection_id,
                            &sql,
                            outcome,
                            started,
                        ));
                        continue;
                    }
                    Some(super::sql::TxVerb::Commit) => {
                        let outcome = finish_tx(Some(c), &mut tx_open, "COMMIT")
                            .await
                            .map(|(h, r)| (h, r, None, false));
                        tx_aborted = false;
                        send(session_message(
                            job_id,
                            tab_id,
                            connection_id,
                            &sql,
                            outcome,
                            started,
                        ));
                        continue;
                    }
                    Some(super::sql::TxVerb::Rollback) => {
                        let outcome = finish_tx(Some(c), &mut tx_open, "ROLLBACK")
                            .await
                            .map(|(h, r)| (h, r, None, false));
                        tx_aborted = false;
                        send(session_message(
                            job_id,
                            tab_id,
                            connection_id,
                            &sql,
                            outcome,
                            started,
                        ));
                        continue;
                    }
                    None => {}
                }

                if tx_aborted {
                    send(session_message(
                        job_id,
                        tab_id,
                        connection_id,
                        &sql,
                        Err("Skipped: the transaction is aborted by an earlier error. Roll back (or commit) before running more statements.".to_string()),
                        started,
                    ));
                    continue;
                }

                if !tx_open {
                    let begin = match connection_type {
                        models::enums::DatabaseType::MySQL => "START TRANSACTION",
                        models::enums::DatabaseType::MsSQL => "BEGIN TRANSACTION",
                        _ => "BEGIN",
                    };
                    if let Err(e) = run_simple(c, begin).await {
                        send(session_message(
                            job_id,
                            tab_id,
                            connection_id,
                            &sql,
                            Err(format!("BEGIN failed: {}", e)),
                            started,
                        ));
                        continue;
                    }
                    tx_open = true;
                }

                // Untuk SQLite: bila task ini di-abort atau timeout tercapai,
                // guard meng-interrupt statement yang masih berjalan.
                let interrupt = match c {
                    SessionConn::Sqlite(sqlite) => {
                        SqliteInterruptHandle::for_connection(sqlite).await
                    }
                    _ => None,
                };
                let statement_guard = SqliteStatementGuard::new(interrupt);
                let (timed, server_messages) = super::server_messages::capture(async {
                    match limits.timeout {
                        Some(limit) => {
                            tokio::time::timeout(limit, run_statement(c, &sql, limits.max_rows))
                                .await
                                .map_err(|_| limit)
                        }
                        None => Ok(run_statement(c, &sql, limits.max_rows).await),
                    }
                })
                .await;
                let outcome = match timed {
                    Ok(result) => {
                        statement_guard.finish();
                        if result.is_err()
                            && matches!(connection_type, models::enums::DatabaseType::PostgreSQL)
                        {
                            tx_aborted = true;
                        }
                        result
                    }
                    Err(limit) => {
                        // Guard di-drop (interrupt) selagi koneksi masih hidup,
                        // baru kemudian koneksinya dibuang.
                        drop(statement_guard);
                        // Koneksi masih punya query berjalan / respons tertunda;
                        // tidak boleh dipakai lagi atau kembali ke pool.
                        discard_session_connection(conn.take());
                        set_pid(None);
                        tx_open = false;
                        tx_aborted = false;
                        Err(format!(
                            "Query timed out after {}s. The session connection was closed and its open transaction was rolled back.",
                            limit.as_secs()
                        ))
                    }
                };
                let mut message =
                    session_message(job_id, tab_id, connection_id, &sql, outcome, started);
                message.server_messages = server_messages;
                send(message);
            }
            SessionCommand::ExecuteBatch { job_id, statements } => {
                let started = Instant::now();
                let label = statements
                    .iter()
                    .map(|s| s.sql.as_str())
                    .collect::<Vec<_>>()
                    .join(";\n");
                if conn.is_none() {
                    match acquire(&pool, &connection_type, database_name.as_deref()).await {
                        Ok((c, pid)) => {
                            conn = Some(c);
                            set_pid(pid);
                        }
                        Err(e) => {
                            send(session_message(
                                job_id,
                                tab_id,
                                connection_id,
                                &label,
                                Err(format!("Cannot open session connection: {}", e)),
                                started,
                            ));
                            continue;
                        }
                    }
                }
                let c = conn.as_mut().expect("session connection acquired");
                if tx_aborted {
                    send(session_message(
                        job_id,
                        tab_id,
                        connection_id,
                        &label,
                        Err("Grid changes were not saved: the transaction is aborted by an earlier error. Roll back first.".to_string()),
                        started,
                    ));
                    continue;
                }
                if !tx_open {
                    let begin = match connection_type {
                        models::enums::DatabaseType::MySQL => "START TRANSACTION",
                        models::enums::DatabaseType::MsSQL => "BEGIN TRANSACTION",
                        _ => "BEGIN",
                    };
                    if let Err(e) = run_simple(c, begin).await {
                        send(session_message(
                            job_id,
                            tab_id,
                            connection_id,
                            &label,
                            Err(format!("BEGIN failed: {}", e)),
                            started,
                        ));
                        continue;
                    }
                    tx_open = true;
                }
                let (create, rollback_to, release) =
                    savepoint_sql(&connection_type, &format!("tabular_grid_{job_id}"));
                if let Err(e) = run_simple(c, &create).await {
                    if matches!(connection_type, models::enums::DatabaseType::PostgreSQL) {
                        tx_aborted = true;
                    }
                    send(session_message(
                        job_id,
                        tab_id,
                        connection_id,
                        &label,
                        Err(format!(
                            "Grid changes were not saved: SAVEPOINT failed: {}",
                            e
                        )),
                        started,
                    ));
                    continue;
                }

                let interrupt = match c {
                    SessionConn::Sqlite(sqlite) => {
                        SqliteInterruptHandle::for_connection(sqlite).await
                    }
                    _ => None,
                };
                let statement_guard = SqliteStatementGuard::new(interrupt);
                let batch = run_batch(c, &statements);
                let timed = match limits.timeout {
                    Some(limit) => tokio::time::timeout(limit, batch).await.map_err(|_| limit),
                    None => Ok(batch.await),
                };
                let outcome = match timed {
                    Ok(Ok(total)) => {
                        statement_guard.finish();
                        if let Some(release) = release
                            && let Err(e) = run_simple(c, &release).await
                        {
                            // Savepoint yang tidak dilepas ikut selesai saat
                            // COMMIT/ROLLBACK; perubahan tetap di transaksi.
                            warn!("session: RELEASE SAVEPOINT failed: {}", e);
                        }
                        Ok((Vec::new(), Vec::new(), Some(total), false))
                    }
                    Ok(Err(failure)) => {
                        statement_guard.finish();
                        match run_simple(c, &rollback_to).await {
                            Ok(()) => {
                                // PostgreSQL: kembali ke savepoint memulihkan
                                // transaksi dari status aborted.
                                tx_aborted = false;
                                if let Some(release) = release {
                                    let _ = run_simple(c, &release).await;
                                }
                                Err(format!(
                                    "{failure}. No grid changes were written; the open transaction is unchanged."
                                ))
                            }
                            Err(e) => {
                                if matches!(
                                    connection_type,
                                    models::enums::DatabaseType::PostgreSQL
                                ) {
                                    tx_aborted = true;
                                }
                                Err(format!(
                                    "{failure}. Undoing the grid changes failed ({e}); roll back the transaction."
                                ))
                            }
                        }
                    }
                    Err(limit) => {
                        drop(statement_guard);
                        discard_session_connection(conn.take());
                        set_pid(None);
                        tx_open = false;
                        tx_aborted = false;
                        Err(format!(
                            "Saving grid changes timed out after {}s. The session connection was closed and its open transaction was rolled back.",
                            limit.as_secs()
                        ))
                    }
                };
                send(session_message(
                    job_id,
                    tab_id,
                    connection_id,
                    &label,
                    outcome,
                    started,
                ));
            }
            SessionCommand::Commit { job_id } => {
                let started = Instant::now();
                tx_aborted = false;
                let outcome = finish_tx(conn.as_mut(), &mut tx_open, "COMMIT")
                    .await
                    .map(|(h, r)| (h, r, None, false));
                send(session_message(
                    job_id,
                    tab_id,
                    connection_id,
                    "COMMIT",
                    outcome,
                    started,
                ));
            }
            SessionCommand::Rollback { job_id } => {
                let started = Instant::now();
                tx_aborted = false;
                let outcome = finish_tx(conn.as_mut(), &mut tx_open, "ROLLBACK")
                    .await
                    .map(|(h, r)| (h, r, None, false));
                send(session_message(
                    job_id,
                    tab_id,
                    connection_id,
                    "ROLLBACK",
                    outcome,
                    started,
                ));
            }
            SessionCommand::Close => {
                if tx_open
                    && let Some(c) = conn.as_mut()
                    && let Err(e) = run_simple(c, "ROLLBACK").await
                {
                    warn!("session close: implicit ROLLBACK failed: {}", e);
                }
                break;
            }
        }
    }
    tx_flag.store(false, std::sync::atomic::Ordering::Release);
    debug!("session task for connection {} ended", connection_id);
}

/// Buang koneksi sesi yang tidak boleh dipakai lagi. Koneksi jaringan di-detach
/// lalu ditutup (server me-rollback transaksinya); koneksi SQLite sudah
/// di-interrupt dan di-rollback oleh hook `after_release` pool.
fn discard_session_connection(conn: Option<SessionConn>) {
    match conn {
        Some(SessionConn::MySql(c)) => drop(c.detach()),
        Some(SessionConn::Postgres(c)) => drop(c.detach()),
        Some(SessionConn::Sqlite(c)) => drop(c),
        Some(SessionConn::MsSQL(c)) => drop(c.detach()),
        None => {}
    }
}

async fn finish_tx(
    conn: Option<&mut SessionConn>,
    tx_open: &mut bool,
    verb: &str,
) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let Some(c) = conn else {
        *tx_open = false;
        return Err("No open session connection".to_string());
    };
    if !*tx_open {
        return Err(format!("{}: no transaction is open", verb));
    }
    run_simple(c, verb).await?;
    *tx_open = false;
    Ok((Vec::new(), Vec::new()))
}

/// Keluaran status satu baris untuk perintah transaksi (BEGIN/COMMIT/ROLLBACK).
fn status_output(message: &str) -> StatementOutput {
    (
        vec!["Status".to_string()],
        vec![vec![message.to_string()]],
        None,
        false,
    )
}

/// Koneksi sesi beserta backend pid-nya (bila dialek mendukung cancel di
/// server).
async fn acquire(
    pool: &models::enums::DatabasePool,
    connection_type: &models::enums::DatabaseType,
    database_name: Option<&str>,
) -> Result<(SessionConn, Option<i64>), String> {
    match pool {
        models::enums::DatabasePool::MySQL(p) => {
            let mut conn = p.acquire().await.map_err(|e| e.to_string())?;
            let pid = sqlx::query_scalar::<_, u64>("SELECT CONNECTION_ID()")
                .fetch_one(&mut *conn)
                .await
                .ok()
                .map(|id| id as i64);
            if let Some(db) = database_name.filter(|d| !d.trim().is_empty()) {
                let use_stmt = format!("USE `{}`", db.replace('`', "``"));
                // Protokol teks: `USE` ditolak protokol prepared statement.
                // Hook `after_release` pool mengembalikan database default.
                sqlx::raw_sql(sqlx::AssertSqlSafe(use_stmt))
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok((SessionConn::MySql(conn), pid))
        }
        models::enums::DatabasePool::PostgreSQL(p) => {
            // The pool is already bound to the selected database.
            let mut conn = p.acquire().await.map_err(|e| e.to_string())?;
            let pid = sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
                .fetch_one(&mut *conn)
                .await
                .ok()
                .map(|id| id as i64);
            Ok((SessionConn::Postgres(conn), pid))
        }
        models::enums::DatabasePool::SQLite(p) => Ok((
            SessionConn::Sqlite(p.acquire().await.map_err(|e| e.to_string())?),
            None,
        )),
        models::enums::DatabasePool::MsSQL(p) => {
            let mut conn = p.get().await.map_err(|e| e.to_string())?;
            if let Some(db) = database_name.filter(|d| !d.trim().is_empty()) {
                let use_sql = format!("USE [{}]", db.replace(']', "]]"));
                conn.client_mut()
                    .ok_or_else(|| "MsSQL pooled connection unavailable".to_string())?
                    .simple_query(use_sql.as_str())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok((SessionConn::MsSQL(Box::new(conn)), None))
        }
        _ => Err(format!(
            "Transactions are not supported for {:?}",
            connection_type
        )),
    }
}

async fn run_simple(conn: &mut SessionConn, sql: &str) -> Result<(), String> {
    match conn {
        // Protokol teks: START TRANSACTION / ROLLBACK tidak didukung protokol
        // prepared statement di semua versi server MySQL/MariaDB.
        SessionConn::MySql(c) => sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut **c)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        SessionConn::Postgres(c) => sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut **c)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        SessionConn::Sqlite(c) => sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut **c)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        SessionConn::MsSQL(c) => c
            .client_mut()
            .ok_or_else(|| "MsSQL pooled connection unavailable".to_string())?
            .simple_query(sql)
            .await
            .map_err(|e| e.to_string()),
    }
}

/// Hasil satu statement di sesi: header, baris, jumlah baris terdampak (Some
/// hanya untuk statement pengubah data), dan penanda result set terpotong.
type StatementOutput = (Vec<String>, Vec<Vec<String>>, Option<u64>, bool);

/// Jalankan satu statement di koneksi sesi. Statement pengubah data dijalankan
/// lewat `execute()` supaya jumlah baris terdampak dari driver bisa dilaporkan.
/// Result set dibaca lewat stream dan berhenti setelah `max_rows` baris.
async fn run_statement(
    conn: &mut SessionConn,
    sql: &str,
    max_rows: usize,
) -> Result<StatementOutput, String> {
    let returns_rows = crate::connection::sql::statement_returns_rows(sql);
    // MySQL: satu jalur untuk keduanya, dengan fallback protokol teks untuk
    // statement yang ditolak protokol prepared statement (error 1295).
    if let SessionConn::MySql(c) = conn {
        let (rows, truncated, _stopped, affected) = run_mysql_statement(
            c,
            sql,
            returns_rows,
            max_rows,
            &StopFlag::default(),
            &mut |_| {},
        )
        .await
        .map_err(|e| e.to_string())?;
        if let Some(n) = affected {
            return Ok((Vec::new(), Vec::new(), Some(n), false));
        }
        let headers = rows
            .first()
            .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
            .unwrap_or_default();
        return Ok((
            headers,
            crate::driver_mysql::convert_mysql_rows_to_table_data(rows),
            None,
            truncated,
        ));
    }
    if !returns_rows {
        let affected = match conn {
            // Sudah ditangani di atas.
            SessionConn::MySql(_) => None,
            SessionConn::Postgres(c) => Some(
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .execute(&mut **c)
                    .await
                    .map_err(|e| e.to_string())?
                    .rows_affected(),
            ),
            SessionConn::Sqlite(c) => Some(
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .execute(&mut **c)
                    .await
                    .map_err(|e| e.to_string())?
                    .rows_affected(),
            ),
            // Driver MsSQL mengembalikan hasil lewat jalur query biasa.
            SessionConn::MsSQL(_) => None,
        };
        if let Some(n) = affected {
            return Ok((Vec::new(), Vec::new(), Some(n), false));
        }
    }
    run_query(conn, sql, max_rows)
        .await
        .map(|(h, r, truncated)| (h, r, None, truncated))
}

/// Baca result set di koneksi sesi, paling banyak `max_rows` baris.
/// Mengembalikan header, baris, dan penanda terpotong.
async fn run_query(
    conn: &mut SessionConn,
    sql: &str,
    max_rows: usize,
) -> Result<(Vec<String>, Vec<Vec<String>>, bool), String> {
    match conn {
        SessionConn::MySql(c) => {
            let (rows, truncated, _stopped, _affected) =
                run_mysql_statement(c, sql, true, max_rows, &StopFlag::default(), &mut |_| {})
                    .await
                    .map_err(|e| e.to_string())?;
            let headers = rows
                .first()
                .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
                .unwrap_or_default();
            Ok((
                headers,
                crate::driver_mysql::convert_mysql_rows_to_table_data(rows),
                truncated,
            ))
        }
        SessionConn::Postgres(c) => {
            // Sesi manual-commit tidak punya tombol Stop: flag kosong.
            let (rows, truncated, _stopped) = fetch_rows_limited!(
                sqlx::query(sqlx::AssertSqlSafe(sql)),
                &mut **c,
                max_rows,
                &StopFlag::default()
            )
            .await
            .map_err(|e| e.to_string())?;
            let headers = rows
                .first()
                .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
                .unwrap_or_default();
            Ok((
                headers,
                crate::driver_postgres::convert_postgres_rows_to_table_data(rows),
                truncated,
            ))
        }
        SessionConn::Sqlite(c) => {
            // Sesi manual-commit tidak punya tombol Stop: flag kosong.
            let (rows, truncated, _stopped) = fetch_rows_limited!(
                sqlx::query(sqlx::AssertSqlSafe(sql)),
                &mut **c,
                max_rows,
                &StopFlag::default()
            )
            .await
            .map_err(|e| e.to_string())?;
            let headers = rows
                .first()
                .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
                .unwrap_or_default();
            Ok((
                headers,
                crate::driver_sqlite::convert_sqlite_rows_to_table_data(rows),
                truncated,
            ))
        }
        SessionConn::MsSQL(c) => {
            let client = c
                .client_mut()
                .ok_or_else(|| "MsSQL pooled connection unavailable".to_string())?;
            crate::driver_mssql::run_query_limited(client, sql, max_rows).await
        }
    }
}

/// SQL savepoint per dialek: `(buat, kembali ke, lepas)`. MsSQL tidak punya
/// RELEASE.
fn savepoint_sql(db: &models::enums::DatabaseType, name: &str) -> (String, String, Option<String>) {
    match db {
        models::enums::DatabaseType::MsSQL => (
            format!("SAVE TRANSACTION {name}"),
            format!("ROLLBACK TRANSACTION {name}"),
            None,
        ),
        _ => (
            format!("SAVEPOINT {name}"),
            format!("ROLLBACK TO SAVEPOINT {name}"),
            Some(format!("RELEASE SAVEPOINT {name}")),
        ),
    }
}

/// Jalankan statement grid berurutan dan periksa jumlah baris terdampak.
/// `Ok(total)` bila semua cocok; `Err` menyebut statement yang gagal.
async fn run_batch(
    conn: &mut SessionConn,
    statements: &[super::atomic::TransactionalStatement],
) -> Result<u64, String> {
    let mut total = 0u64;
    for (i, statement) in statements.iter().enumerate() {
        let preview: String = statement.sql.trim().chars().take(80).collect();
        let affected = run_write(conn, &statement.sql)
            .await
            .map_err(|e| format!("Statement {} failed: {e} ({preview})", i + 1))?;
        if let Some(expected) = statement.expected_rows
            && affected != expected
        {
            return Err(format!(
                "Statement {} affected {affected} rows instead of {expected} ({preview})",
                i + 1
            ));
        }
        total += affected;
    }
    Ok(total)
}

/// Jalankan satu statement pengubah data dan kembalikan jumlah baris terdampak.
async fn run_write(conn: &mut SessionConn, sql: &str) -> Result<u64, String> {
    match conn {
        SessionConn::MySql(c) => {
            run_mysql_statement(c, sql, false, 0, &StopFlag::default(), &mut |_| {})
                .await
                .map(|(_, _, _, affected)| affected.unwrap_or(0))
                .map_err(|e| e.to_string())
        }
        SessionConn::Postgres(c) => sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut **c)
            .await
            .map(|r| r.rows_affected())
            .map_err(|e| e.to_string()),
        SessionConn::Sqlite(c) => sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut **c)
            .await
            .map(|r| r.rows_affected())
            .map_err(|e| e.to_string()),
        SessionConn::MsSQL(c) => c
            .client_mut()
            .ok_or_else(|| "MsSQL pooled connection unavailable".to_string())?
            .execute(sql, &[])
            .await
            .map_err(|e| e.to_string()),
    }
}

fn session_message(
    job_id: u64,
    tab_id: Option<usize>,
    connection_id: i64,
    query: &str,
    outcome: Result<StatementOutput, String>,
    started: Instant,
) -> QueryResultMessage {
    match outcome {
        Ok((headers, rows, affected, truncated)) => QueryResultMessage {
            partial: false,
            mongo_find: None,
            stopped: false,
            job_id,
            tab_id,
            connection_id,
            success: true,
            affected_rows: affected.map(|n| n as usize),
            truncated,
            error_location: None,
            timing: None,
            server_messages: Vec::new(),
            headers,
            rows,
            error: None,
            duration: started.elapsed(),
            query: query.to_string(),
            dba_special_mode: None,
            ast_debug_sql: None,
            ast_headers: None,
            column_metadata: None,
        },
        Err(message) => QueryResultMessage {
            partial: false,
            mongo_find: None,
            stopped: false,
            job_id,
            tab_id,
            connection_id,
            success: false,
            headers: vec!["Error".to_string()],
            rows: vec![vec![message.clone()]],
            error: Some(message),
            duration: started.elapsed(),
            query: query.to_string(),
            dba_special_mode: None,
            ast_debug_sql: None,
            ast_headers: None,
            affected_rows: None,
            column_metadata: None,
            truncated: false,
            error_location: None,
            timing: None,
            server_messages: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::atomic::TransactionalStatement;
    use crate::models::enums::{DatabasePool, DatabaseType};
    use std::sync::Arc;
    use std::time::Duration;

    /// Sesi SQLite di file sementara (tabel `t` berisi satu baris `x`) dan
    /// saluran perintah/hasilnya.
    struct Fixture {
        commands: tokio::sync::mpsc::UnboundedSender<SessionCommand>,
        results: std::sync::mpsc::Receiver<QueryResultMessage>,
        path: std::path::PathBuf,
        next_job: u64,
    }

    impl Fixture {
        async fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "tabular_session_{tag}_{}_{}.db",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.subsec_nanos())
                    .unwrap_or_default()
            ));
            let url = format!("sqlite://{}?mode=rwc", path.display());
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(2)
                .connect(&url)
                .await
                .expect("sqlite file");
            for stmt in [
                "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)",
                "INSERT INTO t VALUES (1, 'x')",
            ] {
                sqlx::query(stmt).execute(&pool).await.expect("seed");
            }
            let (commands, rx) = tokio::sync::mpsc::unbounded_channel();
            let (result_tx, results) = std::sync::mpsc::channel();
            tokio::spawn(run_session(
                DatabasePool::SQLite(Arc::new(pool)),
                DatabaseType::SQLite,
                None,
                1,
                None,
                SessionLimits {
                    max_rows: 100,
                    timeout: None,
                },
                rx,
                result_tx,
                None,
                Default::default(),
                Default::default(),
            ));
            Self {
                commands,
                results,
                path,
                next_job: 1,
            }
        }

        fn send(&mut self, make: impl FnOnce(u64) -> SessionCommand) -> QueryResultMessage {
            let job_id = self.next_job;
            self.next_job += 1;
            self.commands.send(make(job_id)).expect("session alive");
            let msg =
                tokio::task::block_in_place(|| self.results.recv_timeout(Duration::from_secs(10)))
                    .expect("session result");
            assert_eq!(msg.job_id, job_id);
            msg
        }

        fn exec(&mut self, sql: &str) -> QueryResultMessage {
            let sql = sql.to_string();
            self.send(move |job_id| SessionCommand::Execute { job_id, sql })
        }

        fn batch(&mut self, statements: Vec<TransactionalStatement>) -> QueryResultMessage {
            self.send(move |job_id| SessionCommand::ExecuteBatch { job_id, statements })
        }

        fn names(&mut self) -> Vec<String> {
            let msg = self.exec("SELECT name FROM t ORDER BY id");
            assert!(msg.success, "{:?}", msg.error);
            msg.rows.into_iter().map(|r| r[0].clone()).collect()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.commands.send(SessionCommand::Close);
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn st(sql: &str, expected: u64) -> TransactionalStatement {
        TransactionalStatement {
            sql: sql.to_string(),
            expected_rows: Some(expected),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn grid_batch_runs_inside_open_transaction() {
        let mut f = Fixture::new("open").await;
        assert!(f.exec("INSERT INTO t VALUES (2, 'a')").success);
        let msg = f.batch(vec![st("UPDATE t SET name = 'b' WHERE id = 1", 1)]);
        assert!(msg.success, "{:?}", msg.error);
        assert_eq!(msg.affected_rows, Some(1));
        assert_eq!(f.names(), vec!["b".to_string(), "a".to_string()]);
        let rollback = f.send(|job_id| SessionCommand::Rollback { job_id });
        assert!(rollback.success, "{:?}", rollback.error);
        // Batch tidak meng-commit: ROLLBACK membatalkan keduanya.
        assert_eq!(f.names(), vec!["x".to_string()]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn grid_batch_failure_rolls_back_to_savepoint() {
        let mut f = Fixture::new("fail").await;
        assert!(f.exec("INSERT INTO t VALUES (2, 'a')").success);
        let msg = f.batch(vec![
            st("UPDATE t SET name = 'u' WHERE id = 1", 1),
            st("UPDATE t SET name = 'v' WHERE id = 99", 1),
        ]);
        assert!(!msg.success);
        let error = msg.error.unwrap_or_default();
        assert!(error.contains("Statement 2"), "{error}");
        let commit = f.send(|job_id| SessionCommand::Commit { job_id });
        assert!(commit.success, "{:?}", commit.error);
        // Insert sebelum batch tetap ada; update pertama batch dibatalkan.
        assert_eq!(f.names(), vec!["x".to_string(), "a".to_string()]);
    }

    #[test]
    fn savepoint_sql_per_dialect() {
        for db in [
            DatabaseType::PostgreSQL,
            DatabaseType::MySQL,
            DatabaseType::SQLite,
        ] {
            assert_eq!(
                savepoint_sql(&db, "sp"),
                (
                    "SAVEPOINT sp".to_string(),
                    "ROLLBACK TO SAVEPOINT sp".to_string(),
                    Some("RELEASE SAVEPOINT sp".to_string())
                )
            );
        }
        assert_eq!(
            savepoint_sql(&DatabaseType::MsSQL, "sp"),
            (
                "SAVE TRANSACTION sp".to_string(),
                "ROLLBACK TRANSACTION sp".to_string(),
                None
            )
        );
    }
}
