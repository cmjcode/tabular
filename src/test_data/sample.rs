//! Sampling read-only sebelum generate: nilai MAX kolom urutan (agar kunci
//! baru tidak bertabrakan dengan baris yang ada) dan kunci tabel induk yang
//! sudah ada (untuk FK ke tabel yang tidak ikut diisi). Setiap query lewat
//! [`super::meta::check_read`].

use std::collections::HashMap;

use super::meta::check_read;
use super::table_key;
use crate::data_transfer::catalog::Endpoint;
use crate::models::enums::DatabaseType;
use crate::schema_objects::sql::{quote_ident, quote_qualified};

/// Kunci induk yang diambil per FK.
pub const PARENT_SAMPLE: usize = 1000;

/// Hasil sampling.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Samples {
    /// `(table_key, kolom huruf kecil)` → nilai awal urutan (MAX + 1, atau 1).
    pub seq_start: HashMap<(String, String), i64>,
    /// `table_key` induk + kolom induk (huruf kecil, dipisah koma) → tupel
    /// kunci yang sudah ada, sebagai teks dari server.
    pub parent_keys: HashMap<(String, String), Vec<Vec<String>>>,
}

impl Samples {
    pub fn start_for(&self, table: &str, column: &str) -> i64 {
        self.seq_start
            .get(&(table_key(table), column.to_lowercase()))
            .copied()
            .unwrap_or(1)
    }

    pub fn parents(&self, table: &str, columns: &[String]) -> &[Vec<String>] {
        self.parent_keys
            .get(&parent_key(table, columns))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

pub fn parent_key(table: &str, columns: &[String]) -> (String, String) {
    (
        table_key(table),
        columns
            .iter()
            .map(|c| c.to_lowercase())
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// `SELECT MAX(kolom) FROM tabel`.
pub fn max_sql(db: &DatabaseType, table: &str, column: &str) -> String {
    format!(
        "SELECT MAX({}) FROM {}",
        quote_ident(db, column),
        quote_qualified(db, table)
    )
}

/// Ambil sampai `limit` tupel kunci non-NULL, urut kolom pertama agar seed
/// yang sama memberi pilihan yang sama selama datanya tidak berubah.
pub fn keys_sql(db: &DatabaseType, table: &str, columns: &[String], limit: usize) -> String {
    let cols = columns
        .iter()
        .map(|c| quote_ident(db, c))
        .collect::<Vec<_>>();
    let not_null = cols
        .iter()
        .map(|c| format!("{c} IS NOT NULL"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let first = cols.first().cloned().unwrap_or_else(|| "1".into());
    let list = cols.join(", ");
    let target = quote_qualified(db, table);
    match db {
        DatabaseType::MsSQL => {
            format!("SELECT TOP {limit} {list} FROM {target} WHERE {not_null} ORDER BY {first}")
        }
        _ => format!("SELECT {list} FROM {target} WHERE {not_null} ORDER BY {first} LIMIT {limit}"),
    }
}

/// Baca MAX untuk `seq_columns` (tabel, kolom) dan kunci induk untuk
/// `parents` (tabel induk, kolom induk). Endpoint harus sudah tersambung.
pub async fn sample(
    ep: &Endpoint,
    seq_columns: &[(String, String)],
    parents: &[(String, Vec<String>)],
) -> Result<Samples, String> {
    let db = ep.db_type().clone();
    let mut out = Samples::default();
    for (table, column) in seq_columns {
        let key = (table_key(table), column.to_lowercase());
        if out.seq_start.contains_key(&key) {
            continue;
        }
        let sql = max_sql(&db, table, column);
        check_read(&db, &sql)?;
        let set = ep.query(&sql).await?;
        let max = set
            .first_value()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .map(|v| v.floor() as i64)
            .unwrap_or(0);
        out.seq_start.insert(key, max.max(0).saturating_add(1));
    }
    for (table, columns) in parents {
        let key = parent_key(table, columns);
        if out.parent_keys.contains_key(&key) || columns.is_empty() {
            continue;
        }
        let sql = keys_sql(&db, table, columns, PARENT_SAMPLE);
        check_read(&db, &sql)?;
        let set = ep.query(&sql).await?;
        out.parent_keys.insert(key, set.rows);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema_compare::fetch::tests::sqlite_endpoint;

    #[test]
    fn key_queries_per_driver() {
        let cols = vec!["id".to_string()];
        assert_eq!(
            keys_sql(&DatabaseType::MsSQL, "dbo.users", &cols, 1000),
            "SELECT TOP 1000 [id] FROM [dbo].[users] WHERE [id] IS NOT NULL ORDER BY [id]"
        );
        assert_eq!(
            keys_sql(&DatabaseType::MySQL, "users", &cols, 10),
            "SELECT `id` FROM `users` WHERE `id` IS NOT NULL ORDER BY `id` LIMIT 10"
        );
        assert_eq!(
            max_sql(&DatabaseType::PostgreSQL, "public.t", "id"),
            "SELECT MAX(\"id\") FROM \"public\".\"t\""
        );
        for db in [
            DatabaseType::MySQL,
            DatabaseType::PostgreSQL,
            DatabaseType::MsSQL,
            DatabaseType::SQLite,
        ] {
            assert_eq!(check_read(&db, &keys_sql(&db, "t", &cols, 5)), Ok(()));
            assert_eq!(check_read(&db, &max_sql(&db, "t", "id")), Ok(()));
        }
    }

    #[tokio::test]
    async fn samples_max_and_existing_parent_keys() {
        let ep = sqlite_endpoint(
            "CREATE TABLE teams (id INTEGER PRIMARY KEY, name TEXT);
             INSERT INTO teams (id, name) VALUES (3, 'a'), (41, 'b'), (7, NULL);
             CREATE TABLE empty_t (id INTEGER PRIMARY KEY);",
        )
        .await;
        let s = sample(
            &ep,
            &[
                ("teams".into(), "id".into()),
                ("empty_t".into(), "id".into()),
            ],
            &[("teams".into(), vec!["id".into()])],
        )
        .await
        .expect("sample");
        assert_eq!(s.start_for("teams", "ID"), 42);
        assert_eq!(s.start_for("empty_t", "id"), 1);
        let keys = s.parents("Teams", &["id".into()]);
        assert_eq!(
            keys,
            &[vec!["3".to_string()], vec!["7".into()], vec!["41".into()]]
        );
    }
}
