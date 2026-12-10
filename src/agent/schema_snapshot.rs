//! Snapshot skema dari cache lokal `connections.db` (tanpa jaringan) dan
//! lint snippet SQL terhadap snapshot itu. Dipakai Merge Review untuk
//! memeriksa SQL di diff terhadap skema database project.
//!
//! Headless: hanya menerima `SqlitePool` cache dan data polos.

use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::autocomplete::lexer::Dialect;
use crate::models::structs::ForeignKey;
use crate::query_diagnostics::{
    DiagCode, DiagSource, QueryLanguage, SchemaSnapshot, analyze, has_template_vars,
};
use crate::query_tools::LintSeverity;

fn short_name(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// Nama tabel/view di cache untuk koneksi+database (apa adanya, terurut).
pub async fn cached_table_names(
    pool: &SqlitePool,
    connection_id: i64,
    database: &str,
) -> Vec<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT table_name FROM table_cache \
         WHERE connection_id = ? AND database_name = ? COLLATE NOCASE \
           AND table_type IN ('table', 'view') ORDER BY table_name",
    )
    .bind(connection_id)
    .bind(database)
    .fetch_all(pool)
    .await
    .unwrap_or_else(|e| {
        log::warn!("[AGENT] cached_table_names: {e}");
        Vec::new()
    })
}

/// Database default koneksi di cache: `preferred` bila ada di `table_cache`,
/// kalau tidak `database_name` yang paling sering muncul.
pub async fn cached_database(
    pool: &SqlitePool,
    connection_id: i64,
    preferred: Option<&str>,
) -> Option<String> {
    if let Some(p) = preferred.map(str::trim).filter(|p| !p.is_empty()) {
        let found: Option<String> = sqlx::query_scalar(
            "SELECT database_name FROM table_cache \
             WHERE connection_id = ? AND database_name = ? COLLATE NOCASE LIMIT 1",
        )
        .bind(connection_id)
        .bind(p)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
        if found.is_some() {
            return found;
        }
    }
    sqlx::query_scalar(
        "SELECT database_name FROM table_cache WHERE connection_id = ? \
         GROUP BY database_name ORDER BY COUNT(*) DESC, database_name LIMIT 1",
    )
    .bind(connection_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

/// Snapshot skema dari cache lokal (`table_cache`, `column_cache`,
/// `foreign_key_cache`), tanpa jaringan. `tables == None` bila cache kosong
/// untuk koneksi+database ini (lint "tabel tidak ada" dilewati). Kunci
/// `columns` lowercase: nama penuh dan nama pendek. `indexes` tetap `None`.
pub async fn cached_snapshot(
    pool: &SqlitePool,
    connection_id: i64,
    database: &str,
) -> SchemaSnapshot {
    let tables = cached_table_names(pool, connection_id, database).await;
    let mut snap = SchemaSnapshot {
        default_schemas: vec![database.to_string()],
        ..Default::default()
    };
    if tables.is_empty() {
        return snap;
    }
    let cols: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_name, column_name FROM column_cache \
         WHERE connection_id = ? AND database_name = ? COLLATE NOCASE \
         ORDER BY table_name, ordinal_position",
    )
    .bind(connection_id)
    .bind(database)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut columns: HashMap<String, Vec<String>> = HashMap::new();
    for (table, column) in cols {
        let full = table.to_lowercase();
        let short = short_name(&full).to_string();
        columns
            .entry(full.clone())
            .or_default()
            .push(column.clone());
        if short != full {
            columns.entry(short).or_default().push(column);
        }
    }
    let fks: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT constraint_name, table_name, column_name, referenced_table_name, referenced_column_name \
         FROM foreign_key_cache WHERE connection_id = ? AND database_name = ? COLLATE NOCASE",
    )
    .bind(connection_id)
    .bind(database)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    snap.foreign_keys = fks
        .into_iter()
        .map(|(c, t, col, rt, rc)| ForeignKey {
            constraint_name: c,
            table_name: t,
            column_name: col,
            referenced_table_name: rt,
            referenced_column_name: rc,
        })
        .collect();
    snap.tables = Some(tables);
    snap.columns = columns;
    snap
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlFinding {
    pub file: String,
    pub line: usize,
    pub code: Option<DiagCode>,
    pub severity: LintSeverity,
    pub source: DiagSource,
    pub message: String,
}

/// Periksa setiap snippet `(file, baris, sql)` dengan analisis lokal editor
/// (sintaks, skema, lint); hanya `Warning`/`Error`, maksimal `max` temuan.
/// Snippet dengan variabel template (`${x}`, `{{x}}`) tidak diberi temuan
/// sintaks/parser karena teksnya baru lengkap saat runtime.
pub fn lint_snippets(
    snippets: &[(String, usize, String)],
    dialect: Dialect,
    snapshot: &SchemaSnapshot,
    max: usize,
) -> Vec<SqlFinding> {
    let mut out = Vec::new();
    for (file, line, sql) in snippets {
        let templated = has_template_vars(sql);
        for item in analyze(sql, QueryLanguage::Sql(dialect), snapshot).items {
            if item.severity == LintSeverity::Info {
                continue;
            }
            if templated && matches!(item.source, DiagSource::Syntax | DiagSource::Parser) {
                continue;
            }
            out.push(SqlFinding {
                file: file.clone(),
                line: *line,
                code: item.code,
                severity: item.severity,
                source: item.source,
                message: item.message,
            });
            if out.len() >= max {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::enums::DatabaseType;

    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("pool");
        sqlx::raw_sql(
            "CREATE TABLE table_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, \
             database_name TEXT NOT NULL, table_name TEXT NOT NULL, table_type TEXT NOT NULL); \
             CREATE TABLE column_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, \
             database_name TEXT NOT NULL, table_name TEXT NOT NULL, column_name TEXT NOT NULL, \
             data_type TEXT NOT NULL, ordinal_position INTEGER NOT NULL, is_primary_key INTEGER NOT NULL DEFAULT 0, \
             is_indexed INTEGER NOT NULL DEFAULT 0); \
             CREATE TABLE foreign_key_cache (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER NOT NULL, \
             database_name TEXT NOT NULL, table_name TEXT NOT NULL, column_name TEXT NOT NULL, \
             referenced_table_name TEXT NOT NULL, referenced_column_name TEXT NOT NULL, constraint_name TEXT NOT NULL DEFAULT ''); \
             INSERT INTO table_cache (connection_id, database_name, table_name, table_type) VALUES \
             (1, 'shop', 'orders', 'table'), (1, 'shop', 'customers', 'table'), (1, 'shop', 'p_add', 'procedure'), \
             (1, 'other', 'x', 'table'), \
             (2, 'main', 'public.orders', 'table'); \
             INSERT INTO column_cache (connection_id, database_name, table_name, column_name, data_type, ordinal_position) VALUES \
             (1, 'shop', 'orders', 'total', 'numeric', 3), (1, 'shop', 'orders', 'id', 'int', 1), \
             (1, 'shop', 'orders', 'customer_id', 'int', 2), \
             (1, 'shop', 'customers', 'id', 'int', 1), (1, 'shop', 'customers', 'name', 'text', 2), \
             (2, 'main', 'public.orders', 'id', 'int', 1); \
             INSERT INTO foreign_key_cache (connection_id, database_name, table_name, column_name, \
             referenced_table_name, referenced_column_name, constraint_name) VALUES \
             (1, 'shop', 'orders', 'customer_id', 'customers', 'id', 'fk_orders_customers');",
        )
        .execute(&pool)
        .await
        .expect("fixture");
        pool
    }

    #[tokio::test]
    async fn snapshot_has_tables_columns_and_fks() {
        let p = pool().await;
        let s = cached_snapshot(&p, 1, "shop").await;
        assert_eq!(
            s.tables,
            Some(vec!["customers".to_string(), "orders".to_string()])
        );
        assert_eq!(
            s.columns.get("orders"),
            Some(&vec![
                "id".to_string(),
                "customer_id".to_string(),
                "total".to_string()
            ])
        );
        assert_eq!(s.foreign_keys.len(), 1);
        assert_eq!(s.foreign_keys[0].referenced_table_name, "customers");

        let s2 = cached_snapshot(&p, 2, "main").await;
        assert!(s2.columns.contains_key("orders"));
        assert!(s2.columns.contains_key("public.orders"));
    }

    #[tokio::test]
    async fn empty_cache_gives_unknown_tables() {
        let p = pool().await;
        let s = cached_snapshot(&p, 99, "shop").await;
        assert_eq!(s.tables, None);
        assert!(s.columns.is_empty());
    }

    #[tokio::test]
    async fn cached_database_prefers_given_then_most_common() {
        let p = pool().await;
        assert_eq!(
            cached_database(&p, 1, Some("shop")).await.as_deref(),
            Some("shop")
        );
        assert_eq!(
            cached_database(&p, 1, Some("nope")).await.as_deref(),
            Some("shop")
        );
        assert_eq!(cached_database(&p, 1, None).await.as_deref(), Some("shop"));
        assert_eq!(cached_database(&p, 99, None).await, None);
        assert_eq!(
            cached_table_names(&p, 1, "shop").await,
            vec!["customers".to_string(), "orders".to_string()]
        );
    }

    #[test]
    fn dialect_for_type_matches_old_mapping() {
        use crate::autocomplete::lexer::Dialect;
        use crate::query_diagnostics::dialect_for_type;
        assert_eq!(
            dialect_for_type(&DatabaseType::PostgreSQL),
            Some(Dialect::Postgres)
        );
        assert_eq!(dialect_for_type(&DatabaseType::MySQL), Some(Dialect::MySql));
        assert_eq!(
            dialect_for_type(&DatabaseType::SQLite),
            Some(Dialect::Sqlite)
        );
        assert_eq!(dialect_for_type(&DatabaseType::MsSQL), Some(Dialect::MsSql));
        for t in [
            DatabaseType::Redis,
            DatabaseType::MongoDB,
            DatabaseType::ApiHttp,
        ] {
            assert_eq!(dialect_for_type(&t), None);
        }
    }

    #[tokio::test]
    async fn lint_reports_unknown_column_and_delete_without_where() {
        let p = pool().await;
        let s = cached_snapshot(&p, 1, "shop").await;
        let snippets = vec![
            (
                "a.sql".to_string(),
                3,
                "SELECT nope FROM orders".to_string(),
            ),
            ("b.sql".to_string(), 9, "DELETE FROM orders".to_string()),
        ];
        let f = lint_snippets(&snippets, Dialect::Postgres, &s, 10);
        assert!(
            f.iter().any(|x| x.code == Some(DiagCode::UnknownColumn)
                && x.file == "a.sql"
                && x.line == 3),
            "{f:?}"
        );
        assert!(
            f.iter()
                .any(|x| x.code == Some(DiagCode::DeleteWithoutWhere)
                    && x.file == "b.sql"
                    && x.line == 9),
            "{f:?}"
        );
        assert_eq!(lint_snippets(&snippets, Dialect::Postgres, &s, 1).len(), 1);
    }

    #[tokio::test]
    async fn template_vars_do_not_raise_syntax_findings() {
        let p = pool().await;
        let s = cached_snapshot(&p, 1, "shop").await;
        let snippets = vec![(
            "a.ts".to_string(),
            1,
            "SELECT id FROM orders WHERE id = ${id} AND (".to_string(),
        )];
        let f = lint_snippets(&snippets, Dialect::Postgres, &s, 10);
        assert!(
            f.iter()
                .all(|x| x.source != DiagSource::Syntax && x.source != DiagSource::Parser),
            "{f:?}"
        );
    }
}
