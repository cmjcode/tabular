use std::collections::{HashMap, HashSet};

use crate::models::enums::{DatabasePool, DatabaseType, DbaMonitorTab, ProcessStateFilter};
use crate::models::structs::{DbaMonitorState, ProcessInfo};
use eframe::egui;
use sqlx::{Column, Row};

/// Action triggered from the DBA Monitor UI
#[derive(Debug, Clone, PartialEq)]
pub enum DbaAction {
    Refresh,
    CancelQuery(i64),
    KillProcess(i64),
    OpenInSqlTab(String),
    /// Muat ulang daftar slow statement di tab Dashboard.
    RefreshSlowStatements,
    /// Muat lock yang dipegang dan ditunggu sesi `pid`.
    LoadLockDetails(i64),
}

/// Satu lock milik sebuah sesi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockDetail {
    pub resource: String,
    pub mode: String,
    /// `false` = sedang menunggu lock ini.
    pub granted: bool,
    pub object: Option<String>,
}

/// Query lock milik sesi `pid` per engine; `None` bila engine tidak
/// mendukung. `pid` angka (`i64`), tidak pernah teks yang disisipkan.
pub fn lock_details_query(db_type: &DatabaseType, pid: i64) -> Option<String> {
    match db_type {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT l.locktype AS resource, l.mode AS mode, \
CASE WHEN l.granted THEN 1 ELSE 0 END AS granted, \
COALESCE(c.relname::text, '') AS object \
FROM pg_locks l LEFT JOIN pg_class c ON l.relation = c.oid \
WHERE l.pid = {pid} ORDER BY l.granted, l.locktype"
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT l.LOCK_TYPE AS resource, l.LOCK_MODE AS mode, \
CASE WHEN l.LOCK_STATUS = 'GRANTED' THEN 1 ELSE 0 END AS granted, \
COALESCE(CONCAT_WS('.', l.OBJECT_SCHEMA, l.OBJECT_NAME, l.INDEX_NAME), '') AS object \
FROM performance_schema.data_locks l \
JOIN performance_schema.threads t ON t.THREAD_ID = l.THREAD_ID \
WHERE t.PROCESSLIST_ID = {pid}"
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT resource_type AS resource, request_mode AS mode, \
CASE WHEN request_status = 'GRANT' THEN 1 ELSE 0 END AS granted, \
CASE WHEN resource_type = 'OBJECT' \
THEN COALESCE(OBJECT_SCHEMA_NAME(resource_associated_entity_id, resource_database_id) + '.' \
+ OBJECT_NAME(resource_associated_entity_id, resource_database_id), '') \
ELSE COALESCE(LTRIM(RTRIM(resource_description)), '') END AS object \
FROM sys.dm_tran_locks WHERE request_session_id = {pid}"
        )),
        _ => None,
    }
}

/// Baris hasil [`lock_details_query`] menjadi [`LockDetail`].
pub fn parse_lock_details(headers: &[String], rows: &[Vec<String>]) -> Vec<LockDetail> {
    let idx = |name: &str| headers.iter().position(|h| h.eq_ignore_ascii_case(name));
    let get = |row: &Vec<String>, name: &str| {
        idx(name)
            .and_then(|i| row.get(i))
            .map(|v| v.trim().to_string())
            .filter(|v| v != "NULL")
            .unwrap_or_default()
    };
    rows.iter()
        .map(|row| {
            let granted = get(row, "granted");
            let object = get(row, "object");
            LockDetail {
                resource: get(row, "resource"),
                mode: get(row, "mode"),
                granted: granted == "1" || granted.eq_ignore_ascii_case("true"),
                object: (!object.is_empty()).then_some(object),
            }
        })
        .collect()
}

/// Ambil lock milik sesi `pid` (PostgreSQL, MySQL 8, SQL Server).
pub async fn fetch_lock_details(
    pool: &DatabasePool,
    db_type: &DatabaseType,
    pid: i64,
) -> Result<Vec<LockDetail>, String> {
    let sql = lock_details_query(db_type, pid)
        .ok_or_else(|| "Lock details are not available for this database".to_string())?;
    let (headers, rows) = query_string_rows(pool, &sql).await?;
    Ok(parse_lock_details(&headers, &rows))
}

/// Fetch processlist asynchronously directly from the connection pool
pub async fn fetch_dba_processes(
    pool: &DatabasePool,
    db_type: &DatabaseType,
) -> Result<Vec<ProcessInfo>, String> {
    let query = get_processlist_query(db_type);
    log::debug!(
        "[DBA-MONITOR] Fetching processes for db_type={:?}...",
        db_type
    );
    match (db_type, pool) {
        (DatabaseType::PostgreSQL, DatabasePool::PostgreSQL(pg_pool)) => {
            let fut = sqlx::query(sqlx::AssertSqlSafe(query)).fetch_all(&**pg_pool);
            let rows = tokio::time::timeout(std::time::Duration::from_secs(5), fut)
                .await
                .map_err(|_| "Fetching PostgreSQL processes timed out after 5s".to_string())?
                .map_err(|e| e.to_string())?;

            let mut header_names = Vec::new();
            if let Some(first) = rows.first() {
                header_names = first
                    .columns()
                    .iter()
                    .map(|c| c.name().to_string())
                    .collect();
            }
            let mut string_rows = Vec::new();
            for r in rows {
                let mut row_vals = Vec::new();
                for (idx, _col) in r.columns().iter().enumerate() {
                    let val_str: String = if let Ok(s) = r.try_get::<String, _>(idx) {
                        s
                    } else if let Ok(i) = r.try_get::<i64, _>(idx) {
                        i.to_string()
                    } else if let Ok(i) = r.try_get::<i32, _>(idx) {
                        i.to_string()
                    } else if let Ok(f) = r.try_get::<f64, _>(idx) {
                        f.to_string()
                    } else {
                        String::new()
                    };
                    row_vals.push(val_str);
                }
                string_rows.push(row_vals);
            }
            log::debug!(
                "[DBA-MONITOR] PostgreSQL processes fetched: {} rows",
                string_rows.len()
            );
            Ok(parse_processlist_rows(&header_names, &string_rows, db_type))
        }
        (DatabaseType::MySQL, DatabasePool::MySQL(my_pool)) => {
            let fut = sqlx::query(sqlx::AssertSqlSafe(query)).fetch_all(&**my_pool);
            let rows = tokio::time::timeout(std::time::Duration::from_secs(5), fut)
                .await
                .map_err(|_| "Fetching MySQL processlist timed out after 5s".to_string())?
                .map_err(|e| e.to_string())?;

            let mut header_names = Vec::new();
            if let Some(first) = rows.first() {
                header_names = first
                    .columns()
                    .iter()
                    .map(|c| c.name().to_string())
                    .collect();
            }
            let mut string_rows = Vec::new();
            for r in rows {
                let mut row_vals = Vec::new();
                for (idx, _col) in r.columns().iter().enumerate() {
                    let val_str: String = if let Ok(s) = r.try_get::<String, _>(idx) {
                        s
                    } else if let Ok(i) = r.try_get::<i64, _>(idx) {
                        i.to_string()
                    } else if let Ok(i) = r.try_get::<u64, _>(idx) {
                        i.to_string()
                    } else if let Ok(i) = r.try_get::<i32, _>(idx) {
                        i.to_string()
                    } else if let Ok(f) = r.try_get::<f64, _>(idx) {
                        f.to_string()
                    } else {
                        String::new()
                    };
                    row_vals.push(val_str);
                }
                string_rows.push(row_vals);
            }
            log::debug!(
                "[DBA-MONITOR] MySQL processes fetched: {} rows",
                string_rows.len()
            );
            Ok(parse_processlist_rows(&header_names, &string_rows, db_type))
        }
        (DatabaseType::SQLite, DatabasePool::SQLite(sq_pool)) => {
            let fut = sqlx::query(sqlx::AssertSqlSafe(query)).fetch_all(&**sq_pool);
            let rows = tokio::time::timeout(std::time::Duration::from_secs(5), fut)
                .await
                .map_err(|_| "Fetching SQLite processes timed out after 5s".to_string())?
                .map_err(|e| e.to_string())?;

            let mut header_names = Vec::new();
            if let Some(first) = rows.first() {
                header_names = first
                    .columns()
                    .iter()
                    .map(|c| c.name().to_string())
                    .collect();
            }
            let mut string_rows = Vec::new();
            for r in rows {
                let mut row_vals = Vec::new();
                for (idx, _col) in r.columns().iter().enumerate() {
                    let val_str: String = if let Ok(s) = r.try_get::<String, _>(idx) {
                        s
                    } else if let Ok(i) = r.try_get::<i64, _>(idx) {
                        i.to_string()
                    } else {
                        String::new()
                    };
                    row_vals.push(val_str);
                }
                string_rows.push(row_vals);
            }
            log::debug!(
                "[DBA-MONITOR] SQLite processes fetched: {} rows",
                string_rows.len()
            );
            Ok(parse_processlist_rows(&header_names, &string_rows, db_type))
        }
        (DatabaseType::MsSQL, DatabasePool::MsSQL(ms_pool)) => {
            fetch_mssql_snapshot(ms_pool.clone())
                .await
                .map(|s| s.processes)
        }
        _ => Err("Database engine not supported for live process monitor".to_string()),
    }
}

/// Hasil satu refresh Process Monitor.
#[derive(Debug, Clone, Default)]
pub struct DbaSnapshot {
    pub processes: Vec<ProcessInfo>,
    /// Sesi Tabular sendiri (SQL Server `@@SPID`); tidak boleh di-KILL.
    pub own_pid: Option<i64>,
    /// Pesan informasi (mis. info blocking tidak tersedia).
    pub notice: Option<String>,
}

/// Process list plus info pendukung: sesi sendiri (SQL Server) dan lock
/// wait MySQL. Kegagalan membaca lock wait tidak pernah menggagalkan
/// process list.
pub async fn fetch_dba_snapshot(
    pool: &DatabasePool,
    db_type: &DatabaseType,
) -> Result<DbaSnapshot, String> {
    match (db_type, pool) {
        (DatabaseType::MsSQL, DatabasePool::MsSQL(ms_pool)) => {
            fetch_mssql_snapshot(ms_pool.clone()).await
        }
        (DatabaseType::MySQL, DatabasePool::MySQL(_)) => {
            let mut processes = fetch_dba_processes(pool, db_type).await?;
            let first = query_string_rows(pool, MYSQL8_LOCK_WAITS_SQL)
                .await
                .map(|(h, r)| parse_lock_wait_rows(&h, &r));
            let second = if first.is_ok() {
                Err(String::new())
            } else {
                query_string_rows(pool, MYSQL57_LOCK_WAITS_SQL)
                    .await
                    .map(|(h, r)| parse_lock_wait_rows(&h, &r))
            };
            let (waits, notice) = merge_lock_wait_attempts([first, second]);
            apply_lock_waits(&mut processes, &waits);
            Ok(DbaSnapshot {
                processes,
                own_pid: None,
                notice,
            })
        }
        _ => Ok(DbaSnapshot {
            processes: fetch_dba_processes(pool, db_type).await?,
            own_pid: None,
            notice: None,
        }),
    }
}

/// Sesi SQL Server plus `@@SPID` (batch yang sama, result set kedua).
async fn fetch_mssql_snapshot(
    ms_pool: std::sync::Arc<mssql_driver_pool::Pool>,
) -> Result<DbaSnapshot, String> {
    let db_type = DatabaseType::MsSQL;
    let batch = format!(
        "{}\nSELECT @@SPID AS own_session;",
        get_processlist_query(&db_type)
    );
    let fut = crate::driver_mssql::execute_query_multi(ms_pool, &batch);
    let sets = tokio::time::timeout(std::time::Duration::from_secs(5), fut)
        .await
        .map_err(|_| "Fetching SQL Server sessions timed out after 5s".to_string())??;
    let mut sets = sets.into_iter().filter(|(h, _)| !h.is_empty());
    let (headers, rows) = sets.next().unwrap_or_default();
    let own_pid = sets
        .next()
        .and_then(|(_, rows)| rows.first().and_then(|r| r.first()).cloned())
        .and_then(|v| v.trim().parse::<i64>().ok());
    Ok(DbaSnapshot {
        processes: parse_processlist_rows(&headers, &rows, &db_type),
        own_pid,
        notice: None,
    })
}

/// Jalankan query baca dan kembalikan header + baris sebagai teks
/// (PostgreSQL, MySQL, SQL Server). Batas waktu 5 detik.
pub(crate) async fn query_string_rows(
    pool: &DatabasePool,
    sql: &str,
) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let timeout = std::time::Duration::from_secs(5);
    let timed_out = || format!("Query timed out after {}s", timeout.as_secs());
    fn cells<R: Row>(
        rows: &[R],
        cell: impl Fn(&R, usize) -> String,
    ) -> (Vec<String>, Vec<Vec<String>>) {
        let headers = rows
            .first()
            .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
            .unwrap_or_default();
        let data = rows
            .iter()
            .map(|r| (0..r.columns().len()).map(|i| cell(r, i)).collect())
            .collect();
        (headers, data)
    }
    match pool {
        DatabasePool::PostgreSQL(pg) => {
            let rows = tokio::time::timeout(
                timeout,
                sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).fetch_all(&**pg),
            )
            .await
            .map_err(|_| timed_out())?
            .map_err(|e| e.to_string())?;
            Ok(cells(&rows, |r, i| {
                r.try_get::<String, _>(i)
                    .or_else(|_| r.try_get::<i64, _>(i).map(|v| v.to_string()))
                    .or_else(|_| r.try_get::<i32, _>(i).map(|v| v.to_string()))
                    .or_else(|_| r.try_get::<bool, _>(i).map(|v| v.to_string()))
                    .unwrap_or_default()
            }))
        }
        DatabasePool::MySQL(my) => {
            let rows = tokio::time::timeout(
                timeout,
                sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).fetch_all(&**my),
            )
            .await
            .map_err(|_| timed_out())?
            .map_err(|e| e.to_string())?;
            Ok(cells(&rows, |r, i| {
                r.try_get::<String, _>(i)
                    .or_else(|_| r.try_get::<i64, _>(i).map(|v| v.to_string()))
                    .or_else(|_| r.try_get::<u64, _>(i).map(|v| v.to_string()))
                    .or_else(|_| r.try_get::<i32, _>(i).map(|v| v.to_string()))
                    .unwrap_or_default()
            }))
        }
        DatabasePool::MsSQL(ms) => {
            let sets = tokio::time::timeout(
                timeout,
                crate::driver_mssql::execute_query_multi(ms.clone(), sql),
            )
            .await
            .map_err(|_| timed_out())??;
            Ok(sets
                .into_iter()
                .rev()
                .find(|(h, _)| !h.is_empty())
                .unwrap_or_default())
        }
        _ => Err("Not supported for this database".to_string()),
    }
}

/// KILL yang diizinkan: sesi sistem SQL Server (`session_id <= 50`) dan sesi
/// Tabular sendiri ditolak sebelum SQL apa pun dikirim.
pub fn kill_allowed(
    db_type: &DatabaseType,
    pid: i64,
    own_pid: Option<i64>,
) -> Result<(), &'static str> {
    if own_pid == Some(pid) {
        return Err("This is Tabular's own session");
    }
    if *db_type == DatabaseType::MsSQL && pid <= 50 {
        return Err("System sessions cannot be killed");
    }
    Ok(())
}

/// Lock wait MySQL 8: `performance_schema.data_lock_waits` (InnoDB) plus
/// metadata lock yang menunggu (`metadata_locks`, kasus DDL tertahan).
pub(crate) const MYSQL8_LOCK_WAITS_SQL: &str = "\
SELECT t_req.PROCESSLIST_ID AS waiting_pid, t_blk.PROCESSLIST_ID AS blocking_pid, \
COALESCE(CONCAT_WS(' ', l.LOCK_TYPE, l.LOCK_MODE, 'on', CONCAT_WS('.', l.OBJECT_SCHEMA, l.OBJECT_NAME)), '') AS detail \
FROM performance_schema.data_lock_waits w \
JOIN performance_schema.threads t_req ON t_req.THREAD_ID = w.REQUESTING_THREAD_ID \
JOIN performance_schema.threads t_blk ON t_blk.THREAD_ID = w.BLOCKING_THREAD_ID \
LEFT JOIN performance_schema.data_locks l ON l.ENGINE_LOCK_ID = w.REQUESTING_ENGINE_LOCK_ID AND l.ENGINE = w.ENGINE \
WHERE t_req.PROCESSLIST_ID IS NOT NULL AND t_blk.PROCESSLIST_ID IS NOT NULL \
UNION ALL \
SELECT t_req.PROCESSLIST_ID, t_blk.PROCESSLIST_ID, \
COALESCE(CONCAT_WS(' ', 'METADATA', p.LOCK_TYPE, 'on', CONCAT_WS('.', p.OBJECT_SCHEMA, p.OBJECT_NAME)), '') \
FROM performance_schema.metadata_locks p \
JOIN performance_schema.metadata_locks g ON g.OBJECT_TYPE = p.OBJECT_TYPE \
AND g.OBJECT_SCHEMA <=> p.OBJECT_SCHEMA AND g.OBJECT_NAME <=> p.OBJECT_NAME \
AND g.LOCK_STATUS = 'GRANTED' AND g.OWNER_THREAD_ID <> p.OWNER_THREAD_ID \
JOIN performance_schema.threads t_req ON t_req.THREAD_ID = p.OWNER_THREAD_ID \
JOIN performance_schema.threads t_blk ON t_blk.THREAD_ID = g.OWNER_THREAD_ID \
WHERE p.LOCK_STATUS = 'PENDING' AND t_req.PROCESSLIST_ID IS NOT NULL AND t_blk.PROCESSLIST_ID IS NOT NULL";

/// Lock wait MySQL 5.7: `information_schema.INNODB_LOCK_WAITS`.
pub(crate) const MYSQL57_LOCK_WAITS_SQL: &str = "\
SELECT r.trx_mysql_thread_id AS waiting_pid, b.trx_mysql_thread_id AS blocking_pid, \
COALESCE(CONCAT_WS(' ', l.lock_type, l.lock_mode, 'on', l.lock_table), '') AS detail \
FROM information_schema.INNODB_LOCK_WAITS w \
JOIN information_schema.INNODB_TRX r ON r.trx_id = w.requesting_trx_id \
JOIN information_schema.INNODB_TRX b ON b.trx_id = w.blocking_trx_id \
LEFT JOIN information_schema.INNODB_LOCKS l ON l.lock_id = w.requested_lock_id";

/// Banner saat info blocking MySQL tidak bisa dibaca.
pub const MYSQL_BLOCKING_UNAVAILABLE: &str =
    "Blocking info unavailable: needs PROCESS privilege / performance_schema";

/// Satu lock wait: (pid menunggu, pid pemblokir, detail).
pub type LockWait = (i64, i64, String);

fn parse_lock_wait_rows(headers: &[String], rows: &[Vec<String>]) -> Vec<LockWait> {
    let idx = |name: &str| headers.iter().position(|h| h.eq_ignore_ascii_case(name));
    let (Some(w), Some(b)) = (idx("waiting_pid"), idx("blocking_pid")) else {
        return Vec::new();
    };
    let d = idx("detail");
    rows.iter()
        .filter_map(|r| {
            let waiting = r.get(w)?.trim().parse::<i64>().ok()?;
            let blocking = r.get(b)?.trim().parse::<i64>().ok()?;
            let detail = d.and_then(|i| r.get(i)).cloned().unwrap_or_default();
            (waiting != blocking).then_some((waiting, blocking, detail))
        })
        .collect()
}

/// Pilih hasil lock wait: MySQL 8 lebih dulu, lalu 5.7; keduanya gagal =
/// daftar kosong plus banner (process list tetap tampil).
pub fn merge_lock_wait_attempts(
    results: [Result<Vec<LockWait>, String>; 2],
) -> (Vec<LockWait>, Option<String>) {
    for result in results {
        if let Ok(waits) = result {
            return (waits, None);
        }
    }
    (Vec::new(), Some(MYSQL_BLOCKING_UNAVAILABLE.to_string()))
}

/// Gabungkan lock wait ke process list: `blocked_by` = pemblokir pertama,
/// `wait_event` = detail lock; lalu tandai ulang `is_blocking`.
pub fn apply_lock_waits(processes: &mut [ProcessInfo], waits: &[LockWait]) {
    for (waiting, blocking, detail) in waits {
        if let Some(p) = processes.iter_mut().find(|p| p.pid == *waiting) {
            if p.blocked_by.is_none() {
                p.blocked_by = Some(*blocking);
                if !detail.trim().is_empty() {
                    p.wait_event = Some(detail.clone());
                }
            }
        }
    }
    let blockers: HashSet<i64> = processes.iter().filter_map(|p| p.blocked_by).collect();
    for p in processes.iter_mut() {
        if blockers.contains(&p.pid) {
            p.is_blocking = true;
        }
    }
}

/// Execute a cancel or kill command on the database pool
pub async fn execute_dba_command(pool: &DatabasePool, query: &str) -> Result<(), String> {
    let query_owned = query.to_string();
    match pool {
        DatabasePool::PostgreSQL(pg_pool) => {
            sqlx::query(sqlx::AssertSqlSafe(query_owned))
                .execute(&**pg_pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        DatabasePool::MySQL(my_pool) => {
            sqlx::query(sqlx::AssertSqlSafe(query_owned))
                .execute(&**my_pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        DatabasePool::SQLite(sq_pool) => {
            sqlx::query(sqlx::AssertSqlSafe(query_owned))
                .execute(&**sq_pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        DatabasePool::MsSQL(ms_pool) => {
            crate::driver_mssql::execute_query_multi(ms_pool.clone(), &query_owned).await?;
            Ok(())
        }
        _ => Err("Unsupported database pool for DBA command".to_string()),
    }
}

/// SQL query generator for fetching process list and lock status
pub fn get_processlist_query(db_type: &DatabaseType) -> &'static str {
    match db_type {
        DatabaseType::PostgreSQL => {
            r#"SELECT 
    a.pid, 
    COALESCE(a.usename, '') AS usename, 
    COALESCE(a.datname, '') AS datname, 
    COALESCE(CAST(a.client_addr AS TEXT), 'local') AS client_addr, 
    COALESCE(a.state, 'unknown') AS state, 
    COALESCE(EXTRACT(EPOCH FROM (now() - a.query_start)), 0.0) AS duration_secs, 
    COALESCE(a.wait_event_type || ': ' || a.wait_event, '') AS wait_event, 
    COALESCE(a.query, '') AS query_text,
    CASE WHEN EXISTS (
        SELECT 1 FROM pg_locks bl 
        JOIN pg_locks bld ON bl.locktype = bld.locktype 
          AND bl.database IS NOT DISTINCT FROM bld.database 
          AND bl.relation IS NOT DISTINCT FROM bld.relation 
          AND bl.page IS NOT DISTINCT FROM bld.page 
          AND bl.tuple IS NOT DISTINCT FROM bld.tuple 
          AND bl.virtualxid IS NOT DISTINCT FROM bld.virtualxid 
          AND bl.transactionid IS NOT DISTINCT FROM bld.transactionid 
          AND bl.classid IS NOT DISTINCT FROM bld.classid 
          AND bl.objid IS NOT DISTINCT FROM bld.objid 
          AND bl.objsubid IS NOT DISTINCT FROM bld.objsubid 
        WHERE bl.pid = a.pid AND bl.granted AND NOT bld.granted AND bld.pid <> a.pid
    ) THEN 1 ELSE 0 END AS is_blocking,
    (
        SELECT bld_p.pid FROM pg_locks my_l
        JOIN pg_locks bld_l ON my_l.locktype = bld_l.locktype 
          AND my_l.database IS NOT DISTINCT FROM bld_l.database 
          AND my_l.relation IS NOT DISTINCT FROM bld_l.relation 
          AND my_l.page IS NOT DISTINCT FROM bld_l.page 
          AND my_l.tuple IS NOT DISTINCT FROM bld_l.tuple 
          AND my_l.virtualxid IS NOT DISTINCT FROM bld_l.virtualxid 
          AND my_l.transactionid IS NOT DISTINCT FROM bld_l.transactionid 
          AND my_l.classid IS NOT DISTINCT FROM bld_l.classid 
          AND my_l.objid IS NOT DISTINCT FROM bld_l.objid 
          AND my_l.objsubid IS NOT DISTINCT FROM bld_l.objsubid 
        JOIN pg_stat_activity bld_p ON bld_l.pid = bld_p.pid
        WHERE my_l.pid = a.pid AND NOT my_l.granted AND bld_l.granted AND bld_l.pid <> a.pid
        LIMIT 1
    ) AS blocked_by
FROM pg_stat_activity a
WHERE a.pid <> pg_backend_pid()
ORDER BY is_blocking DESC, duration_secs DESC;"#
        }
        DatabaseType::MySQL => {
            r#"SELECT 
    ID, 
    COALESCE(USER, '') AS USER, 
    COALESCE(HOST, '') AS HOST, 
    COALESCE(DB, '') AS DB, 
    COALESCE(COMMAND, '') AS COMMAND, 
    COALESCE(TIME, 0) AS TIME, 
    COALESCE(STATE, '') AS STATE, 
    COALESCE(INFO, '') AS INFO
FROM information_schema.PROCESSLIST 
WHERE ID <> CONNECTION_ID() 
ORDER BY TIME DESC;"#
        }
        DatabaseType::MsSQL => {
            r#"SELECT 
    s.session_id, 
    COALESCE(s.login_name, '') AS login_name, 
    COALESCE(DB_NAME(r.database_id), '') AS db_name, 
    COALESCE(s.host_name, '') AS host_name, 
    COALESCE(r.status, s.status, '') AS status, 
    COALESCE(r.total_elapsed_time / 1000.0, 0.0) AS duration_secs, 
    COALESCE(r.wait_type, '') AS wait_event, 
    COALESCE(t.text, '') AS query_text, 
    COALESCE(r.blocking_session_id, 0) AS blocking_session_id
FROM sys.dm_exec_sessions s
LEFT JOIN sys.dm_exec_requests r ON s.session_id = r.session_id
OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) t 
WHERE s.session_id <> @@SPID AND s.is_user_process = 1
ORDER BY duration_secs DESC;"#
        }
        DatabaseType::SQLite => {
            r#"SELECT 1 AS pid, 'main' AS user, 'main' AS db, 'local' AS host, 'active' AS state, 0.0 AS duration_secs, '' AS wait_event, 'PRAGMA database_list;' AS query_text, 0 AS is_blocking, NULL AS blocked_by;"#
        }
        _ => "SELECT 1 WHERE 1=0;",
    }
}

/// Generate SQL statement to cancel a query
pub fn get_cancel_query(db_type: &DatabaseType, pid: i64) -> Option<String> {
    match db_type {
        DatabaseType::PostgreSQL => Some(format!("SELECT pg_cancel_backend({});", pid)),
        DatabaseType::MySQL => Some(format!("KILL QUERY {};", pid)),
        DatabaseType::MsSQL => Some(format!("KILL {};", pid)), // MSSQL kills session
        _ => None,
    }
}

/// Generate SQL statement to kill / terminate a process
pub fn get_kill_query(db_type: &DatabaseType, pid: i64) -> Option<String> {
    match db_type {
        DatabaseType::PostgreSQL => Some(format!("SELECT pg_terminate_backend({});", pid)),
        DatabaseType::MySQL => Some(format!("KILL {};", pid)),
        DatabaseType::MsSQL => Some(format!("KILL {};", pid)),
        _ => None,
    }
}

/// Parse raw database query result into standard `Vec<ProcessInfo>`
pub fn parse_processlist_rows(
    headers: &[String],
    rows: &[Vec<String>],
    db_type: &DatabaseType,
) -> Vec<ProcessInfo> {
    let mut header_map = HashMap::new();
    for (i, h) in headers.iter().enumerate() {
        header_map.insert(h.to_lowercase(), i);
    }

    let mut result = Vec::new();

    for row in rows {
        let get_val = |key: &str| -> String {
            if let Some(&idx) = header_map.get(key) {
                row.get(idx).cloned().unwrap_or_default()
            } else {
                String::new()
            }
        };

        match db_type {
            DatabaseType::PostgreSQL => {
                let pid = get_val("pid").parse::<i64>().unwrap_or(0);
                if pid == 0 {
                    continue;
                }
                let user = get_val("usename");
                let db = get_val("datname");
                let host = get_val("client_addr");
                let state = get_val("state");
                let duration_secs = get_val("duration_secs").parse::<f64>().unwrap_or(0.0);
                let wait_event_raw = get_val("wait_event");
                let wait_event = if wait_event_raw.trim().is_empty() || wait_event_raw == ":" {
                    None
                } else {
                    Some(wait_event_raw)
                };
                let query = get_val("query_text");
                let is_blocking = get_val("is_blocking") == "1";
                let blocked_by = get_val("blocked_by")
                    .parse::<i64>()
                    .ok()
                    .filter(|&id| id > 0);

                result.push(ProcessInfo {
                    pid,
                    user,
                    db,
                    host,
                    state,
                    duration_secs,
                    wait_event,
                    query,
                    is_blocking,
                    blocked_by,
                });
            }
            DatabaseType::MySQL => {
                let pid = get_val("id").parse::<i64>().unwrap_or(0);
                if pid == 0 {
                    continue;
                }
                let user = get_val("user");
                let db = get_val("db");
                let host = get_val("host");
                let command = get_val("command");
                let state_raw = get_val("state");
                let duration_secs = get_val("time").parse::<f64>().unwrap_or(0.0);
                let query = get_val("info");

                let state = if !state_raw.is_empty() {
                    state_raw
                } else {
                    command.clone()
                };

                let is_waiting = state.to_lowercase().contains("lock")
                    || state.to_lowercase().contains("waiting");

                result.push(ProcessInfo {
                    pid,
                    user,
                    db,
                    host,
                    state,
                    duration_secs,
                    wait_event: if is_waiting {
                        Some("Locked/Waiting".to_string())
                    } else {
                        None
                    },
                    query,
                    is_blocking: false,
                    blocked_by: None,
                });
            }
            DatabaseType::MsSQL => {
                let pid = get_val("session_id").parse::<i64>().unwrap_or(0);
                if pid == 0 {
                    continue;
                }
                let user = get_val("login_name");
                let db = get_val("db_name");
                let host = get_val("host_name");
                let state = get_val("status");
                let duration_secs = get_val("duration_secs").parse::<f64>().unwrap_or(0.0);
                let wait_event_raw = get_val("wait_event");
                let wait_event = if wait_event_raw.trim().is_empty() {
                    None
                } else {
                    Some(wait_event_raw)
                };
                let query = get_val("query_text");
                let blocking_id = get_val("blocking_session_id").parse::<i64>().unwrap_or(0);
                let blocked_by = if blocking_id > 0 && blocking_id != pid {
                    Some(blocking_id)
                } else {
                    None
                };

                result.push(ProcessInfo {
                    pid,
                    user,
                    db,
                    host,
                    state,
                    duration_secs,
                    wait_event,
                    query,
                    is_blocking: false, // Calculated in lock tree pass
                    blocked_by,
                });
            }
            _ => {
                let pid = get_val("pid").parse::<i64>().unwrap_or(1);
                result.push(ProcessInfo {
                    pid,
                    user: get_val("user"),
                    db: get_val("db"),
                    host: get_val("host"),
                    state: get_val("state"),
                    duration_secs: get_val("duration_secs").parse::<f64>().unwrap_or(0.0),
                    wait_event: None,
                    query: get_val("query_text"),
                    is_blocking: false,
                    blocked_by: None,
                });
            }
        }
    }

    // Post-process blocking flags for MySQL/MSSQL if blocked_by is present
    let blocked_ids: HashSet<i64> = result.iter().filter_map(|p| p.blocked_by).collect();
    for p in &mut result {
        if blocked_ids.contains(&p.pid) {
            p.is_blocking = true;
        }
    }

    result
}

/// Hierarchical Node for Lock & Deadlock Tree
#[derive(Debug, Clone)]
pub struct LockTreeNode {
    pub info: ProcessInfo,
    pub children: Vec<LockTreeNode>,
}

/// Build hierarchy of blockers and blocked queries
pub fn build_lock_tree(processes: &[ProcessInfo]) -> (Vec<LockTreeNode>, Vec<ProcessInfo>) {
    let mut by_pid: HashMap<i64, ProcessInfo> = HashMap::new();
    let mut children_map: HashMap<i64, Vec<i64>> = HashMap::new();

    for p in processes {
        by_pid.insert(p.pid, p.clone());
        if let Some(blocker_pid) = p.blocked_by {
            children_map.entry(blocker_pid).or_default().push(p.pid);
        }
    }

    // Find root blockers (processes that are blocking others and are not blocked themselves, or blocking with no parent)
    let mut root_blocker_pids = Vec::new();
    for p in processes {
        if p.is_blocking && p.blocked_by.is_none() {
            root_blocker_pids.push(p.pid);
        }
    }

    fn build_sub_tree(
        pid: i64,
        by_pid: &HashMap<i64, ProcessInfo>,
        children_map: &HashMap<i64, Vec<i64>>,
        visited: &mut HashSet<i64>,
    ) -> Option<LockTreeNode> {
        if visited.contains(&pid) {
            return None; // Prevent infinite cycle in deadlock
        }
        visited.insert(pid);

        let info = by_pid.get(&pid)?.clone();
        let mut children = Vec::new();

        if let Some(child_pids) = children_map.get(&pid) {
            for &child_pid in child_pids {
                if let Some(child_node) = build_sub_tree(child_pid, by_pid, children_map, visited) {
                    children.push(child_node);
                }
            }
        }

        Some(LockTreeNode { info, children })
    }

    let mut trees = Vec::new();
    let mut visited = HashSet::new();

    for root_pid in root_blocker_pids {
        if let Some(tree) = build_sub_tree(root_pid, &by_pid, &children_map, &mut visited) {
            trees.push(tree);
        }
    }

    // Unattached blocked processes (e.g. blocker not found in active list)
    let orphan_blocked: Vec<ProcessInfo> = processes
        .iter()
        .filter(|p| p.blocked_by.is_some() && !visited.contains(&p.pid))
        .cloned()
        .collect();

    (trees, orphan_blocked)
}

/// Format duration in seconds to clean readable string (e.g. "0.45s", "12.8s", "03m 15s")
pub fn format_duration(secs: f64) -> String {
    if secs < 1.0 {
        format!("{:.2}s", secs)
    } else if secs < 60.0 {
        format!("{:.1}s", secs)
    } else {
        let mins = (secs / 60.0).floor() as u64;
        let rem_secs = (secs % 60.0).floor() as u64;
        format!("{:02}m {:02}s", mins, rem_secs)
    }
}

/// Render the DBA Process Monitor interactive view inside a tab
pub fn render_dba_monitor(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    conn_name: &str,
    to_execute: &mut Option<DbaAction>,
) {
    ui.vertical(|ui| {
        // --- 1. Top Bar: Header, Badges, Metrics & Controls ---
        render_header_and_metrics(ui, state, db_type, conn_name, to_execute);
        ui.add_space(6.0);

        // --- 2. Filter & Navigation Bar ---
        render_navigation_and_filters(ui, state, to_execute);
        ui.add_space(4.0);

        // --- 3. Main Body Content (Processlist or Lock Tree) ---
        egui::Frame::group(ui.style())
            .fill(ui.visuals().window_fill())
            .stroke(egui::Stroke::new(
                1.0,
                ui.visuals().widgets.noninteractive.bg_stroke.color,
            ))
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| match state.selected_tab {
                DbaMonitorTab::Processlist => {
                    render_processlist_table(ui, state, to_execute);
                }
                DbaMonitorTab::LockTree => {
                    render_lock_tree_view(ui, state, to_execute);
                }
                DbaMonitorTab::Dashboard => {
                    render_dashboard(ui, state, db_type, to_execute);
                }
            });

        // --- 4. Bottom Panel: Executed SQL Query & Diagnostics ---
        if state.selected_tab != DbaMonitorTab::Dashboard {
            ui.add_space(4.0);
            render_executed_query_panel(ui, state, db_type, to_execute);
        }

        // --- 5. Confirmation Modal for Kill / Cancel ---
        render_confirm_modal(ui, state, to_execute);
    });
}

fn render_executed_query_panel(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    to_execute: &mut Option<DbaAction>,
) {
    let active_db = db_type.cloned().unwrap_or(DatabaseType::PostgreSQL);
    let query = get_processlist_query(&active_db);

    egui::Frame::group(ui.style())
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("{} Executed SQL Query (DBA Live Monitoring)", egui_icons::icons::ICON_TERMINAL.codepoint))
                        .strong()
                        .size(13.0)
                        .color(ui.visuals().strong_text_color()),
                );

                // Status badge
                if state.is_loading {
                    ui.label(
                        egui::RichText::new(format!("{} Fetching live data...", egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint))
                            .color(crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Warning))
                            .size(11.0),
                    );
                } else if let Some((err_msg, true)) = &state.status_message {
                    ui.label(
                        egui::RichText::new(format!("{} Error: {}", egui_icons::icons::ICON_WARNING.codepoint, err_msg))
                            .color(crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Danger))
                            .size(11.0),
                    );
                } else {
                    let total = state.processes.len();
                    let badge_text = if total == 0 {
                        format!("{} 0 active processes retrieved (No current running queries or insufficient privileges)", egui_icons::icons::ICON_WARNING.codepoint)
                    } else {
                        format!("{} {} processes retrieved", egui_icons::icons::ICON_CHECK_CIRCLE.codepoint, total)
                    };
                    let badge_col = if total == 0 {
                        crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Warning)
                    } else {
                        crate::window_egui::style::tone_color(ui.ctx(), crate::window_egui::style::Tone::Success)
                    };
                    ui.label(
                        egui::RichText::new(badge_text)
                            .color(badge_col)
                            .size(11.0),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(format!("{} Open in SQL Tab / Test Query", egui_icons::icons::ICON_BOLT.codepoint)).clicked() {
                        *to_execute = Some(DbaAction::OpenInSqlTab(query.to_string()));
                    }

                    if ui.small_button(format!("{} Copy SQL Query", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked() {
                        ui.ctx().copy_text(query.to_string());
                    }

                    if ui.small_button(format!("{} Re-run", egui_icons::icons::ICON_REFRESH.codepoint)).clicked() {
                        *to_execute = Some(DbaAction::Refresh);
                    }
                });
            });

            ui.separator();
            let mut query_str = query;
            egui::ScrollArea::vertical()
                .id_salt("dba_query_scroll")
                .max_height(100.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut query_str)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3),
                    );
                });
        });
}

fn render_header_and_metrics(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    conn_name: &str,
    to_execute: &mut Option<DbaAction>,
) {
    ui.horizontal(|ui| {
        // Title & Database Badge
        ui.heading(
            egui::RichText::new(format!(
                "{} Live DBA Process Monitor",
                egui_icons::icons::ICON_MONITORING.codepoint
            ))
            .strong()
            .size(16.0),
        );

        ui.add_space(8.0);
        let engine_label = match db_type {
            Some(DatabaseType::PostgreSQL) => "PostgreSQL",
            Some(DatabaseType::MySQL) => "MySQL",
            Some(DatabaseType::MsSQL) => "SQL Server",
            Some(DatabaseType::SQLite) => "SQLite",
            _ => "Database",
        };
        ui.label(
            egui::RichText::new(format!(
                "{} {} — {}",
                egui_icons::icons::ICON_STORAGE.codepoint,
                engine_label,
                conn_name
            ))
            .color(egui::Color32::from_rgb(100, 180, 240))
            .size(12.0),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Manual Refresh Button
            if ui
                .button(format!(
                    "{} Refresh Now",
                    egui_icons::icons::ICON_REFRESH.codepoint
                ))
                .clicked()
            {
                *to_execute = Some(DbaAction::Refresh);
            }

            ui.add_space(4.0);

            // Interval Selector
            egui::ComboBox::from_id_salt("dba_refresh_interval")
                .selected_text(format!("{}s", state.refresh_interval_secs))
                .width(55.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.refresh_interval_secs, 1, "1s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 2, "2s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 3, "3s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 5, "5s");
                    ui.selectable_value(&mut state.refresh_interval_secs, 10, "10s");
                });

            ui.label(
                egui::RichText::new("Interval:")
                    .size(11.0)
                    .color(egui::Color32::GRAY),
            );

            // Auto-refresh Toggle
            let refresh_btn = if state.auto_refresh {
                egui::Button::new(
                    egui::RichText::new(format!(
                        "{} Polling",
                        egui_icons::icons::ICON_FIBER_MANUAL_RECORD.codepoint
                    ))
                    .color(egui::Color32::from_rgb(50, 205, 50)),
                )
            } else {
                egui::Button::new(
                    egui::RichText::new(format!(
                        "{} Paused",
                        egui_icons::icons::ICON_PAUSE.codepoint
                    ))
                    .color(egui::Color32::from_rgb(220, 150, 50)),
                )
            };
            if ui.add(refresh_btn).clicked() {
                state.auto_refresh = !state.auto_refresh;
            }

            if state.is_loading {
                ui.spinner();
            }
        });
    });

    ui.add_space(4.0);

    // --- Metric Cards Bar ---
    let total_count = state.processes.len();
    let active_count = state
        .processes
        .iter()
        .filter(|p| {
            p.state.to_lowercase().contains("active") || p.state.to_lowercase().contains("running")
        })
        .count();
    let blocked_count = state
        .processes
        .iter()
        .filter(|p| {
            p.is_blocking
                || p.blocked_by.is_some()
                || p.state.to_lowercase().contains("lock")
                || p.state.to_lowercase().contains("wait")
        })
        .count();
    let slow_count = state
        .processes
        .iter()
        .filter(|p| p.duration_secs > 5.0)
        .count();

    ui.horizontal(|ui| {
        metric_card(
            ui,
            &format!(
                "{} Total Sessions",
                egui_icons::icons::ICON_PERSON.codepoint
            ),
            &total_count.to_string(),
            egui::Color32::from_rgb(140, 160, 220),
        );
        metric_card(
            ui,
            &format!("{} Active Queries", egui_icons::icons::ICON_BOLT.codepoint),
            &active_count.to_string(),
            egui::Color32::from_rgb(80, 200, 120),
        );
        metric_card(
            ui,
            &format!(
                "{} Blocked / Locks",
                egui_icons::icons::ICON_BLOCK.codepoint
            ),
            &blocked_count.to_string(),
            if blocked_count > 0 {
                egui::Color32::from_rgb(240, 80, 80)
            } else {
                egui::Color32::from_rgb(120, 120, 120)
            },
        );
        metric_card(
            ui,
            &format!(
                "{} Slow (> 5s)",
                egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint
            ),
            &slow_count.to_string(),
            if slow_count > 0 {
                egui::Color32::from_rgb(240, 160, 50)
            } else {
                egui::Color32::from_rgb(120, 120, 120)
            },
        );

        if let Some((msg, is_err)) = &state.status_message {
            ui.add_space(10.0);
            let col = if *is_err {
                egui::Color32::from_rgb(240, 80, 80)
            } else {
                egui::Color32::from_rgb(80, 200, 120)
            };
            ui.label(egui::RichText::new(msg).color(col).size(11.0));
        }
    });
}

fn metric_card(ui: &mut egui::Ui, title: &str, value: &str, accent_color: egui::Color32) {
    egui::Frame::group(ui.style())
        .fill(ui.visuals().faint_bg_color)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(title)
                        .size(11.0)
                        .color(egui::Color32::GRAY),
                );
                ui.label(
                    egui::RichText::new(value)
                        .size(13.0)
                        .strong()
                        .color(accent_color),
                );
            });
        });
}

fn render_navigation_and_filters(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    _to_execute: &mut Option<DbaAction>,
) {
    ui.horizontal(|ui| {
        // Tab Pills
        if ui
            .selectable_label(
                state.selected_tab == DbaMonitorTab::Processlist,
                format!(
                    "{} Processlist ({})",
                    egui_icons::icons::ICON_DNS.codepoint,
                    state.processes.len()
                ),
            )
            .clicked()
        {
            state.selected_tab = DbaMonitorTab::Processlist;
        }

        let blocked_count = state
            .processes
            .iter()
            .filter(|p| p.is_blocking || p.blocked_by.is_some())
            .count();
        if ui
            .selectable_label(
                state.selected_tab == DbaMonitorTab::LockTree,
                format!(
                    "{} Deadlock & Lock Tree ({})",
                    egui_icons::icons::ICON_ACCOUNT_TREE.codepoint,
                    blocked_count
                ),
            )
            .clicked()
        {
            state.selected_tab = DbaMonitorTab::LockTree;
        }

        if ui
            .selectable_label(
                state.selected_tab == DbaMonitorTab::Dashboard,
                format!("{} Dashboard", egui_icons::icons::ICON_MONITORING.codepoint),
            )
            .clicked()
            && state.selected_tab != DbaMonitorTab::Dashboard
        {
            state.selected_tab = DbaMonitorTab::Dashboard;
            // Ambil counter segera; sampel pertama menjadi acuan laju.
            state.last_refreshed = None;
        }

        ui.separator();

        // State Filter Pills
        ui.label(
            egui::RichText::new("Filter:")
                .size(11.0)
                .color(egui::Color32::GRAY),
        );
        if ui
            .selectable_label(state.filter_state == ProcessStateFilter::All, "All")
            .clicked()
        {
            state.filter_state = ProcessStateFilter::All;
        }
        if ui
            .selectable_label(
                state.filter_state == ProcessStateFilter::ActiveOnly,
                format!("{} Active", egui_icons::icons::ICON_PLAY_ARROW.codepoint),
            )
            .clicked()
        {
            state.filter_state = ProcessStateFilter::ActiveOnly;
        }
        if ui
            .selectable_label(
                state.filter_state == ProcessStateFilter::BlockedOnly,
                format!("{} Blocked", egui_icons::icons::ICON_BLOCK.codepoint),
            )
            .clicked()
        {
            state.filter_state = ProcessStateFilter::BlockedOnly;
        }
        if ui
            .selectable_label(
                state.filter_state == ProcessStateFilter::IdleOnly,
                format!("{} Idle", egui_icons::icons::ICON_PAUSE.codepoint),
            )
            .clicked()
        {
            state.filter_state = ProcessStateFilter::IdleOnly;
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::window_egui::style::render_search_field(
                ui,
                &mut state.search_text,
                "Search PID, user, db, query…",
                220.0,
            );
        });
    });
}

fn filter_process(p: &ProcessInfo, state: &DbaMonitorState) -> bool {
    // 1. State filter
    let state_lower = p.state.to_lowercase();
    let matches_state = match state.filter_state {
        ProcessStateFilter::All => true,
        ProcessStateFilter::ActiveOnly => {
            state_lower.contains("active")
                || state_lower.contains("running")
                || state_lower.contains("execut")
        }
        ProcessStateFilter::BlockedOnly => {
            p.is_blocking
                || p.blocked_by.is_some()
                || state_lower.contains("lock")
                || state_lower.contains("wait")
        }
        ProcessStateFilter::IdleOnly => {
            state_lower.contains("idle") || state_lower.contains("sleep")
        }
    };
    if !matches_state {
        return false;
    }

    // 2. Search text filter
    let search = crate::search_match::SearchQuery::new(&state.search_text);
    if search.is_empty() {
        return true;
    }

    let pid = p.pid.to_string();
    search.matches_any([
        pid.as_str(),
        p.user.as_str(),
        p.db.as_str(),
        p.host.as_str(),
        p.query.as_str(),
        p.state.as_str(),
    ])
}

fn render_processlist_table(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    _to_execute: &mut Option<DbaAction>,
) {
    let filtered_processes: Vec<&ProcessInfo> = state
        .processes
        .iter()
        .filter(|p| filter_process(p, state))
        .collect();

    if filtered_processes.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(30.0);
            ui.label(
                egui::RichText::new("No matching active processes found.")
                    .color(egui::Color32::GRAY),
            );
            ui.add_space(30.0);
        });
        return;
    }

    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("dba_processlist_grid")
                .striped(true)
                .spacing([10.0, 6.0])
                .min_col_width(50.0)
                .show(ui, |ui| {
                    // Table Header
                    ui.label(egui::RichText::new("PID").strong());
                    ui.label(egui::RichText::new("User").strong());
                    ui.label(egui::RichText::new("Database").strong());
                    ui.label(egui::RichText::new("Host").strong());
                    ui.label(egui::RichText::new("State").strong());
                    ui.label(egui::RichText::new("Duration").strong());
                    ui.label(egui::RichText::new("Wait Event").strong());
                    ui.label(egui::RichText::new("Query Preview").strong());
                    ui.label(egui::RichText::new("Actions").strong());
                    ui.end_row();

                    let mut pid_to_confirm_cancel = None;
                    let mut pid_to_confirm_kill = None;

                    for p in filtered_processes {
                        let is_selected = state.selected_pid == Some(p.pid);

                        // PID
                        let pid_text = egui::RichText::new(p.pid.to_string())
                            .monospace()
                            .strong()
                            .color(if is_selected {
                                egui::Color32::from_rgb(100, 200, 255)
                            } else {
                                ui.visuals().text_color()
                            });
                        if ui.selectable_label(is_selected, pid_text).clicked() {
                            state.selected_pid = Some(p.pid);
                        }

                        // User & DB & Host
                        ui.label(
                            egui::RichText::new(&p.user)
                                .color(egui::Color32::from_rgb(180, 180, 220)),
                        );
                        ui.label(
                            egui::RichText::new(&p.db)
                                .color(egui::Color32::from_rgb(140, 210, 210)),
                        );
                        ui.label(
                            egui::RichText::new(&p.host)
                                .size(11.0)
                                .color(egui::Color32::GRAY),
                        );

                        // State Pill
                        let state_lower = p.state.to_lowercase();
                        let (state_bg, state_fg) = if p.is_blocking
                            || p.blocked_by.is_some()
                            || state_lower.contains("lock")
                        {
                            (egui::Color32::from_rgb(180, 40, 40), egui::Color32::WHITE)
                        } else if state_lower.contains("active") || state_lower.contains("running")
                        {
                            (egui::Color32::from_rgb(40, 140, 60), egui::Color32::WHITE)
                        } else if state_lower.contains("idle in transaction") {
                            (egui::Color32::from_rgb(180, 130, 30), egui::Color32::WHITE)
                        } else {
                            (
                                egui::Color32::from_rgb(70, 70, 70),
                                egui::Color32::LIGHT_GRAY,
                            )
                        };

                        ui.horizontal(|ui| {
                            let label = if p.is_blocking {
                                format!(
                                    "{} BLOCKER: {}",
                                    egui_icons::icons::ICON_ERROR.codepoint,
                                    p.state
                                )
                            } else if p.blocked_by.is_some() {
                                format!(
                                    "{} BLOCKED by {}",
                                    egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint,
                                    p.blocked_by.unwrap()
                                )
                            } else {
                                p.state.clone()
                            };

                            let frame = egui::Frame::group(ui.style())
                                .fill(state_bg)
                                .inner_margin(egui::Margin::symmetric(4, 1));
                            frame.show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(label)
                                        .color(state_fg)
                                        .size(10.0)
                                        .strong(),
                                );
                            });
                        });

                        // Duration
                        let dur_col = if p.duration_secs > 30.0 {
                            egui::Color32::from_rgb(240, 80, 80)
                        } else if p.duration_secs > 5.0 {
                            egui::Color32::from_rgb(240, 180, 50)
                        } else {
                            ui.visuals().text_color()
                        };
                        ui.label(
                            egui::RichText::new(format_duration(p.duration_secs))
                                .monospace()
                                .color(dur_col),
                        );

                        // Wait Event
                        let wait_text = p.wait_event.as_deref().unwrap_or("-");
                        ui.label(
                            egui::RichText::new(wait_text)
                                .size(11.0)
                                .color(egui::Color32::GRAY),
                        );

                        // Query Preview
                        let clean_query: String = p
                            .query
                            .lines()
                            .map(|l| l.trim())
                            .collect::<Vec<_>>()
                            .join(" ");
                        let truncated = if clean_query.len() > 60 {
                            format!("{}...", &clean_query[..57])
                        } else if clean_query.is_empty() {
                            "-".to_string()
                        } else {
                            clean_query
                        };

                        let mut query_resp = ui.add(
                            egui::Label::new(egui::RichText::new(truncated).monospace().size(11.0))
                                .sense(egui::Sense::click()),
                        );
                        if query_resp.clicked() {
                            state.selected_pid = Some(p.pid);
                        }
                        if !p.query.is_empty() {
                            query_resp = query_resp.on_hover_ui(|ui| {
                                ui.set_max_width(500.0);
                                ui.label(egui::RichText::new("Full Query:").strong());
                                ui.add(egui::Label::new(
                                    egui::RichText::new(&p.query).monospace().size(11.0),
                                ));
                            });
                        }

                        // Actions
                        ui.horizontal(|ui| {
                            if ui
                                .add(egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{} Cancel",
                                        egui_icons::icons::ICON_CANCEL.codepoint
                                    ))
                                    .size(10.0),
                                ))
                                .on_hover_text("Cancel current running query")
                                .clicked()
                            {
                                pid_to_confirm_cancel = Some(p.pid);
                            }
                            if ui
                                .add(egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{} Kill",
                                        egui_icons::icons::ICON_DELETE_FOREVER.codepoint
                                    ))
                                    .color(egui::Color32::from_rgb(240, 80, 80))
                                    .size(10.0),
                                ))
                                .on_hover_text("Terminate connection")
                                .clicked()
                            {
                                pid_to_confirm_kill = Some(p.pid);
                            }
                        });

                        ui.end_row();
                    }

                    if let Some(pid) = pid_to_confirm_cancel {
                        state.confirm_action = Some((pid, true));
                    }
                    if let Some(pid) = pid_to_confirm_kill {
                        state.confirm_action = Some((pid, false));
                    }
                });
        });
}

fn render_lock_tree_view(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    _to_execute: &mut Option<DbaAction>,
) {
    let (trees, orphans) = build_lock_tree(&state.processes);
    // Tombol "Locks" mengosongkan `lock_details`; minta datanya sekali.
    if let Some(pid) = state.selected_pid
        && state
            .lock_details
            .as_ref()
            .is_none_or(|(loaded, _)| *loaded != pid)
        && !state.lock_details_loading
        && state.selected_tab == crate::models::enums::DbaMonitorTab::LockTree
    {
        state.lock_details_loading = true;
        *_to_execute = Some(DbaAction::LoadLockDetails(pid));
    }
    render_lock_details(ui, state);

    if trees.is_empty() && orphans.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} No lock contention or deadlocks detected!",
                    egui_icons::icons::ICON_CHECK_CIRCLE.codepoint
                ))
                .color(egui::Color32::from_rgb(80, 200, 120))
                .size(14.0),
            );
            ui.label(
                egui::RichText::new(
                    "All database sessions are running smoothly without blocking each other.",
                )
                .color(egui::Color32::GRAY)
                .size(12.0),
            );
            ui.add_space(40.0);
        });
        return;
    }

    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} Active Lock Dependencies & Bottlenecks",
                egui_icons::icons::ICON_WARNING.codepoint
            ))
            .strong()
            .color(egui::Color32::from_rgb(240, 100, 100)),
        );
        ui.add_space(6.0);

        for tree in &trees {
            render_tree_node(ui, tree, 0, state);
            ui.add_space(6.0);
        }

        if !orphans.is_empty() {
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} Other Waiting Sessions (Waiting for external / transaction locks)",
                    egui_icons::icons::ICON_HOURGLASS_EMPTY.codepoint
                ))
                .strong()
                .color(egui::Color32::from_rgb(220, 160, 50)),
            );
            for p in &orphans {
                egui::Frame::group(ui.style())
                    .fill(ui.visuals().faint_bg_color)
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("PID {}", p.pid))
                                    .strong()
                                    .monospace(),
                            );
                            ui.label(format!("User: {} | DB: {}", p.user, p.db));
                            ui.label(
                                egui::RichText::new(format!(
                                    "Waiting: {}",
                                    format_duration(p.duration_secs)
                                ))
                                .color(egui::Color32::from_rgb(240, 160, 50)),
                            );
                            if let Some(event) = &p.wait_event {
                                ui.label(
                                    egui::RichText::new(event)
                                        .size(11.0)
                                        .color(egui::Color32::GRAY),
                                );
                            }
                            if ui
                                .button(format!(
                                    "{} Kill",
                                    egui_icons::icons::ICON_DELETE_FOREVER.codepoint
                                ))
                                .clicked()
                            {
                                state.confirm_action = Some((p.pid, false));
                            }
                            if locks_button(ui) {
                                request_lock_details(state, p.pid);
                            }
                        });
                    });
            }
        }
    });
}

/// Tombol "Locks" di baris sesi.
fn locks_button(ui: &mut egui::Ui) -> bool {
    ui.button(format!("{} Locks", egui_icons::icons::ICON_LOCK.codepoint))
        .on_hover_text("Show the locks this session holds and waits for")
        .clicked()
}

/// Pilih sesi untuk panel Lock details (dimuat di frame berikutnya).
fn request_lock_details(state: &mut DbaMonitorState, pid: i64) {
    state.selected_pid = Some(pid);
    state.lock_details = None;
    state.lock_details_loading = false;
}

/// Panel lock milik sesi yang dipilih.
fn render_lock_details(ui: &mut egui::Ui, state: &mut DbaMonitorState) {
    use crate::window_egui::style::{self, Tone, tokens};
    let Some(pid) = state.selected_pid else {
        return;
    };
    let mut close = false;
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(tokens::SPACE_MD as i8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("Lock details for PID {pid}")).strong());
                if state.lock_details_loading {
                    ui.spinner();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if style::ai_icon_button(ui, egui_icons::icons::ICON_CLOSE.codepoint, "Close")
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
            match &state.lock_details {
                Some((p, Ok(locks))) if *p == pid => {
                    if locks.is_empty() {
                        ui.label(
                            egui::RichText::new("This session holds no locks.")
                                .color(style::tone_color(ui.ctx(), Tone::Muted)),
                        );
                    } else {
                        egui::Grid::new("dba_lock_details")
                            .striped(true)
                            .num_columns(4)
                            .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
                            .show(ui, |ui| {
                                for h in ["Resource", "Mode", "Status", "Object"] {
                                    ui.label(egui::RichText::new(h).strong());
                                }
                                ui.end_row();
                                for lock in locks {
                                    ui.label(&lock.resource);
                                    ui.label(&lock.mode);
                                    let (tone, text) = if lock.granted {
                                        (Tone::Success, "Held")
                                    } else {
                                        (Tone::Warning, "Waiting")
                                    };
                                    ui.label(
                                        egui::RichText::new(text)
                                            .color(style::tone_color(ui.ctx(), tone)),
                                    );
                                    ui.label(lock.object.as_deref().unwrap_or(""));
                                    ui.end_row();
                                }
                            });
                    }
                }
                Some((p, Err(e))) if *p == pid => {
                    ui.label(
                        egui::RichText::new(format!("Cannot read locks: {e}"))
                            .color(style::tone_color(ui.ctx(), Tone::Danger)),
                    );
                }
                _ => {}
            }
        });
    if close {
        state.selected_pid = None;
        state.lock_details = None;
        state.lock_details_loading = false;
    }
    ui.add_space(tokens::SPACE_SM);
}

fn render_tree_node(
    ui: &mut egui::Ui,
    node: &LockTreeNode,
    depth: usize,
    state: &mut DbaMonitorState,
) {
    let is_root = depth == 0;
    let bg_color = if is_root {
        egui::Color32::from_rgb(60, 20, 20)
    } else {
        egui::Color32::from_rgb(35, 35, 45)
    };

    let p = &node.info;
    let indent = (depth as f32) * 20.0;

    ui.horizontal(|ui| {
        if indent > 0.0 {
            ui.add_space(indent);
            ui.label(
                egui::RichText::new(format!(
                    "{} ",
                    egui_icons::icons::ICON_CHEVRON_RIGHT.codepoint
                ))
                .color(egui::Color32::from_rgb(240, 100, 100)),
            );
        }

        egui::Frame::group(ui.style())
            .fill(bg_color)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if is_root {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} ROOT BLOCKER",
                                egui_icons::icons::ICON_ERROR.codepoint
                            ))
                            .strong()
                            .color(egui::Color32::from_rgb(255, 80, 80)),
                        );
                    }
                    ui.label(
                        egui::RichText::new(format!("PID: {}", p.pid))
                            .monospace()
                            .strong(),
                    );
                    ui.label(format!("User: {} | DB: {}", p.user, p.db));
                    ui.label(egui::RichText::new(format_duration(p.duration_secs)).monospace());
                    ui.label(
                        egui::RichText::new(&p.state)
                            .size(11.0)
                            .color(egui::Color32::GRAY),
                    );

                    let clean_query: String = p
                        .query
                        .lines()
                        .map(|l| l.trim())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let short_query = if clean_query.len() > 40 {
                        format!("{}...", &clean_query[..37])
                    } else {
                        clean_query
                    };
                    ui.label(
                        egui::RichText::new(short_query)
                            .monospace()
                            .size(11.0)
                            .color(egui::Color32::LIGHT_GRAY),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(
                                egui::RichText::new(format!(
                                    "{} Terminate",
                                    egui_icons::icons::ICON_DELETE_FOREVER.codepoint
                                ))
                                .color(egui::Color32::from_rgb(255, 100, 100)),
                            )
                            .clicked()
                        {
                            state.confirm_action = Some((p.pid, false));
                        }
                        if ui
                            .button(format!(
                                "{} Cancel",
                                egui_icons::icons::ICON_CANCEL.codepoint
                            ))
                            .clicked()
                        {
                            state.confirm_action = Some((p.pid, true));
                        }
                        if locks_button(ui) {
                            request_lock_details(state, p.pid);
                        }
                    });
                });
            });
    });

    for child in &node.children {
        render_tree_node(ui, child, depth + 1, state);
    }
}

/// Tab Dashboard: metrik server real-time dan statement paling lambat (I3).
fn render_dashboard(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    db_type: Option<&DatabaseType>,
    to_execute: &mut Option<DbaAction>,
) {
    use crate::server_metrics::{format_rate_bytes, is_supported, statements_label};
    use egui_plot::{Legend, Line, Plot, PlotPoints};

    let Some(db_type) = db_type.filter(|t| is_supported(t)) else {
        ui.label("The server dashboard is available for PostgreSQL, MySQL/MariaDB and SQL Server connections.");
        return;
    };
    let dash = &state.dashboard;
    if let Some(err) = &dash.error {
        ui.colored_label(
            egui::Color32::from_rgb(240, 80, 80),
            format!("Cannot read server metrics: {err}"),
        );
    }
    let latest = dash.samples.back().copied();
    let counters = dash.latest_counters().cloned().unwrap_or_default();
    let dim = egui::Color32::from_rgb(120, 120, 120);

    ui.horizontal_wrapped(|ui| {
        let rate = latest
            .and_then(|s| s.statements_per_sec)
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "…".into());
        metric_card(
            ui,
            statements_label(db_type),
            &rate,
            egui::Color32::from_rgb(90, 140, 230),
        );
        let conns = match (counters.connections, counters.max_connections) {
            (Some(c), Some(m)) if m > 0.0 => format!("{c:.0} / {m:.0} ({:.0}%)", c / m * 100.0),
            (Some(c), _) => format!("{c:.0}"),
            _ => "—".into(),
        };
        metric_card(
            ui,
            "Connections",
            &conns,
            egui::Color32::from_rgb(140, 160, 220),
        );
        metric_card(
            ui,
            "Running",
            &counters
                .active
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "—".into()),
            egui::Color32::from_rgb(80, 200, 120),
        );
        let hit = latest.and_then(|s| s.cache_hit_pct);
        metric_card(
            ui,
            "Buffer cache hit",
            &hit.map(|v| format!("{v:.1}%"))
                .unwrap_or_else(|| "—".into()),
            match hit {
                Some(v) if v < 90.0 => egui::Color32::from_rgb(240, 160, 50),
                Some(_) => egui::Color32::from_rgb(80, 200, 120),
                None => dim,
            },
        );
        if let Some(s) = latest
            && let (Some(i), Some(o)) = (s.bytes_in_per_sec, s.bytes_out_per_sec)
        {
            metric_card(
                ui,
                "Network in / out",
                &format!("{} / {}", format_rate_bytes(i), format_rate_bytes(o)),
                egui::Color32::from_rgb(180, 140, 220),
            );
        }
    });
    ui.add_space(4.0);

    let series = |f: fn(&crate::server_metrics::MetricsSample) -> Option<f64>| -> Vec<[f64; 2]> {
        state
            .dashboard
            .samples
            .iter()
            .filter_map(|s| f(s).map(|v| [s.t_secs, v]))
            .collect()
    };
    let stmt = series(|s| s.statements_per_sec);
    let conns = series(|s| s.connections);
    let active = series(|s| s.active);
    let hit = series(|s| s.cache_hit_pct);

    if stmt.is_empty() && conns.is_empty() {
        ui.label(
            egui::RichText::new(if state.auto_refresh {
                "Collecting samples… rates appear after the second refresh."
            } else {
                "Polling is paused. Press Refresh Now or resume polling to collect samples."
            })
            .color(dim),
        );
    } else {
        let plot_h = 150.0;
        ui.columns(2, |cols| {
            cols[0].label(
                egui::RichText::new(statements_label(db_type))
                    .strong()
                    .size(12.0),
            );
            Plot::new("dba_dash_statements")
                .height(plot_h)
                .allow_zoom(false)
                .allow_drag(false)
                .allow_scroll(false)
                .include_y(0.0)
                .show(&mut cols[0], |p| {
                    p.line(Line::new(
                        statements_label(db_type),
                        PlotPoints::from(stmt.clone()),
                    ));
                });
            cols[1].label(egui::RichText::new("Connections").strong().size(12.0));
            Plot::new("dba_dash_connections")
                .height(plot_h)
                .allow_zoom(false)
                .allow_drag(false)
                .allow_scroll(false)
                .include_y(0.0)
                .legend(Legend::default())
                .show(&mut cols[1], |p| {
                    p.line(Line::new("Open", PlotPoints::from(conns.clone())));
                    p.line(Line::new("Running", PlotPoints::from(active.clone())));
                });
        });
        if !hit.is_empty() {
            ui.label(
                egui::RichText::new("Buffer cache hit %")
                    .strong()
                    .size(12.0),
            );
            Plot::new("dba_dash_hit")
                .height(110.0)
                .allow_zoom(false)
                .allow_drag(false)
                .allow_scroll(false)
                .include_y(100.0)
                .show(ui, |p| {
                    p.line(Line::new("Hit %", PlotPoints::from(hit)));
                });
        }
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Slowest statements (server statistics)").strong());
        if state.dashboard.slow_loading {
            ui.spinner();
        } else if ui.small_button("Reload").clicked() {
            *to_execute = Some(DbaAction::RefreshSlowStatements);
        }
        ui.label(
            egui::RichText::new(match db_type {
                DatabaseType::PostgreSQL => "pg_stat_statements, current database",
                DatabaseType::MySQL => "performance_schema digests",
                _ => "sys.dm_exec_query_stats (plan cache)",
            })
            .size(11.0)
            .color(dim),
        );
    });
    if let Some(err) = &state.dashboard.slow_error {
        ui.colored_label(egui::Color32::from_rgb(220, 150, 50), err);
        return;
    }
    if state.dashboard.slow.is_empty() {
        ui.label(egui::RichText::new("No statement statistics yet.").color(dim));
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("dba_dash_slow")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Kolom angka lebar tetap; kolom Statement mengisi sisa lebar sehingga
            // tabel memenuhi panel.
            const COL_CALLS: f32 = 80.0;
            const COL_AVG: f32 = 80.0;
            const COL_TOTAL: f32 = 90.0;
            const COL_LAST: f32 = 150.0;
            const COL_ACTION: f32 = 56.0;
            const GAP: f32 = 14.0;
            let fixed = COL_CALLS + COL_AVG + COL_TOTAL + COL_LAST + COL_ACTION + GAP * 5.0;
            let stmt_w = (ui.available_width() - fixed).max(200.0);
            let cell = |ui: &mut egui::Ui, w: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.allocate_ui_with_layout(
                    egui::vec2(w, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(w);
                        add(ui);
                    },
                );
            };
            egui::Grid::new("dba_dash_slow_grid")
                .striped(true)
                .spacing([GAP, 4.0])
                .show(ui, |ui| {
                    let widths = [stmt_w, COL_CALLS, COL_AVG, COL_TOTAL, COL_LAST, COL_ACTION];
                    let headers = ["Statement", "Calls", "Avg", "Total", "Last run", ""];
                    for (h, w) in headers.iter().zip(widths) {
                        cell(ui, w, &mut |ui| {
                            let resp = ui.label(egui::RichText::new(*h).strong());
                            if *h == "Last run" {
                                resp.on_hover_text(
                                    "Last execution in server time. PostgreSQL (pg_stat_statements) does not record it.",
                                );
                            }
                        });
                    }
                    ui.end_row();
                    for s in &state.dashboard.slow {
                        cell(ui, stmt_w, &mut |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&s.query)
                                        .family(egui::FontFamily::Monospace)
                                        .size(12.0),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&s.query);
                        });
                        cell(ui, COL_CALLS, &mut |ui| {
                            ui.label(format!("{:.0}", s.calls));
                        });
                        cell(ui, COL_AVG, &mut |ui| {
                            ui.label(crate::query_stats::format_ms(s.avg_ms));
                        });
                        cell(ui, COL_TOTAL, &mut |ui| {
                            ui.label(crate::query_stats::format_ms(s.total_ms));
                        });
                        cell(ui, COL_LAST, &mut |ui| {
                            ui.label(s.last_seen.as_deref().unwrap_or("—"));
                        });
                        cell(ui, COL_ACTION, &mut |ui| {
                            if ui.small_button("Open").clicked() {
                                *to_execute = Some(DbaAction::OpenInSqlTab(s.query.clone()));
                            }
                        });
                        ui.end_row();
                    }
                });
        });
}

fn render_confirm_modal(
    ui: &mut egui::Ui,
    state: &mut DbaMonitorState,
    to_execute: &mut Option<DbaAction>,
) {
    if let Some((pid, is_cancel)) = state.confirm_action {
        let action_name = if is_cancel {
            "Cancel Query"
        } else {
            "Kill Process / Session"
        };
        let action_verb = if is_cancel { "Cancel" } else { "Kill" };

        let proc_info = state.processes.iter().find(|p| p.pid == pid).cloned();

        egui::Window::new(format!(
            "{} Confirm {}",
            egui_icons::icons::ICON_WARNING.codepoint,
            action_name
        ))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Are you sure you want to {} for PID {}?",
                        action_verb.to_lowercase(),
                        pid
                    ))
                    .strong()
                    .size(13.0),
                );
                ui.add_space(4.0);

                if let Some(p) = proc_info {
                    ui.label(format!("• User: {}", p.user));
                    ui.label(format!("• Database: {}", p.db));
                    ui.label(format!("• Duration: {}", format_duration(p.duration_secs)));
                    if !p.query.is_empty() {
                        ui.label(egui::RichText::new("• Query:").size(11.0));
                        egui::Frame::group(ui.style())
                            .fill(ui.visuals().faint_bg_color)
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(&p.query).monospace().size(11.0));
                            });
                    }
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("No, Keep Running").clicked() {
                        state.confirm_action = None;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm_btn = egui::Button::new(
                            egui::RichText::new(format!("Yes, {}", action_verb))
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(200, 40, 40));

                        if ui.add(confirm_btn).clicked() {
                            if is_cancel {
                                *to_execute = Some(DbaAction::CancelQuery(pid));
                            } else {
                                *to_execute = Some(DbaAction::KillProcess(pid));
                            }
                            state.confirm_action = None;
                        }
                    });
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_details_query_per_engine() {
        let pg = lock_details_query(&DatabaseType::PostgreSQL, 42).unwrap();
        assert!(pg.contains("pg_locks") && pg.contains("l.pid = 42"));
        let my = lock_details_query(&DatabaseType::MySQL, 7).unwrap();
        assert!(my.contains("data_locks") && my.contains("PROCESSLIST_ID = 7"));
        let ms = lock_details_query(&DatabaseType::MsSQL, 61).unwrap();
        assert!(ms.contains("dm_tran_locks") && ms.contains("request_session_id = 61"));
        assert!(lock_details_query(&DatabaseType::SQLite, 1).is_none());
    }

    #[test]
    fn parse_mssql_lock_details() {
        let headers: Vec<String> = ["resource", "mode", "granted", "object"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rows = vec![
            vec![
                "OBJECT".into(),
                "IX".into(),
                "1".into(),
                "dbo.orders".into(),
            ],
            vec![
                "KEY".into(),
                "X".into(),
                "0".into(),
                "(8194443284a0)".into(),
            ],
            vec!["DATABASE".into(), "S".into(), "1".into(), "".into()],
        ];
        let locks = parse_lock_details(&headers, &rows);
        assert_eq!(locks.len(), 3);
        assert_eq!(locks[0].object.as_deref(), Some("dbo.orders"));
        assert!(locks[0].granted);
        assert!(!locks[1].granted);
        assert_eq!(locks[1].mode, "X");
        assert_eq!(locks[2].object, None);
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn mssql_headers() -> Vec<String> {
        s(&[
            "session_id",
            "login_name",
            "db_name",
            "host_name",
            "status",
            "duration_secs",
            "wait_event",
            "query_text",
            "blocking_session_id",
        ])
    }

    #[test]
    fn mssql_processlist_rows_parse_with_blockers() {
        let rows = vec![
            s(&[
                "58", "app", "shop", "web1", "sleeping", "12.5", "", "UPDATE t", "0",
            ]),
            s(&[
                "61",
                "app",
                "shop",
                "web2",
                "suspended",
                "3.0",
                "LCK_M_X",
                "SELECT",
                "58",
            ]),
        ];
        let procs = parse_processlist_rows(&mssql_headers(), &rows, &DatabaseType::MsSQL);
        assert_eq!(procs.len(), 2);
        let (trees, orphans) = build_lock_tree(&procs);
        assert!(orphans.is_empty());
        assert_eq!(trees.len(), 1);
        assert_eq!(trees[0].info.pid, 58);
        assert_eq!(trees[0].children[0].info.pid, 61);
    }

    #[test]
    fn mssql_self_block_is_ignored() {
        let rows = vec![s(&[
            "70", "app", "shop", "web", "running", "1", "CXPACKET", "SELECT", "70",
        ])];
        let procs = parse_processlist_rows(&mssql_headers(), &rows, &DatabaseType::MsSQL);
        assert_eq!(procs[0].blocked_by, None);
        assert!(!procs[0].is_blocking);
        let (trees, orphans) = build_lock_tree(&procs);
        assert!(trees.is_empty() && orphans.is_empty());
    }

    #[test]
    fn mssql_kill_refuses_system_and_own_session() {
        let ms = DatabaseType::MsSQL;
        assert_eq!(
            kill_allowed(&ms, 12, Some(77)),
            Err("System sessions cannot be killed")
        );
        assert_eq!(
            kill_allowed(&ms, 77, Some(77)),
            Err("This is Tabular's own session")
        );
        assert_eq!(kill_allowed(&ms, 61, Some(77)), Ok(()));
        // Engine lain tidak punya batas sesi sistem.
        assert_eq!(kill_allowed(&DatabaseType::PostgreSQL, 12, None), Ok(()));
    }

    fn mysql_proc(pid: i64) -> ProcessInfo {
        ProcessInfo {
            pid,
            user: "app".into(),
            db: "shop".into(),
            host: "h".into(),
            state: "".into(),
            duration_secs: 0.0,
            wait_event: None,
            query: String::new(),
            is_blocking: false,
            blocked_by: None,
        }
    }

    #[test]
    fn apply_lock_waits_sets_blocked_by_and_detail() {
        let mut procs = vec![mysql_proc(10), mysql_proc(11), mysql_proc(12)];
        let waits = vec![
            (11, 10, "RECORD X on shop.orders".to_string()),
            (11, 12, "RECORD X on shop.orders".to_string()),
            (12, 10, String::new()),
        ];
        apply_lock_waits(&mut procs, &waits);
        assert_eq!(procs[1].blocked_by, Some(10));
        assert_eq!(
            procs[1].wait_event.as_deref(),
            Some("RECORD X on shop.orders")
        );
        assert_eq!(procs[2].blocked_by, Some(10));
        assert_eq!(procs[2].wait_event, None);
        assert!(procs[0].is_blocking);
        assert!(!procs[1].is_blocking);
        let rows = vec![s(&["5", "5", "self"]), s(&["6", "5", "x"])];
        let parsed = parse_lock_wait_rows(&s(&["waiting_pid", "blocking_pid", "detail"]), &rows);
        assert_eq!(parsed, vec![(6, 5, "x".to_string())]);
    }

    #[test]
    fn mysql_lock_waits_falls_back_and_never_fails_processlist() {
        let w = vec![(2, 1, "d".to_string())];
        assert_eq!(
            merge_lock_wait_attempts([Ok(w.clone()), Err(String::new())]),
            (w.clone(), None)
        );
        assert_eq!(
            merge_lock_wait_attempts([Err("no table".into()), Ok(w.clone())]),
            (w, None)
        );
        let (waits, banner) =
            merge_lock_wait_attempts([Err("denied".into()), Err("denied".into())]);
        assert!(waits.is_empty());
        assert_eq!(banner.as_deref(), Some(MYSQL_BLOCKING_UNAVAILABLE));
    }

    #[test]
    fn test_get_queries_postgres() {
        let q = get_processlist_query(&DatabaseType::PostgreSQL);
        assert!(q.contains("pg_stat_activity"));
        assert!(q.contains("pg_locks"));

        let cancel_q = get_cancel_query(&DatabaseType::PostgreSQL, 1234).unwrap();
        assert_eq!(cancel_q, "SELECT pg_cancel_backend(1234);");

        let kill_q = get_kill_query(&DatabaseType::PostgreSQL, 1234).unwrap();
        assert_eq!(kill_q, "SELECT pg_terminate_backend(1234);");
    }

    #[test]
    fn test_get_queries_mysql() {
        let q = get_processlist_query(&DatabaseType::MySQL);
        assert!(q.contains("information_schema.PROCESSLIST"));

        let cancel_q = get_cancel_query(&DatabaseType::MySQL, 5678).unwrap();
        assert_eq!(cancel_q, "KILL QUERY 5678;");

        let kill_q = get_kill_query(&DatabaseType::MySQL, 5678).unwrap();
        assert_eq!(kill_q, "KILL 5678;");
    }

    #[test]
    fn test_parse_and_lock_tree() {
        let headers = vec![
            "pid".to_string(),
            "usename".to_string(),
            "datname".to_string(),
            "client_addr".to_string(),
            "state".to_string(),
            "duration_secs".to_string(),
            "wait_event".to_string(),
            "query_text".to_string(),
            "is_blocking".to_string(),
            "blocked_by".to_string(),
        ];

        let rows = vec![
            vec![
                "101".to_string(),
                "admin".to_string(),
                "mydb".to_string(),
                "127.0.0.1".to_string(),
                "active".to_string(),
                "45.2".to_string(),
                "".to_string(),
                "UPDATE accounts SET balance = 100 WHERE id = 1;".to_string(),
                "1".to_string(),
                "".to_string(),
            ],
            vec![
                "102".to_string(),
                "app_user".to_string(),
                "mydb".to_string(),
                "127.0.0.1".to_string(),
                "waiting".to_string(),
                "30.1".to_string(),
                "Lock:transactionid".to_string(),
                "SELECT * FROM accounts WHERE id = 1 FOR UPDATE;".to_string(),
                "0".to_string(),
                "101".to_string(),
            ],
        ];

        let procs = parse_processlist_rows(&headers, &rows, &DatabaseType::PostgreSQL);
        assert_eq!(procs.len(), 2);
        assert_eq!(procs[0].pid, 101);
        assert!(procs[0].is_blocking);
        assert_eq!(procs[1].blocked_by, Some(101));

        let (trees, orphans) = build_lock_tree(&procs);
        assert_eq!(trees.len(), 1);
        assert_eq!(trees[0].info.pid, 101);
        assert_eq!(trees[0].children.len(), 1);
        assert_eq!(trees[0].children[0].info.pid, 102);
        assert_eq!(orphans.len(), 0);
    }
}
