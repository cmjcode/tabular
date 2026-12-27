//! Registry penjelasan per [`DiagCode`]: id stabil, judul, penjelasan
//! "kenapa salah dan cara memperbaiki", serta contoh salah/benar.
//!
//! Teks di sini tampil ke user (English) di kartu hover, panel Problems,
//! dan `docs/QUERY_DIAGNOSTICS.md` (satu heading `### <id>` per kode, dijaga
//! test `docs_have_an_anchor_for_every_code`). Id bersifat append-only:
//! jangan dinomori ulang setelah rilis karena dipakai di preferensi
//! `disabled_diag_codes` dan tautan "Learn more".

use super::DiagCode;

/// Penjelasan satu jenis diagnostik.
#[derive(Clone, Copy, Debug)]
pub struct Explanation {
    pub code: DiagCode,
    /// Id stabil, mis. `SQL2002`.
    pub id: &'static str,
    /// Judul singkat.
    pub title: &'static str,
    /// Kenapa ini masalah dan cara memperbaikinya (1-3 kalimat).
    pub explanation: &'static str,
    /// Contoh `(salah, benar)`.
    pub example: Option<(&'static str, &'static str)>,
}

/// Halaman dokumentasi yang memuat anchor per kode.
pub const DIAG_DOCS_URL: &str =
    "https://github.com/tabular-id/tabular/blob/main/docs/QUERY_DIAGNOSTICS.md";

const EXPLANATIONS: &[Explanation] = &[
    Explanation {
        code: DiagCode::UnknownVariable,
        id: "SQL2011",
        title: "Unknown variable in the active environment",
        explanation: "The query uses {{name}}, but the active project environment has no variable with that name (secret variables are never available to SQL). The query is not run until the variable exists or the text is changed.",
        example: Some(("SELECT * FROM {{tabel}}", "SELECT * FROM {{table}}")),
    },
    // ---- Sintaks (SQL1xxx) -------------------------------------------------
    Explanation {
        code: DiagCode::UnterminatedString,
        id: "SQL1001",
        title: "Unterminated string literal",
        explanation: "A string starts with a quote but never ends. Everything after the opening quote is read as text, so the rest of the statement is lost. Add the closing quote; to write a quote inside a string, double it.",
        example: Some(("WHERE name = 'O'Brien'", "WHERE name = 'O''Brien'")),
    },
    Explanation {
        code: DiagCode::UnterminatedIdentifier,
        id: "SQL1002",
        title: "Unterminated quoted name",
        explanation: "A quoted table or column name is opened with \" or [ but never closed. The database cannot tell where the name ends. Add the matching closing quote or bracket.",
        example: Some((
            "SELECT \"user name FROM users",
            "SELECT \"user name\" FROM users",
        )),
    },
    Explanation {
        code: DiagCode::UnterminatedComment,
        id: "SQL1003",
        title: "Unterminated block comment",
        explanation: "A /* comment has no matching */, so everything that follows is treated as a comment and nothing runs. Close the comment, or use -- for a one-line comment.",
        example: Some(("/* todo SELECT 1", "/* todo */ SELECT 1")),
    },
    Explanation {
        code: DiagCode::UnbalancedParen,
        id: "SQL1004",
        title: "Unbalanced parentheses",
        explanation: "Every opening parenthesis needs a closing one and vice versa. Count the parentheses around function calls, IN lists and subqueries.",
        example: Some(("SELECT COUNT(id FROM t", "SELECT COUNT(id) FROM t")),
    },
    Explanation {
        code: DiagCode::StrayComma,
        id: "SQL1005",
        title: "Misplaced comma",
        explanation: "A comma separates items in a list, so it cannot appear before a keyword, before a closing parenthesis or twice in a row. Remove the extra comma or add the missing item.",
        example: Some(("SELECT a, b, FROM t", "SELECT a, b FROM t")),
    },
    Explanation {
        code: DiagCode::UnknownStatement,
        id: "SQL1006",
        title: "Unknown statement",
        explanation: "A statement must begin with a keyword such as SELECT, INSERT, UPDATE or CREATE. This word is not one the database knows, usually because of a typo.",
        example: Some(("SELEC id FROM users", "SELECT id FROM users")),
    },
    Explanation {
        code: DiagCode::KeywordTypo,
        id: "SQL1007",
        title: "Misspelled keyword",
        explanation: "This word is not a table or column Tabular knows and is one letter away from a clause keyword, so the database will most likely report a syntax error. Replace it with the keyword it resembles.",
        example: Some(("SELECT id FORM users", "SELECT id FROM users")),
    },
    Explanation {
        code: DiagCode::SyntaxError,
        id: "SQL1008",
        title: "Syntax error",
        explanation: "Tabular's local SQL parser could not read the statement at this point. The message says what it expected. Dialect features the parser does not know can trigger this; the server check removes the mark when the server accepts the statement.",
        example: Some(("SELECT a FROM t WHERE", "SELECT a FROM t WHERE a > 0")),
    },
    // ---- Skema (SQL2xxx) ---------------------------------------------------
    Explanation {
        code: DiagCode::UnknownTable,
        id: "SQL2001",
        title: "Table or view does not exist",
        explanation: "No table or view with this name is in the cached schema of the current database. Check the spelling, or refresh the connection if the table was created recently.",
        example: Some(("SELECT * FROM custmers", "SELECT * FROM customers")),
    },
    Explanation {
        code: DiagCode::UnknownColumn,
        id: "SQL2002",
        title: "Column does not exist",
        explanation: "None of the tables in the FROM clause has a column with this name. The closest existing name is offered as a fix. If the column was added recently, refresh the connection.",
        example: Some(("SELECT nmae FROM users", "SELECT name FROM users")),
    },
    Explanation {
        code: DiagCode::UnknownQualifier,
        id: "SQL2003",
        title: "Unknown table or alias",
        explanation: "The part before the dot must be a table or alias listed in the FROM clause of this query. Add the table to FROM, or use one of the names already in scope.",
        example: Some(("SELECT x.id FROM users u", "SELECT u.id FROM users u")),
    },
    Explanation {
        code: DiagCode::AliasRequired,
        id: "SQL2004",
        title: "Table has an alias in this query",
        explanation: "Once a table gets an alias, the original name is no longer valid as a qualifier in that query. Use the alias instead.",
        example: Some(("SELECT users.id FROM users u", "SELECT u.id FROM users u")),
    },
    Explanation {
        code: DiagCode::AmbiguousColumn,
        id: "SQL2005",
        title: "Ambiguous column",
        explanation: "Two or more tables in the FROM clause have a column with this name, so the database cannot decide which one you mean. Qualify it with the table name or alias.",
        example: Some((
            "SELECT id FROM users u JOIN orders o ON o.user_id = u.id",
            "SELECT u.id FROM users u JOIN orders o ON o.user_id = u.id",
        )),
    },
    Explanation {
        code: DiagCode::IdentifierCase,
        id: "SQL2006",
        title: "Wrong letter case for a quoted name",
        explanation: "PostgreSQL folds unquoted names to lower case, so a table or column created with double quotes and capital letters can only be reached by quoting it with the exact same case.",
        example: Some((
            "SELECT username FROM accounts",
            "SELECT \"userName\" FROM \"Accounts\"",
        )),
    },
    Explanation {
        code: DiagCode::ValueCountMismatch,
        id: "SQL2007",
        title: "Column and value counts differ",
        explanation: "INSERT assigns values to columns by position, so the number of values must equal the number of columns listed (or all columns of the table when no list is given).",
        example: Some((
            "INSERT INTO t (a, b) VALUES (1)",
            "INSERT INTO t (a, b) VALUES (1, 2)",
        )),
    },
    Explanation {
        code: DiagCode::DuplicateColumn,
        id: "SQL2008",
        title: "Column listed twice",
        explanation: "A column can only be assigned once in an INSERT column list. Remove the duplicate.",
        example: Some((
            "INSERT INTO t (id, id) VALUES (1, 2)",
            "INSERT INTO t (id, name) VALUES (1, 'x')",
        )),
    },
    Explanation {
        code: DiagCode::SetOpColumnCount,
        id: "SQL2009",
        title: "UNION branches have different column counts",
        explanation: "UNION, INTERSECT and EXCEPT combine rows position by position, so every branch must return the same number of columns. Add or remove columns so the branches match.",
        example: Some((
            "SELECT a, b FROM t UNION SELECT a FROM u",
            "SELECT a, b FROM t UNION SELECT a, NULL FROM u",
        )),
    },
    Explanation {
        code: DiagCode::StringAsIdentifier,
        id: "SQL2010",
        title: "String used as a name",
        explanation: "Single quotes make a string value, not a table or column name. Use double quotes (or backticks in MySQL, brackets in SQL Server) to quote a name.",
        example: Some(("SELECT 'name' FROM users", "SELECT \"name\" FROM users")),
    },
    // ---- Server (SQL3xxx) --------------------------------------------------
    Explanation {
        code: DiagCode::Server,
        id: "SQL3001",
        title: "Rejected by the server",
        explanation: "The server prepared this statement without running it and reported an error. The message is the server's own; it knows about types, functions, permissions and GROUP BY rules that Tabular does not check locally.",
        example: None,
    },
    Explanation {
        code: DiagCode::Execution,
        id: "SQL3002",
        title: "Error from the last run",
        explanation: "The last time this query ran, the server failed at this position. The mark disappears when the text here changes or the query runs successfully.",
        example: None,
    },
    // ---- Lint gaya dan performa (SQL4xxx) ----------------------------------
    Explanation {
        code: DiagCode::SelectStar,
        id: "SQL4001",
        title: "SELECT * returns every column",
        explanation: "Selecting every column moves more data than needed, prevents index-only scans and breaks code that depends on column order when the table changes. List the columns you need.",
        example: Some((
            "SELECT * FROM orders",
            "SELECT id, total, created_at FROM orders",
        )),
    },
    Explanation {
        code: DiagCode::DeleteWithoutWhere,
        id: "SQL4002",
        title: "DELETE without WHERE removes every row",
        explanation: "Without a WHERE clause this statement deletes the whole table. If that is intended, consider TRUNCATE or run it inside a transaction so it can be rolled back.",
        example: Some((
            "DELETE FROM sessions",
            "DELETE FROM sessions WHERE expires_at < NOW()",
        )),
    },
    Explanation {
        code: DiagCode::UpdateWithoutWhere,
        id: "SQL4003",
        title: "UPDATE without WHERE changes every row",
        explanation: "Without a WHERE clause every row of the table is updated. Add a condition that selects only the rows you mean, or run inside a transaction so you can check the row count first.",
        example: Some((
            "UPDATE users SET active = 0",
            "UPDATE users SET active = 0 WHERE last_login < '2024-01-01'",
        )),
    },
    Explanation {
        code: DiagCode::DropWithoutIfExists,
        id: "SQL4004",
        title: "DROP without IF EXISTS",
        explanation: "DROP fails with an error when the object is already gone, which stops scripts that are meant to be re-runnable. IF EXISTS makes the statement succeed either way.",
        example: Some(("DROP TABLE tmp_import", "DROP TABLE IF EXISTS tmp_import")),
    },
    Explanation {
        code: DiagCode::JoinWithoutIndex,
        id: "SQL4005",
        title: "Join column has no index",
        explanation: "The column used in this join condition is not indexed, so the database has to scan the whole table for every join. An index on the join column lets it look rows up directly.",
        example: Some((
            "JOIN orders o ON o.user_id = u.id   -- no index on orders.user_id",
            "CREATE INDEX idx_orders_user_id ON orders (user_id);",
        )),
    },
    Explanation {
        code: DiagCode::FilterWithoutIndex,
        id: "SQL4006",
        title: "Filter or GROUP BY column has no index",
        explanation: "The column used to filter or group rows is not indexed, so the database reads every row to find matches. On large tables an index on these columns makes the query much faster.",
        example: Some((
            "WHERE email = 'a@b.c'   -- no index on email",
            "CREATE INDEX idx_users_email ON users (email);",
        )),
    },
    Explanation {
        code: DiagCode::IndexDefeated,
        id: "SQL4007",
        title: "Index cannot be used here",
        explanation: "The column is indexed, but wrapping it in a function, casting it or using a leading wildcard in LIKE hides the value from the index, so the database scans the table anyway. Rewrite the condition so the bare column is compared.",
        example: Some((
            "WHERE LOWER(email) = 'a@b.c'",
            "WHERE email = 'a@b.c'   -- or create an index on LOWER(email)",
        )),
    },
    Explanation {
        code: DiagCode::JoinWithoutCondition,
        id: "SQL4008",
        title: "JOIN without a condition",
        explanation: "A JOIN with no ON or USING clause combines every row of one table with every row of the other (a cross product). Add the join condition, or write CROSS JOIN if that is intended.",
        example: Some((
            "FROM users u JOIN orders o",
            "FROM users u JOIN orders o ON o.user_id = u.id",
        )),
    },
    // ---- MongoDB (MDB5xxx) -------------------------------------------------
    Explanation {
        code: DiagCode::InvalidJson,
        id: "MDB5001",
        title: "Invalid JSON",
        explanation: "The query must be a JSON document. The message points at the first character the parser could not read; common causes are a missing comma, a trailing comma or unquoted keys.",
        example: Some((
            "{\"collection\": \"users\" \"filter\": {}}",
            "{\"collection\": \"users\", \"filter\": {}}",
        )),
    },
    Explanation {
        code: DiagCode::InvalidQuery,
        id: "MDB5002",
        title: "Unknown query field",
        explanation: "A MongoDB command is JSON: collection plus filter, projection, sort, skip and limit (find) or pipeline (aggregate), or an op such as count, distinct, insertOne, updateMany or deleteOne. The runner refuses an unknown field or a value of the wrong shape, such as an update without $ operators.",
        example: Some((
            "{\"collection\": \"users\", \"where\": {}}",
            "{\"collection\": \"users\", \"filter\": {}}",
        )),
    },
    Explanation {
        code: DiagCode::UnknownOperator,
        id: "MDB5003",
        title: "Unknown operator",
        explanation: "Keys that start with $ are MongoDB operators, and this one does not exist. MongoDB rejects unknown operators. Check the spelling against the suggested operator.",
        example: Some(("{\"age\": {\"$gtee\": 18}}", "{\"age\": {\"$gte\": 18}}")),
    },
    Explanation {
        code: DiagCode::UnknownCollection,
        id: "MDB5004",
        title: "Collection does not exist",
        explanation: "No collection with this name is in the cached list for the current database. MongoDB would return no documents rather than an error, so the typo would go unnoticed. Check the spelling or refresh the connection.",
        example: None,
    },
    // ---- Redis (RDS6xxx) ---------------------------------------------------
    Explanation {
        code: DiagCode::UnknownCommand,
        id: "RDS6001",
        title: "Unknown Redis command",
        explanation: "Redis does not have a command with this name. Commands are not case sensitive, but every letter must match. The closest known command is suggested.",
        example: Some(("GTE user:1", "GET user:1")),
    },
    Explanation {
        code: DiagCode::UnsupportedCommand,
        id: "RDS6002",
        title: "Command not run by the editor",
        explanation: "This is a real Redis command, but the query editor does not run it because it would hold the connection open forever. Subscriptions (SUBSCRIBE, PSUBSCRIBE, SSUBSCRIBE, MONITOR) belong in Database > Redis Pub/Sub Monitor. Blocking commands such as BLPOP, BRPOP or XREAD BLOCK need a timeout greater than 0.",
        example: Some(("BLPOP jobs 0", "BLPOP jobs 5")),
    },
    Explanation {
        code: DiagCode::WrongArgCount,
        id: "RDS6003",
        title: "Wrong number of arguments",
        explanation: "Each Redis command takes a fixed shape of arguments. The hint shows the expected usage; compare it with what you typed.",
        example: Some(("GET a b", "GET a")),
    },
    Explanation {
        code: DiagCode::UnclosedQuote,
        id: "RDS6004",
        title: "Unclosed quote",
        explanation: "Redis arguments follow redis-cli quoting: a value with spaces goes in double or single quotes. This line opens a quote and never closes it, so the editor cannot tell where the argument ends. Inside double quotes write \\\" for a quote; inside single quotes write '' for an apostrophe.",
        example: Some(("SET greeting \"hello world", "SET greeting \"hello world\"")),
    },
];

impl DiagCode {
    /// Semua varian; dijaga oleh [`Self::ensure_listed`] agar varian baru
    /// tidak terlewat dari registry.
    pub const ALL: &'static [DiagCode] = &[
        DiagCode::UnterminatedString,
        DiagCode::UnterminatedIdentifier,
        DiagCode::UnterminatedComment,
        DiagCode::UnbalancedParen,
        DiagCode::StrayComma,
        DiagCode::UnknownStatement,
        DiagCode::KeywordTypo,
        DiagCode::SyntaxError,
        DiagCode::UnknownTable,
        DiagCode::UnknownColumn,
        DiagCode::UnknownQualifier,
        DiagCode::AliasRequired,
        DiagCode::AmbiguousColumn,
        DiagCode::IdentifierCase,
        DiagCode::ValueCountMismatch,
        DiagCode::DuplicateColumn,
        DiagCode::SetOpColumnCount,
        DiagCode::StringAsIdentifier,
        DiagCode::Server,
        DiagCode::Execution,
        DiagCode::SelectStar,
        DiagCode::DeleteWithoutWhere,
        DiagCode::UpdateWithoutWhere,
        DiagCode::DropWithoutIfExists,
        DiagCode::JoinWithoutIndex,
        DiagCode::FilterWithoutIndex,
        DiagCode::IndexDefeated,
        DiagCode::JoinWithoutCondition,
        DiagCode::InvalidJson,
        DiagCode::InvalidQuery,
        DiagCode::UnknownOperator,
        DiagCode::UnknownCollection,
        DiagCode::UnknownCommand,
        DiagCode::UnsupportedCommand,
        DiagCode::WrongArgCount,
        DiagCode::UnknownVariable,
        DiagCode::UnclosedQuote,
    ];

    /// `match` lengkap: menambah varian tanpa menambahkannya ke [`Self::ALL`]
    /// gagal kompilasi di sini (dan test memastikan isi `ALL` cocok).
    #[allow(dead_code)]
    const fn ensure_listed(self) -> usize {
        match self {
            DiagCode::UnterminatedString => 0,
            DiagCode::UnterminatedIdentifier => 1,
            DiagCode::UnterminatedComment => 2,
            DiagCode::UnbalancedParen => 3,
            DiagCode::StrayComma => 4,
            DiagCode::UnknownStatement => 5,
            DiagCode::KeywordTypo => 6,
            DiagCode::SyntaxError => 7,
            DiagCode::UnknownTable => 8,
            DiagCode::UnknownColumn => 9,
            DiagCode::UnknownQualifier => 10,
            DiagCode::AliasRequired => 11,
            DiagCode::AmbiguousColumn => 12,
            DiagCode::IdentifierCase => 13,
            DiagCode::ValueCountMismatch => 14,
            DiagCode::DuplicateColumn => 15,
            DiagCode::SetOpColumnCount => 16,
            DiagCode::StringAsIdentifier => 17,
            DiagCode::Server => 18,
            DiagCode::Execution => 19,
            DiagCode::SelectStar => 20,
            DiagCode::DeleteWithoutWhere => 21,
            DiagCode::UpdateWithoutWhere => 22,
            DiagCode::DropWithoutIfExists => 23,
            DiagCode::JoinWithoutIndex => 24,
            DiagCode::FilterWithoutIndex => 25,
            DiagCode::IndexDefeated => 26,
            DiagCode::JoinWithoutCondition => 27,
            DiagCode::InvalidJson => 28,
            DiagCode::InvalidQuery => 29,
            DiagCode::UnknownOperator => 30,
            DiagCode::UnknownCollection => 31,
            DiagCode::UnknownCommand => 32,
            DiagCode::UnsupportedCommand => 33,
            DiagCode::WrongArgCount => 34,
            DiagCode::UnknownVariable => 35,
            DiagCode::UnclosedQuote => 36,
        }
    }

    /// Penjelasan kode ini. Registry dijaga lengkap oleh test, jadi
    /// kegagalan di sini adalah bug pemrograman.
    pub fn info(self) -> &'static Explanation {
        EXPLANATIONS
            .iter()
            .find(|e| e.code == self)
            .unwrap_or_else(|| panic!("[DIAG] no explanation registered for {self:?}"))
    }

    /// Id stabil, mis. `SQL2002`.
    pub fn id(self) -> &'static str {
        self.info().id
    }

    pub fn title(self) -> &'static str {
        self.info().title
    }

    pub fn explanation(self) -> &'static str {
        self.info().explanation
    }

    pub fn example(self) -> Option<(&'static str, &'static str)> {
        self.info().example
    }

    /// Anchor GitHub untuk heading `### <id>` di dokumentasi.
    pub fn help_anchor(self) -> String {
        self.id().to_ascii_lowercase()
    }

    pub fn help_url(self) -> String {
        format!("{DIAG_DOCS_URL}#{}", self.help_anchor())
    }

    /// Lint gaya/performa (bukan kesalahan): boleh disembunyikan per aturan.
    pub fn is_lint(self) -> bool {
        self.id().starts_with("SQL4")
    }

    /// Label tombol quick fix untuk satu saran mentah (`""` = hapus teks).
    pub fn fix_label(self, suggestion: &str) -> String {
        if suggestion.is_empty() {
            return "Remove it".to_string();
        }
        match self {
            DiagCode::UnknownColumn
            | DiagCode::UnknownTable
            | DiagCode::UnknownQualifier
            | DiagCode::KeywordTypo
            | DiagCode::UnknownStatement
            | DiagCode::UnknownOperator
            | DiagCode::UnknownCommand
            | DiagCode::UnknownCollection => format!("Replace with {suggestion}"),
            DiagCode::IdentifierCase => format!("Use {suggestion}"),
            DiagCode::AliasRequired => format!("Use alias {suggestion}"),
            DiagCode::AmbiguousColumn => format!("Qualify as {suggestion}"),
            DiagCode::DropWithoutIfExists => format!("Change to {suggestion}"),
            DiagCode::SelectStar => "Expand * to the column list".to_string(),
            _ => format!("Use {suggestion}"),
        }
    }
}

/// Kode dari id-nya (`SQL2002`), tidak peka huruf besar.
pub fn find_by_id(id: &str) -> Option<DiagCode> {
    let id = id.trim();
    EXPLANATIONS
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(id))
        .map(|e| e.code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_code_has_exactly_one_explanation() {
        for code in DiagCode::ALL {
            let n = EXPLANATIONS.iter().filter(|e| e.code == *code).count();
            assert_eq!(n, 1, "{code:?} has {n} explanations");
        }
        assert_eq!(EXPLANATIONS.len(), DiagCode::ALL.len());
    }

    #[test]
    fn all_matches_the_exhaustive_match() {
        for (i, code) in DiagCode::ALL.iter().enumerate() {
            assert_eq!(code.ensure_listed(), i, "{code:?} is out of order in ALL");
        }
    }

    #[test]
    fn ids_are_unique_and_well_formed() {
        let mut seen = HashSet::new();
        for e in EXPLANATIONS {
            assert!(seen.insert(e.id), "duplicate id {}", e.id);
            let (prefix, digits) = e.id.split_at(3);
            assert!(matches!(prefix, "SQL" | "MDB" | "RDS"), "{}", e.id);
            assert_eq!(digits.len(), 4, "{}", e.id);
            assert!(digits.chars().all(|c| c.is_ascii_digit()), "{}", e.id);
            assert_eq!(find_by_id(&e.id.to_ascii_lowercase()), Some(e.code));
        }
    }

    #[test]
    fn explanations_are_short_sentences() {
        for e in EXPLANATIONS {
            assert!(!e.title.is_empty() && !e.title.ends_with('.'), "{}", e.id);
            assert!(
                e.explanation.ends_with('.'),
                "{} must end with a period",
                e.id
            );
            assert!(e.explanation.len() <= 400, "{} is too long", e.id);
            if let Some((wrong, right)) = e.example {
                assert_ne!(wrong, right, "{}: contoh salah dan benar identik", e.id);
            }
        }
    }

    #[test]
    fn docs_have_an_anchor_for_every_code() {
        let docs = include_str!("../../../../docs/QUERY_DIAGNOSTICS.md");
        for e in EXPLANATIONS {
            let heading = format!("\n### {}\n", e.id);
            assert!(
                docs.contains(&heading),
                "docs/QUERY_DIAGNOSTICS.md has no heading for {}",
                e.id
            );
        }
    }

    #[test]
    fn lint_codes_are_the_sql4_band() {
        assert!(DiagCode::SelectStar.is_lint());
        assert!(!DiagCode::UnknownColumn.is_lint());
        assert_eq!(DiagCode::UnknownColumn.fix_label(""), "Remove it");
        assert_eq!(
            DiagCode::UnknownColumn.fix_label("name"),
            "Replace with name"
        );
        assert_eq!(DiagCode::AliasRequired.fix_label("u"), "Use alias u");
        assert!(DiagCode::UnknownColumn.help_url().ends_with("#sql2002"));
    }
}
