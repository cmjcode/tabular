//! Metadata live per tabel untuk generator: kolom (nullable, PK, unik
//! satu kolom, identity/auto, default, generated, nilai enum, panjang) dan
//! foreign key per constraint. Semua query berupa `SELECT` dan diperiksa
//! `connection_safety::assess` dalam mode Read-only sebelum dijalankan.
//!
//! Bentuk baris kolom yang seragam untuk semua engine:
//! `name, type, nullable (YES/NO), key (PRI/UNI/''), auto (1/0),
//! has_default (1/0), max_len, enum_values ('|'), generated (1/0)`.
//! Baris FK: `constraint, column, ref_schema, ref_table, ref_column`.

use super::{ColumnSchema, FkRef, TableSchema, same_table};
use crate::connection_safety::{SafetyMode, Verdict, assess};
use crate::data_transfer::catalog::Endpoint;
use crate::models::enums::DatabaseType;
use crate::schema_objects::ResultSet;
use crate::schema_objects::sql::{quote_qualified, split_qualified, sql_literal};

/// Schema default per engine untuk nama tanpa kualifikasi.
pub fn default_schema(db: &DatabaseType, database: Option<&str>) -> String {
    match db {
        DatabaseType::PostgreSQL => "public".into(),
        DatabaseType::MsSQL => "dbo".into(),
        DatabaseType::MySQL => database.unwrap_or("").to_string(),
        _ => String::new(),
    }
}

const MSSQL_TYPE: &str = "CASE WHEN t.name IN ('varchar', 'char', 'varbinary', 'binary') THEN t.name + '(' + \
    CASE WHEN c.max_length = -1 THEN 'max' ELSE CAST(c.max_length AS varchar(10)) END + ')' \
    WHEN t.name IN ('nvarchar', 'nchar') THEN t.name + '(' + \
    CASE WHEN c.max_length = -1 THEN 'max' ELSE CAST(c.max_length / 2 AS varchar(10)) END + ')' \
    WHEN t.name IN ('decimal', 'numeric') THEN t.name + '(' + \
    CAST(c.precision AS varchar(10)) + ',' + CAST(c.scale AS varchar(10)) + ')' \
    ELSE t.name END";

/// Query kolom (bentuk seragam, lihat doc modul).
pub fn columns_sql(db: &DatabaseType, database: Option<&str>, table: &str) -> Option<String> {
    match db {
        DatabaseType::MySQL => {
            let (schema, name) = split_qualified(table, database.unwrap_or(""));
            let schema = if schema.is_empty() {
                "DATABASE()".to_string()
            } else {
                sql_literal(db, &schema)
            };
            Some(format!(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, \
                 CASE WHEN COLUMN_KEY = 'PRI' THEN 'PRI' WHEN COLUMN_KEY = 'UNI' THEN 'UNI' ELSE '' END, \
                 CASE WHEN EXTRA LIKE '%auto_increment%' THEN '1' ELSE '0' END, \
                 CASE WHEN COLUMN_DEFAULT IS NOT NULL OR EXTRA LIKE '%DEFAULT_GENERATED%' THEN '1' ELSE '0' END, \
                 COALESCE(CAST(CHARACTER_MAXIMUM_LENGTH AS CHAR), ''), '', \
                 CASE WHEN EXTRA LIKE '%VIRTUAL GENERATED%' OR EXTRA LIKE '%STORED GENERATED%' THEN '1' ELSE '0' END \
                 FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {} \
                 ORDER BY ORDINAL_POSITION",
                sql_literal(db, &name)
            ))
        }
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), \
             CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END, \
             CASE WHEN EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid \
               AND i.indisprimary AND a.attnum = ANY(i.indkey)) THEN 'PRI' \
             WHEN EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid \
               AND i.indisunique AND i.indnkeyatts = 1 AND i.indkey[0] = a.attnum) THEN 'UNI' ELSE '' END, \
             CASE WHEN a.attidentity <> '' OR COALESCE(pg_get_expr(d.adbin, d.adrelid), '') LIKE 'nextval(%' \
               THEN '1' ELSE '0' END, \
             CASE WHEN d.adbin IS NOT NULL OR a.attidentity <> '' THEN '1' ELSE '0' END, \
             CASE WHEN t.typcategory = 'S' AND a.atttypmod > 4 THEN (a.atttypmod - 4)::text ELSE '' END, \
             COALESCE((SELECT string_agg(e.enumlabel, '|' ORDER BY e.enumsortorder) \
               FROM pg_enum e WHERE e.enumtypid = a.atttypid), ''), \
             CASE WHEN a.attgenerated <> '' THEN '1' ELSE '0' END \
             FROM pg_attribute a JOIN pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = {}::regclass AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            sql_literal(db, &quote_qualified(db, table))
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT c.name, {MSSQL_TYPE}, \
             CASE WHEN c.is_nullable = 1 THEN 'YES' ELSE 'NO' END, \
             CASE WHEN EXISTS (SELECT 1 FROM sys.index_columns ic \
               JOIN sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
               WHERE i.is_primary_key = 1 AND ic.object_id = c.object_id \
               AND ic.column_id = c.column_id) THEN 'PRI' \
             WHEN EXISTS (SELECT 1 FROM sys.index_columns ic \
               JOIN sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
               WHERE i.is_unique = 1 AND i.is_primary_key = 0 AND ic.object_id = c.object_id \
               AND ic.column_id = c.column_id AND (SELECT COUNT(*) FROM sys.index_columns k \
                 WHERE k.object_id = i.object_id AND k.index_id = i.index_id \
                 AND k.is_included_column = 0) = 1) THEN 'UNI' ELSE '' END, \
             CASE WHEN c.is_identity = 1 THEN '1' ELSE '0' END, \
             CASE WHEN c.default_object_id <> 0 THEN '1' ELSE '0' END, \
             CASE WHEN t.name IN ('nvarchar', 'nchar') AND c.max_length > 0 \
               THEN CAST(c.max_length / 2 AS varchar(10)) \
             WHEN t.name IN ('varchar', 'char') AND c.max_length > 0 \
               THEN CAST(c.max_length AS varchar(10)) ELSE '' END, \
             '', \
             CASE WHEN c.is_computed = 1 OR t.name IN ('timestamp', 'rowversion') THEN '1' ELSE '0' END \
             FROM sys.columns c JOIN sys.types t ON t.user_type_id = c.user_type_id \
             WHERE c.object_id = OBJECT_ID({}) ORDER BY c.column_id",
            sql_literal(db, &quote_qualified(db, table))
        )),
        DatabaseType::SQLite => {
            let name = sql_literal(db, &split_qualified(table, "").1);
            Some(format!(
                "SELECT name, type, CASE WHEN \"notnull\" = 1 THEN 'NO' ELSE 'YES' END, \
                 CASE WHEN pk > 0 THEN 'PRI' ELSE '' END, '0', \
                 CASE WHEN dflt_value IS NULL THEN '0' ELSE '1' END, '', '', '0' \
                 FROM pragma_table_info({name}) ORDER BY cid"
            ))
        }
        _ => None,
    }
}

/// SQLite: kolom yang menjadi satu-satunya kolom indeks unik (bukan PK).
pub fn sqlite_unique_sql(table: &str) -> String {
    let db = DatabaseType::SQLite;
    let name = sql_literal(&db, &split_qualified(table, "").1);
    format!(
        "SELECT ii.name FROM pragma_index_list({name}) AS il, pragma_index_info(il.name) AS ii \
         WHERE il.\"unique\" = 1 AND il.origin <> 'pk' \
         AND (SELECT COUNT(*) FROM pragma_index_info(il.name)) = 1"
    )
}

/// Query foreign key (bentuk seragam, lihat doc modul).
pub fn fks_sql(db: &DatabaseType, database: Option<&str>, table: &str) -> Option<String> {
    match db {
        DatabaseType::MySQL => {
            let (schema, name) = split_qualified(table, database.unwrap_or(""));
            let schema = if schema.is_empty() {
                "DATABASE()".to_string()
            } else {
                sql_literal(db, &schema)
            };
            Some(format!(
                "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, \
                 REFERENCED_COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {} AND REFERENCED_TABLE_NAME IS NOT NULL \
                 ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
                sql_literal(db, &name)
            ))
        }
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT c.conname::text, a.attname::text, rn.nspname::text, r.relname::text, ra.attname::text \
             FROM pg_constraint c \
             JOIN LATERAL unnest(c.conkey, c.confkey) WITH ORDINALITY AS k(col, refcol, pos) ON true \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.col \
             JOIN pg_class r ON r.oid = c.confrelid \
             JOIN pg_namespace rn ON rn.oid = r.relnamespace \
             JOIN pg_attribute ra ON ra.attrelid = c.confrelid AND ra.attnum = k.refcol \
             WHERE c.contype = 'f' AND c.conrelid = {}::regclass ORDER BY c.conname, k.pos",
            sql_literal(db, &quote_qualified(db, table))
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT fk.name, pc.name, SCHEMA_NAME(rt.schema_id), rt.name, rc.name \
             FROM sys.foreign_keys fk \
             JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
             JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
             JOIN sys.tables rt ON rt.object_id = fkc.referenced_object_id \
             JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id \
               AND rc.column_id = fkc.referenced_column_id \
             WHERE fk.parent_object_id = OBJECT_ID({}) ORDER BY fk.name, fkc.constraint_column_id",
            sql_literal(db, &quote_qualified(db, table))
        )),
        DatabaseType::SQLite => {
            let name = sql_literal(db, &split_qualified(table, "").1);
            Some(format!(
                "SELECT CAST(id AS TEXT), \"from\", '', \"table\", COALESCE(\"to\", '') \
                 FROM pragma_foreign_key_list({name}) ORDER BY id, seq"
            ))
        }
        _ => None,
    }
}

/// Nilai `enum('a','b')` / `set('a')` MySQL; `''` di dalam nilai = kutip.
pub fn mysql_enum_values(data_type: &str) -> Vec<String> {
    let lower = data_type.trim().to_lowercase();
    let Some(open) = ["enum(", "set("]
        .iter()
        .find(|p| lower.starts_with(**p))
        .map(|p| p.len())
    else {
        return Vec::new();
    };
    let inner = &data_type.trim()[open..];
    let mut out = Vec::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\'' {
            continue;
        }
        let mut value = String::new();
        loop {
            match chars.next() {
                Some('\'') if chars.peek() == Some(&'\'') => {
                    chars.next();
                    value.push('\'');
                }
                Some('\'') | None => break,
                Some('\\') => {
                    if let Some(n) = chars.next() {
                        value.push(n);
                    }
                }
                Some(ch) => value.push(ch),
            }
        }
        out.push(value);
    }
    out
}

fn cell(row: &[String], i: usize) -> &str {
    row.get(i).map(String::as_str).unwrap_or("")
}

fn opt(s: &str) -> &str {
    if s == "NULL" { "" } else { s }
}

/// Urai hasil [`columns_sql`]. `unique` = kolom unik tambahan (SQLite).
pub fn parse_columns(db: &DatabaseType, set: &ResultSet, unique: &[String]) -> Vec<ColumnSchema> {
    let mut cols: Vec<ColumnSchema> = set
        .rows
        .iter()
        .filter(|r| !cell(r, 0).is_empty())
        .map(|r| {
            let data_type = opt(cell(r, 1)).to_string();
            let key = cell(r, 3);
            let enums = opt(cell(r, 7));
            let enum_values = if !enums.is_empty() {
                enums.split('|').map(str::to_string).collect()
            } else if matches!(db, DatabaseType::MySQL) {
                mysql_enum_values(&data_type)
            } else {
                Vec::new()
            };
            ColumnSchema {
                name: cell(r, 0).to_string(),
                nullable: !cell(r, 2).eq_ignore_ascii_case("NO"),
                primary_key: key == "PRI",
                auto: cell(r, 4) == "1",
                has_default: cell(r, 5) == "1",
                unique: key == "UNI" || unique.iter().any(|u| u.eq_ignore_ascii_case(cell(r, 0))),
                generated: cell(r, 8) == "1",
                enum_values,
                max_len: opt(cell(r, 6)).parse().ok(),
                data_type,
            }
        })
        .collect();
    // SQLite: satu kolom `INTEGER PRIMARY KEY` adalah alias rowid (otomatis,
    // tidak pernah NULL walau `pragma_table_info` melaporkan notnull = 0).
    if matches!(db, DatabaseType::SQLite) {
        let pks: Vec<usize> = (0..cols.len()).filter(|i| cols[*i].primary_key).collect();
        if let [only] = pks[..]
            && cols[only].data_type.eq_ignore_ascii_case("INTEGER")
        {
            cols[only].auto = true;
            cols[only].nullable = false;
        }
    }
    cols
}

/// Urai hasil [`fks_sql`]: baris berurutan dengan nama constraint sama
/// menjadi satu [`FkRef`]. Tabel induk di schema default ditulis tanpa schema.
pub fn parse_fks(set: &ResultSet, default_schema: &str) -> Vec<FkRef> {
    let mut out: Vec<FkRef> = Vec::new();
    for r in &set.rows {
        let name = cell(r, 0);
        let schema = opt(cell(r, 2));
        let table = cell(r, 3);
        if table.is_empty() {
            continue;
        }
        let ref_table = if schema.is_empty() || schema.eq_ignore_ascii_case(default_schema) {
            table.to_string()
        } else {
            format!("{schema}.{table}")
        };
        let ref_col = opt(cell(r, 4)).to_string();
        match out.last_mut() {
            Some(fk) if fk.name == name && fk.ref_table == ref_table => {
                fk.columns.push(cell(r, 1).to_string());
                fk.ref_columns.push(ref_col);
            }
            _ => out.push(FkRef {
                name: name.to_string(),
                columns: vec![cell(r, 1).to_string()],
                ref_table,
                ref_columns: vec![ref_col],
            }),
        }
    }
    out
}

/// Tolak query metadata yang bukan baca (pengaman terhadap bug builder).
pub fn check_read(db: &DatabaseType, sql: &str) -> Result<(), String> {
    match assess(db, sql, SafetyMode::ReadOnly) {
        Verdict::Allow => Ok(()),
        Verdict::Confirm { reason, .. } | Verdict::Block { reason } => Err(format!(
            "A metadata query was refused because it is not read-only: {reason}"
        )),
    }
}

async fn read(ep: &Endpoint, sql: &str) -> Result<ResultSet, String> {
    check_read(ep.db_type(), sql)?;
    ep.query(sql).await
}

/// Skema satu tabel dari server. Endpoint harus sudah tersambung.
pub async fn fetch_table(ep: &Endpoint, table: &str) -> Result<TableSchema, String> {
    let db = ep.db_type().clone();
    let database = ep.database.as_deref();
    let sql = columns_sql(&db, database, table)
        .ok_or_else(|| "This connection type has no tables to fill".to_string())?;
    let unique = if matches!(db, DatabaseType::SQLite) {
        read(ep, &sqlite_unique_sql(table)).await?.first_column()
    } else {
        Vec::new()
    };
    let columns = parse_columns(&db, &read(ep, &sql).await?, &unique);
    if columns.is_empty() {
        return Err(format!("Table \"{table}\" was not found or has no columns"));
    }
    let fk_sql = fks_sql(&db, database, table)
        .ok_or_else(|| "This connection type has no foreign keys".to_string())?;
    let (own_schema, _) = split_qualified(table, &default_schema(&db, database));
    let fks = parse_fks(&read(ep, &fk_sql).await?, &own_schema);
    Ok(TableSchema {
        name: table.to_string(),
        columns,
        fks,
    })
}

/// Skema semua tabel target. FK tanpa kolom tujuan (SQLite `REFERENCES t`)
/// dilengkapi dengan primary key tabel induk.
pub async fn fetch_schemas(ep: &Endpoint, tables: &[String]) -> Result<Vec<TableSchema>, String> {
    let mut out: Vec<TableSchema> = Vec::new();
    for t in tables {
        out.push(fetch_table(ep, t).await?);
    }
    let mut parents: Vec<TableSchema> = Vec::new();
    for i in 0..out.len() {
        for f in 0..out[i].fks.len() {
            if out[i].fks[f].ref_columns.iter().all(|c| !c.is_empty()) {
                continue;
            }
            let parent_name = out[i].fks[f].ref_table.clone();
            let known = out
                .iter()
                .chain(parents.iter())
                .find(|p| same_table(&p.name, &parent_name))
                .cloned();
            let parent = match known {
                Some(p) => p,
                None => {
                    let p = fetch_table(ep, &parent_name).await?;
                    parents.push(p.clone());
                    p
                }
            };
            let pk: Vec<String> = parent
                .primary_key()
                .iter()
                .map(|c| c.name.clone())
                .collect();
            if pk.len() != out[i].fks[f].columns.len() {
                return Err(format!(
                    "The foreign key {} on \"{}\" references \"{}\" without naming columns, \
                     and that table's primary key does not match",
                    out[i].fks[f].name, out[i].name, parent_name
                ));
            }
            out[i].fks[f].ref_columns = pk;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema_compare::fetch::tests::sqlite_endpoint;

    #[test]
    fn mysql_enum_values_parse_quotes() {
        assert_eq!(
            mysql_enum_values("enum('new','it''s','a,b')"),
            vec!["new", "it's", "a,b"]
        );
        assert_eq!(mysql_enum_values("set('x')"), vec!["x"]);
        assert!(mysql_enum_values("varchar(10)").is_empty());
    }

    #[test]
    fn fk_rows_group_per_constraint() {
        let set = ResultSet {
            headers: vec![],
            rows: vec![
                vec![
                    "fk1".into(),
                    "a".into(),
                    "public".into(),
                    "p".into(),
                    "x".into(),
                ],
                vec![
                    "fk1".into(),
                    "b".into(),
                    "public".into(),
                    "p".into(),
                    "y".into(),
                ],
                vec![
                    "fk2".into(),
                    "c".into(),
                    "audit".into(),
                    "q".into(),
                    "id".into(),
                ],
            ],
        };
        let fks = parse_fks(&set, "public");
        assert_eq!(fks.len(), 2);
        assert_eq!(fks[0].columns, vec!["a", "b"]);
        assert_eq!(fks[0].ref_columns, vec!["x", "y"]);
        assert_eq!(fks[0].ref_table, "p");
        assert_eq!(fks[1].ref_table, "audit.q");
    }

    #[test]
    fn metadata_queries_are_read_only() {
        for db in [
            DatabaseType::MySQL,
            DatabaseType::PostgreSQL,
            DatabaseType::MsSQL,
            DatabaseType::SQLite,
        ] {
            let c = columns_sql(&db, Some("shop"), "users").expect("columns sql");
            let f = fks_sql(&db, Some("shop"), "users").expect("fks sql");
            assert_eq!(check_read(&db, &c), Ok(()), "{db:?} columns");
            assert_eq!(check_read(&db, &f), Ok(()), "{db:?} fks");
        }
        assert_eq!(
            check_read(&DatabaseType::SQLite, &sqlite_unique_sql("users")),
            Ok(())
        );
    }

    #[tokio::test]
    async fn reads_sqlite_metadata() {
        let ep = sqlite_endpoint(
            "CREATE TABLE teams (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE);
             CREATE TABLE people (
               id INTEGER PRIMARY KEY,
               email VARCHAR(80) NOT NULL,
               team_id INTEGER NOT NULL REFERENCES teams,
               manager_id INTEGER REFERENCES people(id),
               joined TEXT DEFAULT CURRENT_TIMESTAMP
             );
             CREATE UNIQUE INDEX people_email ON people(email);",
        )
        .await;
        let schemas = fetch_schemas(&ep, &["people".into(), "teams".into()])
            .await
            .expect("schemas");
        let people = &schemas[0];
        let id = people.column("id").expect("id");
        assert!(id.primary_key && id.auto && !id.nullable);
        let email = people.column("email").expect("email");
        assert!(email.unique && !email.nullable);
        assert_eq!(email.max_len, None);
        assert!(people.column("joined").expect("joined").has_default);
        assert_eq!(people.fks.len(), 2);
        let team_fk = people
            .fks
            .iter()
            .find(|f| f.ref_table == "teams")
            .expect("team fk");
        assert_eq!(team_fk.columns, vec!["team_id"]);
        assert_eq!(team_fk.ref_columns, vec!["id"]);
        assert!(!people.fk_nullable(team_fk));
        let mgr = people
            .fks
            .iter()
            .find(|f| f.ref_table == "people")
            .expect("self fk");
        assert!(people.fk_nullable(mgr));
        assert!(schemas[1].column("code").expect("code").unique);
    }
}
