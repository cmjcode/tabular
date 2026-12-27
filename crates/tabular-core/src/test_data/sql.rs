//! Render SQL `INSERT`/`UPDATE` per dialek. Nilai dirender sebagai literal
//! yang di-escape (`schema_objects::sql::sql_literal`), bukan parameter: jalur
//! eksekusi transaksi (`Endpoint::execute_atomic`) menerima teks SQL, dan
//! pratinjau harus menampilkan statement yang persis akan dijalankan.

use super::values::Lit;
use crate::models::enums::DatabaseType;
use crate::schema_objects::sql::{quote_ident, quote_qualified, sql_literal};

/// MsSQL menolak lebih dari 1000 baris dalam satu `VALUES`.
pub const MSSQL_MAX_VALUES: usize = 1000;

/// Literal satu nilai untuk dialek `db`.
pub fn literal(db: &DatabaseType, value: &Lit) -> String {
    match value {
        Lit::Null => "NULL".into(),
        Lit::Int(n) => n.to_string(),
        // Teks angka bisa berasal dari server (kunci induk sampel): hanya
        // disisipkan tanpa kutip bila benar-benar angka berhingga.
        Lit::Num(s) if is_numeric_literal(s) => s.clone(),
        Lit::Num(s) => sql_literal(db, s),
        Lit::Bool(b) => match db {
            DatabaseType::PostgreSQL => (if *b { "TRUE" } else { "FALSE" }).into(),
            _ => (if *b { "1" } else { "0" }).into(),
        },
        // MsSQL: bentuk ISO 8601 dengan `T` tidak bergantung SET LANGUAGE /
        // DATEFORMAT untuk `datetime`.
        Lit::DateTime(s) if matches!(db, DatabaseType::MsSQL) => {
            sql_literal(db, &s.replacen(' ', "T", 1))
        }
        Lit::Date(s) | Lit::DateTime(s) | Lit::Time(s) | Lit::Uuid(s) | Lit::Json(s) => {
            sql_literal(db, s)
        }
        Lit::Text(s) => sql_literal(db, s),
        Lit::Bytes(b) => {
            let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
            match db {
                DatabaseType::PostgreSQL => format!("'\\x{hex}'::bytea"),
                DatabaseType::MsSQL => format!("0x{hex}"),
                _ => format!("X'{hex}'"),
            }
        }
    }
}

/// True bila `s` aman ditulis sebagai literal angka tanpa kutip: hanya digit,
/// tanda, titik dan eksponen, dan terbaca sebagai angka berhingga.
pub fn is_numeric_literal(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'))
        && s.parse::<f64>().is_ok_and(f64::is_finite)
}

/// `INSERT` berkelompok, `batch` baris per statement (MsSQL maksimal 1000).
/// `overriding` menambah `OVERRIDING SYSTEM VALUE` (PostgreSQL identity
/// `GENERATED ALWAYS`) agar nilai kunci eksplisit diterima.
pub fn insert_batches(
    db: &DatabaseType,
    table: &str,
    cols: &[String],
    rows: &[Vec<Lit>],
    batch: usize,
    overriding: bool,
) -> Vec<String> {
    let mut batch = batch.max(1);
    if matches!(db, DatabaseType::MsSQL) {
        batch = batch.min(MSSQL_MAX_VALUES);
    }
    let head = if cols.is_empty() {
        None
    } else {
        Some(
            cols.iter()
                .map(|c| quote_ident(db, c))
                .collect::<Vec<_>>()
                .join(", "),
        )
    };
    let target = quote_qualified(db, table);
    let overriding = if overriding && matches!(db, DatabaseType::PostgreSQL) {
        " OVERRIDING SYSTEM VALUE"
    } else {
        ""
    };
    let Some(head) = head else {
        // Semua kolom memakai default: satu statement per baris.
        let one = match db {
            DatabaseType::MySQL => format!("INSERT INTO {target} () VALUES ()"),
            _ => format!("INSERT INTO {target} DEFAULT VALUES"),
        };
        return rows.iter().map(|_| one.clone()).collect();
    };
    rows.chunks(batch)
        .map(|chunk| {
            let values = chunk
                .iter()
                .map(|row| {
                    let cells = row
                        .iter()
                        .map(|v| literal(db, v))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("({cells})")
                })
                .collect::<Vec<_>>()
                .join(",\n  ");
            format!("INSERT INTO {target} ({head}){overriding} VALUES\n  {values}")
        })
        .collect()
}

/// `UPDATE` satu baris untuk FK pass kedua: `SET kolom = nilai ... WHERE kunci = nilai`.
pub fn update_row(
    db: &DatabaseType,
    table: &str,
    set: &[(String, Lit)],
    key: &[(String, Lit)],
) -> String {
    let pairs = |items: &[(String, Lit)], sep: &str| {
        items
            .iter()
            .map(|(c, v)| match v {
                Lit::Null if sep == " AND " => format!("{} IS NULL", quote_ident(db, c)),
                _ => format!("{} = {}", quote_ident(db, c), literal(db, v)),
            })
            .collect::<Vec<_>>()
            .join(sep)
    };
    format!(
        "UPDATE {} SET {} WHERE {}",
        quote_qualified(db, table),
        pairs(set, ", "),
        pairs(key, " AND ")
    )
}

/// `SET IDENTITY_INSERT ... ON/OFF` (MsSQL) di sekitar insert kunci eksplisit.
pub fn mssql_identity_insert(table: &str, on: bool) -> String {
    format!(
        "SET IDENTITY_INSERT {} {}",
        quote_qualified(&DatabaseType::MsSQL, table),
        if on { "ON" } else { "OFF" }
    )
}

/// Selaraskan sequence PostgreSQL setelah insert kunci eksplisit. `setval`
/// dengan sequence NULL (kolom tanpa sequence) mengembalikan NULL tanpa error.
pub fn pg_sync_sequence(table: &str, column: &str) -> String {
    let db = DatabaseType::PostgreSQL;
    let t = quote_qualified(&db, table);
    let c = quote_ident(&db, column);
    format!(
        "SELECT setval(pg_get_serial_sequence({}, {}), (SELECT MAX({c}) FROM {t}))",
        sql_literal(&db, &t),
        sql_literal(&db, column)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize) -> Vec<Vec<Lit>> {
        (0..n)
            .map(|i| vec![Lit::Int(i as i64), Lit::Text(format!("o'neil {i}"))])
            .collect()
    }

    #[test]
    fn num_literal_from_server_text_is_quoted_unless_numeric() {
        let evil = Lit::Num("1); DELETE FROM t; --".to_string());
        for db in [
            DatabaseType::MySQL,
            DatabaseType::PostgreSQL,
            DatabaseType::SQLite,
            DatabaseType::MsSQL,
        ] {
            let out = literal(&db, &evil);
            assert!(out.starts_with('\'') || out.starts_with("N'"), "{out}");
            assert!(out.ends_with('\''), "{out}");
        }
        assert_eq!(
            literal(&DatabaseType::MySQL, &Lit::Num("12.50".into())),
            "12.50"
        );
        assert_eq!(
            literal(&DatabaseType::MySQL, &Lit::Num("-1e3".into())),
            "-1e3"
        );
        for bad in ["NaN", "inf", "", "1 OR 1=1", "0x10"] {
            assert!(!is_numeric_literal(bad), "{bad}");
        }
    }

    fn cols() -> Vec<String> {
        vec!["id".into(), "name".into()]
    }

    #[test]
    fn mysql_quotes_and_escapes() {
        let out = insert_batches(
            &DatabaseType::MySQL,
            "shop.users",
            &cols(),
            &rows(1),
            500,
            false,
        );
        assert_eq!(
            out,
            vec!["INSERT INTO `shop`.`users` (`id`, `name`) VALUES\n  (0, 'o''neil 0')"]
        );
        assert_eq!(
            literal(&DatabaseType::MySQL, &Lit::Text("a\\b".into())),
            "'a\\\\b'"
        );
        assert_eq!(literal(&DatabaseType::MySQL, &Lit::Bool(true)), "1");
    }

    #[test]
    fn postgres_literals_and_identity_override() {
        let db = DatabaseType::PostgreSQL;
        let out = insert_batches(&db, "public.users", &cols(), &rows(2), 500, true);
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with(
            "INSERT INTO \"public\".\"users\" (\"id\", \"name\") OVERRIDING SYSTEM VALUE VALUES"
        ));
        assert_eq!(literal(&db, &Lit::Bool(false)), "FALSE");
        assert_eq!(literal(&db, &Lit::Bytes(vec![0xab, 1])), "'\\xab01'::bytea");
        assert_eq!(
            literal(&db, &Lit::Json("{\"a\": 1}".into())),
            "'{\"a\": 1}'"
        );
        assert_eq!(
            pg_sync_sequence("public.users", "id"),
            "SELECT setval(pg_get_serial_sequence('\"public\".\"users\"', 'id'), \
             (SELECT MAX(\"id\") FROM \"public\".\"users\"))"
        );
    }

    #[test]
    fn mssql_literals_and_values_limit() {
        let db = DatabaseType::MsSQL;
        let out = insert_batches(&db, "dbo.t", &cols(), &rows(2500), 5000, false);
        assert_eq!(out.len(), 3);
        assert!(
            out.iter()
                .all(|s| s.matches("),").count() < MSSQL_MAX_VALUES)
        );
        assert!(out[0].starts_with("INSERT INTO [dbo].[t] ([id], [name]) VALUES"));
        assert!(out[0].contains("N'o''neil 0'"));
        assert_eq!(
            literal(&db, &Lit::DateTime("2024-05-01 10:00:00".into())),
            "N'2024-05-01T10:00:00'"
        );
        assert_eq!(literal(&db, &Lit::Bytes(vec![0xff])), "0xff");
        assert_eq!(
            mssql_identity_insert("dbo.t", true),
            "SET IDENTITY_INSERT [dbo].[t] ON"
        );
    }

    #[test]
    fn sqlite_batches_and_default_rows() {
        let db = DatabaseType::SQLite;
        let out = insert_batches(&db, "t", &cols(), &rows(1001), 500, true);
        assert_eq!(out.len(), 3);
        assert!(!out[0].contains("OVERRIDING"));
        assert_eq!(literal(&db, &Lit::Bytes(vec![1, 2])), "X'0102'");
        let defaults = insert_batches(&db, "t", &[], &rows(2), 500, false);
        assert_eq!(defaults, vec!["INSERT INTO \"t\" DEFAULT VALUES"; 2]);
    }

    #[test]
    fn update_sets_deferred_keys() {
        let sql = update_row(
            &DatabaseType::SQLite,
            "employees",
            &[("manager_id".into(), Lit::Int(3))],
            &[("id".into(), Lit::Int(7))],
        );
        assert_eq!(
            sql,
            "UPDATE \"employees\" SET \"manager_id\" = 3 WHERE \"id\" = 7"
        );
    }
}
