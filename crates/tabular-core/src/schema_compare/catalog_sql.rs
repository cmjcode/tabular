//! Query katalog per jenis objek untuk satu skema penuh (bukan per tabel),
//! supaya skema 500 tabel cukup beberapa round trip. Murni: hanya menyusun SQL.
//! SQLite tidak punya katalog seperti ini; ia dibaca per tabel lewat pragma.

use crate::models::enums::DatabaseType;
use crate::schema_objects::sql::sql_literal;

/// Filter schema PostgreSQL untuk kolom namespace `col`.
fn pg_schema_filter(col: &str, schema: Option<&str>) -> String {
    match schema {
        Some(s) => format!("{col} = {}", sql_literal(&DatabaseType::PostgreSQL, s)),
        None => format!(
            "{col} NOT IN ('pg_catalog', 'information_schema') AND {col} NOT LIKE 'pg_toast%' \
             AND {col} NOT LIKE 'pg_temp%'"
        ),
    }
}

/// Nama tampilan PostgreSQL: tanpa schema untuk `public`.
fn pg_name(ns: &str, rel: &str) -> String {
    format!("CASE WHEN {ns} = 'public' THEN {rel}::text ELSE {ns}::text || '.' || {rel}::text END")
}

/// Database MySQL: literal bila dipilih, `DATABASE()` bila tidak.
fn mysql_db(database: Option<&str>) -> String {
    database
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| sql_literal(&DatabaseType::MySQL, d))
        .unwrap_or_else(|| "DATABASE()".to_string())
}

/// Filter schema MsSQL (alias `s` = `sys.schemas`); tanpa filter bila kosong.
fn mssql_schema_filter(schema: Option<&str>) -> String {
    match schema.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => format!(" AND s.name = {}", sql_literal(&DatabaseType::MsSQL, s)),
        None => String::new(),
    }
}

/// Nama tampilan MsSQL: tanpa schema untuk `dbo`.
fn mssql_name(schema: &str, name: &str) -> String {
    format!("CASE WHEN {schema} = 'dbo' THEN {name} ELSE {schema} + '.' + {name} END")
}

const PG_FK_ACTION: &str = "CASE {c} WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' \
     WHEN 'n' THEN 'SET NULL' WHEN 'd' THEN 'SET DEFAULT' ELSE 'NO ACTION' END";

fn pg_fk_action(col: &str) -> String {
    PG_FK_ACTION.replace("{c}", col)
}

/// Indeks selain primary key. Kolom: table, index, column, seq, unique (`YES`/`NO`),
/// method, desc (`DESC`/kosong), include (`YES`/`NO`), predicate, constraint
/// (`YES` = milik constraint UNIQUE), sub_part (panjang prefix MySQL).
pub fn indexes_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT {tbl}, i.relname::text, pg_get_indexdef(x.indexrelid, k.n::int, true), \
             k.n::text, CASE WHEN x.indisunique THEN 'YES' ELSE 'NO' END, am.amname::text, \
             CASE WHEN k.n <= x.indnkeyatts AND (x.indoption[k.n - 1] & 1) = 1 \
             THEN 'DESC' ELSE '' END, \
             CASE WHEN k.n > x.indnkeyatts THEN 'YES' ELSE 'NO' END, \
             pg_get_expr(x.indpred, x.indrelid), \
             CASE WHEN EXISTS (SELECT 1 FROM pg_constraint pc WHERE pc.conindid = x.indexrelid \
             AND pc.contype = 'u') THEN 'YES' ELSE 'NO' END, NULL::text \
             FROM pg_index x JOIN pg_class t ON t.oid = x.indrelid \
             JOIN pg_class i ON i.oid = x.indexrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace JOIN pg_am am ON am.oid = i.relam \
             CROSS JOIN LATERAL generate_series(1, x.indnatts::int) AS k(n) \
             WHERE x.indisprimary = false AND t.relkind IN ('r', 'p') AND {f} \
             ORDER BY 1, 2, k.n",
            tbl = pg_name("n.nspname", "t.relname"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT TABLE_NAME, INDEX_NAME, COLUMN_NAME, CAST(SEQ_IN_INDEX AS CHAR), \
             CASE WHEN NON_UNIQUE = 0 THEN 'YES' ELSE 'NO' END, INDEX_TYPE, \
             CASE WHEN COLLATION = 'D' THEN 'DESC' ELSE '' END, 'NO', NULL, 'NO', \
             CAST(SUB_PART AS CHAR) \
             FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = {} \
             AND INDEX_NAME <> 'PRIMARY' ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT {tbl}, i.name, c.name, CAST(ic.key_ordinal AS varchar(10)), \
             CASE WHEN i.is_unique = 1 THEN 'YES' ELSE 'NO' END, i.type_desc, \
             CASE WHEN ic.is_descending_key = 1 THEN 'DESC' ELSE '' END, \
             CASE WHEN ic.is_included_column = 1 THEN 'YES' ELSE 'NO' END, \
             i.filter_definition, \
             CASE WHEN i.is_unique_constraint = 1 THEN 'YES' ELSE 'NO' END, NULL \
             FROM sys.indexes i JOIN sys.tables t ON t.object_id = i.object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE i.is_primary_key = 0 AND i.type > 0{f} \
             ORDER BY 1, 2, ic.is_included_column, ic.key_ordinal, ic.index_column_id",
            tbl = mssql_name("s.name", "t.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

/// Foreign key. Kolom: table, name, column, ref_table, ref_column, seq, on_delete, on_update.
pub fn foreign_keys_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT {tbl}, c.conname::text, a.attname::text, {rtbl}, ra.attname::text, k.n::text, \
             {del}, {upd} \
             FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             JOIN pg_class rt ON rt.oid = c.confrelid JOIN pg_namespace rn ON rn.oid = rt.relnamespace \
             CROSS JOIN LATERAL generate_subscripts(c.conkey, 1) AS k(n) \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = c.conkey[k.n] \
             JOIN pg_attribute ra ON ra.attrelid = c.confrelid AND ra.attnum = c.confkey[k.n] \
             WHERE c.contype = 'f' AND {f} ORDER BY 1, 2, k.n",
            tbl = pg_name("n.nspname", "t.relname"),
            rtbl = pg_name("rn.nspname", "rt.relname"),
            del = pg_fk_action("c.confdeltype"),
            upd = pg_fk_action("c.confupdtype"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT k.TABLE_NAME, k.CONSTRAINT_NAME, k.COLUMN_NAME, \
             CASE WHEN k.REFERENCED_TABLE_SCHEMA = k.TABLE_SCHEMA THEN k.REFERENCED_TABLE_NAME \
             ELSE CONCAT(k.REFERENCED_TABLE_SCHEMA, '.', k.REFERENCED_TABLE_NAME) END, \
             k.REFERENCED_COLUMN_NAME, CAST(k.ORDINAL_POSITION AS CHAR), r.DELETE_RULE, r.UPDATE_RULE \
             FROM information_schema.KEY_COLUMN_USAGE k \
             JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
             ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME \
             AND r.TABLE_NAME = k.TABLE_NAME \
             WHERE k.TABLE_SCHEMA = {} AND k.REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT {tbl}, fk.name, pc.name, {rtbl}, rc.name, \
             CAST(fkc.constraint_column_id AS varchar(10)), \
             REPLACE(fk.delete_referential_action_desc, '_', ' '), \
             REPLACE(fk.update_referential_action_desc, '_', ' ') \
             FROM sys.foreign_keys fk JOIN sys.tables t ON t.object_id = fk.parent_object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             JOIN sys.tables rt ON rt.object_id = fk.referenced_object_id \
             JOIN sys.schemas rs ON rs.schema_id = rt.schema_id \
             JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
             JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
             JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
             WHERE 1 = 1{f} ORDER BY 1, 2, fkc.constraint_column_id",
            tbl = mssql_name("s.name", "t.name"),
            rtbl = mssql_name("rs.name", "rt.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

/// Check constraint. Kolom: table, name, expression.
pub fn checks_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT {tbl}, c.conname::text, pg_get_constraintdef(c.oid, true) \
             FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             WHERE c.contype = 'c' AND t.relkind IN ('r', 'p') AND {f} ORDER BY 1, 2",
            tbl = pg_name("n.nspname", "t.relname"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        // CHECK_CONSTRAINTS baru ada sejak MySQL 8.0.16; di server lama query
        // ini gagal dan pemanggil menganggapnya "tidak ada check".
        DatabaseType::MySQL => Some(format!(
            "SELECT tc.TABLE_NAME, cc.CONSTRAINT_NAME, cc.CHECK_CLAUSE \
             FROM information_schema.CHECK_CONSTRAINTS cc \
             JOIN information_schema.TABLE_CONSTRAINTS tc \
             ON tc.CONSTRAINT_SCHEMA = cc.CONSTRAINT_SCHEMA AND tc.CONSTRAINT_NAME = cc.CONSTRAINT_NAME \
             AND tc.CONSTRAINT_TYPE = 'CHECK' \
             WHERE cc.CONSTRAINT_SCHEMA = {} ORDER BY 1, 2",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT {tbl}, cc.name, cc.definition FROM sys.check_constraints cc \
             JOIN sys.tables t ON t.object_id = cc.parent_object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id WHERE 1 = 1{f} ORDER BY 1, 2",
            tbl = mssql_name("s.name", "t.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

/// Kolom primary key. Kolom: table, column, seq.
pub fn primary_keys_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT {tbl}, a.attname::text, k.n::text \
             FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             CROSS JOIN LATERAL generate_subscripts(c.conkey, 1) AS k(n) \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = c.conkey[k.n] \
             WHERE c.contype = 'p' AND {f} ORDER BY 1, k.n",
            tbl = pg_name("n.nspname", "t.relname"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT TABLE_NAME, COLUMN_NAME, CAST(ORDINAL_POSITION AS CHAR) \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA = {} AND CONSTRAINT_NAME = 'PRIMARY' \
             ORDER BY TABLE_NAME, ORDINAL_POSITION",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT {tbl}, c.name, CAST(ic.key_ordinal AS varchar(10)) \
             FROM sys.indexes i JOIN sys.tables t ON t.object_id = i.object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE i.is_primary_key = 1{f} ORDER BY 1, ic.key_ordinal",
            tbl = mssql_name("s.name", "t.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

/// View. Kolom: name, definition (teks `CREATE VIEW` lengkap).
pub fn views_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT {name}, 'CREATE OR REPLACE VIEW ' || c.oid::regclass::text || E' AS\\n' \
             || pg_get_viewdef(c.oid, true) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind = 'v' AND {f} ORDER BY 1",
            name = pg_name("n.nspname", "c.relname"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT TABLE_NAME, CONCAT('CREATE VIEW `', REPLACE(TABLE_NAME, '`', '``'), '` AS ', \
             VIEW_DEFINITION) FROM information_schema.VIEWS WHERE TABLE_SCHEMA = {} ORDER BY 1",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT {name}, OBJECT_DEFINITION(v.object_id) FROM sys.views v \
             JOIN sys.schemas s ON s.schema_id = v.schema_id WHERE v.is_ms_shipped = 0{f} ORDER BY 1",
            name = mssql_name("s.name", "v.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

/// Procedure dan function. Kolom: name, kind (`PROCEDURE`/`FUNCTION`), definition.
/// Definisi MySQL dari katalog hanya body; pemanggil menggantinya dengan
/// `SHOW CREATE PROCEDURE|FUNCTION`. Nama PostgreSQL membawa argumen
/// identitas (`f(integer)`) karena fungsi boleh di-overload.
pub fn routines_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT {name} || '(' || pg_get_function_identity_arguments(p.oid) || ')', \
             CASE p.prokind WHEN 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END, \
             pg_get_functiondef(p.oid) \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE p.prokind IN ('f', 'p') AND {f} \
             AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass \
               AND d.objid = p.oid AND d.deptype = 'e') ORDER BY 1",
            name = pg_name("n.nspname", "p.proname"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT ROUTINE_NAME, ROUTINE_TYPE, ROUTINE_DEFINITION FROM information_schema.ROUTINES \
             WHERE ROUTINE_SCHEMA = {} ORDER BY 1",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT {name}, CASE WHEN o.type = 'P' THEN 'PROCEDURE' ELSE 'FUNCTION' END, \
             OBJECT_DEFINITION(o.object_id) FROM sys.objects o \
             JOIN sys.schemas s ON s.schema_id = o.schema_id \
             WHERE o.type IN ('P', 'FN', 'IF', 'TF') AND o.is_ms_shipped = 0{f} ORDER BY 1",
            name = mssql_name("s.name", "o.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

/// Trigger tabel. Kolom: name, table, definition.
pub fn triggers_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT t.tgname::text, {tbl}, pg_get_triggerdef(t.oid, true) \
             FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE NOT t.tgisinternal AND {f} ORDER BY 2, 1",
            tbl = pg_name("n.nspname", "c.relname"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE, CONCAT('CREATE TRIGGER `', \
             REPLACE(TRIGGER_NAME, '`', '``'), '` ', ACTION_TIMING, ' ', EVENT_MANIPULATION, \
             ' ON `', REPLACE(EVENT_OBJECT_TABLE, '`', '``'), '` FOR EACH ROW ', ACTION_STATEMENT) \
             FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = {} ORDER BY 2, 1",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT tr.name, {tbl}, OBJECT_DEFINITION(tr.object_id) FROM sys.triggers tr \
             JOIN sys.tables t ON t.object_id = tr.parent_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             WHERE tr.parent_class = 1 AND tr.is_ms_shipped = 0{f} ORDER BY 2, 1",
            tbl = mssql_name("s.name", "t.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

/// Default dan atribut kolom (tidak dibawa `catalog::fetch_columns`). Kolom:
/// table, column, default, extra (PostgreSQL: identity `ALWAYS`/`BY DEFAULT`;
/// MySQL: `EXTRA`, mis. `auto_increment`, `DEFAULT_GENERATED on update ...`).
pub fn column_defaults_sql(
    db: &DatabaseType,
    database: Option<&str>,
    schema: Option<&str>,
) -> Option<String> {
    match db {
        DatabaseType::PostgreSQL => Some(format!(
            "SELECT {tbl}, a.attname::text, pg_get_expr(d.adbin, d.adrelid), \
             CASE a.attidentity WHEN 'a' THEN 'ALWAYS' WHEN 'd' THEN 'BY DEFAULT' ELSE '' END \
             FROM pg_attribute a JOIN pg_class t ON t.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE t.relkind IN ('r', 'p') AND a.attnum > 0 AND NOT a.attisdropped \
             AND (d.adbin IS NOT NULL OR a.attidentity <> '') AND {f} ORDER BY 1, 2",
            tbl = pg_name("n.nspname", "t.relname"),
            f = pg_schema_filter("n.nspname", schema)
        )),
        DatabaseType::MySQL => Some(format!(
            "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_DEFAULT, EXTRA FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = {} ORDER BY 1, 2",
            mysql_db(database)
        )),
        DatabaseType::MsSQL => Some(format!(
            "SELECT {tbl}, c.name, dc.definition, '' FROM sys.default_constraints dc \
             JOIN sys.tables t ON t.object_id = dc.parent_object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             JOIN sys.columns c ON c.object_id = dc.parent_object_id AND c.column_id = dc.parent_column_id \
             WHERE 1 = 1{f} ORDER BY 1, 2",
            tbl = mssql_name("s.name", "t.name"),
            f = mssql_schema_filter(schema)
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [fn(&DatabaseType, Option<&str>, Option<&str>) -> Option<String>; 8] = [
        indexes_sql,
        foreign_keys_sql,
        checks_sql,
        primary_keys_sql,
        views_sql,
        routines_sql,
        triggers_sql,
        column_defaults_sql,
    ];

    #[test]
    fn pg_queries_target_system_catalogs() {
        let sql = indexes_sql(&DatabaseType::PostgreSQL, None, Some("public")).expect("pg");
        assert!(sql.contains("pg_index"), "{sql}");
        assert!(sql.contains("'public'"), "{sql}");
        assert!(!sql.contains("indisprimary = true"), "{sql}");
    }

    #[test]
    fn mysql_queries_filter_database() {
        let sql = foreign_keys_sql(&DatabaseType::MySQL, Some("shop"), None).expect("mysql");
        assert!(sql.contains("REFERENTIAL_CONSTRAINTS"), "{sql}");
        assert!(sql.contains("'shop'"), "{sql}");
    }

    #[test]
    fn mssql_queries_use_object_definition() {
        for f in [views_sql, routines_sql] {
            let sql = f(&DatabaseType::MsSQL, None, None).expect("mssql");
            assert!(sql.contains("OBJECT_DEFINITION"), "{sql}");
        }
    }

    #[test]
    fn mysql_defaults_read_extra_for_every_column() {
        let sql = column_defaults_sql(&DatabaseType::MySQL, None, None).expect("mysql");
        assert!(sql.contains("EXTRA"), "{sql}");
        assert!(!sql.contains("IS NOT NULL"), "{sql}");
    }

    #[test]
    fn pg_defaults_read_identity() {
        let sql = column_defaults_sql(&DatabaseType::PostgreSQL, None, None).expect("pg");
        assert!(sql.contains("attidentity"), "{sql}");
    }

    #[test]
    fn index_queries_carry_fidelity_columns() {
        let pg = indexes_sql(&DatabaseType::PostgreSQL, None, None).expect("pg");
        for needle in ["indpred", "indoption", "indnatts", "conindid"] {
            assert!(pg.contains(needle), "{needle}: {pg}");
        }
        let my = indexes_sql(&DatabaseType::MySQL, None, None).expect("mysql");
        for needle in ["SUB_PART", "COLLATION"] {
            assert!(my.contains(needle), "{needle}: {my}");
        }
        let ms = indexes_sql(&DatabaseType::MsSQL, None, None).expect("mssql");
        for needle in [
            "is_included_column",
            "filter_definition",
            "is_unique_constraint",
            "is_descending_key",
        ] {
            assert!(ms.contains(needle), "{needle}: {ms}");
        }
        assert!(!ms.contains("is_included_column = 0"), "{ms}");
    }

    #[test]
    fn literals_are_escaped() {
        let sql = indexes_sql(&DatabaseType::MySQL, Some("a'b"), None).expect("mysql");
        assert!(sql.contains("'a''b'"), "{sql}");
    }

    #[test]
    fn sqlite_and_nosql_have_no_catalog_query() {
        for db in [
            DatabaseType::SQLite,
            DatabaseType::Redis,
            DatabaseType::MongoDB,
        ] {
            for f in ALL {
                assert!(f(&db, Some("x"), Some("y")).is_none(), "{db:?}");
            }
        }
    }

    #[test]
    fn every_sql_engine_has_every_query() {
        for db in [
            DatabaseType::PostgreSQL,
            DatabaseType::MySQL,
            DatabaseType::MsSQL,
        ] {
            for f in ALL {
                assert!(f(&db, None, None).is_some(), "{db:?}");
            }
        }
    }
}
