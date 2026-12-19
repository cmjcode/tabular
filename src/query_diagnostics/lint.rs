//! Lint gaya dan performa yang ditampilkan saat mengetik (`DiagSource::Lint`):
//! `SELECT *`, `DELETE`/`UPDATE` tanpa `WHERE`, `DROP` tanpa `IF EXISTS`,
//! `JOIN` tanpa kondisi, dan saran index dari `autocomplete::index_advisor`.
//!
//! Prinsip sama dengan diagnostik lain (ADR 0009): hanya aturan yang presisi.
//! Semua berbasis token (bukan pencarian teks), sehingga kata di dalam string
//! atau komentar tidak memicu tanda. Saran index hanya dijalankan bila
//! metadata index koneksi sudah dimuat (`SchemaSnapshot::indexes`).

use std::ops::Range;

use super::{DiagCode, DiagSource, SchemaSnapshot, diag};
use crate::autocomplete::analyzer::is_reserved;
use crate::autocomplete::index_advisor::{AdviceKind, AdviceLevel, IndexCatalog, IndexDef, advise};
use crate::autocomplete::lexer::{Dialect, TokKind, Token, tokenize};
use crate::models::structs::ForeignKey;
use crate::query_tools::{LintMessage, LintSeverity};

/// Kode diagnostik untuk satu jenis saran index.
pub fn advice_code(kind: AdviceKind) -> DiagCode {
    match kind {
        AdviceKind::JoinNoIndex => DiagCode::JoinWithoutIndex,
        AdviceKind::FilterNoIndex => DiagCode::FilterWithoutIndex,
        AdviceKind::Defeated => DiagCode::IndexDefeated,
    }
}

/// Periksa satu statement (rentang isi `span` di `text`).
pub fn check(
    text: &str,
    span: Range<usize>,
    dialect: Dialect,
    schema: &SchemaSnapshot,
    out: &mut Vec<LintMessage>,
) {
    let Some(stmt) = text.get(span.clone()) else {
        return;
    };
    let base = span.start;
    let toks: Vec<Token> = tokenize(stmt, dialect)
        .into_iter()
        .filter(|t| t.kind != TokKind::Comment)
        .map(|mut t| {
            t.start += base;
            t.end += base;
            t
        })
        .collect();
    let Some(first) = toks.first() else {
        return;
    };
    if first.is_kw("DELETE") || first.is_kw("UPDATE") {
        missing_where(&toks, out);
    }
    if first.is_kw("DROP") {
        drop_without_if_exists(text, &toks, dialect, out);
    }
    select_star(&toks, dialect, schema, out);
    join_without_condition(&toks, out);
    index_advice(stmt, base, dialect, schema, out);
}

/// Lint seluruh teks (dipakai `query_tools::lint_sql` untuk jalur eksekusi
/// lama saat diagnostik live dimatikan).
pub fn check_text(sql: &str, dialect: Dialect, schema: &SchemaSnapshot) -> Vec<LintMessage> {
    let mut out = Vec::new();
    for span in super::statement_spans(sql, dialect) {
        check(sql, span, dialect, schema, &mut out);
    }
    out
}

fn lint(
    severity: LintSeverity,
    code: DiagCode,
    span: Range<usize>,
    message: impl Into<String>,
) -> LintMessage {
    diag(severity, code, DiagSource::Lint, span, message)
}

/// Kedalaman kurung tiap token (sebelum token itu diproses).
fn depths(toks: &[Token]) -> Vec<i32> {
    let mut depth = 0;
    toks.iter()
        .map(|t| {
            if t.kind == TokKind::RParen {
                depth -= 1;
            }
            let d = depth;
            if t.kind == TokKind::LParen {
                depth += 1;
            }
            d
        })
        .collect()
}

fn missing_where(toks: &[Token], out: &mut Vec<LintMessage>) {
    let d = depths(toks);
    let has_where = toks
        .iter()
        .zip(&d)
        .any(|(t, depth)| *depth == 0 && (t.is_kw("WHERE") || t.is_kw("CURRENT")));
    if has_where {
        return;
    }
    let first = &toks[0];
    let (code, message, hint) = if first.is_kw("DELETE") {
        (
            DiagCode::DeleteWithoutWhere,
            "DELETE without a WHERE clause removes every row of the table",
            "Add a WHERE clause, or run it inside a transaction so it can be rolled back.",
        )
    } else {
        (
            DiagCode::UpdateWithoutWhere,
            "UPDATE without a WHERE clause changes every row of the table",
            "Add a WHERE clause that selects only the rows you mean.",
        )
    };
    let mut m = lint(LintSeverity::Warning, code, first.start..first.end, message);
    m.hint = Some(hint.to_string());
    out.push(m);
}

fn drop_without_if_exists(
    text: &str,
    toks: &[Token],
    dialect: Dialect,
    out: &mut Vec<LintMessage>,
) {
    let Some(kind) = toks.get(1) else {
        return;
    };
    let supported = kind.is_kw("TABLE")
        || kind.is_kw("VIEW")
        // MySQL tidak mengenal `DROP INDEX IF EXISTS`.
        || (kind.is_kw("INDEX") && dialect != Dialect::MySql);
    if !supported || toks.len() < 3 || toks[2].is_kw("IF") {
        return;
    }
    // PostgreSQL: `DROP INDEX CONCURRENTLY IF EXISTS x` — IF EXISTS harus
    // diletakkan sesudah CONCURRENTLY, jadi span quick fix ikut mencakupnya.
    let concurrently = kind.is_kw("INDEX") && toks[2].is_kw("CONCURRENTLY");
    if concurrently && (toks.len() < 4 || toks[3].is_kw("IF")) {
        return;
    }
    let span_end = if concurrently { toks[2].end } else { kind.end };
    let span = toks[0].start..span_end;
    let mut m = lint(
        LintSeverity::Info,
        DiagCode::DropWithoutIfExists,
        span.clone(),
        format!(
            "DROP {} fails when the object does not exist",
            kind.text.to_ascii_uppercase()
        ),
    );
    m.hint = Some("Add IF EXISTS so the script can be run more than once.".to_string());
    // SQL Server < 2016 tidak mengenal IF EXISTS; jangan tawarkan quick fix.
    if dialect != Dialect::MsSql {
        m.suggestions = vec![format!("{} IF EXISTS", &text[span])];
    }
    out.push(m);
}

/// `SELECT *` / `alias.*` di select list terluar.
fn select_star(
    toks: &[Token],
    dialect: Dialect,
    schema: &SchemaSnapshot,
    out: &mut Vec<LintMessage>,
) {
    let d = depths(toks);
    let Some(sel) = toks
        .iter()
        .zip(&d)
        .position(|(t, depth)| *depth == 0 && t.is_kw("SELECT"))
    else {
        return;
    };
    let mut i = sel + 1;
    while i < toks.len() {
        let t = &toks[i];
        if d[i] == 0 && (t.is_kw("FROM") || t.is_kw("INTO") || t.kind == TokKind::Semicolon) {
            break;
        }
        if d[i] == 0 && t.is_op("*") {
            let prev = &toks[i - 1];
            let item_start = i == sel + 1
                || prev.kind == TokKind::Comma
                || prev.kind == TokKind::Dot
                || prev.is_kw("DISTINCT")
                || prev.is_kw("ALL");
            if item_start {
                let mut m = lint(
                    LintSeverity::Info,
                    DiagCode::SelectStar,
                    t.start..t.end,
                    "SELECT * returns every column of the table",
                );
                m.hint = Some("List only the columns you need.".to_string());
                if prev.kind != TokKind::Dot
                    && let Some(cols) = single_table_columns(toks, &d, i, schema)
                {
                    let quoted: Vec<String> =
                        cols.iter().map(|c| quote_column(dialect, c)).collect();
                    m.suggestions = vec![quoted.join(", ")];
                }
                out.push(m);
            }
        }
        i += 1;
    }
}

/// Kolom tabel tunggal di FROM (tanpa JOIN/koma), untuk quick fix yang
/// mengganti `*` dengan daftar kolom.
fn single_table_columns(
    toks: &[Token],
    d: &[i32],
    from_idx: usize,
    schema: &SchemaSnapshot,
) -> Option<Vec<String>> {
    let from = (from_idx..toks.len()).find(|&i| d[i] == 0 && toks[i].is_kw("FROM"))?;
    let rest = &toks[from + 1..];
    let rest_d = &d[from + 1..];
    if rest
        .iter()
        .zip(rest_d)
        .any(|(t, depth)| *depth == 0 && (t.is_kw("JOIN") || t.kind == TokKind::Comma))
    {
        return None;
    }
    let mut j = 0;
    let mut name = String::new();
    while let Some(t) = rest.get(j) {
        match t.kind {
            TokKind::Word | TokKind::QuotedIdent => name = t.text.clone(),
            _ => return None,
        }
        if rest.get(j + 1).is_some_and(|t| t.kind == TokKind::Dot) {
            j += 2;
        } else {
            break;
        }
    }
    if name.is_empty() {
        return None;
    }
    let table = schema.find_table(&name)?;
    let cols = schema.columns_of(table)?;
    (cols.len() <= 40).then(|| cols.to_vec())
}

/// Kata reserved yang sering dipakai sebagai nama kolom dan tidak ada di
/// daftar `is_reserved` milik analyzer (daftar itu fokus pada batas klausa).
const COLUMN_RESERVED: &[&str] = &[
    "user",
    "group",
    "order",
    "key",
    "desc",
    "asc",
    "table",
    "index",
    "default",
    "check",
    "primary",
    "references",
    "to",
    "column",
    "range",
    "rank",
    "window",
    "all",
    "any",
    "case",
    "end",
    "when",
    "then",
    "else",
    "current_user",
    "session_user",
    "grant",
    "constraint",
    "unique",
    "foreign",
    "level",
    "option",
    "row",
    "rows",
];

/// Kutip nama kolom hanya bila perlu (kata kunci, huruf besar, spasi, dll.)
/// agar quick fix `SELECT *` tetap menghasilkan SQL yang sah.
fn quote_column(dialect: Dialect, name: &str) -> String {
    let plain = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if plain && !is_reserved(name) && !COLUMN_RESERVED.contains(&name) {
        return name.to_string();
    }
    match dialect {
        Dialect::MySql => format!("`{}`", name.replace('`', "``")),
        Dialect::MsSql => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// `JOIN x` tanpa `ON`/`USING` (selain `CROSS JOIN` / `NATURAL JOIN`).
fn join_without_condition(toks: &[Token], out: &mut Vec<LintMessage>) {
    for (i, t) in toks.iter().enumerate() {
        if !t.is_kw("JOIN") {
            continue;
        }
        let crossish = toks[..i]
            .iter()
            .rev()
            .take(3)
            .take_while(|p| {
                p.is_kw("LEFT")
                    || p.is_kw("RIGHT")
                    || p.is_kw("FULL")
                    || p.is_kw("OUTER")
                    || p.is_kw("INNER")
                    || p.is_kw("CROSS")
                    || p.is_kw("NATURAL")
            })
            .any(|p| p.is_kw("CROSS") || p.is_kw("NATURAL"));
        if crossish || toks.get(i + 1).is_some_and(|n| n.is_kw("LATERAL")) {
            continue;
        }
        let mut j = i + 1;
        // Subquery atau nama (boleh ber-schema), lalu argumen fungsi tabel.
        if toks.get(j).is_some_and(|n| n.kind == TokKind::LParen) {
            j = skip_parens(toks, j);
        } else {
            while toks
                .get(j)
                .is_some_and(|n| matches!(n.kind, TokKind::Word | TokKind::QuotedIdent))
            {
                if toks.get(j + 1).is_some_and(|n| n.kind == TokKind::Dot) {
                    j += 2;
                } else {
                    j += 1;
                    break;
                }
            }
            if toks.get(j).is_some_and(|n| n.kind == TokKind::LParen) {
                j = skip_parens(toks, j);
            }
        }
        if j == i + 1 {
            continue;
        }
        if toks.get(j).is_some_and(|n| n.is_kw("AS")) {
            j += 1;
        }
        if toks.get(j).is_some_and(|n| {
            n.kind == TokKind::QuotedIdent || (n.kind == TokKind::Word && !is_reserved(&n.text))
        }) {
            j += 1;
        }
        // MsSQL table hint: `JOIN t WITH (NOLOCK) ON ...`
        if toks.get(j).is_some_and(|n| n.is_kw("WITH"))
            && toks.get(j + 1).is_some_and(|n| n.kind == TokKind::LParen)
        {
            j = skip_parens(toks, j + 1);
        }
        let has_condition = toks
            .get(j)
            .is_some_and(|n| n.is_kw("ON") || n.is_kw("USING"));
        // Teks belum selesai diketik (JOIN di akhir statement): jangan ganggu.
        if has_condition || j >= toks.len() {
            continue;
        }
        let mut m = lint(
            LintSeverity::Warning,
            DiagCode::JoinWithoutCondition,
            t.start..t.end,
            "JOIN has no ON or USING condition, so every row is paired with every row",
        );
        m.hint = Some("Add ON <condition>, or write CROSS JOIN if that is intended.".to_string());
        out.push(m);
    }
}

/// Index setelah kurung yang dibuka di `open`.
fn skip_parens(toks: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for (k, t) in toks.iter().enumerate().skip(open) {
        match t.kind {
            TokKind::LParen => depth += 1,
            TokKind::RParen => {
                depth -= 1;
                if depth == 0 {
                    return k + 1;
                }
            }
            _ => {}
        }
    }
    toks.len()
}

/// Katalog index dari snapshot diagnostik.
struct SnapshotIndexes<'a> {
    schema: &'a SchemaSnapshot,
    map: &'a std::collections::HashMap<String, Vec<IndexDef>>,
}

impl IndexCatalog for SnapshotIndexes<'_> {
    fn indexes(&self, table: &str) -> Option<&[IndexDef]> {
        let t = table.to_ascii_lowercase();
        match self.map.get(&t) {
            Some(v) => Some(v.as_slice()),
            // Tabel dikenal tetapi tanpa baris index: benar-benar tanpa index.
            None if self.schema.find_table(table).is_some() => Some(&[]),
            None => None,
        }
    }

    fn columns(&self, table: &str) -> Option<&[String]> {
        self.schema.columns_of(table)
    }

    fn foreign_keys(&self) -> &[ForeignKey] {
        &self.schema.foreign_keys
    }
}

fn index_advice(
    stmt: &str,
    base: usize,
    dialect: Dialect,
    schema: &SchemaSnapshot,
    out: &mut Vec<LintMessage>,
) {
    let Some(map) = schema.indexes.as_deref() else {
        return;
    };
    let cat = SnapshotIndexes { schema, map };
    for a in advise(stmt, dialect, &cat) {
        let Some(span) = a.span.clone() else {
            continue;
        };
        let severity = match a.level {
            AdviceLevel::Warning => LintSeverity::Warning,
            AdviceLevel::Info => LintSeverity::Info,
        };
        let mut m = lint(
            severity,
            advice_code(a.kind),
            span.start + base..span.end + base,
            a.message,
        );
        m.hint = a.hint;
        m.fix = a.ddl;
        out.push(m);
    }
}

/// `{{nama}}` yang tidak ada di environment aktif (`known`). Variabel
/// dinamis REST client (`{{$uuid}}`) tidak berlaku di SQL dan ikut ditandai.
pub fn template_vars(text: &str, known: &[String]) -> Vec<LintMessage> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(start) = text[from..].find("{{").map(|i| from + i) {
        let Some(end) = text[start + 2..].find("}}").map(|i| start + 2 + i) else {
            break;
        };
        let name = text[start + 2..end].trim();
        if !name.is_empty() && !known.iter().any(|k| k == name) {
            out.push(diag(
                LintSeverity::Error,
                DiagCode::UnknownVariable,
                DiagSource::Lint,
                start..end + 2,
                format!("Unknown variable `{{{{{name}}}}}` in the active environment"),
            ));
        }
        from = end + 2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn var_lint_flags_unknown_name() {
        let text = "select * from {{t}} join {{ x }} on 1=1";
        let items = template_vars(text, &["t".to_string()]);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].code, Some(DiagCode::UnknownVariable));
        assert_eq!(&text[items[0].span.clone().unwrap()], "{{ x }}");
        assert!(items[0].message.contains("{{x}}"), "{}", items[0].message);
        assert!(template_vars("select 1", &[]).is_empty());
    }

    fn schema() -> SchemaSnapshot {
        let mut columns = HashMap::new();
        columns.insert(
            "users".to_string(),
            vec!["id".to_string(), "name".to_string(), "email".to_string()],
        );
        columns.insert(
            "orders".to_string(),
            vec!["id".to_string(), "user_id".to_string(), "total".to_string()],
        );
        SchemaSnapshot {
            tables: Some(vec!["users".into(), "orders".into()]),
            columns,
            default_schemas: vec!["public".into()],
            ..Default::default()
        }
    }

    fn found_with(sql: &str, schema: &SchemaSnapshot) -> Vec<(DiagCode, String)> {
        check_text(sql, Dialect::Postgres, schema)
            .into_iter()
            .map(|m| (m.code.unwrap(), sql[m.span.unwrap()].to_string()))
            .collect()
    }

    fn found(sql: &str) -> Vec<(DiagCode, String)> {
        found_with(sql, &schema())
    }

    #[test]
    fn delete_and_update_without_where_are_marked_on_the_keyword() {
        assert_eq!(
            found("DELETE FROM users"),
            vec![(DiagCode::DeleteWithoutWhere, "DELETE".into())]
        );
        assert_eq!(
            found("update users set name = 'x'"),
            vec![(DiagCode::UpdateWithoutWhere, "update".into())]
        );
        assert!(found("DELETE FROM users WHERE id = 1").is_empty());
        assert!(found("UPDATE users SET name = 'x' WHERE id IN (SELECT 1)").is_empty());
        // WHERE hanya di subquery tidak membatasi UPDATE.
        assert_eq!(
            found("UPDATE users SET name = (SELECT 'x' WHERE true)").len(),
            1
        );
    }

    #[test]
    fn where_inside_a_comment_does_not_count() {
        assert_eq!(found("DELETE FROM users -- WHERE id = 1").len(), 1);
    }

    #[test]
    fn drop_without_if_exists_offers_a_fix() {
        let out = check_text("drop table tmp_x", Dialect::Postgres, &schema());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].code, Some(DiagCode::DropWithoutIfExists));
        assert_eq!(out[0].suggestions, vec!["drop table IF EXISTS".to_string()]);
        assert!(found("DROP TABLE IF EXISTS tmp_x").is_empty());
        assert!(check_text("DROP INDEX idx ON t", Dialect::MySql, &schema()).is_empty());
        let mssql = check_text("DROP TABLE t", Dialect::MsSql, &schema());
        assert!(mssql[0].suggestions.is_empty());
        let conc = check_text(
            "DROP INDEX CONCURRENTLY idx_a",
            Dialect::Postgres,
            &schema(),
        );
        assert_eq!(
            conc[0].suggestions,
            vec!["DROP INDEX CONCURRENTLY IF EXISTS".to_string()]
        );
        assert!(found("DROP INDEX CONCURRENTLY IF EXISTS idx_a").is_empty());
    }

    #[test]
    fn select_star_fix_quotes_columns_that_need_it() {
        assert_eq!(quote_column(Dialect::Postgres, "user_id"), "user_id");
        assert_eq!(quote_column(Dialect::Postgres, "order"), "\"order\"");
        assert_eq!(
            quote_column(Dialect::Postgres, "Mixed Case"),
            "\"Mixed Case\""
        );
        assert_eq!(quote_column(Dialect::MySql, "order"), "`order`");
        assert_eq!(quote_column(Dialect::MsSql, "user"), "[user]");
    }

    #[test]
    fn select_star_is_marked_only_in_the_outer_select_list() {
        assert_eq!(
            found("SELECT * FROM users"),
            vec![(DiagCode::SelectStar, "*".into())]
        );
        assert_eq!(
            found("SELECT u.* FROM users u"),
            vec![(DiagCode::SelectStar, "*".into())]
        );
        assert!(found("SELECT COUNT(*) FROM users").is_empty());
        assert!(found("SELECT id FROM users WHERE EXISTS (SELECT * FROM orders)").is_empty());
        assert!(found("SELECT 2 * 3 FROM users").is_empty());
    }

    #[test]
    fn select_star_on_one_known_table_expands_to_its_columns() {
        let out = check_text("SELECT * FROM users", Dialect::Postgres, &schema());
        assert_eq!(out[0].suggestions, vec!["id, name, email".to_string()]);
        let joined = check_text(
            "SELECT * FROM users u JOIN orders o ON o.user_id = u.id",
            Dialect::Postgres,
            &schema(),
        );
        assert!(joined[0].suggestions.is_empty());
    }

    #[test]
    fn join_without_condition_is_marked() {
        assert_eq!(
            found("SELECT u.id FROM users u JOIN orders o WHERE o.total > 1"),
            vec![(DiagCode::JoinWithoutCondition, "JOIN".into())]
        );
        assert!(found("SELECT u.id FROM users u JOIN orders o ON o.user_id = u.id").is_empty());
        assert!(found("SELECT u.id FROM users u CROSS JOIN orders o").is_empty());
        assert!(found("SELECT u.id FROM users u NATURAL JOIN orders").is_empty());
        assert!(found("SELECT u.id FROM users u JOIN orders o USING (id)").is_empty());
        assert!(found("SELECT 1 FROM users u JOIN LATERAL (SELECT 1) x ON true").is_empty());
        // Masih diketik.
        assert!(found("SELECT u.id FROM users u JOIN orders o").is_empty());
    }

    #[test]
    fn index_advice_needs_index_metadata() {
        let sql = "SELECT o.total FROM orders o WHERE o.user_id = 5";
        assert!(
            found(sql).is_empty(),
            "no index metadata yet: nothing marked"
        );
        let mut snap = schema();
        let mut idx = HashMap::new();
        idx.insert(
            "users".to_string(),
            vec![IndexDef {
                name: "users_pkey".into(),
                columns: vec!["id".into()],
                unique: true,
            }],
        );
        snap.indexes = Some(Arc::new(idx));
        let out = check_text(sql, Dialect::Postgres, &snap);
        let filter = out
            .iter()
            .find(|m| m.code == Some(DiagCode::FilterWithoutIndex))
            .unwrap_or_else(|| panic!("{out:?}"));
        assert_eq!(filter.source, DiagSource::Lint);
        assert!(
            filter
                .fix
                .as_deref()
                .is_some_and(|f| f.starts_with("CREATE INDEX"))
        );
    }
}
