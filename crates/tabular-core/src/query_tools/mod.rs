pub mod statement_parser;
pub mod text_actions;

pub use statement_parser::{SqlStatementSpan, find_statement_at_cursor, split_statements};
pub use text_actions::{duplicate_lines, move_lines, toggle_line_comments};

use sqlformat::{FormatOptions, Indent};
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LintSeverity {
    #[default]
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LintMessage {
    pub severity: LintSeverity,
    pub message: String,
    pub span: Option<Range<usize>>,
    pub hint: Option<String>,
    /// SQL perbaikan siap salin (mis. `CREATE INDEX ...`).
    pub fix: Option<String>,
    /// Jenis kesalahan diagnostik live (`None` untuk lint lama).
    pub code: Option<crate::query_diagnostics::DiagCode>,
    pub source: crate::query_diagnostics::DiagSource,
    /// Pengganti teks `span` untuk quick fix, terbaik dulu.
    pub suggestions: Vec<String>,
    /// Lokasi lain di teks yang membantu memahami masalah (tabel di scope,
    /// tempat alias dideklarasikan).
    pub related: Vec<RelatedInfo>,
    /// Kode asli dari server, sudah berlabel: `SQLSTATE 42703`,
    /// `MySQL error 1054 (42S22)`, `SQL Server error 207`.
    pub server_code: Option<String>,
}

/// Lokasi terkait sebuah diagnostik.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelatedInfo {
    pub span: Range<usize>,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnippetContext {
    Any,
    SelectList,
    FromClause,
    WhereClause,
}

impl SnippetContext {
    #[inline]
    fn matches(self, other: SnippetContext) -> bool {
        matches!(self, SnippetContext::Any) || self == other || other == SnippetContext::Any
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SnippetDefinition {
    pub label: &'static str,
    pub template: &'static str,
    pub note: &'static str,
    pub context: SnippetContext,
}

const SNIPPETS: &[SnippetDefinition] = &[
    SnippetDefinition {
        label: "sel -> SELECT * FROM",
        template: "SELECT * FROM ",
        note: "Quick SELECT statement",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "with -> WITH cte AS",
        template: "WITH cte AS (\n    SELECT 1 AS id\n)\nSELECT * FROM cte;",
        note: "Common Table Expression (CTE)",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "ins -> INSERT INTO",
        template: "INSERT INTO ",
        note: "Quick INSERT statement",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "upd -> UPDATE ... SET",
        template: "UPDATE table_name SET column = value WHERE condition;",
        note: "Quick UPDATE statement",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "df -> DELETE FROM",
        template: "DELETE FROM ",
        note: "Quick DELETE statement",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "join -> JOIN ... ON",
        template: "JOIN table_name ON condition",
        note: "Inner JOIN statement",
        context: SnippetContext::FromClause,
    },
    SnippetDefinition {
        label: "gb -> GROUP BY",
        template: "GROUP BY ",
        note: "Group rows by column",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "ob -> ORDER BY",
        template: "ORDER BY ",
        note: "Order rows by column",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "SELECT skeleton",
        template: "SELECT column1\nFROM table_name\nWHERE condition;",
        note: "Basic SELECT template",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "SELECT COUNT(*)",
        template: "SELECT COUNT(*) AS total\nFROM table_name;",
        note: "Count rows in a table",
        context: SnippetContext::SelectList,
    },
    SnippetDefinition {
        label: "JOIN template",
        template: "LEFT JOIN other_table ON condition",
        note: "Skeleton for a JOIN clause",
        context: SnippetContext::FromClause,
    },
    SnippetDefinition {
        label: "INSERT row",
        template: "INSERT INTO table_name (column1, column2)\nVALUES (value1, value2);",
        note: "Insert a single row",
        context: SnippetContext::Any,
    },
    SnippetDefinition {
        label: "UPDATE with WHERE",
        template: "UPDATE table_name\nSET column1 = value1\nWHERE condition;",
        note: "Update rows guarded by a WHERE clause",
        context: SnippetContext::WhereClause,
    },
];

pub fn snippet_candidates(prefix: &str, ctx: SnippetContext) -> Vec<SnippetDefinition> {
    let lowered = prefix.trim().to_ascii_lowercase();
    SNIPPETS
        .iter()
        .copied()
        .filter(|snippet| snippet.context.matches(ctx))
        .filter(|snippet| {
            if lowered.is_empty() {
                return true;
            }
            let label_low = snippet.label.to_ascii_lowercase();
            let tmpl_low = snippet.template.to_ascii_lowercase();
            label_low.starts_with(&lowered)
                || tmpl_low.starts_with(&lowered)
                || (lowered == "sel" && label_low.contains("sel"))
                || (lowered == "ins" && label_low.contains("ins"))
                || (lowered == "upd" && label_low.contains("upd"))
                || ((lowered == "df" || lowered == "del") && label_low.contains("delete"))
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub struct ParameterSuggestion {
    pub label: &'static str,
    pub template: &'static str,
    pub note: &'static str,
}

const PARAMETERS: &[ParameterSuggestion] = &[
    ParameterSuggestion {
        label: ":id",
        template: ":id",
        note: "Named identifier parameter",
    },
    ParameterSuggestion {
        label: ":start_date",
        template: ":start_date",
        note: "Start date parameter",
    },
    ParameterSuggestion {
        label: ":end_date",
        template: ":end_date",
        note: "End date parameter",
    },
    ParameterSuggestion {
        label: "@user_id",
        template: "@user_id",
        note: "SQL Server style parameter",
    },
    ParameterSuggestion {
        label: "$1",
        template: "$1",
        note: "Positional parameter",
    },
    ParameterSuggestion {
        label: "$2",
        template: "$2",
        note: "Positional parameter",
    },
];

pub fn parameter_candidates(prefix: &str) -> Vec<ParameterSuggestion> {
    if prefix.is_empty() {
        return Vec::new();
    }
    let first = prefix.chars().next().unwrap_or_default();
    if !matches!(first, ':' | '@' | '$') {
        return Vec::new();
    }
    let lowered = prefix.to_ascii_lowercase();
    PARAMETERS
        .iter()
        .copied()
        .filter(|param| param.label.to_ascii_lowercase().starts_with(&lowered))
        .collect()
}

/// Lint gaya untuk SQL apa adanya (dialek generik, tanpa skema). Aturannya
/// sama dengan lint live di editor (`query_diagnostics::lint`), sehingga toast
/// eksekusi, laporan agent, dan squiggle selalu sepakat.
pub fn lint_sql(sql: &str) -> Vec<LintMessage> {
    if sql.trim().is_empty() {
        return Vec::new();
    }
    crate::query_diagnostics::lint::check_text(
        sql,
        crate::autocomplete::Dialect::Generic,
        &crate::query_diagnostics::SchemaSnapshot::default(),
    )
}

// Centralized sqlformat options used across the app
pub fn default_sqlformat_options() -> FormatOptions<'static> {
    FormatOptions {
        joins_as_top_level: true,
        indent: Indent::Spaces(4),
        uppercase: Some(true),
        lines_between_queries: 2,
        inline: false,
        max_inline_block: 50, // characters allowed to keep a parenthesized block inline
        max_inline_arguments: Some(40),
        max_inline_top_level: Some(40),
        ..Default::default()
    }
}

pub fn format_sql(sql: &str) -> Option<String> {
    format_sql_with_options(sql, &default_sqlformat_options())
}

pub fn format_sql_with_casing(
    sql: &str,
    casing: crate::models::enums::KeywordCasing,
) -> Option<String> {
    let mut opts = default_sqlformat_options();
    match casing {
        crate::models::enums::KeywordCasing::Upper => opts.uppercase = Some(true),
        crate::models::enums::KeywordCasing::Lower => opts.uppercase = Some(false),
        crate::models::enums::KeywordCasing::Preserve => opts.uppercase = None,
    }
    format_sql_with_options(sql, &opts)
}

pub fn format_sql_with_options(sql: &str, options: &FormatOptions) -> Option<String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return None;
    }

    let formatted = format_per_statement(trimmed, options);
    let trimmed_formatted = formatted.trim();

    if trimmed_formatted.is_empty() || trimmed_formatted == trimmed {
        None
    } else {
        Some(formatted)
    }
}

/// `sqlformat` atas seluruh dokumen tumbuh lebih cepat dari linear (300
/// statement ~1 detik di debug). Hasilnya sama persis bila tiap statement
/// diformat sendiri lalu digabung dengan `lines_between_queries` newline
/// (yang ditulis formatter sesudah `;`): formatter mereset indentasi di setiap `;`. Pemecahnya memakai
/// aturan komentar yang sama dengan `sqlformat` (`#` selalu komentar baris).
fn format_per_statement(sql: &str, options: &FormatOptions) -> String {
    let separator = "\n".repeat(usize::from(options.lines_between_queries).max(1));
    let mut out = String::with_capacity(sql.len() + sql.len() / 4);
    for seg in crate::connection::sql::split_sql_segments(sql, true) {
        let piece = sql[seg.raw].trim();
        if piece.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(&separator);
        }
        out.push_str(sqlformat::format(piece, &sqlformat::QueryParams::None, options).trim_end());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Format per statement harus identik dengan `sqlformat` atas seluruh teks.
    #[test]
    fn per_statement_formatting_matches_whole_document_formatting() {
        let cases = [
            "select a,b from t where x=1; select * from u join v on u.id=v.uid order by 1 limit 5;",
            "-- c1\nselect 1;\n-- c2; tricky\nselect 'a;b' as x;\n/* block ; */ update t set a=1 where b=2;",
            "with x as (select 1 as a) select * from x; insert into t (a,b) values (1,'x'),(2,'y');",
            "select 1",
            "select 1;;select 2;",
            "create function f() returns int as $$ begin return 1; end $$ language plpgsql; select f();",
            "SELECT u.id, (select count(*) from orders o where o.user_id=u.id) c FROM users u WHERE u.a IN (1,2,3); delete from t where id in (select id from s);",
            "select case when a>1 then 'x' else 'y' end from t group by 1 having count(*)>1; select 2",
            "select 1 # mysql comment; still comment\n; select \"a;b\" from `t;x`;",
        ];
        for options in [default_sqlformat_options(), FormatOptions::default()] {
            for case in cases {
                let whole = sqlformat::format(case.trim(), &sqlformat::QueryParams::None, &options);
                assert_eq!(
                    format_per_statement(case.trim(), &options),
                    whole.trim_end(),
                    "case {case:?}"
                );
            }
        }
    }

    #[test]
    fn test_format_sql_basic() {
        let unformatted = "select a,b from users where a=1 order by b";
        let formatted = format_sql(unformatted).expect("should format");
        assert!(formatted.contains("SELECT"));
        assert!(formatted.contains("FROM"));
        assert!(formatted.contains("WHERE"));
        assert!(formatted.contains("ORDER BY"));
    }

    #[test]
    fn test_format_sql_joins() {
        let sql = "select u.id, o.amount from users u left join orders o on u.id = o.user_id where o.amount > 100";
        let formatted = format_sql(sql).expect("should format");
        assert!(formatted.contains("LEFT JOIN"));
    }

    #[test]
    fn test_format_sql_empty() {
        assert!(format_sql("   ").is_none());
        assert!(format_sql("").is_none());
    }
}
