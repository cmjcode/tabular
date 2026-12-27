//! Parameter query (`:nama`, `$1`, `?`) untuk editor.
//!
//! Modul ini headless: memindai placeholder di luar string/komentar, lalu
//! mengganti tiap placeholder berdasarkan posisinya dengan literal SQL yang
//! sudah di-escape sesuai dialek. Nilai tidak pernah ditempel mentah kecuali
//! pengguna memilih [`ParamKind::Raw`] secara eksplisit.

use crate::models::enums::DatabaseType;
use crate::schema_objects::sql::sql_literal;
use std::ops::Range;

/// Satu kemunculan placeholder di teks SQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    /// Rentang byte placeholder di SQL asal.
    pub range: Range<usize>,
    /// Nama tampilan: `:status`, `$1`, atau `? (Param 3)`.
    pub name: String,
}

/// Cara nilai parameter diterjemahkan menjadi SQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParamKind {
    /// Tebak: `NULL`, angka, boolean, selain itu string.
    #[default]
    Auto,
    /// Selalu literal string.
    Text,
    /// Harus angka yang valid.
    Number,
    /// `NULL`, isi kolom nilai diabaikan.
    Null,
    /// Ditempel apa adanya (ekspresi SQL). Tidak di-escape.
    Raw,
}

impl ParamKind {
    pub const ALL: [ParamKind; 5] = [
        ParamKind::Auto,
        ParamKind::Text,
        ParamKind::Number,
        ParamKind::Null,
        ParamKind::Raw,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ParamKind::Auto => "Auto",
            ParamKind::Text => "Text",
            ParamKind::Number => "Number",
            ParamKind::Null => "NULL",
            ParamKind::Raw => "SQL expression",
        }
    }
}

/// Nilai yang diisi pengguna untuk satu nama parameter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParamValue {
    pub name: String,
    pub text: String,
    pub kind: ParamKind,
}

impl ParamValue {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            text: String::new(),
            kind: ParamKind::Auto,
        }
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Bila `sql[i..]` diawali tag dollar-quote PostgreSQL (`$$` atau `$tag$`),
/// kembalikan panjang tag pembuka.
fn dollar_tag_len(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    if bytes.get(j).is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    while j < bytes.len() && is_ident_byte(bytes[j]) {
        j += 1;
    }
    (bytes.get(j) == Some(&b'$')).then(|| j + 1 - i)
}

/// Pindai semua placeholder di luar string, identifier berkutip, dan komentar.
pub fn scan(sql: &str) -> Vec<Placeholder> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out: Vec<Placeholder> = Vec::new();
    let mut unique: Vec<String> = Vec::new();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();

        // Komentar baris.
        if (b == b'-' && next == Some(b'-')) || b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Komentar blok.
        if b == b'/' && next == Some(b'*') {
            i += 2;
            while i < len && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // String dan identifier berkutip.
        if b == b'\'' || b == b'"' || b == b'`' {
            let quote = b;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && quote != b'`' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i = (i + 1).min(len);
            continue;
        }
        // Dollar-quote PostgreSQL atau parameter posisi `$1`.
        if b == b'$' {
            if let Some(tag_len) = dollar_tag_len(bytes, i) {
                let tag = &sql[i..i + tag_len];
                let body_start = i + tag_len;
                i = match sql[body_start..].find(tag) {
                    Some(pos) => body_start + pos + tag_len,
                    None => len,
                };
                continue;
            }
            if next.is_some_and(|c| c.is_ascii_digit()) {
                let start = i;
                i += 1;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                push(&mut out, &mut unique, start..i, sql[start..i].to_string());
                continue;
            }
            i += 1;
            continue;
        }
        // Cast PostgreSQL `::type`.
        if b == b':' && next == Some(b':') {
            i += 2;
            continue;
        }
        if b == b':' && next.is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') {
            // `a[1:n]` bukan parameter: karakter sebelumnya bagian identifier/angka.
            let prev_is_ident = i > 0 && is_ident_byte(bytes[i - 1]);
            let start = i;
            i += 1;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            if !prev_is_ident {
                push(&mut out, &mut unique, start..i, sql[start..i].to_string());
            }
            continue;
        }
        if b == b'?' {
            // Operator jsonb PostgreSQL `?|` dan `?&` bukan parameter.
            if matches!(next, Some(b'|') | Some(b'&')) {
                i += 2;
                continue;
            }
            let name = format!("? (Param {})", unique.len() + 1);
            push(&mut out, &mut unique, i..i + 1, name);
            i += 1;
            continue;
        }
        i += 1;
    }
    out
}

fn push(out: &mut Vec<Placeholder>, unique: &mut Vec<String>, range: Range<usize>, name: String) {
    if !unique.contains(&name) {
        unique.push(name.clone());
    }
    out.push(Placeholder { range, name });
}

/// Placeholder yang berlaku untuk dialek `db`: di PostgreSQL `?` adalah
/// operator jsonb, bukan parameter.
fn scan_for(sql: &str, db: &DatabaseType) -> Vec<Placeholder> {
    let mut found = scan(sql);
    if matches!(db, DatabaseType::PostgreSQL) {
        found.retain(|p| !p.name.starts_with('?'));
    }
    found
}

/// [`names`] untuk dialek `db` (lihat [`scan_for`]).
pub fn names_for(sql: &str, db: &DatabaseType) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for p in scan_for(sql, db) {
        if !unique.contains(&p.name) {
            unique.push(p.name);
        }
    }
    unique
}

/// Nama parameter unik sesuai urutan kemunculan.
pub fn names(sql: &str) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for p in scan(sql) {
        if !unique.contains(&p.name) {
            unique.push(p.name);
        }
    }
    unique
}

fn is_number(text: &str) -> bool {
    text.bytes().any(|b| b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'-' | b'+'))
        && text.parse::<f64>().is_ok_and(|v| v.is_finite())
}

/// Terjemahkan satu nilai menjadi potongan SQL.
pub fn render_value(db: &DatabaseType, value: &ParamValue) -> Result<String, String> {
    let text = value.text.trim();
    match value.kind {
        ParamKind::Null => Ok("NULL".to_string()),
        ParamKind::Text => Ok(sql_literal(db, &value.text)),
        ParamKind::Number => {
            if is_number(text) {
                Ok(text.to_string())
            } else {
                Err(format!("{}: \"{}\" is not a number", value.name, text))
            }
        }
        ParamKind::Raw => {
            if text.is_empty() {
                Err(format!("{}: SQL expression is empty", value.name))
            } else {
                Ok(text.to_string())
            }
        }
        ParamKind::Auto => {
            if text.is_empty() {
                return Err(format!(
                    "{}: value is empty (choose NULL or Text for an empty value)",
                    value.name
                ));
            }
            if text.eq_ignore_ascii_case("null") {
                return Ok("NULL".to_string());
            }
            if is_number(text) {
                return Ok(text.to_string());
            }
            if text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false") {
                let truthy = text.eq_ignore_ascii_case("true");
                let rendered = match (db, truthy) {
                    (DatabaseType::MsSQL, true) => "1",
                    (DatabaseType::MsSQL, false) => "0",
                    (_, true) => "TRUE",
                    (_, false) => "FALSE",
                };
                return Ok(rendered.to_string());
            }
            Ok(sql_literal(db, &value.text))
        }
    }
}

/// Ganti setiap placeholder dengan nilainya. Gagal bila ada nilai yang tidak
/// valid atau placeholder tanpa nilai, sehingga query setengah jadi tidak pernah
/// dikirim ke server.
pub fn substitute(sql: &str, db: &DatabaseType, values: &[ParamValue]) -> Result<String, String> {
    let mut out = String::with_capacity(sql.len() + 32);
    let mut last = 0;
    for p in scan(sql) {
        let value = values
            .iter()
            .find(|v| v.name == p.name)
            .ok_or_else(|| format!("{}: no value provided", p.name))?;
        out.push_str(&sql[last..p.range.start]);
        out.push_str(&render_value(db, value)?);
        last = p.range.end;
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

/// Ada nilai yang ditempel mentah, jadi hasil substitusi perlu dinilai ulang
/// oleh mode keamanan koneksi.
pub fn has_raw(values: &[ParamValue]) -> bool {
    values.iter().any(|v| v.kind == ParamKind::Raw)
}

/// Nilai yang diikat sebagai parameter native driver.
#[derive(Clone, Debug, PartialEq)]
pub enum BindValue {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
}

/// Satu statement dengan placeholder gaya driver dan nilainya berurutan.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundStatement {
    pub sql: String,
    pub params: Vec<BindValue>,
}

/// Nilai dialog → nilai bind. Auto: bilangan bulat → `Int`, pecahan →
/// `Float`, `NULL` → `Null`, selain itu `Text`. `Raw` tidak bisa diikat.
pub fn to_bind_value(value: &ParamValue) -> Result<BindValue, String> {
    let text = value.text.trim();
    let number = |text: &str| match text.parse::<i64>() {
        Ok(n) => BindValue::Int(n),
        Err(_) => BindValue::Float(text.parse::<f64>().unwrap_or_default()),
    };
    match value.kind {
        ParamKind::Null => Ok(BindValue::Null),
        ParamKind::Text => Ok(BindValue::Text(value.text.clone())),
        ParamKind::Number if is_number(text) => Ok(number(text)),
        ParamKind::Number => Err(format!("{}: \"{}\" is not a number", value.name, text)),
        ParamKind::Raw => Err(format!(
            "{}: an SQL expression cannot be bound as a parameter",
            value.name
        )),
        ParamKind::Auto => {
            if text.is_empty() {
                return Err(format!(
                    "{}: value is empty (choose NULL or Text for an empty value)",
                    value.name
                ));
            }
            if text.eq_ignore_ascii_case("null") {
                Ok(BindValue::Null)
            } else if is_number(text) {
                Ok(number(text))
            } else {
                Ok(BindValue::Text(value.text.clone()))
            }
        }
    }
}

/// Rentang isi tiap statement yang dijalankan; statement kosong atau yang
/// hanya berisi komentar dilewati. Dipakai bersama oleh [`bind`] dan
/// [`history_entries`] supaya keduanya selalu sejajar.
fn statement_ranges(sql: &str, db: &DatabaseType) -> Vec<Range<usize>> {
    let hash_is_comment = matches!(db, DatabaseType::MySQL);
    crate::connection::sql::split_sql_segments(sql, hash_is_comment)
        .into_iter()
        .map(|segment| segment.raw.start..segment.body_end)
        .filter(|range| {
            let body = &sql[range.clone()];
            !body.trim().is_empty() && !crate::connection::sql::is_comment_only_statement(body)
        })
        .collect()
}

/// Teks riwayat per statement, sejajar dengan hasil [`bind`]: statement asli
/// (placeholder `:nama`, bukan nilai) ditambah komentar `-- params: …`.
pub fn history_entries(sql: &str, db: &DatabaseType) -> Vec<String> {
    statement_ranges(sql, db)
        .into_iter()
        .map(|range| {
            let body = sql[range].trim();
            let names = names_for(body, db);
            if names.is_empty() {
                body.to_string()
            } else {
                format!("{body}\n-- params: {}", names.join(", "))
            }
        })
        .collect()
}

/// Satu entri per statement (hasil `split_sql_segments`). `Raw` disisipkan
/// sebagai teks (seperti [`substitute`]), sisanya diikat native: `$n`
/// (PostgreSQL, nomor dipakai ulang untuk nama yang sama), `?` (MySQL,
/// SQLite), `@Pn` (MsSQL). Di PostgreSQL `?` adalah operator jsonb, bukan
/// parameter.
pub fn bind(
    sql: &str,
    db: &DatabaseType,
    values: &[ParamValue],
) -> Result<Vec<BoundStatement>, String> {
    let placeholders = scan_for(sql, db);
    let mut out = Vec::new();
    for range in statement_ranges(sql, db) {
        let (start, end) = (range.start, range.end);
        let mut text = String::with_capacity(end - start);
        let mut params: Vec<BindValue> = Vec::new();
        // PostgreSQL: nama → nomor `$n` yang sudah dipakai di statement ini.
        let mut numbered: Vec<String> = Vec::new();
        let mut last = start;
        // Rentang hasil `scan` dipakai langsung (tidak memindai ulang), agar
        // `?` di string atau operator tidak menggeser nomor parameter.
        for p in placeholders
            .iter()
            .filter(|p| p.range.start >= start && p.range.end <= end)
        {
            let value = values
                .iter()
                .find(|v| v.name == p.name)
                .ok_or_else(|| format!("{}: no value provided", p.name))?;
            text.push_str(&sql[last..p.range.start]);
            last = p.range.end;
            if value.kind == ParamKind::Raw {
                text.push_str(&render_value(db, value)?);
                continue;
            }
            let bound = to_bind_value(value)?;
            match db {
                DatabaseType::PostgreSQL => {
                    let n = match numbered.iter().position(|name| *name == p.name) {
                        Some(i) => i + 1,
                        None => {
                            numbered.push(p.name.clone());
                            params.push(bound);
                            params.len()
                        }
                    };
                    text.push_str(&format!("${n}"));
                }
                DatabaseType::MsSQL => {
                    params.push(bound);
                    text.push_str(&format!("@P{}", params.len()));
                }
                _ => {
                    params.push(bound);
                    text.push('?');
                }
            }
        }
        text.push_str(&sql[last..end]);
        out.push(BoundStatement {
            sql: text.trim().to_string(),
            params,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto(name: &str, text: &str) -> ParamValue {
        val(name, text, ParamKind::Auto)
    }

    #[test]
    fn bind_pg_reuses_numbers_for_same_name() {
        let out = bind(
            "select :a, :b, :a",
            &DatabaseType::PostgreSQL,
            &[auto(":a", "1"), auto(":b", "x")],
        )
        .unwrap();
        assert_eq!(
            out,
            vec![BoundStatement {
                sql: "select $1, $2, $1".into(),
                params: vec![BindValue::Int(1), BindValue::Text("x".into())],
            }]
        );
    }

    #[test]
    fn bind_mysql_repeats_values() {
        let out = bind(
            "select :a, :b, :a",
            &DatabaseType::MySQL,
            &[auto(":a", "1"), auto(":b", "x")],
        )
        .unwrap();
        assert_eq!(out[0].sql, "select ?, ?, ?");
        assert_eq!(
            out[0].params,
            vec![
                BindValue::Int(1),
                BindValue::Text("x".into()),
                BindValue::Int(1)
            ]
        );
    }

    #[test]
    fn bind_mssql_uses_at_p() {
        let out = bind(
            "select :a, :b, :a",
            &DatabaseType::MsSQL,
            &[auto(":a", "1"), auto(":b", "x")],
        )
        .unwrap();
        assert_eq!(out[0].sql, "select @P1, @P2, @P3");
        assert_eq!(out[0].params.len(), 3);
    }

    #[test]
    fn bind_ignores_question_mark_operators_and_literals() {
        let out = bind(
            "select '?' , data ? 'k', :id",
            &DatabaseType::PostgreSQL,
            &[auto(":id", "7")],
        )
        .unwrap();
        assert_eq!(out[0].sql, "select '?' , data ? 'k', $1");
        assert_eq!(out[0].params, vec![BindValue::Int(7)]);
        assert_eq!(
            names_for("select data ? 'k', :id", &DatabaseType::PostgreSQL),
            vec![":id"]
        );
    }

    #[test]
    fn bind_splits_parameters_per_statement() {
        let out = bind(
            "select :a; select :a, :b",
            &DatabaseType::SQLite,
            &[auto(":a", "1"), auto(":b", "2")],
        )
        .unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].sql, "select ?");
        assert_eq!(out[0].params, vec![BindValue::Int(1)]);
        assert_eq!(out[1].sql, "select ?, ?");
        assert_eq!(out[1].params, vec![BindValue::Int(1), BindValue::Int(2)]);
    }

    #[test]
    fn raw_kind_is_spliced() {
        let out = bind(
            "select * from t where d > :since and id = :id",
            &DatabaseType::PostgreSQL,
            &[
                val(":since", "now() - interval '1 day'", ParamKind::Raw),
                auto(":id", "3"),
            ],
        )
        .unwrap();
        assert_eq!(
            out[0].sql,
            "select * from t where d > now() - interval '1 day' and id = $1"
        );
        assert_eq!(out[0].params, vec![BindValue::Int(3)]);
    }

    #[test]
    fn history_entries_keep_names_not_values() {
        let sql = "select :a; -- note\nselect * from t where x = :a and y = :b";
        let entries = history_entries(sql, &DatabaseType::PostgreSQL);
        assert_eq!(
            entries,
            vec![
                "select :a\n-- params: :a".to_string(),
                "-- note\nselect * from t where x = :a and y = :b\n-- params: :a, :b".to_string(),
            ]
        );
        let bound = bind(
            sql,
            &DatabaseType::PostgreSQL,
            &[auto(":a", "secret"), auto(":b", "2")],
        )
        .unwrap();
        assert_eq!(bound.len(), entries.len());
        assert!(entries.iter().all(|e| !e.contains("secret")));
    }

    #[test]
    fn auto_kind_infers_types() {
        assert_eq!(to_bind_value(&auto(":a", "42")), Ok(BindValue::Int(42)));
        assert_eq!(to_bind_value(&auto(":a", "1.5")), Ok(BindValue::Float(1.5)));
        assert_eq!(to_bind_value(&auto(":a", "NULL")), Ok(BindValue::Null));
        assert_eq!(
            to_bind_value(&auto(":a", "x'y")),
            Ok(BindValue::Text("x'y".into()))
        );
        assert_eq!(
            to_bind_value(&val(":a", "", ParamKind::Null)),
            Ok(BindValue::Null)
        );
        assert_eq!(
            to_bind_value(&val(":a", "007", ParamKind::Text)),
            Ok(BindValue::Text("007".into()))
        );
        assert!(to_bind_value(&val(":a", "abc", ParamKind::Number)).is_err());
        assert!(to_bind_value(&auto(":a", "")).is_err());
        assert!(bind("select :x", &DatabaseType::SQLite, &[]).is_err());
    }

    fn val(name: &str, text: &str, kind: ParamKind) -> ParamValue {
        ParamValue {
            name: name.to_string(),
            text: text.to_string(),
            kind,
        }
    }

    #[test]
    fn names_in_order_and_unique() {
        let sql =
            "SELECT * FROM users WHERE status = :status AND id = $1 AND name = ? AND s2 = :status";
        assert_eq!(names(sql), vec![":status", "$1", "? (Param 3)"]);
    }

    #[test]
    fn ignores_strings_comments_casts_and_dollar_quotes() {
        let sql = "SELECT ':a', \"b:c\", x::text, $$ :d ? $$, $fn$ :e $fn$ -- :f\n/* :g ? */ FROM t WHERE k = :real";
        assert_eq!(names(sql), vec![":real"]);
    }

    #[test]
    fn ignores_array_slice_and_jsonb_operators() {
        assert!(names("SELECT a[1:n], j ?| array['a'], j ?& array['b'] FROM t").is_empty());
    }

    #[test]
    fn string_values_are_escaped() {
        let out = substitute(
            "SELECT * FROM t WHERE name = :n",
            &DatabaseType::PostgreSQL,
            &[val(":n", "x'; DROP TABLE t; --", ParamKind::Auto)],
        )
        .unwrap();
        assert_eq!(out, "SELECT * FROM t WHERE name = 'x''; DROP TABLE t; --'");
    }

    #[test]
    fn prefix_names_do_not_collide() {
        let out = substitute(
            "SELECT :id, :id2",
            &DatabaseType::SQLite,
            &[
                val(":id", "1", ParamKind::Auto),
                val(":id2", "abc", ParamKind::Auto),
            ],
        )
        .unwrap();
        assert_eq!(out, "SELECT 1, 'abc'");
    }

    #[test]
    fn placeholder_text_inside_literal_is_untouched() {
        let out = substitute(
            "SELECT ':id' AS label, :id",
            &DatabaseType::MySQL,
            &[val(":id", "7", ParamKind::Auto)],
        )
        .unwrap();
        assert_eq!(out, "SELECT ':id' AS label, 7");
    }

    #[test]
    fn positional_question_marks_are_distinct() {
        let out = substitute(
            "SELECT ?, ?",
            &DatabaseType::MsSQL,
            &[
                val("? (Param 1)", "a", ParamKind::Auto),
                val("? (Param 2)", "true", ParamKind::Auto),
            ],
        )
        .unwrap();
        assert_eq!(out, "SELECT N'a', 1");
    }

    #[test]
    fn kinds_are_respected() {
        let db = DatabaseType::PostgreSQL;
        let r = |text: &str, kind| render_value(&db, &val(":a", text, kind));
        assert_eq!(r("42", ParamKind::Text).unwrap(), "'42'");
        assert_eq!(r("", ParamKind::Text).unwrap(), "''");
        assert_eq!(r("x", ParamKind::Null).unwrap(), "NULL");
        assert_eq!(r("-1.5e3", ParamKind::Number).unwrap(), "-1.5e3");
        assert!(r("1 OR 1=1", ParamKind::Number).is_err());
        assert_eq!(r("now()", ParamKind::Raw).unwrap(), "now()");
        assert!(r("", ParamKind::Auto).is_err());
        assert_eq!(r("NaN", ParamKind::Auto).unwrap(), "'NaN'");
    }

    #[test]
    fn missing_value_is_an_error() {
        assert!(substitute("SELECT :a", &DatabaseType::SQLite, &[]).is_err());
    }

    #[test]
    fn mysql_backslash_is_escaped() {
        let out = render_value(&DatabaseType::MySQL, &val(":a", "a\\'b", ParamKind::Text)).unwrap();
        assert_eq!(out, "'a\\\\''b'");
    }
}
