//! Tabel riwayat migrasi di database tujuan (`tabular_schema_migrations`):
//! SQL per engine dan parser baris. Murni; tidak ada I/O.

use crate::models::enums::DatabaseType;
use crate::schema_objects::ResultSet;
use crate::schema_objects::sql::{quote_ident, sql_literal};

/// Nama tabel riwayat.
pub const HISTORY_TABLE: &str = "tabular_schema_migrations";

/// Satu baris riwayat: migrasi yang sudah (atau sedang) diterapkan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedRow {
    pub version: u64,
    pub name: String,
    pub checksum: String,
    pub applied_at: String,
    /// Migrasi gagal di tengah pada engine tanpa DDL transaksional.
    pub dirty: bool,
}

/// `CREATE TABLE` tabel riwayat.
pub fn create_table_sql(db: &DatabaseType) -> String {
    let t = table(db);
    let c = |n: &str| quote_ident(db, n);
    let (text, flag, stamp) = match db {
        DatabaseType::MsSQL => (
            "NVARCHAR(255)",
            "BIT NOT NULL DEFAULT 0",
            "DATETIME2 NOT NULL DEFAULT SYSUTCDATETIME()",
        ),
        DatabaseType::MySQL => (
            "VARCHAR(255)",
            "TINYINT(1) NOT NULL DEFAULT 0",
            "TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP",
        ),
        DatabaseType::PostgreSQL => (
            "VARCHAR(255)",
            "BOOLEAN NOT NULL DEFAULT FALSE",
            "TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP",
        ),
        _ => (
            "TEXT",
            "INTEGER NOT NULL DEFAULT 0",
            "TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP",
        ),
    };
    let version = if matches!(db, DatabaseType::SQLite) {
        "INTEGER"
    } else {
        "BIGINT"
    };
    format!(
        "CREATE TABLE {t} ({} {version} NOT NULL PRIMARY KEY, {} {text} NOT NULL, \
         {} {text} NOT NULL, {} {stamp}, {} {flag})",
        c("version"),
        c("name"),
        c("checksum"),
        c("applied_at"),
        c("dirty")
    )
}

/// Query yang mengembalikan satu baris bila tabel riwayat ada.
pub fn exists_sql(db: &DatabaseType, database: Option<&str>) -> String {
    let name = lit(db, HISTORY_TABLE);
    match db {
        DatabaseType::PostgreSQL => format!(
            "SELECT 1 FROM information_schema.tables WHERE table_name = {name} \
             AND table_schema = current_schema()"
        ),
        DatabaseType::MySQL => {
            let schema = database
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(|d| lit(db, d))
                .unwrap_or_else(|| "DATABASE()".to_string());
            format!(
                "SELECT 1 FROM information_schema.TABLES WHERE TABLE_NAME = {name} \
                 AND TABLE_SCHEMA = {schema}"
            )
        }
        DatabaseType::MsSQL => {
            format!("SELECT 1 FROM sys.tables WHERE name = {name} AND schema_id = SCHEMA_ID()")
        }
        _ => format!("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = {name}"),
    }
}

/// Semua baris riwayat, urut versi.
pub fn select_sql(db: &DatabaseType) -> String {
    let c = |n: &str| quote_ident(db, n);
    format!(
        "SELECT {}, {}, {}, {}, {} FROM {} ORDER BY {}",
        c("version"),
        c("name"),
        c("checksum"),
        c("applied_at"),
        c("dirty"),
        table(db),
        c("version")
    )
}

/// Literal boolean per engine.
fn flag(db: &DatabaseType, v: bool) -> &'static str {
    match (db, v) {
        (DatabaseType::PostgreSQL, true) => "TRUE",
        (DatabaseType::PostgreSQL, false) => "FALSE",
        (_, true) => "1",
        (_, false) => "0",
    }
}

/// `INSERT` satu baris; nilai lewat `sql_literal`.
pub fn insert_sql(db: &DatabaseType, row: &AppliedRow) -> String {
    let c = |n: &str| quote_ident(db, n);
    format!(
        "INSERT INTO {} ({}, {}, {}, {}) VALUES ({}, {}, {}, {})",
        table(db),
        c("version"),
        c("name"),
        c("checksum"),
        c("dirty"),
        row.version,
        lit(db, &row.name),
        lit(db, &row.checksum),
        flag(db, row.dirty)
    )
}

/// Tandai migrasi `version` selesai (`dirty = false`).
pub fn mark_clean_sql(db: &DatabaseType, version: u64) -> String {
    format!(
        "UPDATE {} SET {} = {} WHERE {} = {version}",
        table(db),
        quote_ident(db, "dirty"),
        flag(db, false),
        quote_ident(db, "version")
    )
}

/// Tandai migrasi `version` sedang berjalan (`dirty = true`); dipakai
/// rollback di engine tanpa DDL transaksional.
pub fn mark_dirty_sql(db: &DatabaseType, version: u64) -> String {
    format!(
        "UPDATE {} SET {} = {} WHERE {} = {version}",
        table(db),
        quote_ident(db, "dirty"),
        flag(db, true),
        quote_ident(db, "version")
    )
}

/// Hapus baris `version` (rollback).
pub fn delete_sql(db: &DatabaseType, version: u64) -> String {
    format!(
        "DELETE FROM {} WHERE {} = {version}",
        table(db),
        quote_ident(db, "version")
    )
}

/// Ganti checksum baris `version` (setelah pengguna menerima file yang diubah).
pub fn update_checksum_sql(db: &DatabaseType, version: u64, checksum: &str) -> String {
    format!(
        "UPDATE {} SET {} = {} WHERE {} = {version}",
        table(db),
        quote_ident(db, "checksum"),
        lit(db, checksum),
        quote_ident(db, "version")
    )
}

/// Baca hasil `select_sql`: version, name, checksum, applied_at, dirty.
pub fn parse_rows(set: &ResultSet) -> Result<Vec<AppliedRow>, String> {
    let col = |name: &str, fallback: usize| {
        set.headers
            .iter()
            .position(|h| h.eq_ignore_ascii_case(name))
            .unwrap_or(fallback)
    };
    let (v, n, c, a, d) = (
        col("version", 0),
        col("name", 1),
        col("checksum", 2),
        col("applied_at", 3),
        col("dirty", 4),
    );
    let text = |row: &[String], i: usize| {
        row.get(i)
            .filter(|s| s.as_str() != crate::data_transfer::NULL_MARKER)
            .cloned()
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for row in &set.rows {
        let raw = text(row, v);
        let version = raw
            .trim()
            .parse::<u64>()
            .map_err(|_| format!("Invalid migration version '{raw}' in {HISTORY_TABLE}"))?;
        let dirty = matches!(
            text(row, d).trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "t" | "yes"
        );
        out.push(AppliedRow {
            version,
            name: text(row, n),
            checksum: text(row, c),
            applied_at: text(row, a),
            dirty,
        });
    }
    out.sort_by_key(|r| r.version);
    Ok(out)
}

fn table(db: &DatabaseType) -> String {
    quote_ident(db, HISTORY_TABLE)
}

fn lit(db: &DatabaseType, v: &str) -> String {
    sql_literal(db, v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema_compare::fetch::tests::sqlite_endpoint;

    fn row(version: u64, name: &str) -> AppliedRow {
        AppliedRow {
            version,
            name: name.into(),
            checksum: "abc".into(),
            applied_at: String::new(),
            dirty: false,
        }
    }

    #[test]
    fn create_table_per_dialect() {
        let ms = create_table_sql(&DatabaseType::MsSQL);
        assert!(ms.contains("[tabular_schema_migrations]"), "{ms}");
        assert!(ms.contains("BIT"), "{ms}");
        assert!(ms.contains("SYSUTCDATETIME()"), "{ms}");
        let my = create_table_sql(&DatabaseType::MySQL);
        assert!(my.contains("`tabular_schema_migrations`"), "{my}");
        assert!(my.contains("TINYINT(1)"), "{my}");
        let pg = create_table_sql(&DatabaseType::PostgreSQL);
        assert!(
            pg.contains("BOOLEAN") && pg.contains("CURRENT_TIMESTAMP"),
            "{pg}"
        );
        let lite = create_table_sql(&DatabaseType::SQLite);
        assert!(lite.contains("INTEGER"), "{lite}");
        for db in [
            DatabaseType::MsSQL,
            DatabaseType::MySQL,
            DatabaseType::PostgreSQL,
            DatabaseType::SQLite,
        ] {
            assert!(!exists_sql(&db, Some("shop")).is_empty(), "{db:?}");
        }
        assert!(exists_sql(&DatabaseType::MySQL, Some("shop")).contains("'shop'"));
    }

    #[test]
    fn insert_escapes_name() {
        let sql = insert_sql(&DatabaseType::PostgreSQL, &row(3, "o'neil"));
        assert!(sql.contains("'o''neil'"), "{sql}");
        assert!(sql.contains(" 3,") || sql.contains("(3,"), "{sql}");
        let dirty = insert_sql(
            &DatabaseType::PostgreSQL,
            &AppliedRow {
                dirty: true,
                ..row(4, "x")
            },
        );
        assert!(dirty.contains("TRUE"), "{dirty}");
        assert!(mark_clean_sql(&DatabaseType::MsSQL, 4).contains("= 0"));
        assert!(mark_dirty_sql(&DatabaseType::MsSQL, 4).contains("= 1"));
        assert!(mark_dirty_sql(&DatabaseType::PostgreSQL, 4).contains("= TRUE"));
    }

    #[test]
    fn parse_rows_reads_dirty_flag_variants() {
        let set = ResultSet {
            headers: vec![
                "version".into(),
                "name".into(),
                "checksum".into(),
                "applied_at".into(),
                "dirty".into(),
            ],
            rows: ["1", "true", "t", "0", "false", "f"]
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    vec![
                        (i + 1).to_string(),
                        format!("m{i}"),
                        "c".into(),
                        "2026-01-01".into(),
                        d.to_string(),
                    ]
                })
                .collect(),
        };
        let rows = parse_rows(&set).expect("parse");
        assert_eq!(
            rows.iter().map(|r| r.dirty).collect::<Vec<_>>(),
            vec![true, true, true, false, false, false]
        );
        assert_eq!(rows[0].version, 1);
        let bad = ResultSet {
            headers: set.headers.clone(),
            rows: vec![vec![
                "x".into(),
                "n".into(),
                "c".into(),
                "".into(),
                "0".into(),
            ]],
        };
        assert!(parse_rows(&bad).is_err());
    }

    #[tokio::test]
    async fn history_round_trip_on_sqlite() {
        let db = DatabaseType::SQLite;
        let ep = sqlite_endpoint("").await;
        let exists = ep.query(&exists_sql(&db, None)).await.expect("exists");
        assert!(exists.rows.is_empty());
        ep.execute(&[create_table_sql(&db)]).await.expect("create");
        let exists = ep.query(&exists_sql(&db, None)).await.expect("exists");
        assert_eq!(exists.rows.len(), 1);
        ep.execute(&[
            insert_sql(&db, &row(2, "b")),
            insert_sql(
                &db,
                &AppliedRow {
                    dirty: true,
                    ..row(1, "o'a")
                },
            ),
        ])
        .await
        .expect("insert");
        ep.execute(&[update_checksum_sql(&db, 2, "new")])
            .await
            .expect("update");
        let rows = parse_rows(&ep.query(&select_sql(&db)).await.expect("select")).expect("parse");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].version, rows[0].name.as_str()), (1, "o'a"));
        assert!(rows[0].dirty);
        assert!(!rows[0].applied_at.is_empty());
        assert_eq!(rows[1].checksum, "new");
        ep.execute(&[mark_clean_sql(&db, 1), delete_sql(&db, 2)])
            .await
            .expect("clean+delete");
        let rows = parse_rows(&ep.query(&select_sql(&db)).await.expect("select")).expect("parse");
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].dirty);
    }
}
