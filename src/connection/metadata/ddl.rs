use crate::models;
use log::debug;

pub(crate) fn fetch_view_definition(
    connection: &models::structs::ConnectionConfig,
    database_name: Option<&str>,
    view_name: &str,
) -> Option<String> {
    // Runtime bersama; sebelumnya runtime baru dibuat setiap panggilan.
    let rt = crate::runtime::shared()?;

    let connection_clone = connection.clone();
    let db_name = database_name
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| connection_clone.database.clone());
    let view_name = view_name.to_string();

    rt.block_on(async {
        match connection_clone.connection_type {
            models::enums::DatabaseType::MySQL => {
                if db_name.is_empty() {
                    return None;
                }

                // Helper bersama: tunnel SSH dan opsi SSL sama dengan pool utama.
                match crate::connection::pool::connect_mysql_once(
                    &connection_clone,
                    &db_name,
                    std::time::Duration::from_secs(10),
                )
                .await
                {
                    Ok(pool) => {
                        let query = "SELECT VIEW_DEFINITION FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?";
                        match sqlx::query(query)
                            .bind(&db_name)
                            .bind(&view_name)
                            .fetch_optional(&pool)
                            .await
                        {
                            Ok(Some(row)) => {
                                use sqlx::Row;
                                let definition: Option<String> = row
                                    .try_get::<String, _>("VIEW_DEFINITION")
                                    .ok()
                                    .or_else(|| {
                                        row.try_get::<Vec<u8>, _>("VIEW_DEFINITION")
                                            .ok()
                                            .map(|b| String::from_utf8_lossy(&b).to_string())
                                    });

                                if let Some(def) = definition {
                                    let escape = |name: &str| name.replace('`', "``");
                                    let qualified = format!(
                                        "`{}`.`{}`",
                                        escape(&db_name),
                                        escape(&view_name)
                                    );
                                    let mut body =
                                        def.trim().trim_end_matches(';').to_string();
                                    if body.is_empty() {
                                        body = format!(
                                            "SELECT * FROM `{}`.`{}`",
                                            db_name, view_name
                                        );
                                    }
                                    let script =
                                        format!("ALTER VIEW {} AS\n{};", qualified, body);
                                    Some(script)
                                } else {
                                    None
                                }
                            }
                            Ok(None) => None,
                            Err(e) => {
                                debug!(
                                    "Failed to fetch MySQL view definition for {}: {}",
                                    view_name, e
                                );
                                None
                            }
                        }
                    }
                    Err(e) => {
                        debug!("MySQL connection error fetching view definition: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabaseType::PostgreSQL => {
                if db_name.is_empty() {
                    return None;
                }

                // Helper bersama: tunnel SSH, opsi SSL, dan kredensial tanpa
                // perlu URL-encode (lihat `connect_postgres_once`).
                match crate::connection::pool::connect_postgres_once(
                    &connection_clone,
                    &db_name,
                    std::time::Duration::from_secs(10),
                )
                .await
                {
                    Ok(pool) => {
                        let query = "SELECT table_schema, pg_get_viewdef(format('%I.%I', table_schema, table_name)::regclass, true) AS definition FROM information_schema.views WHERE table_name = $1 ORDER BY CASE WHEN table_schema = 'public' THEN 0 ELSE 1 END LIMIT 1";
                        match sqlx::query(query)
                            .bind(&view_name)
                            .fetch_optional(&pool)
                            .await
                        {
                            Ok(Some(row)) => {
                                use sqlx::Row;
                                let schema: Option<String> =
                                    row.try_get::<String, _>("table_schema").ok();
                                let definition: Option<String> = row
                                    .try_get::<String, _>("definition")
                                    .ok()
                                    .or_else(|| {
                                        row.try_get::<Vec<u8>, _>("definition")
                                            .ok()
                                            .map(|b| String::from_utf8_lossy(&b).to_string())
                                    });

                                if let Some(def) = definition {
                                    let schema =
                                        schema.unwrap_or_else(|| "public".to_string());
                                    let escape = |name: &str| name.replace('"', "\"\"");
                                    let qualified = format!(
                                        "\"{}\".\"{}\"",
                                        escape(&schema),
                                        escape(&view_name)
                                    );
                                    let mut body =
                                        def.trim().trim_end_matches(';').to_string();
                                    if body.is_empty() {
                                        body = format!(
                                            "SELECT * FROM \"{}\".\"{}\"",
                                            schema, view_name
                                        );
                                    }
                                    let script =
                                        format!("ALTER VIEW {} AS\n{};", qualified, body);
                                    Some(script)
                                } else {
                                    None
                                }
                            }
                            Ok(None) => None,
                            Err(e) => {
                                debug!(
                                    "Failed to fetch PostgreSQL view definition for {}: {}",
                                    view_name, e
                                );
                                None
                            }
                        }
                    }
                    Err(e) => {
                        log::warn!("[METADATA] Cannot fetch view definition: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabaseType::SQLite => {
                let connection_string = format!("sqlite:{}", connection_clone.host);

                match sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(1)
                    .acquire_timeout(std::time::Duration::from_secs(10))
                    .connect(&connection_string)
                    .await
                {
                    Ok(pool) => {
                        let query =
                            "SELECT sql FROM sqlite_master WHERE type = 'view' AND name = ?";
                        match sqlx::query(query)
                            .bind(&view_name)
                            .fetch_optional(&pool)
                            .await
                        {
                            Ok(Some(row)) => {
                                use sqlx::Row;
                                let raw_sql: Option<String> =
                                    row.try_get::<String, _>("sql").ok();
                                if let Some(raw) = raw_sql {
                                    let upper = raw.to_uppercase();
                                    if let Some(idx) = upper.find(" AS ") {
                                        let body =
                                            raw[idx + 4..].trim().trim_end_matches(';');
                                        let escape =
                                            |name: &str| name.replace('"', "\"\"");
                                        let script = format!(
                                            "ALTER VIEW \"{}\" AS\n{};",
                                            escape(&view_name),
                                            body
                                        );
                                        Some(script)
                                    } else if let Some(idx) = upper.find("CREATE") {
                                        let mut script = raw.clone();
                                        script.replace_range(
                                            idx..idx + "CREATE".len(),
                                            "ALTER",
                                        );
                                        Some(script)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            }
                            Ok(None) => None,
                            Err(e) => {
                                debug!(
                                    "Failed to fetch SQLite view definition for {}: {}",
                                    view_name, e
                                );
                                None
                            }
                        }
                    }
                    Err(e) => {
                        debug!("SQLite connection error fetching view definition: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabaseType::MsSQL => {
                let db = if db_name.is_empty() {
                    connection_clone.database.clone()
                } else {
                    db_name.clone()
                };

                let rt_res: Result<Option<String>, String> = async {
                    let mut client =
                        crate::driver_mssql::connect_mssql_for(&connection_clone, Some(&db)).await?;

                    let parse_qualified = |name: &str| -> (Option<String>, String) {
                        if name.starts_with('[') && name.contains("].[") && name.ends_with(']') {
                            let trimmed = name.trim_matches(&['[', ']'][..]);
                            let parts: Vec<&str> = trimmed.split("].[").collect();
                            if parts.len() >= 2 {
                                return (Some(parts[0].to_string()), parts[1].to_string());
                            }
                        }
                        if let Some((schema, tbl)) = name.split_once('.') {
                            return (
                                Some(
                                    schema.trim_matches(&['[', ']'][..]).to_string(),
                                ),
                                tbl.trim_matches(&['[', ']'][..]).to_string(),
                            );
                        }
                        (None, name.trim_matches(&['[', ']'][..]).to_string())
                    };

                    let (schema_opt, view_only) = parse_qualified(&view_name);
                    let view_escaped = view_only.replace("'", "''");
                    let mut query = format!(
                        "SELECT TOP 1 TABLE_SCHEMA, VIEW_DEFINITION FROM INFORMATION_SCHEMA.VIEWS WHERE TABLE_NAME = '{}'",
                        view_escaped
                    );
                    if let Some(schema) = &schema_opt {
                        query.push_str(&format!(
                            " AND TABLE_SCHEMA = '{}'",
                            schema.replace("'", "''")
                        ));
                    }

                    let stream = tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        client.query(&query, &[]),
                    )
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(|e| e.to_string())?;

                    for row in stream.collect_all().await.map_err(|e| e.to_string())? {
                        let schema = crate::driver_mssql::cell_string(&row, 0);
                        let definition = crate::driver_mssql::cell_string(&row, 1);
                        if let Some(def) = definition {
                            let schema_name = schema
                                .or(schema_opt.clone())
                                .unwrap_or_else(|| "dbo".to_string());
                            let mut body =
                                def.trim().trim_end_matches(';').to_string();
                            if body.is_empty() {
                                body = format!(
                                    "SELECT * FROM [{}].[{}]",
                                    schema_name, view_only
                                );
                            }
                            let qualified =
                                format!("[{}].[{}]", schema_name, view_only);
                            let script =
                                format!("ALTER VIEW {} AS\n{};", qualified, body);
                            return Ok(Some(script));
                        }
                    }
                    Ok::<Option<String>, String>(None)
                }
                .await;

                match rt_res {
                    Ok(result) => result,
                    Err(e) => {
                        debug!("MsSQL error fetching view definition: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabaseType::Redis
            | models::enums::DatabaseType::MongoDB
            | models::enums::DatabaseType::ApiHttp
            | models::enums::DatabaseType::Plugin(_) => None,
        }
    })
}

/// Fetch stored procedure definition (raw) and return it unchanged.
/// - For MsSQL: returns the CREATE PROCEDURE text from OBJECT_DEFINITION
/// - For MySQL: returns the CREATE PROCEDURE statement from SHOW CREATE PROCEDURE
/// - Others: None
pub(crate) fn fetch_procedure_definition(
    connection: &models::structs::ConnectionConfig,
    database_name: Option<&str>,
    procedure_name: &str,
) -> Option<String> {
    // Runtime bersama; sebelumnya runtime baru dibuat setiap panggilan.
    let rt = crate::runtime::shared()?;

    let connection_clone = connection.clone();
    let db_name = database_name
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| connection_clone.database.clone());
    let proc_name = procedure_name.to_string();

    rt.block_on(async {
        match connection_clone.connection_type {
            models::enums::DatabaseType::MySQL => {
                if db_name.is_empty() {
                    return None;
                }

                // Helper bersama: tunnel SSH dan opsi SSL sama dengan pool utama.
                match crate::connection::pool::connect_mysql_once(
                    &connection_clone,
                    &db_name,
                    std::time::Duration::from_secs(10),
                )
                .await
                {
                    Ok(pool) => {
                        let qualified = format!(
                            "`{}`.`{}`",
                            db_name.replace('`', "``"),
                            proc_name.replace('`', "``")
                        );
                        let query = format!("SHOW CREATE PROCEDURE {}", qualified);
                        match sqlx::query(sqlx::AssertSqlSafe(query.as_str())).fetch_optional(&pool).await {
                            Ok(Some(row)) => {
                                use sqlx::Row;
                                let def = row
                                    .try_get::<String, _>(2)
                                    .ok()
                                    .or_else(|| {
                                        row.try_get::<String, _>("Create Procedure").ok()
                                    });
                                if let Some(text) = def {
                                    Some(text)
                                } else {
                                    match sqlx::query_scalar::<_, Option<String>>(
                                        "SELECT ROUTINE_DEFINITION FROM INFORMATION_SCHEMA.ROUTINES \
                                         WHERE ROUTINE_SCHEMA = ? AND ROUTINE_NAME = ? AND ROUTINE_TYPE = 'PROCEDURE'",
                                    )
                                    .bind(&db_name)
                                    .bind(&proc_name)
                                    .fetch_optional(&pool)
                                    .await
                                    {
                                        Ok(opt) => opt.flatten(),
                                        Err(_) => None,
                                    }
                                }
                            }
                            Ok(None) => None,
                            Err(e) => {
                                debug!(
                                    "Failed to SHOW CREATE PROCEDURE for {}: {}",
                                    proc_name, e
                                );
                                match sqlx::query_scalar::<_, Option<String>>(
                                    "SELECT ROUTINE_DEFINITION FROM INFORMATION_SCHEMA.ROUTINES \
                                     WHERE ROUTINE_SCHEMA = ? AND ROUTINE_NAME = ? AND ROUTINE_TYPE = 'PROCEDURE'",
                                )
                                .bind(&db_name)
                                .bind(&proc_name)
                                .fetch_optional(&pool)
                                .await
                                {
                                    Ok(v) => v.flatten(),
                                    Err(_) => None,
                                }
                            }
                        }
                    }
                    Err(e) => {
                        debug!(
                            "MySQL connection error fetching procedure definition: {}",
                            e
                        );
                        None
                    }
                }
            }
            models::enums::DatabaseType::MsSQL => {
                let db = if db_name.is_empty() {
                    connection_clone.database.clone()
                } else {
                    db_name.clone()
                };

                let rt_res: Result<Option<String>, String> = async {
                    let mut client =
                        crate::driver_mssql::connect_mssql_for(&connection_clone, Some(&db)).await?;

                    let parse_qualified = |name: &str| -> (Option<String>, String) {
                        if name.starts_with('[') && name.contains("].[") && name.ends_with(']') {
                            let trimmed = name.trim_matches(&['[', ']'][..]);
                            let parts: Vec<&str> = trimmed.split("].[").collect();
                            if parts.len() >= 2 {
                                return (Some(parts[0].to_string()), parts[1].to_string());
                            }
                        }
                        if let Some((schema, obj)) = name.split_once('.') {
                            return (
                                Some(
                                    schema.trim_matches(&['[', ']'][..]).to_string(),
                                ),
                                obj.trim_matches(&['[', ']'][..]).to_string(),
                            );
                        }
                        (None, name.trim_matches(&['[', ']'][..]).to_string())
                    };

                    let (schema_opt, proc_only) = parse_qualified(&proc_name);
                    let qualified = if let Some(s) = &schema_opt {
                        format!("[{}].[{}]", s, proc_only)
                    } else {
                        format!("[dbo].[{}]", proc_only)
                    };
                    let q = format!(
                        "SELECT OBJECT_DEFINITION(OBJECT_ID(N'{}'))",
                        qualified.replace("'", "''")
                    );

                    let stream = tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        client.query(&q, &[]),
                    )
                    .await
                    .map_err(|_| "timeout".to_string())?
                    .map_err(|e| e.to_string())?;

                    for row in stream.collect_all().await.map_err(|e| e.to_string())? {
                        if let Some(create_stmt) = crate::driver_mssql::cell_string(&row, 0) {
                            return Ok(Some(create_stmt));
                        }
                    }
                    Ok::<Option<String>, String>(None)
                }
                .await;

                match rt_res {
                    Ok(result) => result,
                    Err(e) => {
                        debug!("MsSQL error fetching procedure definition: {}", e);
                        None
                    }
                }
            }
            _ => None,
        }
    })
}

/// Write-through to the persistent FK cache so SQL-editor autocomplete can
/// suggest `JOIN ... ON fk = pk` later without re-fetching (or an open ERD).
pub(crate) async fn write_foreign_key_cache(
    cache_pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
    keys: &[models::structs::ForeignKey],
) {
    if keys.is_empty() {
        return;
    }
    let _ =
        sqlx::query("DELETE FROM foreign_key_cache WHERE connection_id = ? AND database_name = ?")
            .bind(connection_id)
            .bind(database_name)
            .execute(cache_pool)
            .await;
    for fk in keys {
        let _ = sqlx::query(
            "INSERT OR REPLACE INTO foreign_key_cache (connection_id, database_name, table_name, column_name, referenced_table_name, referenced_column_name, constraint_name) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(connection_id)
        .bind(database_name)
        .bind(&fk.table_name)
        .bind(&fk.column_name)
        .bind(&fk.referenced_table_name)
        .bind(&fk.referenced_column_name)
        .bind(&fk.constraint_name)
        .execute(cache_pool)
        .await;
    }
    // Memo proses di `cache_data` harus ikut dibuang agar grid/autocomplete
    // langsung melihat FK baru, tidak menunggu TTL.
    crate::cache_store::invalidate_foreign_key_memo(connection_id);
}

pub(crate) async fn fetch_mssql_foreign_keys(
    conn: &models::structs::ConnectionConfig,
    database_name: &str,
) -> Vec<models::structs::ForeignKey> {
    // Database yang diminta lebih dulu; database default koneksi hanya cadangan.
    let db = if !database_name.is_empty() {
        database_name.to_string()
    } else {
        conn.database.clone()
    };

    let mut client = match crate::driver_mssql::connect_mssql_for(conn, Some(&db)).await {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };

    let q = r#"
        SELECT
            fk.name AS constraint_name,
            OBJECT_NAME(fkc.parent_object_id)     AS table_name,
            c1.name AS column_name,
            OBJECT_NAME(fkc.referenced_object_id) AS referenced_table_name,
            c2.name AS referenced_column_name
        FROM sys.foreign_keys fk
        JOIN sys.foreign_key_columns fkc ON fk.object_id = fkc.constraint_object_id
        JOIN sys.columns c1 ON c1.object_id = fkc.parent_object_id     AND c1.column_id = fkc.parent_column_id
        JOIN sys.columns c2 ON c2.object_id = fkc.referenced_object_id AND c2.column_id = fkc.referenced_column_id
        ORDER BY table_name, column_name
    "#;

    let mut keys = Vec::new();
    if let Ok(Ok(stream)) =
        tokio::time::timeout(std::time::Duration::from_secs(15), client.query(q, &[])).await
        && let Ok(rows) = stream.collect_all().await
    {
        for row in rows {
            let get = |i: usize| -> String {
                crate::driver_mssql::cell_string(&row, i).unwrap_or_default()
            };
            keys.push(models::structs::ForeignKey {
                constraint_name: get(0),
                table_name: get(1),
                column_name: get(2),
                referenced_table_name: get(3),
                referenced_column_name: get(4),
            });
        }
    }
    keys
}

// Fetch table definition (DDL) for supported databases (MySQL, SQLite)
pub(crate) fn fetch_table_definition(
    connection: &models::structs::ConnectionConfig,
    database_name: Option<&str>,
    table_name: &str,
) -> Option<String> {
    // Runtime bersama; sebelumnya runtime baru dibuat setiap panggilan.
    let rt = crate::runtime::shared()?;

    let connection_clone = connection.clone();
    let db_name = database_name
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| connection_clone.database.clone());
    let tbl_name = table_name.to_string();

    rt.block_on(async {
        match connection_clone.connection_type {
            models::enums::DatabaseType::MySQL => {
                if db_name.is_empty() {
                    return None;
                }

                // Helper bersama: tunnel SSH dan opsi SSL sama dengan pool utama.
                match crate::connection::pool::connect_mysql_once(
                    &connection_clone,
                    &db_name,
                    std::time::Duration::from_secs(10),
                )
                .await
                {
                    Ok(pool) => {
                        let qualified = format!(
                            "`{}`.`{}`",
                            db_name.replace('`', "``"),
                            tbl_name.replace('`', "``")
                        );
                        let query = format!("SHOW CREATE TABLE {}", qualified);
                        match sqlx::query(sqlx::AssertSqlSafe(query.as_str()))
                            .fetch_optional(&pool)
                            .await
                        {
                            Ok(Some(row)) => {
                                use sqlx::Row;
                                row.try_get::<String, _>(1)
                                    .ok()
                                    .or_else(|| row.try_get::<String, _>("Create Table").ok())
                            }
                            Err(e) => {
                                debug!("Failed to fetch table definition: {}", e);
                                None
                            }
                            _ => None,
                        }
                    }
                    Err(e) => {
                        debug!("Failed to connect to MySQL for table definition: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabaseType::SQLite => {
                let connection_string = if connection_clone.host.starts_with("sqlite:") {
                    connection_clone.host.clone()
                } else {
                    format!("sqlite:{}", connection_clone.host)
                };

                match sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(1)
                    .connect(&connection_string)
                    .await
                {
                    Ok(pool) => {
                        match sqlx::query_scalar::<_, String>(
                            "SELECT sql FROM sqlite_master WHERE type='table' AND name = ?",
                        )
                        .bind(&tbl_name)
                        .fetch_optional(&pool)
                        .await
                        {
                            Ok(Some(def)) => Some(def),
                            Err(e) => {
                                debug!("Failed to fetch SQLite table definition: {}", e);
                                None
                            }
                            _ => None,
                        }
                    }
                    Err(e) => {
                        debug!("Failed to connect to SQLite for table definition: {}", e);
                        None
                    }
                }
            }
            models::enums::DatabaseType::PostgreSQL => {
                if db_name.is_empty() {
                    return None;
                }
                let pool = match crate::connection::pool::connect_postgres_once(
                    &connection_clone,
                    &db_name,
                    std::time::Duration::from_secs(10),
                )
                .await
                {
                    Ok(p) => p,
                    Err(e) => {
                        log::warn!("[METADATA] Cannot fetch table definition: {}", e);
                        return None;
                    }
                };
                let ddl = generate_postgres_ddl(&pool, &tbl_name).await;
                pool.close().await;
                ddl
            }
            models::enums::DatabaseType::MsSQL => {
                generate_mssql_ddl(&connection_clone, &db_name, &tbl_name).await
            }
            _ => None,
        }
    })
}

async fn generate_postgres_ddl(pool: &sqlx::PgPool, tbl_name: &str) -> Option<String> {
    use sqlx::Row;
    // Columns
    let col_rows = sqlx::query(
        "SELECT column_name, data_type, character_maximum_length, numeric_precision, numeric_scale, \
         is_nullable, column_default \
         FROM information_schema.columns \
         WHERE table_schema NOT IN ('pg_catalog','information_schema') AND table_name = $1 \
         ORDER BY ordinal_position"
    ).bind(tbl_name).fetch_all(pool).await.ok()?;

    if col_rows.is_empty() {
        return None;
    }

    // PK columns
    let pk_rows = sqlx::query(
        "SELECT kcu.column_name FROM information_schema.table_constraints tc \
         JOIN information_schema.key_column_usage kcu \
           ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
         WHERE tc.table_name = $1 AND tc.constraint_type = 'PRIMARY KEY' \
         ORDER BY kcu.ordinal_position",
    )
    .bind(tbl_name)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let pk_cols: Vec<String> = pk_rows
        .iter()
        .filter_map(|r| r.try_get::<String, _>("column_name").ok())
        .collect();

    // FK constraints
    let fk_rows = sqlx::query(
        "SELECT tc.constraint_name, kcu.column_name, ccu.table_name AS ref_table, ccu.column_name AS ref_col \
         FROM information_schema.table_constraints tc \
         JOIN information_schema.key_column_usage kcu \
           ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
         JOIN information_schema.constraint_column_usage ccu \
           ON tc.constraint_name = ccu.constraint_name AND tc.table_schema = ccu.table_schema \
         WHERE tc.table_name = $1 AND tc.constraint_type = 'FOREIGN KEY'"
    ).bind(tbl_name).fetch_all(pool).await.unwrap_or_default();

    // Unique constraints
    let uq_rows = sqlx::query(
        "SELECT tc.constraint_name, kcu.column_name \
         FROM information_schema.table_constraints tc \
         JOIN information_schema.key_column_usage kcu \
           ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
         WHERE tc.table_name = $1 AND tc.constraint_type = 'UNIQUE' \
         ORDER BY tc.constraint_name, kcu.ordinal_position",
    )
    .bind(tbl_name)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let esc = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));

    let mut lines: Vec<String> = Vec::new();
    for row in &col_rows {
        let col: String = row.try_get("column_name").unwrap_or_default();
        let dtype: String = row.try_get("data_type").unwrap_or_default();
        let char_len: Option<i32> = row.try_get("character_maximum_length").ok();
        let num_p: Option<i32> = row.try_get("numeric_precision").ok();
        let num_s: Option<i32> = row.try_get("numeric_scale").ok();
        let nullable: String = row
            .try_get("is_nullable")
            .unwrap_or_else(|_| "YES".to_string());
        let default: Option<String> = row.try_get("column_default").ok().flatten();

        let full_type = match dtype.as_str() {
            "character varying" | "character" | "char" | "varchar" => {
                if let Some(l) = char_len {
                    format!("{}({})", dtype, l)
                } else {
                    dtype.clone()
                }
            }
            "numeric" | "decimal" => match (num_p, num_s) {
                (Some(p), Some(s)) => format!("{}({},{})", dtype, p, s),
                (Some(p), None) => format!("{}({})", dtype, p),
                _ => dtype.clone(),
            },
            _ => dtype.clone(),
        };
        let mut col_def = format!("  {} {}", esc(&col), full_type.to_uppercase());
        if nullable == "NO" {
            col_def.push_str(" NOT NULL");
        }
        if let Some(d) = default {
            col_def.push_str(&format!(" DEFAULT {}", d));
        }
        lines.push(col_def);
    }

    if !pk_cols.is_empty() {
        let pk_str = pk_cols
            .iter()
            .map(|c| esc(c))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("  PRIMARY KEY ({})", pk_str));
    }

    // Group UQ constraints
    let mut uq_map: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for row in &uq_rows {
        let name: String = row.try_get("constraint_name").unwrap_or_default();
        let col: String = row.try_get("column_name").unwrap_or_default();
        uq_map.entry(name).or_default().push(col);
    }
    for (name, cols) in &uq_map {
        let col_str = cols.iter().map(|c| esc(c)).collect::<Vec<_>>().join(", ");
        lines.push(format!("  CONSTRAINT {} UNIQUE ({})", esc(name), col_str));
    }

    for row in &fk_rows {
        let cname: String = row.try_get("constraint_name").unwrap_or_default();
        let col: String = row.try_get("column_name").unwrap_or_default();
        let ref_table: String = row.try_get("ref_table").unwrap_or_default();
        let ref_col: String = row.try_get("ref_col").unwrap_or_default();
        lines.push(format!(
            "  CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {}({})",
            esc(&cname),
            esc(&col),
            esc(&ref_table),
            esc(&ref_col)
        ));
    }

    Some(format!(
        "CREATE TABLE {} (\n{}\n);",
        esc(tbl_name),
        lines.join(",\n")
    ))
}

async fn generate_mssql_ddl(
    conn: &models::structs::ConnectionConfig,
    db_name: &str,
    tbl_name: &str,
) -> Option<String> {
    let mut client = match crate::driver_mssql::connect_mssql_for(conn, Some(db_name)).await {
        Ok(c) => c,
        Err(_) => return None,
    };

    let tbl_esc = tbl_name.replace("'", "''");
    let q = format!(
        "SELECT c.name AS col_name, tp.name AS type_name, c.max_length, c.precision, c.scale, \
               c.is_nullable, dc.definition AS col_default, c.is_identity \
         FROM sys.columns c \
         JOIN sys.types tp ON tp.user_type_id = c.user_type_id \
         LEFT JOIN sys.default_constraints dc ON dc.parent_object_id = c.object_id AND dc.parent_column_id = c.column_id \
         WHERE c.object_id = OBJECT_ID(N'{}') \
         ORDER BY c.column_id",
        tbl_esc
    );

    let mut col_lines: Vec<String> = Vec::new();
    if let Ok(Ok(stream)) =
        tokio::time::timeout(std::time::Duration::from_secs(15), client.query(&q, &[])).await
        && let Ok(rows) = stream.collect_all().await
    {
        for row in rows {
            let col: String = crate::driver_mssql::cell_string(&row, 0).unwrap_or_default();
            let typename: String = crate::driver_mssql::cell_string(&row, 1).unwrap_or_default();
            let max_len: i16 = row.try_get::<i16>(2).ok().flatten().unwrap_or(0);
            let prec: u8 = row.try_get::<u8>(3).ok().flatten().unwrap_or(0);
            let scale: u8 = row.try_get::<u8>(4).ok().flatten().unwrap_or(0);
            let nullable: bool = row.try_get::<bool>(5).ok().flatten().unwrap_or(true);
            let default: Option<String> = crate::driver_mssql::cell_string(&row, 6);
            let identity: bool = row.try_get::<bool>(7).ok().flatten().unwrap_or(false);

            let full_type = match typename.to_lowercase().as_str() {
                "nvarchar" | "varchar" | "nchar" | "char" | "binary" | "varbinary" => {
                    if max_len == -1 {
                        format!("{}(MAX)", typename)
                    } else {
                        format!("{}({})", typename, max_len)
                    }
                }
                "decimal" | "numeric" => format!("{}({},{})", typename, prec, scale),
                _ => typename.clone(),
            };
            let esc_col = format!("[{}]", col);
            let mut line = format!("  {} {}", esc_col, full_type.to_uppercase());
            if identity {
                line.push_str(" IDENTITY(1,1)");
            }
            if !nullable {
                line.push_str(" NOT NULL");
            }
            if let Some(d) = default {
                line.push_str(&format!(" DEFAULT {}", d));
            }
            col_lines.push(line);
        }
    }

    if col_lines.is_empty() {
        return None;
    }

    // PK query
    let pk_q = format!(
        "SELECT c.name FROM sys.index_columns ic \
         JOIN sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
         JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
         WHERE i.is_primary_key = 1 AND ic.object_id = OBJECT_ID(N'{}') \
         ORDER BY ic.key_ordinal",
        tbl_esc
    );
    let mut pk_cols: Vec<String> = Vec::new();
    if let Ok(Ok(stream)) =
        tokio::time::timeout(std::time::Duration::from_secs(10), client.query(&pk_q, &[])).await
        && let Ok(rows) = stream.collect_all().await
    {
        for row in rows {
            if let Some(n) = crate::driver_mssql::cell_string(&row, 0) {
                pk_cols.push(format!("[{}]", n));
            }
        }
    }
    if !pk_cols.is_empty() {
        col_lines.push(format!("  PRIMARY KEY ({})", pk_cols.join(", ")));
    }

    Some(format!(
        "CREATE TABLE [{}] (\n{}\n);",
        tbl_name,
        col_lines.join(",\n")
    ))
}
