//! Cache metadata lokal (`connections.db`): penulis async dan memo foreign key.
//! Hanya menerima `&SqlitePool` dan data biasa; versi yang membaca state
//! `Tabular` ada di `crate::cache_data` (sisi GUI).

use crate::models;

/// Umur maksimum entri memo foreign key. Jaring pengaman untuk penulis
/// `foreign_key_cache` di modul lain yang belum memanggil
/// [`invalidate_foreign_key_memo`].
pub(crate) const FK_MEMO_TTL: std::time::Duration = std::time::Duration::from_secs(2);

/// Catat kegagalan penulisan cache; cache boleh gagal, tetapi tidak diam-diam.
pub(crate) fn log_cache_write(what: &str, connection_id: i64, result: Result<(), sqlx::Error>) {
    if let Err(e) = result {
        log::warn!(
            "[CACHE] failed to save {} for connection {}: {}",
            what,
            connection_id,
            e
        );
    }
}

/// Ganti daftar database sebuah koneksi dalam SATU transaksi: DELETE dan semua
/// INSERT berhasil bersama atau tidak sama sekali (tx yang di-drop = rollback).
pub(crate) async fn write_databases_cache(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    databases: &[String],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM database_cache WHERE connection_id = ?")
        .bind(connection_id)
        .execute(&mut *tx)
        .await?;
    for db_name in databases {
        sqlx::query(
            "INSERT OR REPLACE INTO database_cache (connection_id, database_name) VALUES (?, ?)",
        )
        .bind(connection_id)
        .bind(db_name)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Ganti isi `table_cache` untuk tiap `table_type` yang ada di `tables`
/// (nama, tipe, komentar) dalam satu transaksi.
pub(crate) async fn write_tables_cache(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
    tables: &[(String, String, Option<String>)],
) -> Result<(), sqlx::Error> {
    let types_to_replace: std::collections::BTreeSet<&str> =
        tables.iter().map(|(_, t, _)| t.as_str()).collect();
    let mut tx = pool.begin().await?;
    for table_type in types_to_replace {
        sqlx::query(
            "DELETE FROM table_cache WHERE connection_id = ? AND database_name = ? AND table_type = ?",
        )
        .bind(connection_id)
        .bind(database_name)
        .bind(table_type)
        .execute(&mut *tx)
        .await?;
    }
    for (table_name, table_type, comment) in tables {
        sqlx::query("INSERT OR REPLACE INTO table_cache (connection_id, database_name, table_name, table_type, comment) VALUES (?, ?, ?, ?, ?)")
            .bind(connection_id)
            .bind(database_name)
            .bind(table_name)
            .bind(table_type)
            .bind(comment)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Ganti kolom (nama, tipe) sebuah tabel dalam satu transaksi.
pub(crate) async fn write_columns_cache(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
    table_name: &str,
    columns: &[(String, String)],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM column_cache WHERE connection_id = ? AND database_name = ? AND table_name = ?",
    )
    .bind(connection_id)
    .bind(database_name)
    .bind(table_name)
    .execute(&mut *tx)
    .await?;
    for (i, (column_name, data_type)) in columns.iter().enumerate() {
        sqlx::query("INSERT OR REPLACE INTO column_cache (connection_id, database_name, table_name, column_name, data_type, ordinal_position) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(connection_id)
            .bind(database_name)
            .bind(table_name)
            .bind(column_name)
            .bind(data_type)
            .bind(i as i64)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Ganti daftar key Redis browser (nama, tipe) sebuah database dalam satu
/// transaksi.
pub(crate) async fn write_redis_browser_keys_cache(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
    keys: &[(String, String)],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM table_cache WHERE connection_id = ? AND database_name = ? AND table_type LIKE 'redis_browser_key::%'",
    )
    .bind(connection_id)
    .bind(database_name)
    .execute(&mut *tx)
    .await?;
    for (key_name, key_type) in keys {
        sqlx::query(
            "INSERT OR REPLACE INTO table_cache (connection_id, database_name, table_name, table_type) VALUES (?, ?, ?, ?)",
        )
        .bind(connection_id)
        .bind(database_name)
        .bind(key_name)
        .bind(redis_browser_cache_type(key_type))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Ganti metadata index sebuah tabel dalam satu transaksi.
pub(crate) async fn write_indexes_cache(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
    table_name: &str,
    indexes: &[models::structs::IndexStructInfo],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM index_cache WHERE connection_id = ? AND database_name = ? AND table_name = ?",
    )
    .bind(connection_id)
    .bind(database_name)
    .bind(table_name)
    .execute(&mut *tx)
    .await?;
    for idx in indexes {
        let cols_json = serde_json::to_string(&idx.columns).unwrap_or("[]".to_string());
        sqlx::query(
            r#"INSERT OR REPLACE INTO index_cache
                (connection_id, database_name, table_name, index_name, method, is_unique, columns_json)
                VALUES (?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(connection_id)
        .bind(database_name)
        .bind(table_name)
        .bind(&idx.name)
        .bind(&idx.method)
        .bind(if idx.unique { 1 } else { 0 })
        .bind(cols_json)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Ganti metadata partisi sebuah tabel dalam satu transaksi. Partisi lama yang
/// sudah tidak ada ikut terhapus.
pub(crate) async fn write_partitions_cache(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
    table_name: &str,
    partitions: &[models::structs::PartitionStructInfo],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM partition_cache WHERE connection_id = ? AND database_name = ? AND table_name = ?",
    )
    .bind(connection_id)
    .bind(database_name)
    .bind(table_name)
    .execute(&mut *tx)
    .await?;
    for part in partitions {
        sqlx::query(
            r#"INSERT OR REPLACE INTO partition_cache
                (connection_id, database_name, table_name, partition_name, partition_type, partition_expression, subpartition_type)
                VALUES (?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(connection_id)
        .bind(database_name)
        .bind(table_name)
        .bind(&part.name)
        .bind(&part.partition_type)
        .bind(&part.partition_expression)
        .bind(&part.subpartition_type)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

pub(crate) type FkMemoKey = (i64, String);

pub(crate) type FkMemoValue = (
    std::time::Instant,
    std::sync::Arc<Vec<models::structs::ForeignKey>>,
);

/// Memo proses untuk [`get_foreign_keys_from_cache_shared`]: grid memanggilnya
/// tiap frame, dan tanpa memo itu berarti satu query SQLite per frame.
pub(crate) static FK_MEMO: std::sync::Mutex<
    Option<std::collections::HashMap<FkMemoKey, FkMemoValue>>,
> = std::sync::Mutex::new(None);

pub(crate) fn lock_fk_memo()
-> std::sync::MutexGuard<'static, Option<std::collections::HashMap<FkMemoKey, FkMemoValue>>> {
    FK_MEMO.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn fk_memo_get(
    connection_id: i64,
    database_name: &str,
    now: std::time::Instant,
) -> Option<std::sync::Arc<Vec<models::structs::ForeignKey>>> {
    let guard = lock_fk_memo();
    let (stored_at, fks) = guard
        .as_ref()?
        .get(&(connection_id, database_name.to_string()))?;
    (now.saturating_duration_since(*stored_at) < FK_MEMO_TTL).then(|| fks.clone())
}

pub(crate) fn fk_memo_put(
    connection_id: i64,
    database_name: &str,
    now: std::time::Instant,
    fks: std::sync::Arc<Vec<models::structs::ForeignKey>>,
) {
    lock_fk_memo()
        .get_or_insert_with(std::collections::HashMap::new)
        .insert((connection_id, database_name.to_string()), (now, fks));
}

/// Buang memo foreign key milik satu koneksi (semua database-nya). Panggil
/// setiap kali tabel `foreign_key_cache` ditulis atau dihapus untuk koneksi itu.
pub fn invalidate_foreign_key_memo(connection_id: i64) {
    if let Some(memo) = lock_fk_memo().as_mut() {
        memo.retain(|(cid, _), _| *cid != connection_id);
    }
}

/// Buang seluruh memo foreign key (mis. setelah `connections.db` diganti atau
/// di-import ulang, ketika id koneksi bisa terpakai lagi).
pub fn invalidate_foreign_key_memo_all() {
    *lock_fk_memo() = None;
}

/// Baca foreign key dari `foreign_key_cache` (headless).
pub(crate) async fn read_foreign_keys_cache(
    pool: &sqlx::SqlitePool,
    connection_id: i64,
    database_name: &str,
) -> Result<Vec<models::structs::ForeignKey>, sqlx::Error> {
    let rows = if database_name.is_empty() {
        sqlx::query_as::<_, (String, String, String, String, String)>(
            "SELECT table_name, column_name, referenced_table_name, referenced_column_name, constraint_name FROM foreign_key_cache WHERE connection_id = ?",
        )
        .bind(connection_id)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, (String, String, String, String, String)>(
            "SELECT table_name, column_name, referenced_table_name, referenced_column_name, constraint_name FROM foreign_key_cache WHERE connection_id = ? AND database_name = ?",
        )
        .bind(connection_id)
        .bind(database_name)
        .fetch_all(pool)
        .await?
    };
    Ok(rows
        .into_iter()
        .map(
            |(
                table_name,
                column_name,
                referenced_table_name,
                referenced_column_name,
                constraint_name,
            )| {
                models::structs::ForeignKey {
                    constraint_name,
                    table_name,
                    column_name,
                    referenced_table_name,
                    referenced_column_name,
                }
            },
        )
        .collect())
}

pub(crate) fn redis_browser_cache_type(key_type: &str) -> String {
    format!("redis_browser_key::{}", key_type)
}

pub(crate) fn redis_browser_preview_cache_name(key_name: &str) -> String {
    format!("__redis_preview__::{}", key_name)
}
