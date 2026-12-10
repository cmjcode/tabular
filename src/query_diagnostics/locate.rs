//! Petakan pesan error server ke rentang teks statement.
//!
//! Server memberi lokasi dengan cara berbeda: PostgreSQL offset karakter,
//! MySQL `near '...' at line N`, MsSQL `line: N` dan nama objek dalam kutip,
//! SQLite hanya nama (`no such column: u.x`, `near "FORM": syntax error`).
//! Semua bentuk itu diubah menjadi rentang token di dalam statement.

use std::ops::Range;

use crate::autocomplete::lexer::{Dialect, TokKind, Token, tokenize};

/// Lokasi yang diketahui dari server, relatif terhadap statement.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerPosition {
    /// Offset karakter (0-based) di statement.
    pub char_offset: Option<usize>,
    /// Nomor baris (1-based) di statement.
    pub line: Option<usize>,
}

/// Nomor baris dari pesan MsSQL (`... (line: 3)` atau `line: 3]`).
pub fn mssql_error_line(message: &str) -> Option<usize> {
    let idx = message.rfind("line: ")?;
    message[idx + "line: ".len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

/// Nama yang disebut pesan error, urut dari yang paling spesifik.
pub fn names_in_message(message: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let s = s.trim().trim_end_matches(['.', ',', ';']);
        if !s.is_empty() && s.len() <= 256 && !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    };
    // SQLite: `no such column: u.x`, `no such table: t`, `ambiguous column name: id`
    for marker in [
        "no such column: ",
        "no such table: ",
        "ambiguous column name: ",
        "no such function: ",
        "has no column named ",
    ] {
        if let Some(idx) = message.find(marker) {
            let rest = &message[idx + marker.len()..];
            push(
                rest.split(|c: char| c.is_whitespace() || c == ',' || c == '(')
                    .next()
                    .unwrap_or(""),
            );
        }
    }
    // Teks dalam kutip: 'x', "x", `x`
    for q in ['\'', '"', '`'] {
        let mut rest = message;
        while let Some(a) = rest.find(q) {
            let after = &rest[a + 1..];
            let Some(b) = after.find(q) else {
                break;
            };
            push(&after[..b]);
            rest = &after[b + 1..];
        }
    }
    out
}

fn is_name(t: &Token) -> bool {
    matches!(t.kind, TokKind::Word | TokKind::QuotedIdent)
}

/// Rentang di `stmt` untuk error ini, atau `None` bila tidak bisa ditentukan.
pub fn locate(
    stmt: &str,
    message: &str,
    pos: &ServerPosition,
    dialect: Dialect,
) -> Option<Range<usize>> {
    let toks: Vec<Token> = tokenize(stmt, dialect)
        .into_iter()
        .filter(|t| t.kind != TokKind::Comment)
        .collect();
    if toks.is_empty() {
        return None;
    }
    if let Some(offset) = pos.char_offset {
        let byte = stmt
            .char_indices()
            .nth(offset)
            .map_or(stmt.len(), |(b, _)| b);
        return toks
            .iter()
            .find(|t| t.end > byte)
            .or(toks.last())
            .map(|t| t.start..t.end);
    }
    let line_range = pos.line.and_then(|line| line_bounds(stmt, line));
    let in_line = |t: &Token| {
        line_range
            .as_ref()
            .is_none_or(|r| t.start >= r.start && t.start < r.end)
    };

    // MySQL: `near 'FORM users' at line 1` → awal teks itu.
    if let Some(near) = mysql_near(message) {
        if near.is_empty() {
            return toks.last().map(|t| t.start..t.end);
        }
        let start = match &line_range {
            Some(r) => stmt[r.start..].find(&near).map(|p| r.start + p),
            None => stmt.find(&near),
        }
        .or_else(|| stmt.find(&near));
        if let Some(start) = start {
            return toks.iter().find(|t| t.end > start).map(|t| t.start..t.end);
        }
    }
    // SQLite `incomplete input` / PostgreSQL `at end of input`.
    let lower = message.to_ascii_lowercase();
    if lower.contains("incomplete input") || lower.contains("end of input") {
        return toks.last().map(|t| t.start..t.end);
    }
    for name in names_in_message(message) {
        let parts: Vec<&str> = name.split('.').collect();
        let last = parts.last().copied().unwrap_or(&name);
        // Rantai lengkap dulu (`u.x`), lalu segmen terakhirnya.
        for (i, t) in toks.iter().enumerate() {
            if !is_name(t) || !in_line(t) {
                continue;
            }
            if parts.len() >= 2 && t.text.eq_ignore_ascii_case(parts[parts.len() - 2]) {
                if toks.get(i + 1).is_some_and(|d| d.kind == TokKind::Dot)
                    && toks
                        .get(i + 2)
                        .is_some_and(|c| c.text.eq_ignore_ascii_case(last))
                {
                    return Some(toks[i + 2].start..toks[i + 2].end);
                }
            }
        }
        let hit = toks
            .iter()
            .filter(|t| in_line(t))
            .find(|t| (is_name(t) || t.kind == TokKind::Op) && t.text.eq_ignore_ascii_case(last))
            .or_else(|| {
                toks.iter()
                    .find(|t| is_name(t) && t.text.eq_ignore_ascii_case(last))
            });
        if let Some(t) = hit {
            return Some(t.start..t.end);
        }
    }
    // Hanya baris yang diketahui: tandai isi baris itu.
    if let Some(r) = line_range {
        let slice = &stmt[r.clone()];
        let lead = slice.len() - slice.trim_start().len();
        let trail = slice.len() - slice.trim_end().len();
        if lead + trail < slice.len() {
            return Some(r.start + lead..r.end - trail);
        }
    }
    None
}

fn line_bounds(stmt: &str, line: usize) -> Option<Range<usize>> {
    let mut offset = 0;
    for (i, piece) in stmt.split_inclusive('\n').enumerate() {
        if i + 1 == line {
            return Some(offset..offset + piece.trim_end_matches('\n').len());
        }
        offset += piece.len();
    }
    None
}

/// Teks setelah `near '` pada pesan MySQL/MariaDB (tanpa kutip penutup).
fn mysql_near(message: &str) -> Option<String> {
    let idx = message.find("near '")?;
    let rest = &message[idx + "near '".len()..];
    // Kutip penutup adalah yang diikuti " at line" (isi bisa memuat kutip).
    let end = rest.rfind("' at line").or_else(|| rest.rfind('\''))?;
    let near = &rest[..end];
    // MySQL memotong teks panjang; cukup awalnya untuk dicari.
    Some(
        near.chars()
            .take(40)
            .collect::<String>()
            .trim_end()
            .to_string(),
    )
}

/// Ubah nomor baris di pesan server (`at line N` MySQL/MariaDB, relatif
/// terhadap statement yang dikirim) menjadi nomor baris editor.
/// `first_line` adalah baris editor (1-based) tempat statement dimulai.
pub fn rebase_line_numbers(message: &str, first_line: usize) -> String {
    const MARK: &str = " at line ";
    if first_line <= 1 {
        return message.to_string();
    }
    let mut out = String::with_capacity(message.len() + 4);
    let mut rest = message;
    while let Some(idx) = rest.find(MARK) {
        let after = &rest[idx + MARK.len()..];
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        out.push_str(&rest[..idx + MARK.len()]);
        match digits.parse::<usize>() {
            Ok(n) if n > 0 => out.push_str(&(n + first_line - 1).to_string()),
            _ => out.push_str(&digits),
        }
        rest = &after[digits.len()..];
    }
    out.push_str(rest);
    out
}

/// Bersihkan prefiks driver dari pesan server untuk tooltip.
pub fn tidy_server_message(message: &str) -> String {
    split_server_code(message).1
}

/// Pisahkan kode error asli server dari pesannya: `(kode berlabel, pesan
/// bersih)`. Kode yang dikenali: MySQL `1054 (42S22): ...` dan MsSQL
/// `server error 207 (severity 16, state 1): ...`. PostgreSQL dan SQLite
/// tidak menyertakan kodenya di teks pesan; `validate.rs` mengambilnya dari
/// error driver.
pub fn split_server_code(message: &str) -> (Option<String>, String) {
    let mut m = message.trim();
    for prefix in [
        "Query error: ",
        "PostgreSQL error: ",
        "error returned from database: ",
        "Error: ",
    ] {
        if let Some(rest) = m.strip_prefix(prefix) {
            m = rest.trim_start();
        }
    }
    let mut code: Option<String> = None;
    // MsSQL: `server error 207 (severity 16, state 1): Invalid column name 'x'. (line: 2)`
    let m = if let Some(rest) = m.strip_prefix("server error ") {
        match rest.split_once("): ") {
            Some((head, msg)) => {
                let number: String = head.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !number.is_empty() {
                    code = Some(format!("SQL Server error {number}"));
                }
                msg
            }
            None => m,
        }
    } else {
        m
    };
    // Lokasi MsSQL di akhir pesan tidak berguna di tooltip.
    let m = match m.rfind(" (line: ").or_else(|| m.rfind(" [line: ")) {
        Some(i) => &m[..i],
        None => m,
    };
    // MySQL: `1054 (42S22): Unknown column ...`
    let m = match m.split_once("): ") {
        Some((head, rest))
            if head.len() <= 16 && head.chars().next().is_some_and(|c| c.is_ascii_digit()) =>
        {
            let (number, state) = head.split_once(" (").unwrap_or((head, ""));
            code = Some(if state.is_empty() {
                format!("MySQL error {number}")
            } else {
                format!("MySQL error {number} ({state})")
            });
            rest
        }
        _ => m,
    };
    (code, m.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(stmt: &str, msg: &str, pos: ServerPosition, d: Dialect) -> Option<String> {
        locate(stmt, msg, &pos, d).map(|r| stmt[r].to_string())
    }

    #[test]
    fn postgres_offset_points_at_the_token() {
        let stmt = "SELECT nmae FROM users";
        let pos = ServerPosition {
            char_offset: Some(7),
            line: None,
        };
        assert_eq!(
            at(
                stmt,
                "column \"nmae\" does not exist",
                pos,
                Dialect::Postgres
            )
            .as_deref(),
            Some("nmae")
        );
    }

    #[test]
    fn mysql_line_is_rebased_to_editor_line() {
        let msg = "You have an error in your SQL syntax; check the manual that corresponds \
                   to your MySQL server version for the right syntax to use near '' at line 8";
        assert!(rebase_line_numbers(msg, 28).ends_with("near '' at line 35"));
        assert_eq!(rebase_line_numbers(msg, 1), msg);
        assert_eq!(
            rebase_line_numbers("near 'x' at line 2; also at line 3", 10),
            "near 'x' at line 11; also at line 12"
        );
        assert_eq!(rebase_line_numbers("at line ", 5), "at line ");
    }

    #[test]
    fn mysql_near_text_is_found() {
        let stmt = "SELECT *\nFORM users";
        let msg =
            "You have an error in your SQL syntax; check the manual near 'FORM users' at line 2";
        let pos = ServerPosition {
            char_offset: None,
            line: Some(2),
        };
        assert_eq!(at(stmt, msg, pos, Dialect::MySql).as_deref(), Some("FORM"));
        let msg = "1054 (42S22): Unknown column 'u.nmae' in 'field list'";
        assert_eq!(
            at(
                "SELECT u.nmae FROM users u",
                msg,
                ServerPosition::default(),
                Dialect::MySql
            )
            .as_deref(),
            Some("nmae")
        );
    }

    #[test]
    fn sqlite_and_mssql_names_are_found() {
        assert_eq!(
            at(
                "SELECT x FROM t",
                "no such column: x",
                ServerPosition::default(),
                Dialect::Sqlite
            )
            .as_deref(),
            Some("x")
        );
        assert_eq!(
            at(
                "SELECT * FORM t",
                "near \"FORM\": syntax error",
                ServerPosition::default(),
                Dialect::Sqlite
            )
            .as_deref(),
            Some("FORM")
        );
        let msg = "server error 207 (severity 16, state 1): Invalid column name 'nmae'. (line: 2)";
        assert_eq!(mssql_error_line(msg), Some(2));
        let pos = ServerPosition {
            char_offset: None,
            line: mssql_error_line(msg),
        };
        assert_eq!(
            at("SELECT id\n, nmae FROM t", msg, pos, Dialect::MsSql).as_deref(),
            Some("nmae")
        );
        assert_eq!(tidy_server_message(msg), "Invalid column name 'nmae'.");
    }

    #[test]
    fn server_codes_are_split_from_the_message() {
        let (code, msg) = split_server_code(
            "server error 207 (severity 16, state 1): Invalid column name 'nmae'. (line: 2)",
        );
        assert_eq!(code.as_deref(), Some("SQL Server error 207"));
        assert_eq!(msg, "Invalid column name 'nmae'.");
        let (code, msg) =
            split_server_code("Query error: 1054 (42S22): Unknown column 'x' in 'field list'");
        assert_eq!(code.as_deref(), Some("MySQL error 1054 (42S22)"));
        assert_eq!(msg, "Unknown column 'x' in 'field list'");
        let (code, msg) = split_server_code("column \"x\" does not exist");
        assert_eq!(code, None);
        assert_eq!(msg, "column \"x\" does not exist");
    }

    #[test]
    fn line_only_marks_the_line() {
        let pos = ServerPosition {
            char_offset: None,
            line: Some(2),
        };
        assert_eq!(
            at(
                "SELECT 1\n  WHERE x\n",
                "Incorrect syntax.",
                pos,
                Dialect::MsSql
            )
            .as_deref(),
            Some("WHERE x")
        );
    }
}
