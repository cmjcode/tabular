//! Tes terhadap server database sungguhan. Dijalankan job CI `drivers`
//! (service PostgreSQL dan MySQL); tanpa variabel lingkungan berikut, setiap
//! tes langsung lulus tanpa melakukan apa pun:
//!
//! - `TABULAR_TEST_PG_URL`, mis. `postgres://postgres:postgres@127.0.0.1:5432/tabular`
//! - `TABULAR_TEST_MYSQL_URL`, mis. `mysql://root:root@127.0.0.1:3306/tabular`
//! - `TABULAR_TEST_MONGO_URL`, mis. `mongodb://127.0.0.1:27017` (database
//!   `tabular_test`, koleksi sementara yang dihapus di akhir tes)
//! - `TABULAR_TEST_REDIS_URL`, mis. `redis://127.0.0.1:6379/15` (key sementara
//!   berawalan `tabular_…` yang dihapus di akhir tes)
//! - `TABULAR_TEST_MSSQL_URL`, mis. `mssql://sa:Tabular_Test1@127.0.0.1:1433/master`
//!   (tabel sementara `tabular_…` yang dihapus di akhir tes)
//!
//! Yang diuji adalah jaminan yang membuat hasil Tabular bisa dipercaya: simpan
//! grid atomik (satu baris yang tidak cocok membatalkan semuanya) dan daftar
//! tabel untuk sidebar.

use std::sync::Arc;

use crate::connection::atomic::{TransactionalStatement, execute_in_transaction};
use crate::models::enums::{DatabasePool, DatabaseType};
use crate::models::structs::ConnectionConfig;

fn env_url(name: &str) -> Option<url::Url> {
    let raw = std::env::var(name).ok()?;
    match url::Url::parse(&raw) {
        Ok(url) => Some(url),
        Err(e) => panic!("{name} is not a valid URL: {e}"),
    }
}

/// Nama tabel unik per tes agar job paralel tidak bentrok.
fn temp_table(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or_default();
    format!("tabular_{prefix}_{}_{nanos}", std::process::id())
}

fn config_from(url: &url::Url, kind: DatabaseType) -> ConnectionConfig {
    ConnectionConfig {
        host: url.host_str().unwrap_or("127.0.0.1").to_string(),
        port: url.port().map(|p| p.to_string()).unwrap_or_default(),
        username: url.username().to_string(),
        password: url.password().unwrap_or_default().to_string(),
        database: url.path().trim_start_matches('/').to_string(),
        connection_type: kind,
        ..Default::default()
    }
}

fn stmt(sql: String, expected: Option<u64>) -> TransactionalStatement {
    TransactionalStatement {
        sql,
        expected_rows: expected,
    }
}

/// Simpan grid: UPDATE kedua tidak mengenai baris mana pun, jadi UPDATE
/// pertama harus ikut dibatalkan. Lalu simpan yang valid harus berhasil.
async fn assert_grid_save_is_atomic(
    pool: &DatabasePool,
    run: impl AsyncFn(&str) -> Vec<String>,
    table: &str,
) {
    let bad = [
        stmt(
            format!("UPDATE {table} SET name = 'changed' WHERE id = 1"),
            Some(1),
        ),
        stmt(
            format!("UPDATE {table} SET name = 'ghost' WHERE id = 999"),
            Some(1),
        ),
    ];
    let err = execute_in_transaction(pool, &bad, None)
        .await
        .expect_err("a statement that matches no row must fail the whole save");
    assert!(err.to_string().contains("nothing was saved"), "{err}");
    assert_eq!(
        run(&format!("SELECT name FROM {table} WHERE id = 1")).await,
        vec!["a".to_string()],
        "the first UPDATE must have been rolled back"
    );

    let good = [
        stmt(
            format!("UPDATE {table} SET name = 'x' WHERE id = 1"),
            Some(1),
        ),
        stmt(
            format!("UPDATE {table} SET name = 'y' WHERE id = 2"),
            Some(1),
        ),
    ];
    let affected = execute_in_transaction(pool, &good, None)
        .await
        .expect("a valid save must succeed");
    assert_eq!(affected, 2);
    assert_eq!(
        run(&format!("SELECT name FROM {table} ORDER BY id")).await,
        vec!["x".to_string(), "y".to_string()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_grid_save_and_table_listing() {
    let Some(url) = env_url("TABULAR_TEST_PG_URL") else {
        return;
    };
    let pg = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_PG_URL");
    let table = temp_table("pg");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE {table} (id INTEGER PRIMARY KEY, name VARCHAR(50))"
    )))
    .execute(&pg)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO {table} VALUES (1, 'a'), (2, 'b')"
    )))
    .execute(&pg)
    .await
    .unwrap();

    let pool = DatabasePool::PostgreSQL(Arc::new(pg.clone()));
    let reader = pg.clone();
    let run = async move |sql: &str| -> Vec<String> {
        sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_all(&reader)
            .await
            .unwrap()
    };
    assert_grid_save_is_atomic(&pool, run, &table).await;

    let config = config_from(&url, DatabaseType::PostgreSQL);
    let tables = crate::driver_postgres::list_postgres_tables(&config, &config.database, "table")
        .await
        .expect("list tables");
    assert!(tables.contains(&table), "{table} missing from {tables:?}");

    sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE {table}")))
        .execute(&pg)
        .await
        .unwrap();
}

/// Tabel di schema selain `public` harus muncul di sidebar sebagai
/// `schema.tabel` (tabel, view, dan versi dengan komentar), sedangkan tabel
/// `public` tetap bernama polos. Query buka tabel memakai nama yang sama.
#[tokio::test(flavor = "multi_thread")]
async fn postgres_lists_tables_outside_public_schema() {
    let Some(url) = env_url("TABULAR_TEST_PG_URL") else {
        return;
    };
    let pg = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_PG_URL");
    let schema = temp_table("schema");
    let run = async |sql: String| {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&pg)
            .await
            .unwrap();
    };
    run(format!(
        "CREATE SCHEMA {schema}; \
         CREATE TABLE {schema}.orders (id INTEGER PRIMARY KEY, total INTEGER); \
         INSERT INTO {schema}.orders VALUES (1, 10); \
         CREATE VIEW {schema}.big_orders AS SELECT * FROM {schema}.orders WHERE total > 5"
    ))
    .await;

    let config = config_from(&url, DatabaseType::PostgreSQL);
    let qualified = format!("{schema}.orders");
    let tables = crate::driver_postgres::list_postgres_tables(&config, &config.database, "table")
        .await
        .expect("list tables");
    let views = crate::driver_postgres::list_postgres_tables(&config, &config.database, "view")
        .await
        .expect("list views");
    let commented = crate::driver_postgres::list_postgres_tables_with_comments(
        &config,
        &config.database,
        "table",
    )
    .await
    .expect("list tables with comments");
    let open_sql = format!(
        "SELECT count(*)::text FROM {}",
        crate::schema_objects::sql::quote_qualified(&DatabaseType::PostgreSQL, &qualified)
    );
    let opened = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(open_sql))
        .fetch_one(&pg)
        .await;
    run(format!("DROP SCHEMA {schema} CASCADE")).await;

    assert!(
        tables.contains(&qualified),
        "{qualified} missing from {tables:?}"
    );
    assert!(
        views.contains(&format!("{schema}.big_orders")),
        "view missing from {views:?}"
    );
    assert!(
        commented.iter().any(|(n, _)| n == &qualified),
        "{qualified} missing from {commented:?}"
    );
    assert!(
        !tables
            .iter()
            .any(|t| t.starts_with("pg_catalog.") || t.starts_with("information_schema.")),
        "system schemas leaked into {tables:?}"
    );
    assert_eq!(opened.expect("open qualified table"), "1");
}

#[tokio::test(flavor = "multi_thread")]
async fn mysql_grid_save_and_table_listing() {
    let Some(url) = env_url("TABULAR_TEST_MYSQL_URL") else {
        return;
    };
    let my = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(2)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_MYSQL_URL");
    let table = temp_table("my");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE {table} (id INTEGER PRIMARY KEY, name VARCHAR(50))"
    )))
    .execute(&my)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO {table} VALUES (1, 'a'), (2, 'b')"
    )))
    .execute(&my)
    .await
    .unwrap();

    let pool = DatabasePool::MySQL(Arc::new(my.clone()));
    let reader = my.clone();
    let run = async move |sql: &str| -> Vec<String> {
        sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_all(&reader)
            .await
            .unwrap()
    };
    assert_grid_save_is_atomic(&pool, run, &table).await;

    let database = url.path().trim_start_matches('/').to_string();
    let tables = crate::driver_mysql::list_mysql_tables(&my, &database, "table")
        .await
        .expect("list tables");
    assert!(tables.contains(&table), "{table} missing from {tables:?}");

    sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE {table}")))
        .execute(&my)
        .await
        .unwrap();
}

/// Validasi diagnostik: statement valid diterima, kolom salah ditandai di
/// token yang benar, dan DELETE yang divalidasi tidak menghapus apa pun.
async fn assert_validation_never_executes(
    pool: &DatabasePool,
    run: impl AsyncFn(&str) -> Vec<String>,
    table: &str,
    target: &crate::connection::validate::ValidationTarget,
) {
    use crate::connection::validate::{ValidationOutcome, validate_statement};
    use crate::query_diagnostics::ServerVerdict;

    let ok = validate_statement(pool, target, &format!("SELECT id, name FROM {table}")).await;
    assert_eq!(ok, ValidationOutcome::Verdict(ServerVerdict::Valid));

    let bad = format!("SELECT id, nmae FROM {table}");
    let ValidationOutcome::Verdict(ServerVerdict::Invalid(items)) =
        validate_statement(pool, target, &bad).await
    else {
        panic!("an unknown column must be reported");
    };
    assert_eq!(&bad[items[0].span.clone().unwrap()], "nmae", "{items:?}");

    let delete = validate_statement(pool, target, &format!("DELETE FROM {table}")).await;
    assert_eq!(delete, ValidationOutcome::Verdict(ServerVerdict::Valid));
    assert_eq!(
        run(&format!("SELECT name FROM {table} WHERE id = 2")).await,
        vec!["b".to_string()],
        "validating a DELETE must not delete anything"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_and_mysql_validation_prepares_without_running() {
    if let Some(url) = env_url("TABULAR_TEST_PG_URL") {
        let pg = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect(url.as_str())
            .await
            .expect("connect to TABULAR_TEST_PG_URL");
        let table = temp_table("pgv");
        for sql in [
            format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, name VARCHAR(50))"),
            format!("INSERT INTO {table} VALUES (1, 'a'), (2, 'b')"),
        ] {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .execute(&pg)
                .await
                .unwrap();
        }
        let reader = pg.clone();
        let run = async move |sql: &str| -> Vec<String> {
            sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()))
                .fetch_all(&reader)
                .await
                .unwrap()
        };
        let pool = DatabasePool::PostgreSQL(Arc::new(pg.clone()));
        assert_validation_never_executes(&pool, run, &table, &Default::default()).await;
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE {table}")))
            .execute(&pg)
            .await
            .unwrap();
    }
    if let Some(url) = env_url("TABULAR_TEST_MYSQL_URL") {
        let my = sqlx::mysql::MySqlPoolOptions::new()
            .max_connections(2)
            .connect(url.as_str())
            .await
            .expect("connect to TABULAR_TEST_MYSQL_URL");
        let table = temp_table("myv");
        for sql in [
            format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, name VARCHAR(50))"),
            format!("INSERT INTO {table} VALUES (1, 'a'), (2, 'b')"),
        ] {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .execute(&my)
                .await
                .unwrap();
        }
        let reader = my.clone();
        let run = async move |sql: &str| -> Vec<String> {
            sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()))
                .fetch_all(&reader)
                .await
                .unwrap()
        };
        let pool = DatabasePool::MySQL(Arc::new(my.clone()));
        let target = crate::connection::validate::ValidationTarget {
            database: Some(url.path().trim_start_matches('/').to_string()),
            schema: None,
        };
        assert_validation_never_executes(&pool, run, &table, &target).await;
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE {table}")))
            .execute(&my)
            .await
            .unwrap();
    }
}

/// Schema Compare membaca indeks, FK, check, view, routine dan trigger dari
/// schema PostgreSQL sementara.
#[tokio::test(flavor = "multi_thread")]
async fn pg_fetch_schema_reads_indexes_fks_views_routines() {
    use crate::schema_compare::fetch::{FetchScope, fetch_schema};
    let Some(url) = env_url("TABULAR_TEST_PG_URL") else {
        return;
    };
    let pg = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_PG_URL");
    let schema = temp_table("sc");
    let run = async |sql: String| {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&pg)
            .await
            .unwrap();
    };
    run(format!(
        "CREATE SCHEMA {schema}; \
         CREATE TABLE {schema}.users (id INTEGER PRIMARY KEY, email TEXT UNIQUE); \
         CREATE TABLE {schema}.orders (id INTEGER PRIMARY KEY, \
           user_id INTEGER REFERENCES {schema}.users(id) ON DELETE CASCADE, \
           total NUMERIC DEFAULT 0 CONSTRAINT total_pos CHECK (total >= 0)); \
         CREATE INDEX orders_user ON {schema}.orders(user_id); \
         CREATE VIEW {schema}.v_orders AS SELECT id, total FROM {schema}.orders; \
         CREATE FUNCTION {schema}.touch() RETURNS trigger LANGUAGE plpgsql AS \
           $$BEGIN RETURN NEW; END$$; \
         CREATE TRIGGER trg_orders BEFORE INSERT ON {schema}.orders \
           FOR EACH ROW EXECUTE FUNCTION {schema}.touch();"
    ))
    .await;

    let config = config_from(&url, DatabaseType::PostgreSQL);
    let ep = crate::data_transfer::catalog::Endpoint::new(config, None, None)
        .connect()
        .await
        .expect("endpoint");
    let scope = FetchScope {
        schema: Some(schema.clone()),
        ..Default::default()
    };
    let fetched = fetch_schema(&ep, &scope, &std::sync::atomic::AtomicBool::new(false)).await;
    run(format!("DROP SCHEMA {schema} CASCADE")).await;

    let m = fetched.expect("fetch schema");
    assert_eq!(m.tables.len(), 2, "{:?}", m.tables.keys());
    // Dengan schema terpilih, kunci tabel relatif ke schema itu (`key_in_scope`):
    // `<schema>.orders` menjadi `orders`.
    let orders = &m.tables["orders"];
    assert_eq!(orders.indexes.len(), 1, "{:?}", orders.indexes);
    assert_eq!(orders.foreign_keys.len(), 1);
    assert_eq!(orders.foreign_keys[0].on_delete.as_deref(), Some("CASCADE"));
    assert_eq!(orders.checks.len(), 1);
    assert_eq!(orders.primary_key, vec!["id".to_string()]);
    let users = &m.tables["users"];
    assert!(
        users.indexes.iter().any(|i| i.unique),
        "{:?}",
        users.indexes
    );
    assert_eq!(m.views.len(), 1);
    assert_eq!(m.routines.len(), 1);
    assert_eq!(m.triggers.len(), 1);
}

/// Schema Compare membaca indeks, FK, view, routine dan trigger dari database
/// MySQL sementara.
#[tokio::test(flavor = "multi_thread")]
async fn mysql_fetch_schema_reads_indexes_fks_views_routines() {
    use crate::schema_compare::fetch::{FetchScope, fetch_schema};
    let Some(url) = env_url("TABULAR_TEST_MYSQL_URL") else {
        return;
    };
    let my = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(2)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_MYSQL_URL");
    let database = temp_table("sc");
    for sql in [
        format!("CREATE DATABASE {database}"),
        format!("CREATE TABLE {database}.users (id INT PRIMARY KEY, email VARCHAR(80) UNIQUE)"),
        format!(
            "CREATE TABLE {database}.orders (id INT PRIMARY KEY, user_id INT, total INT DEFAULT 0, \
             CONSTRAINT fk_user FOREIGN KEY (user_id) REFERENCES {database}.users(id) ON DELETE CASCADE)"
        ),
        format!("CREATE INDEX orders_total ON {database}.orders(total)"),
        format!("CREATE VIEW {database}.v_orders AS SELECT id, total FROM {database}.orders"),
        format!("CREATE PROCEDURE {database}.p_count() SELECT COUNT(*) FROM {database}.orders"),
        format!(
            "CREATE TRIGGER {database}.trg_orders BEFORE INSERT ON {database}.orders \
             FOR EACH ROW SET NEW.total = NEW.total"
        ),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&my)
            .await
            .unwrap();
    }

    let config = config_from(&url, DatabaseType::MySQL);
    let ep = crate::data_transfer::catalog::Endpoint::new(config, None, Some(database.clone()))
        .connect()
        .await
        .expect("endpoint");
    let fetched = fetch_schema(
        &ep,
        &FetchScope::default(),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP DATABASE {database}")))
        .execute(&my)
        .await
        .unwrap();

    let m = fetched.expect("fetch schema");
    assert_eq!(m.tables.len(), 2, "{:?}", m.tables.keys());
    let orders = &m.tables["orders"];
    assert!(orders.indexes.iter().any(|i| i.name == "orders_total"));
    assert_eq!(orders.foreign_keys.len(), 1);
    assert_eq!(orders.foreign_keys[0].ref_table, "users");
    assert_eq!(m.views.len(), 1);
    assert!(!m.views["v_orders"].definition.contains(&database));
    assert_eq!(m.routines.len(), 1);
    assert!(m.routines["p_count"].definition.contains("PROCEDURE"));
    assert_eq!(m.triggers.len(), 1);
}

// ---- MongoDB ---------------------------------------------------------------

/// Klien dan nama koleksi sementara, atau `None` tanpa `TABULAR_TEST_MONGO_URL`.
async fn mongo_fixture(prefix: &str) -> Option<(mongodb::Client, String)> {
    let raw = std::env::var("TABULAR_TEST_MONGO_URL").ok()?;
    let client = mongodb::Client::with_uri_str(&raw)
        .await
        .expect("TABULAR_TEST_MONGO_URL is not a valid MongoDB URL");
    Some((client, temp_table(prefix)))
}

const MONGO_DB: &str = "tabular_test";

async fn mongo_run(
    client: &mongodb::Client,
    text: &str,
    max_rows: u64,
) -> crate::data_transfer::mongo_source::CommandOutput {
    use crate::data_transfer::mongo_source::{parse_mongo_command, run_command};
    let cmd = parse_mongo_command(text).expect("command parses");
    run_command(
        client,
        MONGO_DB,
        &cmd,
        max_rows,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .await
    .unwrap_or_else(|e| panic!("{text}: {e}"))
}

async fn mongo_drop(client: &mongodb::Client, coll: &str) {
    let _ = client
        .database(MONGO_DB)
        .collection::<mongodb::bson::Document>(coll)
        .drop()
        .await;
}

#[tokio::test]
async fn mongo_find_count_distinct_and_writes() {
    let Some((client, coll)) = mongo_fixture("mongo_cmds").await else {
        return;
    };
    let insert = mongo_run(
        &client,
        &format!(
            r#"{{"op":"insertMany","collection":"{coll}","documents":[{{"_id":"a","s":"open","n":1}},{{"_id":2,"s":"open","n":2}},{{"_id":{{"$numberLong":"3"}},"s":"done","n":3}}]}}"#
        ),
        100,
    )
    .await;
    assert_eq!(insert.affected, Some(3));
    let count = mongo_run(
        &client,
        &format!(r#"{{"op":"count","collection":"{coll}","filter":{{"s":"open"}}}}"#),
        100,
    )
    .await;
    assert_eq!(count.table.value(0, 0), Some("2"));
    let distinct = mongo_run(
        &client,
        &format!(r#"{{"op":"distinct","collection":"{coll}","key":"s"}}"#),
        100,
    )
    .await;
    assert_eq!(distinct.table.rows.len(), 2);
    let find = mongo_run(
        &client,
        &format!(r#"{{"collection":"{coll}","sort":{{"n":1}},"skip":1}}"#),
        100,
    )
    .await;
    assert_eq!(find.table.rows.len(), 2);
    let keys = find.row_keys.expect("row keys");
    assert_eq!(
        crate::data_transfer::mongo_source::parse_id_key(&keys[1]).unwrap(),
        mongodb::bson::Bson::Int64(3)
    );
    let update = mongo_run(
        &client,
        &format!(
            r#"{{"op":"updateOne","collection":"{coll}","filter":{{"_id":"a"}},"update":{{"$set":{{"n":10}}}}}}"#
        ),
        100,
    )
    .await;
    assert_eq!(update.affected, Some(1));
    let delete = mongo_run(
        &client,
        &format!(r#"{{"op":"deleteMany","collection":"{coll}","filter":{{"s":"open"}}}}"#),
        100,
    )
    .await;
    assert_eq!(delete.affected, Some(2));
    mongo_drop(&client, &coll).await;
}

#[tokio::test]
async fn find_without_limit_uses_max_rows() {
    let Some((client, coll)) = mongo_fixture("mongo_cap").await else {
        return;
    };
    let docs: Vec<String> = (0..120).map(|i| format!(r#"{{"i":{i}}}"#)).collect();
    mongo_run(
        &client,
        &format!(
            r#"{{"op":"insertMany","collection":"{coll}","documents":[{}]}}"#,
            docs.join(",")
        ),
        100,
    )
    .await;
    let find = mongo_run(&client, &format!(r#"{{"collection":"{coll}"}}"#), 100).await;
    assert_eq!(find.table.rows.len(), 100);
    assert!(find.truncated);
    assert_eq!(find.row_keys.map(|k| k.len()), Some(100));
    mongo_drop(&client, &coll).await;
}

#[tokio::test]
async fn aggregate_with_out_writes_the_target() {
    let Some((client, coll)) = mongo_fixture("mongo_out").await else {
        return;
    };
    let target = format!("{coll}_out");
    mongo_run(
        &client,
        &format!(
            r#"{{"op":"insertMany","collection":"{coll}","documents":[{{"s":"open"}},{{"s":"open"}},{{"s":"done"}}]}}"#
        ),
        100,
    )
    .await;
    // Tanpa `$limit` tambahan: server menolak stage setelah `$out`.
    let out = mongo_run(
        &client,
        &format!(
            r#"{{"collection":"{coll}","pipeline":[{{"$match":{{"s":"open"}}}},{{"$out":"{target}"}}]}}"#
        ),
        1,
    )
    .await;
    assert_eq!(out.table.headers, vec!["Result".to_string()]);
    let count = mongo_run(
        &client,
        &format!(r#"{{"op":"count","collection":"{target}"}}"#),
        100,
    )
    .await;
    assert_eq!(count.table.value(0, 0), Some("2"));
    mongo_drop(&client, &target).await;
    mongo_drop(&client, &coll).await;
}

/// Job editor dengan parameter native (dialog parameter).
fn bound_job(
    pool: DatabasePool,
    kind: DatabaseType,
    sql: &str,
    params: Vec<crate::query_params::BindValue>,
) -> crate::connection::types::QueryJob {
    use crate::connection::types::{QueryExecutionOptions, QueryJob};
    QueryJob {
        job_id: 1,
        tab_id: None,
        options: QueryExecutionOptions {
            connection_id: 1,
            connection: ConnectionConfig {
                connection_type: kind,
                ..Default::default()
            },
            query: sql.to_string(),
            selected_database: None,
            schema_name: None,
            use_server_pagination: false,
            current_page: 0,
            page_size: 100,
            base_query: None,
            dba_special_mode: None,
            save_to_history: false,
            split_result_sets: false,
            ast_enabled: false,
            job_id: 1,
            query_timeout: None,
            max_rows: 100,
            backend_pids: Default::default(),
            read_only: false,
            stop: Default::default(),
            early_rows: None,
            params,
        },
        connection_pool: pool,
        started_at: std::time::Instant::now(),
        on_result: None,
    }
}

/// Nilai parameter dikirim terpisah dari SQL: kutip di dalam nilai tidak
/// mengubah statement, dan NULL tetap NULL.
#[tokio::test(flavor = "multi_thread")]
async fn pg_job_binds_params() {
    use crate::query_params::BindValue;
    let Some(url) = env_url("TABULAR_TEST_PG_URL") else {
        return;
    };
    let pg = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_PG_URL");
    let job = bound_job(
        DatabasePool::PostgreSQL(Arc::new(pg)),
        DatabaseType::PostgreSQL,
        "select $1 as a, $2 as b, $3::text is null as n",
        vec![
            BindValue::Int(1),
            BindValue::Text("x' or '1'='1".into()),
            BindValue::Null,
        ],
    );
    let msg = crate::connection::execute::execute_query_job(job).await;
    assert!(msg.success, "{:?}", msg.error);
    assert_eq!(msg.rows[0][0], "1");
    assert_eq!(msg.rows[0][1], "x' or '1'='1");
    assert_eq!(msg.rows[0][2].to_ascii_lowercase(), "true");
}

#[tokio::test(flavor = "multi_thread")]
async fn mysql_job_binds_params() {
    use crate::query_params::BindValue;
    let Some(url) = env_url("TABULAR_TEST_MYSQL_URL") else {
        return;
    };
    let my = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_MYSQL_URL");
    let job = bound_job(
        DatabasePool::MySQL(Arc::new(my)),
        DatabaseType::MySQL,
        "select ? as a, ? as b, ? is null as n",
        vec![
            BindValue::Int(1),
            BindValue::Text("x' or '1'='1".into()),
            BindValue::Null,
        ],
    );
    let msg = crate::connection::execute::execute_query_job(job).await;
    assert!(msg.success, "{:?}", msg.error);
    assert_eq!(msg.rows[0][0], "1");
    assert_eq!(msg.rows[0][1], "x' or '1'='1");
    assert_eq!(msg.rows[0][2], "1");
}

/// Manager Redis untuk `TABULAR_TEST_REDIS_URL` plus prefix key unik per tes.
async fn redis_fixture(prefix: &str) -> Option<(Arc<redis::aio::ConnectionManager>, String)> {
    let url = env_url("TABULAR_TEST_REDIS_URL")?;
    let client = redis::Client::open(url.as_str()).expect("TABULAR_TEST_REDIS_URL is valid");
    let manager = redis::aio::ConnectionManager::new(client)
        .await
        .expect("connect to TABULAR_TEST_REDIS_URL");
    Some((Arc::new(manager), temp_table(prefix)))
}

async fn redis_editor(
    manager: &Arc<redis::aio::ConnectionManager>,
    text: &str,
) -> crate::connection::types::QueryResultMessage {
    let job = bound_job(
        DatabasePool::Redis(manager.clone()),
        DatabaseType::Redis,
        text,
        Vec::new(),
    );
    crate::connection::execute::execute_query_job(job).await
}

async fn redis_cleanup(manager: &Arc<redis::aio::ConnectionManager>, keys: &[String]) {
    let mut conn = manager.as_ref().clone();
    let _: Result<i64, _> = redis::cmd("DEL").arg(keys).query_async(&mut conn).await;
}

/// Argumen berkutip dikirim persis: key dan nilai dengan spasi.
#[tokio::test(flavor = "multi_thread")]
async fn redis_editor_runs_set_get_hset_with_quotes() {
    let Some((manager, prefix)) = redis_fixture("redis_quotes").await else {
        return;
    };
    let key = format!("{prefix} a b");
    let hash = format!("{prefix}:h");
    let set = redis_editor(&manager, &format!("SET \"{key}\" \"x y\"")).await;
    assert!(set.success, "{:?}", set.error);
    let get = redis_editor(&manager, &format!("GET \"{key}\"")).await;
    assert!(get.success, "{:?}", get.error);
    assert_eq!(get.rows[0][0], "x y");
    let hset = redis_editor(&manager, &format!("HSET {hash} f 'it''s'")).await;
    assert!(hset.success, "{:?}", hset.error);
    let hget = redis_editor(&manager, &format!("HGET {hash} f")).await;
    assert_eq!(hget.rows[0][0], "it's");
    let all = redis_editor(&manager, &format!("HGETALL {hash}")).await;
    assert_eq!(all.headers, vec!["Field".to_string(), "Value".to_string()]);
    assert_eq!(all.rows, vec![vec!["f".to_string(), "it's".to_string()]]);
    redis_cleanup(&manager, &[key, hash]).await;
}

/// Beberapa baris dijalankan berurutan; hasil baris terakhir ditampilkan.
#[tokio::test(flavor = "multi_thread")]
async fn redis_editor_runs_lines_in_order() {
    let Some((manager, prefix)) = redis_fixture("redis_lines").await else {
        return;
    };
    let key = format!("{prefix}:n");
    let msg = redis_editor(
        &manager,
        &format!("# counter\nSET {key} 1\nINCR {key}\nINCRBY {key} 5\nGET {key}"),
    )
    .await;
    assert!(msg.success, "{:?}", msg.error);
    assert_eq!(msg.rows[0][0], "7");
    let blocked = redis_editor(&manager, &format!("BLPOP {key}:q 0")).await;
    assert!(!blocked.success);
    redis_cleanup(&manager, &[key]).await;
}

/// Config + nama keyspace (`dbN`) untuk `apply_redis_edit` dari URL tes.
fn redis_edit_target() -> Option<(ConnectionConfig, String)> {
    let url = env_url("TABULAR_TEST_REDIS_URL")?;
    let config = config_from(&url, DatabaseType::Redis);
    let keyspace = if config.database.is_empty() {
        "db0".to_string()
    } else {
        format!("db{}", config.database)
    };
    let config = ConnectionConfig {
        database: String::new(),
        port: if config.port.is_empty() {
            "6379".to_string()
        } else {
            config.port
        },
        ..config
    };
    Some((config, keyspace))
}

/// `RENAMENX` ke key yang sudah ada tidak menimpa apa pun.
#[tokio::test(flavor = "multi_thread")]
async fn rename_reports_existing_target() {
    use crate::connection_safety::SafetyMode;
    use crate::redis_ops::{EditOutcome, RedisEdit};
    let Some((manager, prefix)) = redis_fixture("redis_rename").await else {
        return;
    };
    let Some((config, keyspace)) = redis_edit_target() else {
        return;
    };
    let (a, b) = (format!("{prefix}:a"), format!("{prefix}:b"));
    let set = redis_editor(&manager, &format!("SET {a} 1\nSET {b} 2")).await;
    assert!(set.success, "{:?}", set.error);
    let rename = RedisEdit::Rename {
        key: a.clone(),
        new_key: b.clone(),
    };
    let outcome = crate::driver_redis::apply_redis_edit(
        &config,
        &keyspace,
        &rename,
        SafetyMode::Standard,
        false,
    )
    .await
    .expect("rename runs");
    assert_eq!(outcome, EditOutcome::RenameTargetExists);
    let get = redis_editor(&manager, &format!("GET {b}")).await;
    assert_eq!(get.rows[0][0], "2");
    redis_cleanup(&manager, &[a, b]).await;
}

/// TTL dipasang lalu dilepas lagi.
#[tokio::test(flavor = "multi_thread")]
async fn expire_then_persist() {
    use crate::connection_safety::SafetyMode;
    use crate::redis_ops::{EditOutcome, RedisEdit};
    let Some((manager, prefix)) = redis_fixture("redis_ttl").await else {
        return;
    };
    let Some((config, keyspace)) = redis_edit_target() else {
        return;
    };
    let key = format!("{prefix}:t");
    assert!(
        redis_editor(&manager, &format!("SET {key} v"))
            .await
            .success
    );
    let apply = |edit: RedisEdit| {
        let (config, keyspace) = (config.clone(), keyspace.clone());
        async move {
            crate::driver_redis::apply_redis_edit(
                &config,
                &keyspace,
                &edit,
                SafetyMode::Standard,
                false,
            )
            .await
        }
    };
    let expire = apply(RedisEdit::Expire {
        key: key.clone(),
        seconds: 60,
    })
    .await;
    assert_eq!(expire, Ok(EditOutcome::Done));
    let ttl = redis_editor(&manager, &format!("TTL {key}")).await;
    assert!(ttl.rows[0][0].parse::<i64>().unwrap() > 0);
    let persist = apply(RedisEdit::Persist { key: key.clone() }).await;
    assert_eq!(persist, Ok(EditOutcome::Done));
    let ttl = redis_editor(&manager, &format!("TTL {key}")).await;
    assert_eq!(ttl.rows[0][0], "-1");
    redis_cleanup(&manager, &[key]).await;
}

/// List besar dimuat per halaman `PREVIEW_PAGE`, dengan kursor indeks.
#[tokio::test(flavor = "multi_thread")]
async fn preview_pages_large_collections() {
    use crate::redis_ops::PREVIEW_PAGE;
    let Some((manager, prefix)) = redis_fixture("redis_page").await else {
        return;
    };
    let Some((config, keyspace)) = redis_edit_target() else {
        return;
    };
    let key = format!("{prefix}:list");
    let mut conn = manager.as_ref().clone();
    let items: Vec<String> = (0..1000).map(|i| format!("item {i}")).collect();
    let _: i64 = redis::cmd("RPUSH")
        .arg(&key)
        .arg(&items)
        .query_async(&mut conn)
        .await
        .expect("RPUSH");
    let page = crate::driver_redis::redis_key_page_async(&config, &keyspace, &key, "list", None)
        .await
        .expect("first page");
    assert_eq!(page.rows.len(), PREVIEW_PAGE);
    assert_eq!(page.cursor.as_deref(), Some("200"));
    assert_eq!(page.total, Some(1000));
    let next =
        crate::driver_redis::redis_key_page_async(&config, &keyspace, &key, "list", page.cursor)
            .await
            .expect("second page");
    assert_eq!(
        next.rows[0],
        vec!["200".to_string(), "item 200".to_string()]
    );
    redis_cleanup(&manager, &[key]).await;
}

/// Preview stream membaca entri lewat `XRANGE` dan label `XINFO STREAM`.
#[tokio::test(flavor = "multi_thread")]
async fn stream_preview_reads_entries() {
    let Some((manager, prefix)) = redis_fixture("redis_stream").await else {
        return;
    };
    let Some((config, keyspace)) = redis_edit_target() else {
        return;
    };
    let key = format!("{prefix}:s");
    let add = redis_editor(
        &manager,
        &format!("XADD {key} 1-0 a 1\nXADD {key} 2-0 a \"x y\""),
    )
    .await;
    assert!(add.success, "{:?}", add.error);
    let page = crate::driver_redis::redis_key_page_async(&config, &keyspace, &key, "stream", None)
        .await
        .expect("stream page");
    assert_eq!(page.columns, vec!["ID".to_string(), "Fields".to_string()]);
    assert_eq!(
        page.rows[1],
        vec!["2-0".to_string(), r#"{"a":"x y"}"#.to_string()]
    );
    assert_eq!(page.total, Some(2));
    let preview = crate::driver_redis::redis_browser_preview_async(
        config.clone(),
        keyspace.clone(),
        key.clone(),
        "stream".to_string(),
    )
    .await
    .expect("preview");
    assert!(
        preview.length_label.starts_with("2 entries"),
        "{}",
        preview.length_label
    );
    redis_cleanup(&manager, &[key]).await;
}

/// Pesan yang di-PUBLISH sampai ke task langganan.
#[test]
fn pubsub_receives_published_message() {
    let Some(url) = env_url("TABULAR_TEST_REDIS_URL") else {
        return;
    };
    use crate::redis_pubsub::{PubSubCommand, PubSubEvent};
    let channel = temp_table("redis_pubsub");
    let client = redis::Client::open(url.as_str()).expect("client");
    let handle = crate::redis_pubsub::start(client.clone(), || {});
    let wait = |pred: &dyn Fn(&PubSubEvent) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Ok(event) = handle
                .events
                .recv_timeout(std::time::Duration::from_millis(200))
                && pred(&event)
            {
                return true;
            }
        }
        false
    };
    assert!(wait(&|e| matches!(e, PubSubEvent::Subscribed { .. })));
    assert!(handle.send(PubSubCommand::Subscribe(vec![channel.clone()])));
    assert!(wait(
        &|e| matches!(e, PubSubEvent::Subscribed { channels, .. } if channels.contains(&channel))
    ));
    let mut conn = client.get_connection().expect("connect");
    let _: i64 = redis::cmd("PUBLISH")
        .arg(&channel)
        .arg("hello world")
        .query(&mut conn)
        .expect("PUBLISH");
    assert!(wait(
        &|e| matches!(e, PubSubEvent::Message(m) if m.channel == channel && m.payload == "hello world")
    ));
}

/// Satu sesi memegang `SELECT … FOR UPDATE`, sesi lain menunggu: Process
/// Monitor melaporkan `blocked_by` lewat lock wait MySQL.
#[tokio::test(flavor = "multi_thread")]
async fn mysql_blocking_is_detected() {
    let Some(url) = env_url("TABULAR_TEST_MYSQL_URL") else {
        return;
    };
    let pool = sqlx::mysql::MySqlPoolOptions::new()
        .max_connections(4)
        .connect(url.as_str())
        .await
        .expect("connect to TABULAR_TEST_MYSQL_URL");
    let table = temp_table("lockwait");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TABLE {table} (id INT PRIMARY KEY, v INT) ENGINE=InnoDB"
    )))
    .execute(&pool)
    .await
    .expect("create");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO {table} VALUES (1, 0)"
    )))
    .execute(&pool)
    .await
    .expect("insert");
    let mut holder = pool.begin().await.expect("begin");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT v FROM {table} WHERE id = 1 FOR UPDATE"
    )))
    .fetch_all(&mut *holder)
    .await
    .expect("lock row");
    let waiter_pool = pool.clone();
    let waiter_table = table.clone();
    let waiter = tokio::spawn(async move {
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {waiter_table} SET v = 1 WHERE id = 1"
        )))
        .execute(&waiter_pool)
        .await;
    });
    let db_pool = DatabasePool::MySQL(Arc::new(pool.clone()));
    let mut found = false;
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let snapshot = crate::dba_queries::fetch_dba_snapshot(&db_pool, &DatabaseType::MySQL)
            .await
            .expect("processlist loads");
        if snapshot.processes.iter().any(|p| p.blocked_by.is_some()) {
            found = true;
            break;
        }
    }
    holder.rollback().await.expect("rollback");
    let _ = waiter.await;
    let _ = sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE {table}")))
        .execute(&pool)
        .await;
    assert!(found, "a waiting session reports blocked_by");
}

/// Pool SQL Server untuk `TABULAR_TEST_MSSQL_URL` lewat jalur pool produksi
/// (`create_connection_pool_for_config`), plus config-nya.
async fn mssql_fixture() -> Option<(DatabasePool, ConnectionConfig)> {
    let url = env_url("TABULAR_TEST_MSSQL_URL")?;
    let mut config = config_from(&url, DatabaseType::MsSQL);
    if config.port.is_empty() {
        config.port = "1433".to_string();
    }
    if config.database.is_empty() {
        config.database = "master".to_string();
    }
    let pool = crate::connection::pool::create_connection_pool_for_config(&config)
        .await
        .expect("connect to TABULAR_TEST_MSSQL_URL");
    Some((pool, config))
}

/// Jalankan SQL lewat sambungan sekali pakai; kembalikan kolom pertama.
async fn mssql_column(config: &ConnectionConfig, sql: &str) -> Vec<String> {
    let mut client = crate::driver_mssql::connect_mssql_for(config, Some(config.database.as_str()))
        .await
        .expect("mssql connect");
    let (_, rows) = crate::driver_mssql::run_query(&mut client, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    rows.into_iter()
        .filter_map(|r| r.into_iter().next())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn mssql_grid_save_and_table_listing() {
    let Some((pool, config)) = mssql_fixture().await else {
        return;
    };
    let table = temp_table("ms");
    mssql_column(
        &config,
        &format!(
            "CREATE TABLE {table} (id INT PRIMARY KEY, name NVARCHAR(50)); \
             INSERT INTO {table} VALUES (1, N'a'), (2, N'b'); SELECT 1"
        ),
    )
    .await;

    let reader = config.clone();
    let run = async move |sql: &str| -> Vec<String> { mssql_column(&reader, sql).await };
    assert_grid_save_is_atomic(&pool, run, &table).await;

    let DatabasePool::MsSQL(inner) = &pool else {
        panic!("expected an MsSQL pool");
    };
    let tables = crate::driver_mssql::list_mssql_tables(inner, &config.database, "table")
        .await
        .expect("list tables");
    // Daftar tabel MsSQL memakai bentuk berkurung: `[dbo].[nama]`.
    assert!(
        tables.iter().any(|t| {
            let t = t.replace(['[', ']'], "");
            t == table || t.ends_with(&format!(".{table}"))
        }),
        "{table} missing from {tables:?}"
    );

    mssql_column(&config, &format!("DROP TABLE {table}; SELECT 1")).await;
}

/// Nilai parameter MsSQL dikirim sebagai `@P1..@Pn`, terpisah dari SQL.
#[tokio::test(flavor = "multi_thread")]
async fn mssql_job_binds_params() {
    use crate::query_params::BindValue;
    let Some((pool, _config)) = mssql_fixture().await else {
        return;
    };
    let job = bound_job(
        pool,
        DatabaseType::MsSQL,
        "SELECT @P1 AS a, @P2 AS b",
        vec![BindValue::Int(1), BindValue::Text("x' or '1'='1".into())],
    );
    let msg = crate::connection::execute::execute_query_job(job).await;
    assert!(msg.success, "{:?}", msg.error);
    assert_eq!(msg.rows[0][0], "1");
    assert_eq!(msg.rows[0][1], "x' or '1'='1");
}
