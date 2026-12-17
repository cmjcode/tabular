use crate::models;
use log::debug;

/// Render an `ObjectName` back to a plain "db.table" string, ignoring any
/// quote style (backtick/double-quote/bracket) the parser recorded for each
/// identifier part. `ObjectName`'s own `Display` impl re-adds the original
/// quote characters, which caused table names like `` `branches` `` (quoted
/// in the user's query) to be inferred WITH the backticks still attached —
/// downstream code that quotes the identifier again (e.g. building
/// `` ALTER TABLE `{table}` ADD COLUMN ... `` ) then produced a doubled
/// backtick and a MySQL syntax error.
fn object_name_plain(name: &sqlparser::ast::ObjectName) -> String {
    name.0
        .iter()
        .map(|part| match part.as_ident() {
            Some(ident) => ident.value.clone(),
            None => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// Infer column origins (which table each column belongs to) from a SQL SELECT query.
pub(crate) fn infer_column_origins(query: &str) -> (Option<Vec<Option<String>>>, Vec<String>) {
    let dialect = sqlparser::dialect::MySqlDialect {};
    let ast = match sqlparser::parser::Parser::parse_sql(&dialect, query) {
        Ok(a) => a,
        Err(_) => return (None, Vec::new()),
    };

    let query_body = if let Some(sqlparser::ast::Statement::Query(q)) = ast.first() {
        &q.body
    } else {
        return (None, Vec::new());
    };

    if let sqlparser::ast::SetExpr::Select(select) = &**query_body {
        // 1. Build map of alias/table -> real_table_name
        let mut table_map: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        let mut primary_table: Option<String> = None;
        let mut all_tables = Vec::new();

        for (i, table_with_join) in select.from.iter().enumerate() {
            let relation = &table_with_join.relation;
            if let sqlparser::ast::TableFactor::Table { name, alias, .. } = relation {
                let real_name = object_name_plain(name);
                if i == 0 {
                    primary_table = Some(real_name.clone());
                }
                table_map.insert(real_name.clone(), real_name.clone());
                if !all_tables.contains(&real_name) {
                    all_tables.push(real_name.clone());
                }

                if let Some(a) = alias {
                    table_map.insert(a.name.value.clone(), real_name);
                }
            } else {
                // Derived tables etc not supported yet
            }
            for join in &table_with_join.joins {
                if let sqlparser::ast::TableFactor::Table { name, alias, .. } = &join.relation {
                    let real_name = object_name_plain(name);
                    table_map.insert(real_name.clone(), real_name.clone());
                    if !all_tables.contains(&real_name) {
                        all_tables.push(real_name.clone());
                    }

                    if let Some(a) = alias {
                        table_map.insert(a.name.value.clone(), real_name);
                    }
                }
            }
        }

        // 2. Map projection items to tables
        let mut origins = Vec::new();
        for item in &select.projection {
            match item {
                sqlparser::ast::SelectItem::UnnamedExpr(expr)
                | sqlparser::ast::SelectItem::ExprWithAlias { expr, .. }
                | sqlparser::ast::SelectItem::ExprWithAliases { expr, .. } => match expr {
                    sqlparser::ast::Expr::Identifier(_) => {
                        // Column without prefix. If only 1 table, assign it. Else ambiguous (None)
                        if table_map.len() == 1 {
                            origins.push(primary_table.clone());
                        } else {
                            origins.push(None);
                        }
                    }
                    sqlparser::ast::Expr::CompoundIdentifier(idents) => {
                        // t.col -> idents[0] is alias/table
                        if idents.len() >= 2 {
                            let prefix = idents[0].value.clone();
                            origins.push(table_map.get(&prefix).cloned());
                        } else {
                            origins.push(None);
                        }
                    }
                    _ => origins.push(None), // Functions, literals etc
                },
                sqlparser::ast::SelectItem::Wildcard(_opts) => {
                    origins.push(None);
                }
                sqlparser::ast::SelectItem::QualifiedWildcard(obj, _) => {
                    origins.push(table_map.get(&obj.to_string()).cloned());
                }
            }
        }
        (Some(origins), all_tables)
    } else {
        (None, Vec::new())
    }
}

pub fn query_contains_pagination(sql: &str) -> bool {
    ["LIMIT", "OFFSET", "FETCH", "TOP"]
        .iter()
        .any(|kw| has_top_level_keyword(sql, kw))
}

/// Token di level teratas statement: identifier (termasuk yang ber-quote dan
/// berkualifikasi `db.tabel`), angka, dan tanda baca di luar string, komentar,
/// dan tanda kurung. Dipakai untuk mendeteksi klausa seperti `LIMIT`/`ORDER BY`
/// tanpa terkecoh subquery, literal (`WHERE x = 'top'`), atau kolom bernama
/// `offset`. Kurung buka/tutup di level teratas ikut dikembalikan sebagai
/// token `(` / `)` supaya subquery di FROM bisa dikenali.
pub fn top_level_tokens(sql: &str) -> Vec<&str> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut depth = 0usize;

    // Lewati literal/identifier ber-quote mulai di `pos` (karakter pembuka),
    // kembalikan posisi setelah penutup. Quote ganda (`''`) dan backslash
    // (untuk `'`/`"`) dianggap escape.
    fn skip_quoted(bytes: &[u8], pos: usize) -> usize {
        let q = bytes[pos];
        let close = if q == b'[' { b']' } else { q };
        let mut i = pos + 1;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\\' && (q == b'\'' || q == b'"') {
                i += 2;
                continue;
            }
            if b == close {
                if close != b']' && bytes.get(i + 1) == Some(&close) {
                    i += 2;
                    continue;
                }
                return i + 1;
            }
            i += 1;
        }
        bytes.len()
    }

    while i < len {
        let b = bytes[i];
        if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        if b == b'\'' {
            i = skip_quoted(bytes, i);
            continue;
        }
        // Dollar quoting PostgreSQL: `$$ ... $$` atau `$tag$ ... $tag$`.
        if b == b'$' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < len && bytes[j] == b'$' {
                let tag = &sql[i..=j];
                i = match sql[j + 1..].find(tag) {
                    Some(rel) => j + 1 + rel + tag.len(),
                    None => len,
                };
                continue;
            }
        }
        match b {
            b'(' => {
                if depth == 0 {
                    tokens.push(&sql[i..i + 1]);
                }
                depth += 1;
                i += 1;
                continue;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    tokens.push(&sql[i..i + 1]);
                }
                i += 1;
                continue;
            }
            _ => {}
        }
        let ident_start = b.is_ascii_alphanumeric() || matches!(b, b'_' | b'"' | b'`' | b'[');
        if ident_start {
            let start = i;
            loop {
                if i < len && matches!(bytes[i], b'"' | b'`' | b'[') {
                    i = skip_quoted(bytes, i);
                } else {
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && bytes[i] == b'.' {
                    i += 1;
                } else {
                    break;
                }
            }
            if depth == 0 {
                tokens.push(&sql[start..i]);
            }
            continue;
        }
        if depth == 0 && b.is_ascii() && !b.is_ascii_whitespace() {
            tokens.push(&sql[i..i + 1]);
        }
        i += 1;
    }
    tokens
}

/// Apakah `keyword` (boleh beberapa kata, mis. "ORDER BY") muncul di level
/// teratas `sql`. Lihat [`top_level_tokens`].
pub fn has_top_level_keyword(sql: &str, keyword: &str) -> bool {
    let words: Vec<&str> = keyword.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    top_level_tokens(sql).windows(words.len()).any(|window| {
        window
            .iter()
            .zip(&words)
            .all(|(token, word)| token.eq_ignore_ascii_case(word))
    })
}

/// Nama tabel (apa adanya, termasuk kualifikasi dan quote) bila statement
/// berbentuk `SELECT ... FROM <satu tabel> [WHERE ...]`: tanpa JOIN, GROUP BY,
/// DISTINCT, set operation, CTE, alias, atau subquery di FROM. Dipakai untuk
/// memilih primary key sebagai `ORDER BY` paginasi.
pub fn single_table_of_select(sql: &str) -> Option<String> {
    let tokens = top_level_tokens(sql);
    if !tokens.first()?.eq_ignore_ascii_case("SELECT") {
        return None;
    }
    const COMPLEX: [&str; 8] = [
        "JOIN",
        "GROUP",
        "DISTINCT",
        "UNION",
        "INTERSECT",
        "EXCEPT",
        "HAVING",
        "WITH",
    ];
    if tokens
        .iter()
        .any(|t| COMPLEX.iter().any(|k| t.eq_ignore_ascii_case(k)))
    {
        return None;
    }
    let from = tokens.iter().position(|t| t.eq_ignore_ascii_case("FROM"))?;
    let table = tokens.get(from + 1)?;
    if table.len() == 1 && !table.as_bytes()[0].is_ascii_alphanumeric() {
        return None;
    }
    match tokens.get(from + 2) {
        None => {}
        Some(next) if next.eq_ignore_ascii_case("WHERE") || *next == ";" => {}
        Some(_) => return None,
    }
    Some((*table).to_string())
}

/// Pecah identifier berkualifikasi (`db.tabel`, `"s"."t"`, `[d].[s].[t]`)
/// menjadi segmen tanpa quote.
pub fn split_qualified_ident(ident: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for c in ident.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '"' | '`' => quote = Some(c),
                '[' => quote = Some(']'),
                '.' => parts.push(std::mem::take(&mut current)),
                _ => current.push(c),
            },
        }
    }
    parts.push(current);
    parts
}

fn normalize_sql_token(token: &str) -> String {
    token
        .trim_matches(|c: char| {
            matches!(
                c,
                ',' | ';' | '(' | ')' | '`' | '"' | '\'' | '[' | ']' | '{' | '}'
            )
        })
        .to_uppercase()
}

fn is_reserved_after_from(token: &str) -> bool {
    matches!(
        token,
        "" | "WHERE"
            | "ORDER"
            | "GROUP"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "FETCH"
            | "FOR"
            | "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "JOIN"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "FULL"
            | "CROSS"
            | "ON"
            | "USING"
            | "WINDOW"
            | "TABLESAMPLE"
    )
}

fn contains_complex_keywords(tokens: &[String]) -> bool {
    for window in tokens.windows(2) {
        if window[0] == "GROUP" && window[1] == "BY" {
            return true;
        }
        if window[0] == "ORDER" && window[1] == "BY" {
            return true;
        }
    }

    tokens.iter().any(|tok| {
        matches!(
            tok.as_str(),
            "JOIN"
                | "WHERE"
                | "HAVING"
                | "UNION"
                | "INTERSECT"
                | "EXCEPT"
                | "WITH"
                | "LIMIT"
                | "OFFSET"
                | "FETCH"
                | "FOR"
                | "PIVOT"
                | "UNPIVOT"
                | "RETURNING"
        )
    })
}

fn select_has_alias_or_multiple_tables(raw_tokens: &[&str], normalized_tokens: &[String]) -> bool {
    let from_pos = normalized_tokens.iter().position(|tok| tok == "FROM");
    let Some(from_idx) = from_pos else {
        debug!(
            "select_has_alias: no FROM found in tokens: {:?}",
            normalized_tokens
        );
        return true; // Cannot determine target without FROM
    };

    if from_idx + 1 >= raw_tokens.len() {
        debug!("select_has_alias: missing table token after FROM");
        return true;
    }

    let table_token_raw = raw_tokens[from_idx + 1];
    let table_token_clean = table_token_raw
        .trim_matches(|c: char| matches!(c, ',' | ';' | '`' | '"' | '\'' | '[' | ']' | '{' | '}'))
        .trim();

    if table_token_clean.is_empty()
        || table_token_raw.contains(',')
        || table_token_raw.contains('(')
    {
        debug!(
            "select_has_alias: table segment unclear '{}', raw='{}'",
            table_token_clean, table_token_raw
        );
        return true;
    }

    if let Some(token_upper) = normalized_tokens.get(from_idx + 2) {
        if token_upper == "AS" {
            debug!("select_has_alias: alias via AS detected");
            return true;
        }
        if is_reserved_after_from(token_upper) {
            debug!(
                "✅ select_has_alias: reserved token '{}' stops scan",
                token_upper
            );
        } else {
            // Any non-reserved token after table indicates alias or additional tables
            debug!(
                "select_has_alias: token '{}' treated as alias/additional table",
                token_upper
            );
            return true;
        }
    }

    debug!(
        "✅ select_has_alias: no alias detected (tokens after FROM: {:?})",
        &normalized_tokens[from_idx..]
    );
    false
}

/// Pisahkan `*` yang menempel pada `SELECT`/`FROM` (`SELECT* FROM t`,
/// `SELECT *FROM t`, `SELECT*FROM t`) supaya tokenisasi per spasi tetap
/// menghasilkan `SELECT * FROM t`. Tanpa ini query semacam itu dianggap tidak
/// sederhana, auto-paginasi mati, dan seluruh isi tabel diambil tanpa LIMIT.
fn space_out_select_star(stmt: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = stmt.trim_start();
    if !starts_with_ascii_ci(trimmed, "SELECT") {
        return std::borrow::Cow::Borrowed(stmt);
    }
    let rest = &trimmed["SELECT".len()..];
    let after_ws = rest.trim_start();
    let Some(after_star) = after_ws.strip_prefix('*') else {
        return std::borrow::Cow::Borrowed(stmt);
    };
    let star_glued_left = rest.len() == after_ws.len();
    let star_glued_right = after_star
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace());
    if !star_glued_left && !star_glued_right {
        return std::borrow::Cow::Borrowed(stmt);
    }
    std::borrow::Cow::Owned(format!("SELECT * {}", after_star.trim_start()))
}

pub(crate) fn is_simple_select_statement(stmt: &str) -> bool {
    let spaced = space_out_select_star(stmt);
    let raw_tokens: Vec<&str> = spaced.split_whitespace().collect();
    if raw_tokens.is_empty() {
        return false;
    }

    let normalized_tokens: Vec<String> = raw_tokens
        .iter()
        .map(|tok| normalize_sql_token(tok))
        .filter(|tok| !tok.is_empty())
        .collect();

    debug!(
        "🔍 is_simple_select_statement tokens raw={:?}, normalized={:?}",
        raw_tokens, normalized_tokens
    );

    if normalized_tokens.first().map(|tok| tok.as_str()) != Some("SELECT") {
        return false;
    }

    if contains_complex_keywords(&normalized_tokens) {
        debug!("is_simple_select_statement: complex keyword detected");
        return false;
    }

    if normalized_tokens.len() != 4 {
        debug!(
            "is_simple_select_statement: expected 4 tokens, got {}",
            normalized_tokens.len()
        );
        return false;
    }

    if normalized_tokens.get(1).map(|tok| tok.as_str()) != Some("*") {
        debug!("is_simple_select_statement: only SELECT * patterns are eligible");
        return false;
    }

    let result = !select_has_alias_or_multiple_tables(&raw_tokens, &normalized_tokens);
    debug!(
        "✅ is_simple_select_statement result={} for stmt='{}'",
        result, stmt
    );
    result
}

pub fn should_enable_auto_pagination(sql: &str) -> bool {
    if query_contains_pagination(sql) {
        debug!("should_enable_auto_pagination: pagination clause already present");
        return false;
    }

    let mut simple_select_count = 0;
    for stmt in split_sql_statements(sql, false) {
        if is_comment_only_statement(&stmt) {
            continue;
        }
        let trimmed = strip_leading_sql_comments(&stmt);

        if trimmed.to_uppercase().starts_with("SELECT") {
            let is_simple = is_simple_select_statement(trimmed);
            debug!(
                "🔍 should_enable_auto_pagination: stmt='{}' is_simple={}",
                trimmed, is_simple
            );
            if !is_simple {
                debug!("should_enable_auto_pagination: statement not simple enough");
                return false;
            }
            simple_select_count += 1;
            if simple_select_count > 1 {
                debug!("should_enable_auto_pagination: more than one SELECT statement");
                return false;
            }
        }
    }

    let enable = simple_select_count == 1;
    if enable {
        debug!(
            "✅ should_enable_auto_pagination: enabling for sql='{}'",
            sql
        );
    } else {
        debug!("ℹ️ should_enable_auto_pagination: no eligible SELECT statements detected");
    }
    enable
}

/// Cari `needle` (harus ASCII dan tidak kosong) di dalam `haystack` mulai dari
/// offset byte `from`, tanpa membedakan huruf besar/kecil ASCII.
///
/// Pencarian dilakukan langsung pada byte teks asli. Jangan mencari di salinan
/// `to_lowercase()` lalu memakai offset-nya pada teks asli: lowercase Unicode
/// bisa mengubah panjang byte (`İ` → `i̇`), sehingga offset bergeser dan slicing
/// panic di tengah karakter. Karena `needle` ASCII, offset awal maupun akhir
/// kecocokan selalu berada di batas karakter.
pub(crate) fn find_ascii_ci(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    let hay = haystack.as_bytes();
    let pat = needle.as_bytes();
    if pat.is_empty() || !needle.is_ascii() || from > hay.len() || pat.len() > hay.len() - from {
        return None;
    }
    (from..=hay.len() - pat.len()).find(|&i| hay[i..i + pat.len()].eq_ignore_ascii_case(pat))
}

/// Seperti [`find_ascii_ci`], tetapi mengembalikan kecocokan terakhir.
pub(crate) fn rfind_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let pat = needle.as_bytes();
    if pat.is_empty() || !needle.is_ascii() || pat.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - pat.len())
        .rev()
        .find(|&i| hay[i..i + pat.len()].eq_ignore_ascii_case(pat))
}

/// True jika `haystack` diawali `prefix` (ASCII) tanpa membedakan huruf
/// besar/kecil ASCII. Aman untuk teks non-ASCII karena membandingkan byte.
pub(crate) fn starts_with_ascii_ci(haystack: &str, prefix: &str) -> bool {
    haystack
        .as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn is_identifier_byte(byte: u8) -> bool {
    // Byte non-ASCII adalah bagian dari karakter multibyte, yang di sini
    // dianggap bagian identifier (mis. kolom `fromagé`).
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

/// Infer column headers from a SELECT statement when no rows are returned.
/// This is a best-effort parser handling simple SELECT lists (supports aliases, functions, qualified names).
pub(crate) fn infer_select_headers(statement: &str) -> Vec<String> {
    let bytes = statement.as_bytes();
    let select_pos = match find_ascii_ci(statement, "select", 0) {
        Some(p) => p,
        None => return Vec::new(),
    };
    let list_start = select_pos + "select".len();
    // Cari FROM di luar tanda kurung dan di luar literal ber-quote. Semua offset
    // berasal dari `char_indices()` teks asli, jadi selalu di batas karakter.
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut from_pos: Option<usize> = None;
    for (rel, ch) in statement[list_start..].char_indices() {
        let i = list_start + rel;
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                quote = Some(ch);
                continue;
            }
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0
            && starts_with_ascii_ci(&statement[i..], "from")
            && !is_identifier_byte(bytes[i - 1])
            && bytes.get(i + 4).is_none_or(|b| !is_identifier_byte(*b))
        {
            from_pos = Some(i);
            break;
        }
    }
    let from_pos = match from_pos {
        Some(p) => p,
        None => return Vec::new(),
    };
    let select_list = &statement[list_start..from_pos];
    // Split by commas at top level (ignore commas inside parentheses and quotes)
    let mut headers = Vec::new();
    let mut current = String::new();
    depth = 0;
    quote = None;
    for ch in select_list.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            current.push(ch);
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                quote = Some(ch);
                current.push(ch);
            }
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            ',' if depth == 0 => {
                let h = extract_alias_or_name(&current);
                if !h.is_empty() {
                    headers.push(h);
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        let h = extract_alias_or_name(&current);
        if !h.is_empty() {
            headers.push(h);
        }
    }
    headers
}

fn extract_alias_or_name(fragment: &str) -> String {
    let frag = fragment.trim();
    if frag.is_empty() {
        return String::new();
    }
    // Offset dicari di teks asli (bukan salinan lowercase) supaya slicing aman
    // untuk teks non-ASCII.
    if let Some(as_pos) = rfind_ascii_ci(frag, " as ") {
        // alias with AS
        let alias = frag[as_pos + 4..].trim();
        return clean_identifier(alias);
    }
    // Alias without AS: take last token after space if it is not a function call
    let tokens: Vec<&str> = frag.split_whitespace().collect();
    if tokens.len() > 1
        && let Some(last) = tokens.last()
        // Avoid returning keywords or expressions
        && !last.contains('(')
        && !last.eq_ignore_ascii_case("distinct")
    {
        return clean_identifier(last);
    }
    // Otherwise, strip qualification
    if let Some(idx) = frag.rfind('.') {
        return clean_identifier(&frag[idx + 1..]);
    }
    clean_identifier(frag)
}

fn clean_identifier(id: &str) -> String {
    id.trim()
        .trim_matches('`')
        .trim_matches('"')
        .trim_matches('[')
        .trim_matches(']')
        .to_string()
}

/// Add an auto LIMIT/TOP clause to a SELECT query if one is not already present.
pub fn add_auto_limit_if_needed(query: &str, db_type: &models::enums::DatabaseType) -> String {
    let trimmed_query = query.trim();

    // Don't add LIMIT/TOP if the entire query already has LIMIT/TOP/OFFSET/FETCH
    if query_contains_pagination(trimmed_query) {
        return trimmed_query.to_string();
    }

    // Only operate on simple SELECT queries
    let upper_query = trimmed_query.to_uppercase();
    if !upper_query.starts_with("SELECT") {
        return trimmed_query.to_string();
    }

    match db_type {
        models::enums::DatabaseType::MsSQL => {
            // Insert TOP 5000 after SELECT if no TOP present
            if upper_query.starts_with("SELECT")
                && let Some(rest) = trimmed_query.get(6..)
            {
                return format!("SELECT TOP 5000{}", rest);
            }
            trimmed_query.to_string()
        }
        _ => {
            // MySQL/PostgreSQL/SQLite/MongoDB/Redis: append LIMIT 5000
            format!("{} LIMIT 5000", trimmed_query)
        }
    }
}

/// Split a SQL script into individual statements on top-level semicolons.
///
/// Honors quoted strings (`'…'`, `"…"`, `` `…` ``) with doubled-quote and
/// backslash escapes, line comments (`--`, and `#` when `hash_is_comment`
/// Split a SQL script into individual statements on top-level semicolons.
///
/// Honors quoted strings (`'…'`, `"…"`, `` `…` ``) with doubled-quote and
/// backslash escapes, line comments (`--`, and `#` when `hash_is_comment`
/// is true — MySQL only, since `#` is an operator elsewhere), block
/// comments (`/* … */`), and PostgreSQL dollar-quoted strings (`$$…$$`, `$tag$…$tag$`).
/// Comments stay part of their statement's text.
pub fn split_sql_statements(sql: &str, hash_is_comment: bool) -> Vec<String> {
    split_sql_spans(sql, hash_is_comment)
        .into_iter()
        .map(|span| sql[span.body].to_string())
        .collect()
}

/// Posisi satu statement di dalam skrip, dalam byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlSpan {
    /// Dari akhir statement sebelumnya (setelah `;`) sampai dan termasuk `;`
    /// statement ini (atau akhir teks). Memuat spasi dan komentar di depannya.
    pub raw: std::ops::Range<usize>,
    /// Teks statement tanpa spasi di tepi dan tanpa `;` penutup.
    pub body: std::ops::Range<usize>,
}

/// Satu segmen mentah di antara `;` level teratas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlSegment {
    /// Dari setelah `;` sebelumnya sampai dan termasuk `;` segmen ini (atau
    /// akhir teks). Segmen-segmen menutupi seluruh teks tanpa celah.
    pub raw: std::ops::Range<usize>,
    /// Akhir isi segmen sebelum `;` penutup.
    pub body_end: usize,
}

/// Satu-satunya lexer pemecah statement di aplikasi; pemecah lain (editor,
/// `query_tools`, safety guard) memakai fungsi ini. Mengembalikan semua segmen,
/// termasuk yang kosong (`;;`) atau hanya komentar, sehingga gabungannya sama
/// dengan teks masukan.
///
/// Perintah klien `DELIMITER <token>` (gaya CLI `mysql`, dipakai skrip
/// trigger/procedure) dikenali bila berada di awal baris dan di awal statement.
/// Baris itu menjadi segmen tanpa isi (tidak pernah dikirim ke server), lalu
/// statement berikutnya diakhiri `<token>` alih-alih `;`.
pub fn split_sql_segments(sql: &str, hash_is_comment: bool) -> Vec<SqlSegment> {
    let mut spans = Vec::new();
    let mut seg_start = 0usize;
    let mut chars = sql.char_indices().peekable();
    let mut inside_quote: Option<char> = None;
    let mut inside_dollar_tag: Option<String> = None;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    // Pemisah statement aktif; diganti oleh perintah `DELIMITER`.
    let mut delimiter = String::from(";");
    // Segmen saat ini sudah memuat teks selain spasi dan komentar.
    let mut seg_has_content = false;

    while let Some((i, c)) = chars.next() {
        let after = i + c.len_utf8();
        if in_line_comment {
            if c == '\n' {
                in_line_comment = false;
            }
            continue;
        }
        if in_block_comment {
            if c == '*' && chars.peek().map(|&(_, n)| n) == Some('/') {
                chars.next();
                in_block_comment = false;
            }
            continue;
        }
        if let Some(ref tag) = inside_dollar_tag {
            // Teks sejak awal segmen memuat tag pembuka; penutup cocok bila
            // segmen berakhir dengan tag yang sama.
            if c == '$' && sql[seg_start..after].ends_with(tag.as_str()) {
                inside_dollar_tag = None;
            }
            continue;
        }
        if let Some(q) = inside_quote {
            if c == '\\' {
                // Escape gaya MySQL: karakter berikutnya literal (termasuk \' dan \\).
                chars.next();
            } else if c == q {
                if chars.peek().map(|&(_, n)| n) == Some(q) {
                    // Quote ganda ('' / "" / ``) tetap di dalam literal.
                    chars.next();
                } else {
                    inside_quote = None;
                }
            }
            continue;
        }
        if !seg_has_content
            && (c == 'd' || c == 'D')
            && let Some((token, line_end)) = parse_delimiter_command(sql, i)
        {
            spans.push(SqlSegment {
                raw: seg_start..line_end,
                body_end: seg_start,
            });
            seg_start = line_end;
            delimiter = token;
            while chars.peek().is_some_and(|&(j, _)| j < line_end) {
                chars.next();
            }
            continue;
        }
        if delimiter != ";" && sql[i..].starts_with(delimiter.as_str()) {
            let end = i + delimiter.len();
            spans.push(SqlSegment {
                raw: seg_start..end,
                body_end: i,
            });
            seg_start = end;
            seg_has_content = false;
            while chars.peek().is_some_and(|&(j, _)| j < end) {
                chars.next();
            }
            continue;
        }
        let starts_comment = match c {
            '-' => chars.peek().map(|&(_, n)| n) == Some('-'),
            '/' => chars.peek().map(|&(_, n)| n) == Some('*'),
            '#' => hash_is_comment,
            _ => false,
        };
        if !c.is_whitespace() && !starts_comment && !(c == ';' && delimiter == ";") {
            seg_has_content = true;
        }
        match c {
            '\'' | '"' | '`' => inside_quote = Some(c),
            '$' if !hash_is_comment => {
                // Kemungkinan dollar-quote PostgreSQL: $$ atau $tag$.
                let mut tag = String::from("$");
                let mut peek_chars = chars.clone();
                let mut is_tag = false;
                while let Some(&(_, next_c)) = peek_chars.peek() {
                    if next_c == '$' {
                        tag.push('$');
                        is_tag = true;
                        break;
                    } else if next_c.is_ascii_alphanumeric() || next_c == '_' {
                        tag.push(next_c);
                        peek_chars.next();
                    } else {
                        break;
                    }
                }
                if is_tag {
                    for _ in 1..tag.len() {
                        chars.next();
                    }
                    inside_dollar_tag = Some(tag);
                }
            }
            '-' if chars.peek().map(|&(_, n)| n) == Some('-') => {
                chars.next();
                in_line_comment = true;
            }
            '#' if hash_is_comment => in_line_comment = true,
            '/' if chars.peek().map(|&(_, n)| n) == Some('*') => {
                chars.next();
                in_block_comment = true;
            }
            ';' if delimiter == ";" => {
                spans.push(SqlSegment {
                    raw: seg_start..after,
                    body_end: i,
                });
                seg_start = after;
                seg_has_content = false;
            }
            _ => {}
        }
    }
    if seg_start < sql.len() {
        spans.push(SqlSegment {
            raw: seg_start..sql.len(),
            body_end: sql.len(),
        });
    }
    spans
}

/// Kenali `DELIMITER <token>` yang dimulai di `pos`: hanya spasi boleh ada di
/// depannya pada baris yang sama. Mengembalikan token baru dan offset setelah
/// akhir baris (termasuk `\n`).
fn parse_delimiter_command(sql: &str, pos: usize) -> Option<(String, usize)> {
    let line_start = sql[..pos].rfind('\n').map_or(0, |n| n + 1);
    if !sql[line_start..pos].trim().is_empty() {
        return None;
    }
    let line_end = sql[pos..].find('\n').map_or(sql.len(), |n| pos + n + 1);
    let line = &sql[pos..line_end];
    const KEYWORD: &str = "DELIMITER";
    if !starts_with_ascii_ci(line, KEYWORD) {
        return None;
    }
    let rest = &line[KEYWORD.len()..];
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    let token = rest.split_whitespace().next()?;
    Some((token.to_string(), line_end))
}

/// Statement non-kosong dari [`split_sql_segments`]; aturannya sama dengan
/// [`split_sql_statements`].
pub fn split_sql_spans(sql: &str, hash_is_comment: bool) -> Vec<SqlSpan> {
    split_sql_segments(sql, hash_is_comment)
        .into_iter()
        .filter_map(|seg| {
            let start = seg.raw.start;
            let segment = &sql[start..seg.body_end];
            let trimmed_start = segment.trim_start();
            if trimmed_start.is_empty() {
                return None;
            }
            let lead = segment.len() - trimmed_start.len();
            let body_len = trimmed_start.trim_end().len();
            Some(SqlSpan {
                raw: seg.raw,
                body: start + lead..start + lead + body_len,
            })
        })
        .collect()
}

/// Lewati spasi, komentar baris `-- …` / `# …`, dan komentar blok `/* … */` di
/// awal statement supaya statement bisa diklasifikasi dari keyword pertamanya.
pub fn strip_leading_sql_comments(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("--").or_else(|| rest.strip_prefix('#')) {
            rest = match after.find('\n') {
                Some(pos) => after[pos + 1..].trim_start(),
                None => "",
            };
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = match after.find("*/") {
                Some(pos) => after[pos + 2..].trim_start(),
                None => "",
            };
        } else {
            return rest;
        }
    }
}

/// True jika statement hanya berisi komentar dan spasi.
pub fn is_comment_only_statement(sql: &str) -> bool {
    strip_leading_sql_comments(sql)
        .trim_end_matches(';')
        .trim()
        .is_empty()
}

/// Batas pengulangan `GO n` agar salah ketik tidak menjalankan batch ribuan kali.
const MAX_GO_REPEAT: usize = 1000;

/// Pecah script T-SQL di baris `GO` (separator batch milik klien seperti SSMS,
/// bukan statement SQL). `GO n` mengulang batch `n` kali. `GO` di dalam string,
/// identifier `[...]`, atau komentar blok diabaikan. Mengembalikan `None` bila
/// script tidak berisi `GO` sama sekali.
pub fn split_mssql_go_batches(sql: &str) -> Option<Vec<String>> {
    let mut batches: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut comment_depth = 0usize;
    let mut open_quote: Option<char> = None;
    let mut found = false;

    for line in sql.split_inclusive('\n') {
        if comment_depth == 0
            && open_quote.is_none()
            && let Some(repeat) = parse_go_line(line)
        {
            found = true;
            if !current.trim().is_empty() {
                for _ in 0..repeat {
                    batches.push(current.trim().to_string());
                }
            }
            current.clear();
            continue;
        }
        scan_tsql_line(line, &mut comment_depth, &mut open_quote);
        current.push_str(line);
    }

    if !found {
        return None;
    }
    if !current.trim().is_empty() {
        batches.push(current.trim().to_string());
    }
    Some(batches)
}

/// `Some(n)` jika baris hanya berisi `GO` (opsional jumlah ulang dan komentar `--`).
fn parse_go_line(line: &str) -> Option<usize> {
    let code = match line.find("--") {
        Some(pos) => &line[..pos],
        None => line,
    };
    let mut words = code.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("GO") {
        return None;
    }
    let repeat = match words.next() {
        None => 1,
        Some(n) => n.parse::<usize>().ok()?.clamp(1, MAX_GO_REPEAT),
    };
    if words.next().is_some() {
        return None;
    }
    Some(repeat)
}

/// Perbarui state komentar blok (bisa bersarang di T-SQL) dan quote terbuka
/// setelah membaca satu baris.
fn scan_tsql_line(line: &str, comment_depth: &mut usize, open_quote: &mut Option<char>) {
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(close) = *open_quote {
            if c == close {
                if chars.peek() == Some(&close) {
                    chars.next();
                } else {
                    *open_quote = None;
                }
            }
            continue;
        }
        if *comment_depth > 0 {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                *comment_depth -= 1;
            } else if c == '/' && chars.peek() == Some(&'*') {
                chars.next();
                *comment_depth += 1;
            }
            continue;
        }
        match c {
            '-' if chars.peek() == Some(&'-') => return,
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                *comment_depth += 1;
            }
            '\'' => *open_quote = Some('\''),
            '"' => *open_quote = Some('"'),
            '[' => *open_quote = Some(']'),
            _ => {}
        }
    }
}

/// Menentukan apakah statement diharapkan menghasilkan result set.
///
/// Perubahan data/skema tanpa `RETURNING`/`OUTPUT` dijalankan lewat `execute()`
/// agar jumlah baris terdampak dari driver bisa dilaporkan. Selain itu (termasuk
/// statement yang tidak bisa diklasifikasi) diambil sebagai baris, yang selalu aman.
pub fn statement_returns_rows(sql: &str) -> bool {
    const MODIFYING: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE", "UPSERT", "TRUNCATE", "CREATE", "ALTER",
        "DROP", "GRANT", "REVOKE", "RENAME", "COMMENT",
    ];
    let body = strip_leading_sql_comments(sql);
    let first = body
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    if !MODIFYING.contains(&first.as_str()) {
        return true;
    }
    body.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| word.eq_ignore_ascii_case("RETURNING") || word.eq_ignore_ascii_case("OUTPUT"))
}

/// Ambil nomor baris dari pesan error MySQL/MariaDB, misalnya
/// "... near 'FORM users' at line 2".
pub fn mysql_error_line(message: &str) -> Option<usize> {
    let idx = message.rfind("at line ")?;
    message[idx + "at line ".len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()
}

/// Ubah lokasi error menjadi offset byte di dalam teks editor. Statement dicari
/// apa adanya di teks editor; mengembalikan None jika statement tidak ditemukan
/// (misalnya teks sudah diubah setelah query dijalankan).
pub fn locate_error_in_text(text: &str, location: &super::types::ErrorLocation) -> Option<usize> {
    let statement = location.statement.as_str();
    if statement.is_empty() {
        return None;
    }
    // Statement yang dikirim ke server bisa sudah ditulis ulang (prefiks
    // `USE db;`, `ORDER BY`/`LIMIT ... OFFSET` paginasi); coba juga bentuk
    // aslinya supaya "Go to error" tetap bekerja pada SELECT berpaginasi.
    let (statement, start) = statement_candidates(statement)
        .into_iter()
        .find_map(|candidate| text.find(&candidate).map(|start| (candidate, start)))?;
    let statement = statement.as_str();
    let relative = if let Some(char_offset) = location.char_offset {
        statement
            .char_indices()
            .nth(char_offset)
            .map(|(byte, _)| byte)
            .unwrap_or(statement.len())
    } else if let Some(line) = location.line {
        let mut byte = 0;
        for (index, piece) in statement.split_inclusive('\n').enumerate() {
            if index + 1 == line {
                // Lompat ke karakter non-spasi pertama di baris tersebut.
                let indent = piece.len() - piece.trim_start().len();
                return Some(start + byte + indent.min(piece.trim_end_matches('\n').len()));
            }
            byte += piece.len();
        }
        0
    } else {
        0
    };
    Some(start + relative)
}

/// Varian teks statement yang mungkin ada di editor, dari yang paling
/// lengkap: apa adanya, tanpa `;` akhir, tanpa prefiks `USE db;`, tanpa
/// sufiks ` LIMIT n OFFSET m` dan ` ORDER BY ...` yang ditambah paginasi.
fn statement_candidates(statement: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let s = s.trim().trim_end_matches(';').trim_end();
        if !s.is_empty() && !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    };
    push(statement);
    let mut body = statement.trim();
    if starts_with_ascii_ci(body, "USE")
        && let Some(pos) = body.find(';')
    {
        body = body[pos + 1..].trim();
        push(body);
    }
    if let Some(pos) = body.rfind(" LIMIT ") {
        body = &body[..pos];
        push(body);
    }
    if let Some(pos) = body.rfind(" OFFSET ") {
        body = &body[..pos];
        push(body);
    }
    if let Some(pos) = body.rfind(" ORDER BY ") {
        push(&body[..pos]);
    }
    out
}

/// Kata kunci kontrol transaksi di awal statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxVerb {
    Begin,
    Commit,
    Rollback,
}

/// `BEGIN` / `START TRANSACTION` / `COMMIT` / `ROLLBACK` (juga `END` sebagai
/// COMMIT di PostgreSQL/SQLite) di awal statement, setelah komentar.
pub fn transaction_verb(statement: &str) -> Option<TxVerb> {
    let body = strip_leading_sql_comments(statement);
    let mut words = body
        .split(|c: char| c.is_whitespace() || c == ';')
        .filter(|w| !w.is_empty());
    let first = words.next()?.to_ascii_uppercase();
    match first.as_str() {
        "BEGIN" => {
            // `BEGIN ... END` (blok procedure) bukan kontrol transaksi, tetapi
            // `BEGIN`, `BEGIN TRANSACTION`, `BEGIN WORK`, `BEGIN TRAN` iya.
            match words.next().map(|w| w.to_ascii_uppercase()) {
                None => Some(TxVerb::Begin),
                Some(w)
                    if matches!(
                        w.as_str(),
                        "TRANSACTION"
                            | "TRAN"
                            | "WORK"
                            | "DEFERRED"
                            | "IMMEDIATE"
                            | "EXCLUSIVE"
                            | "ISOLATION"
                    ) =>
                {
                    Some(TxVerb::Begin)
                }
                Some(_) => None,
            }
        }
        "START" => words
            .next()
            .filter(|w| w.eq_ignore_ascii_case("TRANSACTION"))
            .map(|_| TxVerb::Begin),
        "COMMIT" | "END" => Some(TxVerb::Commit),
        "ROLLBACK" => {
            // `ROLLBACK TO SAVEPOINT` tidak menutup transaksi.
            match words.next().map(|w| w.to_ascii_uppercase()) {
                Some(w) if w == "TO" => None,
                _ => Some(TxVerb::Rollback),
            }
        }
        _ => None,
    }
}

/// Judul tab hasil dari komentar baris pertama statement (`-- Total per
/// bulan` menjadi "Total per bulan"). Komentar `--AI` dan baris kosong
/// diabaikan.
pub fn result_title_from_query(query: &str) -> Option<String> {
    let first = query.lines().find(|l| !l.trim().is_empty())?.trim();
    let title = first.strip_prefix("--")?;
    if title.starts_with("AI") {
        return None;
    }
    let title = title.trim().trim_end_matches(';').trim();
    if title.is_empty() {
        return None;
    }
    let shortened: String = title.chars().take(40).collect();
    Some(if shortened.len() < title.len() {
        format!("{}…", shortened)
    } else {
        shortened
    })
}

/// Kumpulan teks "aneh" deterministik untuk uji tahan-panic: potongan SQL
/// dicampur karakter multibyte, quote tak berpasangan, dan kurung liar.
#[cfg(test)]
pub(crate) fn odd_sql_inputs() -> Vec<String> {
    let pieces = [
        "SELECT",
        "select",
        "FROM",
        "from",
        " as ",
        " AS ",
        "TOP",
        "top",
        "PERCENT",
        "(",
        ")",
        ",",
        "'",
        "\"",
        "`",
        ".",
        "*",
        " ",
        "\n",
        "\t",
        "café",
        "—",
        "İ",
        "ı",
        "ſ",
        "\u{212A}",
        "😀",
        "ß",
        "ǅ",
        "日本語",
        "\u{0301}",
        "\u{200d}",
        "10",
        "%",
        "[",
        "]",
        ";",
        "USE ",
        "t",
    ];
    // LCG sederhana: urutan selalu sama di setiap run.
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    let mut inputs = Vec::new();
    for _ in 0..4000 {
        let len = 1 + next() % 12;
        let mut text = String::new();
        for _ in 0..len {
            text.push_str(pieces[next() % pieces.len()]);
        }
        inputs.push(text);
    }
    // Setiap potongan juga diuji sebagai awalan/akhiran SELECT sederhana.
    for piece in pieces {
        inputs.push(format!("SELECT {piece} FROM t"));
        inputs.push(format!(
            "{piece}SELECT TOP 5 {piece} AS {piece} FROM {piece}"
        ));
        inputs.push(format!("SELECT{piece}"));
    }
    inputs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_headers_survives_non_ascii_text() {
        // Regresi: offset karakter dulu dipakai sebagai offset byte dan panic
        // ("byte index is not a char boundary") untuk literal non-ASCII.
        assert_eq!(
            infer_select_headers("SELECT 'café' AS x FROM t WHERE 1=0"),
            vec!["x"]
        );
        assert_eq!(
            infer_select_headers("select id, nama — AS \"judul\" from t"),
            vec!["id", "judul"]
        );
        // `İ` berubah panjang byte saat di-lowercase.
        assert_eq!(
            infer_select_headers("SELECT 'İİİİ' AS a, b AS İsim FROM t"),
            vec!["a", "İsim"]
        );
        assert_eq!(
            infer_select_headers("SELECT '😀😀' AS emoji, count(*) AS n FROM t"),
            vec!["emoji", "n"]
        );
        // FROM di dalam literal, kurung, atau nama kolom bukan pemisah.
        assert_eq!(
            infer_select_headers(
                "SELECT 'a from b' AS s, from_date, (SELECT 1 FROM x) AS y FROM t"
            ),
            vec!["s", "from_date", "y"]
        );
        assert!(infer_select_headers("SELECT 'café'").is_empty());
        assert!(infer_select_headers("İİİİ").is_empty());
    }

    #[test]
    fn ascii_case_insensitive_search_helpers() {
        assert_eq!(find_ascii_ci("İİ SeLeCt x", "select", 0), Some(5));
        assert_eq!(find_ascii_ci("select", "select", 1), None);
        assert_eq!(find_ascii_ci("", "select", 0), None);
        assert_eq!(find_ascii_ci("abc", "abc", 9), None);
        assert_eq!(rfind_ascii_ci("a AS b As c", " as "), Some(6));
        assert_eq!(rfind_ascii_ci("é", " as "), None);
        assert!(starts_with_ascii_ci("FrOm t", "from"));
        assert!(!starts_with_ascii_ci("fr", "from"));
        assert!(!starts_with_ascii_ci("éfrom", "from"));
    }

    #[test]
    fn sql_helpers_never_panic_on_odd_input() {
        for input in odd_sql_inputs() {
            let _ = infer_select_headers(&input);
            let _ = query_contains_pagination(&input);
            let _ = should_enable_auto_pagination(&input);
            let _ = is_simple_select_statement(&input);
            let _ = statement_returns_rows(&input);
            let _ = strip_leading_sql_comments(&input);
            let _ = split_sql_statements(&input, true);
            let _ = split_sql_statements(&input, false);
            let _ = split_mssql_go_batches(&input);
            for db in [
                models::enums::DatabaseType::MsSQL,
                models::enums::DatabaseType::MySQL,
            ] {
                let _ = add_auto_limit_if_needed(&input, &db);
            }
        }
    }

    #[test]
    fn go_batches_split_on_separator_lines_only() {
        assert_eq!(split_mssql_go_batches("SELECT 1; SELECT 2;"), None);
        let sql = "CREATE PROCEDURE p AS\nBEGIN\n  SELECT 1;\nEND\nGO\nEXEC p;\ngo 3 -- repeat\nSELECT 'GO'\n";
        let batches = split_mssql_go_batches(sql).unwrap();
        assert_eq!(
            batches,
            vec![
                "CREATE PROCEDURE p AS\nBEGIN\n  SELECT 1;\nEND".to_string(),
                "EXEC p;".to_string(),
                "EXEC p;".to_string(),
                "EXEC p;".to_string(),
                "SELECT 'GO'".to_string(),
            ]
        );
    }

    #[test]
    fn go_inside_strings_and_comments_is_ignored() {
        let sql = "SELECT 'a\nGO\nb'\nGO\n/* x\nGO\n/* nested */\nGO\n*/ SELECT [col\nGO]\nGO";
        let batches = split_mssql_go_batches(sql).unwrap();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0], "SELECT 'a\nGO\nb'");
        assert!(batches[1].ends_with("SELECT [col\nGO]"));
        // Bukan separator: ada teks lain di baris yang sama.
        assert_eq!(split_mssql_go_batches("SELECT 1\nGO SELECT 2"), None);
    }

    #[test]
    fn parses_mysql_error_line() {
        assert_eq!(
            mysql_error_line(
                "You have an error in your SQL syntax; check the manual ... near 'FORM t' at line 3"
            ),
            Some(3)
        );
        assert_eq!(mysql_error_line("Table 'x.y' doesn't exist"), None);
    }

    #[test]
    fn locates_error_by_char_offset_and_line() {
        use crate::connection::types::ErrorLocation;
        let text = "SELECT 1;\n\n-- ✓ komentar\nSELECT naem\nFROM users;";
        let statement = "-- ✓ komentar\nSELECT naem\nFROM users";
        let by_offset = ErrorLocation {
            statement: statement.to_string(),
            char_offset: Some(21),
            line: None,
        };
        let pos = locate_error_in_text(text, &by_offset).unwrap();
        assert!(text[pos..].starts_with("naem"));

        let by_line = ErrorLocation {
            statement: statement.to_string(),
            char_offset: None,
            line: Some(3),
        };
        let pos = locate_error_in_text(text, &by_line).unwrap();
        assert!(text[pos..].starts_with("FROM users"));

        let missing = ErrorLocation {
            statement: "SELECT gone".to_string(),
            char_offset: Some(0),
            line: None,
        };
        assert_eq!(locate_error_in_text(text, &missing), None);
    }

    #[test]
    fn locates_error_in_rewritten_paginated_statement() {
        use crate::connection::types::ErrorLocation;
        let text = "SELECT naem FROM users";
        let location = ErrorLocation {
            statement: "SELECT naem FROM users ORDER BY \"id\" LIMIT 100 OFFSET 0".to_string(),
            char_offset: Some(7),
            line: None,
        };
        let pos = locate_error_in_text(text, &location).unwrap();
        assert!(text[pos..].starts_with("naem"));
        let with_use = ErrorLocation {
            statement: "USE `db`;\nSELECT naem FROM users LIMIT 10 OFFSET 0".to_string(),
            char_offset: None,
            line: None,
        };
        assert_eq!(locate_error_in_text(text, &with_use), Some(0));
    }

    #[test]
    fn transaction_verbs_and_result_titles() {
        assert_eq!(transaction_verb("begin"), Some(TxVerb::Begin));
        assert_eq!(
            transaction_verb("-- c\nSTART TRANSACTION;"),
            Some(TxVerb::Begin)
        );
        assert_eq!(transaction_verb("BEGIN\n UPDATE t SET a = 1; END"), None);
        assert_eq!(transaction_verb("COMMIT"), Some(TxVerb::Commit));
        assert_eq!(transaction_verb("ROLLBACK TO SAVEPOINT s"), None);
        assert_eq!(transaction_verb("ROLLBACK"), Some(TxVerb::Rollback));
        assert_eq!(transaction_verb("SELECT 1"), None);
        assert_eq!(
            result_title_from_query("\n-- Total per bulan\nSELECT 1"),
            Some("Total per bulan".to_string())
        );
        assert_eq!(result_title_from_query("--AI buat laporan\nSELECT 1"), None);
        assert_eq!(result_title_from_query("SELECT 1 -- x"), None);
    }

    #[test]
    fn leading_comments_are_stripped() {
        assert_eq!(strip_leading_sql_comments("-- note\nSELECT 1"), "SELECT 1");
        assert_eq!(
            strip_leading_sql_comments("/* a */ /* b */\n  UPDATE t"),
            "UPDATE t"
        );
        assert_eq!(
            strip_leading_sql_comments("# mysql\nDELETE FROM t"),
            "DELETE FROM t"
        );
        assert!(is_comment_only_statement("-- just a note"));
        assert!(is_comment_only_statement("/* unterminated"));
        assert!(!is_comment_only_statement("-- note\nSELECT 1"));
    }

    #[test]
    fn classifies_row_returning_statements() {
        assert!(statement_returns_rows("SELECT * FROM t"));
        assert!(statement_returns_rows(
            "-- c\nWITH x AS (SELECT 1) SELECT * FROM x"
        ));
        assert!(statement_returns_rows("SHOW TABLES"));
        assert!(statement_returns_rows("EXPLAIN UPDATE t SET a = 1"));
        assert!(!statement_returns_rows("update t set a = 1 where id = 2"));
        assert!(!statement_returns_rows(
            "/* bulk */ INSERT INTO t VALUES (1)"
        ));
        assert!(!statement_returns_rows("CREATE TABLE t (id int)"));
        assert!(statement_returns_rows(
            "INSERT INTO t VALUES (1) RETURNING id"
        ));
        assert!(statement_returns_rows("DELETE FROM t OUTPUT deleted.id"));
        assert!(!statement_returns_rows(
            "UPDATE t SET returning_customer = 1"
        ));
    }

    #[test]
    fn simple_select_allows_auto_pagination() {
        assert!(should_enable_auto_pagination("SELECT * FROM users"));
        assert!(should_enable_auto_pagination(
            "USE mydb; SELECT * FROM `users`"
        ));
        assert!(should_enable_auto_pagination(
            "SELECT * FROM schema.table_name"
        ));
    }

    #[test]
    fn select_star_without_spaces_still_auto_paginates() {
        // Regresi: `SELECT*` tanpa spasi dulu dianggap tidak sederhana sehingga
        // seluruh tabel diambil tanpa LIMIT.
        for sql in [
            "SELECT* FROM users",
            "select *FROM users",
            "SELECT*FROM users;",
            "  SELECT*\nFROM users",
        ] {
            assert!(should_enable_auto_pagination(sql), "{sql}");
        }
        assert!(!should_enable_auto_pagination("SELECT* FROM users u"));
        assert!(!should_enable_auto_pagination(
            "SELECT*FROM users WHERE id = 1"
        ));
        assert!(!should_enable_auto_pagination("SELECT COUNT(*) FROM users"));
    }

    #[test]
    fn select_with_alias_skips_auto_pagination() {
        assert!(!should_enable_auto_pagination("SELECT * FROM users u"));
        assert!(!should_enable_auto_pagination("SELECT * FROM `users` AS u"));
        assert!(!should_enable_auto_pagination("SELECT column1 FROM users"));
    }

    #[test]
    fn select_with_join_or_filters_skips_auto_pagination() {
        assert!(!should_enable_auto_pagination(
            "SELECT * FROM users JOIN orders ON users.id = orders.user_id"
        ));
        assert!(!should_enable_auto_pagination(
            "SELECT * FROM users WHERE users.active = 1"
        ));
    }

    #[test]
    fn multiple_selects_do_not_auto_paginate() {
        assert!(!should_enable_auto_pagination(
            "SELECT * FROM users; SELECT * FROM orders"
        ));
    }

    #[test]
    fn split_basic_statements() {
        let stmts = split_sql_statements("SELECT 1; SELECT 2;  ; SELECT 3", false);
        assert_eq!(stmts, vec!["SELECT 1", "SELECT 2", "SELECT 3"]);
    }

    #[test]
    fn split_ignores_semicolons_in_strings() {
        let stmts = split_sql_statements("SELECT 'a;b'; SELECT \"x;y\"", false);
        assert_eq!(stmts, vec!["SELECT 'a;b'", "SELECT \"x;y\""]);
    }

    #[test]
    fn split_handles_doubled_and_escaped_quotes() {
        let stmts = split_sql_statements("SELECT 'it''s; fine'; SELECT 'a\\'; b'", false);
        assert_eq!(stmts, vec!["SELECT 'it''s; fine'", "SELECT 'a\\'; b'"]);
    }

    #[test]
    fn split_ignores_semicolons_and_quotes_in_comments() {
        let stmts = split_sql_statements(
            "SELECT 1; -- don't split; here\nSELECT 2; /* nor; 'here' */ SELECT 3",
            false,
        );
        assert_eq!(stmts.len(), 3);
        assert_eq!(stmts[0], "SELECT 1");
        assert!(stmts[1].starts_with("-- don't split; here"));
        assert!(stmts[1].ends_with("SELECT 2"));
        assert!(stmts[2].starts_with("/* nor; 'here' */"));
    }

    #[test]
    fn split_hash_comment_only_when_enabled() {
        // MySQL: '#' starts a comment, semicolon inside is not a separator
        let mysql = split_sql_statements("SELECT 1 # trailing; comment\n; SELECT 2", true);
        assert_eq!(mysql.len(), 2);
        // PostgreSQL: '#' is an operator, the semicolon splits normally
        let pg = split_sql_statements("SELECT a # b; SELECT 2", false);
        assert_eq!(pg, vec!["SELECT a # b", "SELECT 2"]);
    }

    #[test]
    fn split_mysql_delimiter_command() {
        let script = "-- header; comment\nALTER TABLE t ADD c INT;\nDROP TRIGGER IF EXISTS x;\n\nDELIMITER $$\n\nCREATE TRIGGER x BEFORE DELETE ON t FOR EACH ROW\nBEGIN\n  IF OLD.c IS NOT NULL THEN\n    SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'no; $$ here';\n  END IF;\nEND$$\n\nCREATE TRIGGER y BEFORE UPDATE ON t FOR EACH ROW\nBEGIN\n  SET NEW.c = 1;\nEND$$\n\ndelimiter ;\nSELECT 1;\n";
        for hash in [true, false] {
            let stmts = split_sql_statements(script, hash);
            assert_eq!(stmts.len(), 5, "{stmts:#?}");
            assert!(stmts[0].ends_with("ALTER TABLE t ADD c INT"));
            assert_eq!(stmts[1], "DROP TRIGGER IF EXISTS x");
            assert!(stmts[2].starts_with("CREATE TRIGGER x"));
            assert!(stmts[2].ends_with("END IF;\nEND"));
            assert!(stmts[2].contains("'no; $$ here'"));
            assert!(stmts[3].starts_with("CREATE TRIGGER y"));
            assert!(stmts[3].ends_with("SET NEW.c = 1;\nEND"));
            assert_eq!(stmts[4], "SELECT 1");
            // Segmen menutupi seluruh teks tanpa celah.
            let segs = split_sql_segments(script, hash);
            let joined: String = segs.iter().map(|s| &script[s.raw.clone()]).collect();
            assert_eq!(joined, script);
        }
    }

    #[test]
    fn delimiter_word_mid_statement_is_not_a_command() {
        // Opsi COPY PostgreSQL: DELIMITER di awal baris tapi di tengah statement.
        let pg = "COPY t FROM '/x.csv' WITH (FORMAT csv,\nDELIMITER ';');\nSELECT 2;";
        let stmts = split_sql_statements(pg, false);
        assert_eq!(stmts.len(), 2, "{stmts:#?}");
        assert!(stmts[0].ends_with("DELIMITER ';')"));
        // Tanpa token atau bukan kata utuh: diperlakukan sebagai teks biasa.
        assert_eq!(split_sql_statements("DELIMITER\n; SELECT 1", true).len(), 2);
        assert_eq!(
            split_sql_statements("DELIMITERS $$; SELECT 1", true),
            vec!["DELIMITERS $$", "SELECT 1"]
        );
    }

    #[test]
    fn split_postgresql_dollar_quoting() {
        let pg_func = "CREATE FUNCTION foo() RETURNS void AS $$ BEGIN SELECT 1; SELECT 2; END; $$ LANGUAGE plpgsql; SELECT 3;";
        let stmts = split_sql_statements(pg_func, false);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].starts_with("CREATE FUNCTION foo()"));
        assert!(stmts[0].ends_with("LANGUAGE plpgsql"));
        assert_eq!(stmts[1], "SELECT 3");

        let tagged = "CREATE FUNCTION bar() RETURNS void AS $BODY$ SELECT ';'; $BODY$; SELECT 4;";
        let stmts2 = split_sql_statements(tagged, false);
        assert_eq!(stmts2.len(), 2);
        assert_eq!(stmts2[1], "SELECT 4");
    }
}

#[cfg(test)]
mod top_level_tests {
    use super::*;

    #[test]
    fn keyword_di_level_teratas_saja() {
        assert!(has_top_level_keyword("SELECT * FROM t LIMIT 5", "LIMIT"));
        assert!(!has_top_level_keyword(
            "SELECT * FROM (SELECT * FROM t LIMIT 5) x",
            "LIMIT"
        ));
        assert!(!has_top_level_keyword(
            "SELECT * FROM t WHERE x = 'top'",
            "TOP"
        ));
        assert!(!has_top_level_keyword("SELECT \"offset\" FROM t", "OFFSET"));
        assert!(!has_top_level_keyword(
            "SELECT * FROM t -- limit 1",
            "LIMIT"
        ));
        assert!(!has_top_level_keyword(
            "SELECT * FROM t /* limit 1 */",
            "LIMIT"
        ));
        assert!(!has_top_level_keyword(
            "SELECT $$ order by $$ FROM t",
            "ORDER BY"
        ));
        assert!(has_top_level_keyword(
            "SELECT * FROM t ORDER BY id",
            "ORDER BY"
        ));
        assert!(!has_top_level_keyword(
            "SELECT row_number() OVER (ORDER BY id) FROM t",
            "ORDER BY"
        ));
        assert!(!query_contains_pagination("SELECT offset_ms FROM t"));
        assert!(query_contains_pagination("SELECT TOP 10 * FROM t"));
    }

    #[test]
    fn tabel_tunggal_select() {
        assert_eq!(
            single_table_of_select("SELECT * FROM `db`.`users` WHERE id > 1"),
            Some("`db`.`users`".to_string())
        );
        assert_eq!(
            single_table_of_select("SELECT a, b FROM \"s\".\"t\""),
            Some("\"s\".\"t\"".to_string())
        );
        assert_eq!(single_table_of_select("SELECT * FROM t u"), None);
        assert_eq!(
            single_table_of_select("SELECT * FROM a JOIN b ON 1=1"),
            None
        );
        assert_eq!(single_table_of_select("SELECT * FROM (SELECT 1) x"), None);
        assert_eq!(
            split_qualified_ident("[db].[dbo].[t]"),
            vec!["db", "dbo", "t"]
        );
    }
}
