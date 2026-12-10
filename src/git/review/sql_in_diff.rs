//! SQL dan DDL yang ditemukan di diff merge request: statement di file
//! `.sql`, literal string berisi SQL di file kode, perubahan skema
//! (`CREATE/ALTER/DROP`), dan migrasi ORM (Rails, Alembic, Knex, TypeORM).
//!
//! Headless dan murni: hanya membaca `ChangedFile::patch`.

use std::sync::OnceLock;

use regex::Regex;

use super::types::ChangedFile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlKind {
    Select,
    Insert,
    Update,
    Delete,
    Ddl,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlSnippet {
    pub file: String,
    /// Nomor baris di file baru (dari header hunk `@@ -a,b +c,d @@`).
    pub line: usize,
    pub sql: String,
    pub kind: SqlKind,
}

pub const MAX_SNIPPETS: usize = 60;
pub const MAX_SNIPPET_CHARS: usize = 2_000;
/// Literal multi-baris lebih panjang dari ini tidak dianggap SQL.
const MAX_LITERAL_LINES: usize = 40;

/// Ekstensi file kode yang literal string-nya dipindai.
const CODE_EXTS: &[&str] = &[
    "js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "py", "php", "rb", "go", "rs", "java",
    "kt", "kts", "scala", "groovy", "cs", "swift", "ex", "exs", "dart",
];

fn ext_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Baris yang ditambah: (nomor baris di file baru, isi tanpa `+`).
pub(crate) fn added_lines(patch: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut line = 1usize;
    for raw in patch.lines() {
        if let Some(rest) = raw.strip_prefix("@@") {
            // @@ -a,b +c,d @@
            if let Some(plus) = rest.split_whitespace().find(|t| t.starts_with('+')) {
                let start = plus[1..].split(',').next().unwrap_or("1");
                line = start.parse().unwrap_or(1);
            }
            continue;
        }
        if raw.starts_with("+++") || raw.starts_with("---") || raw.starts_with('\\') {
            continue;
        }
        if let Some(text) = raw.strip_prefix('+') {
            out.push((line, text));
            line += 1;
        } else if raw.starts_with('-') {
            // baris dihapus: tidak menggeser nomor baris file baru
        } else {
            line += 1;
        }
    }
    out
}

/// Kata pertama setelah spasi dan komentar SQL.
fn first_word(sql: &str) -> String {
    let mut s = sql.trim_start();
    loop {
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map_or("", |(_, r)| r).trim_start();
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map_or("", |(_, r)| r).trim_start();
        } else {
            break;
        }
    }
    s.chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase()
}

fn kind_of(word: &str, literal: bool) -> Option<SqlKind> {
    Some(match word {
        "SELECT" | "WITH" => SqlKind::Select,
        "INSERT" => SqlKind::Insert,
        "UPDATE" => SqlKind::Update,
        "DELETE" => SqlKind::Delete,
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" => SqlKind::Ddl,
        "RENAME" if !literal => SqlKind::Ddl,
        "MERGE" => SqlKind::Other,
        _ => return None,
    })
}

fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

/// Teks gabungan baris-baris tambahan beserta nomor baris tiap offset awal baris.
struct Joined {
    text: String,
    /// (offset awal baris di `text`, nomor baris file)
    starts: Vec<(usize, usize)>,
}

impl Joined {
    fn new(lines: &[(usize, &str)]) -> Self {
        let mut text = String::new();
        let mut starts = Vec::new();
        for (n, l) in lines {
            starts.push((text.len(), *n));
            text.push_str(l);
            text.push('\n');
        }
        Self { text, starts }
    }

    fn line_at(&self, offset: usize) -> usize {
        match self.starts.binary_search_by(|(o, _)| o.cmp(&offset)) {
            Ok(i) => self.starts[i].1,
            Err(0) => self.starts.first().map_or(1, |s| s.1),
            Err(i) => self.starts[i - 1].1,
        }
    }
}

/// Kelompokkan baris tambahan yang nomornya berurutan.
fn blocks<'a>(lines: &[(usize, &'a str)]) -> Vec<Vec<(usize, &'a str)>> {
    let mut out: Vec<Vec<(usize, &'a str)>> = Vec::new();
    for &(n, l) in lines {
        match out.last_mut() {
            Some(b) if b.last().is_some_and(|(p, _)| *p + 1 == n) => b.push((n, l)),
            _ => out.push(vec![(n, l)]),
        }
    }
    out
}

fn sql_file_snippets(file: &str, lines: &[(usize, &str)], out: &mut Vec<SqlSnippet>) {
    let joined = Joined::new(lines);
    for seg in crate::connection::sql::split_sql_segments(&joined.text, false) {
        let body = &joined.text[seg.raw.start..seg.body_end];
        let Some(kind) = kind_of(&first_word(body), false) else {
            continue;
        };
        let lead = body.len() - body.trim_start().len();
        out.push(SqlSnippet {
            file: file.to_string(),
            line: joined.line_at(seg.raw.start + lead),
            sql: truncate_chars(body.trim(), MAX_SNIPPET_CHARS),
            kind,
        });
    }
}

/// Literal string dalam satu blok teks: (offset awal isi, isi).
fn literals(text: &str) -> Vec<(usize, &str)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if !matches!(c, b'\'' | b'"' | b'`') {
            i += 1;
            continue;
        }
        let triple = i + 2 < bytes.len() && bytes[i + 1] == c && bytes[i + 2] == c;
        let (open_len, end) = if triple {
            let delim = &text[i..i + 3];
            (3, text[i + 3..].find(delim).map(|e| i + 3 + e))
        } else if c == b'`' {
            (1, text[i + 1..].find('`').map(|e| i + 1 + e))
        } else {
            // ' dan " hanya satu baris, dengan escape backslash
            let mut j = i + 1;
            let mut found = None;
            while j < bytes.len() && bytes[j] != b'\n' {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == c {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            (1, found)
        };
        match end {
            Some(e) => {
                let start = i + open_len;
                let content = &text[start..e];
                if content.lines().count() <= MAX_LITERAL_LINES {
                    out.push((start, content));
                }
                i = e + open_len;
            }
            None => i += 1,
        }
    }
    out
}

/// Literal kode yang diawali kata kunci SQL juga harus punya kata kunci
/// struktural kedua, supaya teks UI seperti "Delete this item?" atau
/// "Update available" tidak dianggap SQL.
fn has_sql_shape(content: &str, kind: SqlKind) -> bool {
    let upper = content.to_ascii_uppercase();
    let words: std::collections::HashSet<&str> = upper
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect();
    let any = |ks: &[&str]| ks.iter().any(|k| words.contains(k));
    match kind {
        SqlKind::Select | SqlKind::Delete => any(&["FROM"]),
        SqlKind::Insert => any(&["INTO"]),
        SqlKind::Update => any(&["SET"]),
        SqlKind::Ddl => any(&[
            "TABLE",
            "INDEX",
            "VIEW",
            "SCHEMA",
            "DATABASE",
            "COLUMN",
            "SEQUENCE",
            "TRIGGER",
            "FUNCTION",
            "PROCEDURE",
            "TYPE",
            "EXTENSION",
            "CONSTRAINT",
        ]),
        SqlKind::Other => any(&["INTO", "USING"]),
    }
}

fn code_snippets(file: &str, lines: &[(usize, &str)], out: &mut Vec<SqlSnippet>) {
    let down = down_lines(lines);
    for block in blocks(lines) {
        let joined = Joined::new(&block);
        for (start, content) in literals(&joined.text) {
            let Some(kind) = kind_of(&first_word(content), true) else {
                continue;
            };
            if !has_sql_shape(content, kind) {
                continue;
            }
            let lead = content.len() - content.trim_start().len();
            let line = joined.line_at(start + lead);
            // DDL di langkah rollback (down/downgrade) bukan perubahan schema
            if kind == SqlKind::Ddl && down.contains(&line) {
                continue;
            }
            out.push(SqlSnippet {
                file: file.to_string(),
                line,
                sql: truncate_chars(content.trim(), MAX_SNIPPET_CHARS),
                kind,
            });
        }
    }
}

/// Nomor baris (di antara baris tambahan) yang berada di fungsi rollback
/// migrasi: Rails `def down`, Alembic `def downgrade`, Knex `exports.down` /
/// `export async function down`, TypeORM `public async down(`.
fn down_lines(lines: &[(usize, &str)]) -> std::collections::HashSet<usize> {
    static RX: OnceLock<(Regex, Regex)> = OnceLock::new();
    let (down, up) = RX.get_or_init(|| {
        let start = |names: &str| {
            re(&format!(
                r"^\s*(?:def\s+(?:{names})\b|(?:module\.)?exports\.(?:{names})\s*=|(?:export\s+)?(?:async\s+)?function\s+(?:{names})\b|(?:public\s+|private\s+)?(?:async\s+)?(?:{names})\s*\()"
            ))
        };
        (start("down|downgrade"), start("up|upgrade|change"))
    });
    let mut out = std::collections::HashSet::new();
    let mut in_down = false;
    for (n, text) in lines {
        if down.is_match(text) {
            in_down = true;
        } else if up.is_match(text) {
            in_down = false;
        }
        if in_down {
            out.insert(*n);
        }
    }
    out
}

/// File migrasi rollback (`0002_x.down.sql`, `x_down.sql`, `down/…`).
fn is_down_migration_path(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    let name = l.rsplit('/').next().unwrap_or(&l);
    name.contains(".down.")
        || name.contains("_down.")
        || name.contains("-down.")
        || l.split('/').any(|seg| seg == "down")
}

/// Statement SQL pada baris yang ditambah: isi file `.sql` dipecah per
/// statement; di file kode, literal string (', ", `, """, ''') yang diawali
/// kata kunci SQL.
pub fn extract_sql(files: &[ChangedFile]) -> Vec<SqlSnippet> {
    let mut out = Vec::new();
    for f in files {
        let Some(patch) = &f.patch else {
            continue;
        };
        let lines = added_lines(patch);
        if lines.is_empty() {
            continue;
        }
        let ext = ext_of(&f.filename);
        if ext == "sql" {
            sql_file_snippets(&f.filename, &lines, &mut out);
        } else if CODE_EXTS.contains(&ext.as_str()) {
            code_snippets(&f.filename, &lines, &mut out);
        }
        if out.len() >= MAX_SNIPPETS {
            out.truncate(MAX_SNIPPETS);
            break;
        }
    }
    out
}

/// Path yang lazim untuk migrasi skema.
pub fn is_migration_path(path: &str) -> bool {
    let p = path.replace('\\', "/").to_ascii_lowercase();
    if matches!(ext_of(&p).as_str(), "md" | "txt" | "rst" | "adoc") {
        return false;
    }
    let p = format!("/{p}");
    [
        "/migrations/",
        "/migration/",
        "/db/migrate/",
        "/alembic/versions/",
        "/db/changelog/",
        "/liquibase/",
        "/flyway/",
        "/db/migration/",
    ]
    .iter()
    .any(|m| p.contains(m))
        || p.ends_with("/migration.sql")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DdlKind {
    CreateTable,
    DropTable,
    RenameTable,
    AddColumn,
    DropColumn,
    RenameColumn,
    AlterColumnType,
    CreateIndex,
    DropIndex,
    Other,
}

impl DdlKind {
    /// Perubahan yang bisa mematahkan kode/query yang sudah ada.
    pub fn is_breaking(self) -> bool {
        matches!(
            self,
            DdlKind::DropTable
                | DdlKind::RenameTable
                | DdlKind::DropColumn
                | DdlKind::RenameColumn
                | DdlKind::AlterColumnType
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            DdlKind::CreateTable => "create table",
            DdlKind::DropTable => "drop table",
            DdlKind::RenameTable => "rename table",
            DdlKind::AddColumn => "add column",
            DdlKind::DropColumn => "drop column",
            DdlKind::RenameColumn => "rename column",
            DdlKind::AlterColumnType => "change column type",
            DdlKind::CreateIndex => "create index",
            DdlKind::DropIndex => "drop index",
            DdlKind::Other => "other schema change",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdlChange {
    pub file: String,
    pub line: usize,
    pub kind: DdlKind,
    pub table: String,
    pub column: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Word(String),
    Punct(char),
}

impl Tok {
    fn is(&self, kw: &str) -> bool {
        matches!(self, Tok::Word(w) if w.eq_ignore_ascii_case(kw))
    }
    fn word(&self) -> Option<&str> {
        match self {
            Tok::Word(w) => Some(w),
            Tok::Punct(_) => None,
        }
    }
}

/// Token SQL sederhana: identifier (kutip dibuang, bagian `a.b` digabung)
/// dan tanda baca. Literal string dilewati.
fn tokenize(sql: &str) -> Vec<Tok> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let read_piece = |i: &mut usize| -> Option<String> {
        let c = *chars.get(*i)?;
        let close = match c {
            '"' => Some('"'),
            '`' => Some('`'),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(close) = close {
            let start = *i + 1;
            let mut j = start;
            while j < chars.len() && chars[j] != close {
                j += 1;
            }
            *i = (j + 1).min(chars.len());
            return Some(chars[start..j.min(chars.len())].iter().collect());
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            let start = *i;
            while *i < chars.len()
                && (chars[*i].is_alphanumeric() || chars[*i] == '_' || chars[*i] == '$')
            {
                *i += 1;
            }
            return Some(chars[start..*i].iter().collect());
        }
        None
    };
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '\'' {
            i += 1;
            while i < chars.len() && chars[i] != '\'' {
                i += 1;
            }
            i += 1;
            continue;
        }
        if let Some(mut word) = read_piece(&mut i) {
            while chars.get(i) == Some(&'.') {
                let mut j = i + 1;
                match read_piece(&mut j) {
                    Some(p) => {
                        word.push('.');
                        word.push_str(&p);
                        i = j;
                    }
                    None => break,
                }
            }
            out.push(Tok::Word(word));
            continue;
        }
        out.push(Tok::Punct(c));
        i += 1;
    }
    out
}

/// Kursor token dengan helper kata kunci opsional.
struct Cur<'a> {
    t: &'a [Tok],
    i: usize,
}

impl<'a> Cur<'a> {
    fn peek(&self, kw: &str) -> bool {
        self.t.get(self.i).is_some_and(|t| t.is(kw))
    }
    fn eat(&mut self, kw: &str) -> bool {
        let ok = self.peek(kw);
        if ok {
            self.i += 1;
        }
        ok
    }
    fn eat_seq(&mut self, kws: &[&str]) -> bool {
        let ok = kws
            .iter()
            .enumerate()
            .all(|(k, kw)| self.t.get(self.i + k).is_some_and(|t| t.is(kw)));
        if ok {
            self.i += kws.len();
        }
        ok
    }
    fn word(&mut self) -> Option<String> {
        let w = self.t.get(self.i)?.word()?.to_string();
        self.i += 1;
        Some(w)
    }
}

/// Aksi `ALTER TABLE` per bagian yang dipisah koma level teratas.
fn alter_actions(toks: &[Tok]) -> Vec<&[Tok]> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => depth -= 1,
            Tok::Punct(',') if depth == 0 => {
                out.push(&toks[start..i]);
                start = i + 1;
            }
            Tok::Punct(';') if depth == 0 => {
                out.push(&toks[start..i]);
                return out;
            }
            _ => {}
        }
    }
    out.push(&toks[start..]);
    out
}

const NOT_COLUMN: &[&str] = &[
    "CONSTRAINT",
    "INDEX",
    "KEY",
    "PRIMARY",
    "FOREIGN",
    "UNIQUE",
    "CHECK",
    "PARTITION",
];

fn alter_action(action: &[Tok]) -> (DdlKind, Option<String>) {
    let mut c = Cur { t: action, i: 0 };
    let not_col = |c: &Cur| NOT_COLUMN.iter().any(|k| c.peek(k));
    if c.eat("DROP") {
        if not_col(&c) {
            return (DdlKind::Other, None);
        }
        c.eat("COLUMN");
        c.eat_seq(&["IF", "EXISTS"]);
        return (DdlKind::DropColumn, c.word());
    }
    if c.eat("ADD") {
        if not_col(&c) {
            return (DdlKind::Other, None);
        }
        c.eat("COLUMN");
        c.eat_seq(&["IF", "NOT", "EXISTS"]);
        return (DdlKind::AddColumn, c.word());
    }
    if c.eat("RENAME") {
        if c.eat("TO") || c.eat("AS") {
            return (DdlKind::RenameTable, None);
        }
        if c.peek("CONSTRAINT") || c.peek("INDEX") || c.peek("KEY") {
            return (DdlKind::Other, None);
        }
        c.eat("COLUMN");
        return (DdlKind::RenameColumn, c.word());
    }
    if c.eat("ALTER") {
        c.eat("COLUMN");
        let col = c.word();
        if c.peek("TYPE") || c.eat_seq(&["SET", "DATA", "TYPE"]) {
            return (DdlKind::AlterColumnType, col);
        }
        // MsSQL: ALTER COLUMN c INT NOT NULL
        if c.peek("SET") || c.peek("DROP") || c.peek("ADD") {
            return (DdlKind::Other, col);
        }
        return (DdlKind::AlterColumnType, col);
    }
    if c.eat("MODIFY") {
        c.eat("COLUMN");
        return (DdlKind::AlterColumnType, c.word());
    }
    if c.eat("CHANGE") {
        c.eat("COLUMN");
        let old = c.word();
        let new = c.word();
        let kind = match (&old, &new) {
            (Some(o), Some(n)) if !o.eq_ignore_ascii_case(n) => DdlKind::RenameColumn,
            _ => DdlKind::AlterColumnType,
        };
        return (kind, old);
    }
    (DdlKind::Other, None)
}

fn parse_ddl(sql: &str) -> Vec<(DdlKind, String, Option<String>)> {
    let toks = tokenize(sql);
    let mut c = Cur { t: &toks, i: 0 };
    let mut out = Vec::new();
    if c.eat("CREATE") {
        c.eat_seq(&["OR", "REPLACE"]);
        c.eat("UNIQUE");
        let _ = c.eat("CLUSTERED") || c.eat("NONCLUSTERED");
        if c.eat("INDEX") {
            c.eat("CONCURRENTLY");
            c.eat_seq(&["IF", "NOT", "EXISTS"]);
            if !c.peek("ON") {
                c.word();
            }
            if c.eat("ON") {
                c.eat("ONLY");
                if let Some(t) = c.word() {
                    out.push((DdlKind::CreateIndex, t, None));
                }
            }
            return out;
        }
        let _ = c.eat("TEMP") || c.eat("TEMPORARY");
        if c.eat("TABLE") {
            c.eat_seq(&["IF", "NOT", "EXISTS"]);
            if let Some(t) = c.word() {
                out.push((DdlKind::CreateTable, t, None));
            }
        }
        return out;
    }
    if c.eat("DROP") {
        if c.eat("TABLE") {
            c.eat_seq(&["IF", "EXISTS"]);
            while let Some(t) = c.word() {
                out.push((DdlKind::DropTable, t, None));
                if !matches!(toks.get(c.i), Some(Tok::Punct(','))) {
                    break;
                }
                c.i += 1;
            }
        } else if c.eat("INDEX") {
            c.eat("CONCURRENTLY");
            c.eat_seq(&["IF", "EXISTS"]);
            let name = c.word();
            let table = if c.eat("ON") { c.word() } else { None };
            if let Some(t) = table.or(name) {
                out.push((DdlKind::DropIndex, t, None));
            }
        }
        return out;
    }
    if c.eat_seq(&["RENAME", "TABLE"]) {
        if let Some(t) = c.word() {
            out.push((DdlKind::RenameTable, t, None));
        }
        return out;
    }
    if c.eat_seq(&["ALTER", "TABLE"]) {
        c.eat_seq(&["IF", "EXISTS"]);
        c.eat("ONLY");
        let Some(table) = c.word() else {
            return out;
        };
        for action in alter_actions(&toks[c.i..]) {
            if action.is_empty() {
                continue;
            }
            let (kind, column) = alter_action(action);
            out.push((kind, table.clone(), column));
        }
    }
    out
}

/// DDL dari snippet SQL (`CREATE/ALTER/DROP TABLE`, `CREATE/DROP INDEX`,
/// `RENAME`); kutip `"`, `` ` ``, `[]` dibuang, `IF [NOT] EXISTS` dilewati,
/// prefix schema dipertahankan.
pub fn ddl_changes(snippets: &[SqlSnippet]) -> Vec<DdlChange> {
    snippets
        .iter()
        .filter(|s| s.kind == SqlKind::Ddl && !is_down_migration_path(&s.file))
        .flat_map(|s| {
            parse_ddl(&s.sql)
                .into_iter()
                .map(move |(kind, table, column)| DdlChange {
                    file: s.file.clone(),
                    line: s.line,
                    kind,
                    table,
                    column,
                })
        })
        .collect()
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("regex valid")
}

struct OrmRules {
    rails: Vec<(Regex, DdlKind)>,
    two_args: Vec<(Regex, DdlKind)>,
    one_table: Vec<(Regex, DdlKind)>,
    knex_table: Regex,
    knex_column: Vec<(Regex, DdlKind)>,
}

fn orm_rules() -> &'static OrmRules {
    static R: OnceLock<OrmRules> = OnceLock::new();
    R.get_or_init(|| {
        let q = r#"['"](\w+)['"]"#;
        OrmRules {
            rails: vec![
                (
                    re(r"\bremove_column\s*\(?\s*:(\w+)\s*,\s*:(\w+)"),
                    DdlKind::DropColumn,
                ),
                (
                    re(r"\brename_column\s*\(?\s*:(\w+)\s*,\s*:(\w+)"),
                    DdlKind::RenameColumn,
                ),
                (
                    re(r"\bchange_column\s*\(?\s*:(\w+)\s*,\s*:(\w+)"),
                    DdlKind::AlterColumnType,
                ),
                (re(r"\bdrop_table\s*\(?\s*:(\w+)"), DdlKind::DropTable),
                (re(r"\brename_table\s*\(?\s*:(\w+)"), DdlKind::RenameTable),
            ],
            two_args: vec![
                (
                    re(&format!(r"\bdrop_column\(\s*{q}\s*,\s*{q}")),
                    DdlKind::DropColumn,
                ),
                (
                    re(&format!(r"\bdropColumn\(\s*{q}\s*,\s*{q}")),
                    DdlKind::DropColumn,
                ),
                (
                    re(&format!(r"\brenameColumn\(\s*{q}\s*,\s*{q}\s*,")),
                    DdlKind::RenameColumn,
                ),
            ],
            one_table: vec![
                (re(&format!(r"\bdrop_table\(\s*{q}")), DdlKind::DropTable),
                (
                    re(&format!(r"\bdropTable(?:IfExists)?\(\s*{q}")),
                    DdlKind::DropTable,
                ),
                (
                    re(&format!(r"\brename_table\(\s*{q}")),
                    DdlKind::RenameTable,
                ),
                (re(&format!(r"\brenameTable\(\s*{q}")), DdlKind::RenameTable),
            ],
            knex_table: re(&format!(r"\b(?:alterTable|table)\(\s*{q}")),
            knex_column: vec![
                (
                    re(&format!(r"\.dropColumns?\(\s*{q}\s*\)")),
                    DdlKind::DropColumn,
                ),
                (
                    re(&format!(r"\.renameColumn\(\s*{q}\s*,")),
                    DdlKind::RenameColumn,
                ),
            ],
        }
    })
}

fn alembic_alter(line: &str) -> Option<(DdlKind, String, String)> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| re(r#"\balter_column\(\s*['"](\w+)['"]\s*,\s*['"](\w+)['"]"#));
    let c = r.captures(line)?;
    let kind = if line.contains("new_column_name") {
        DdlKind::RenameColumn
    } else if line.contains("type_") {
        DdlKind::AlterColumnType
    } else {
        DdlKind::Other
    };
    Some((kind, c[1].to_string(), c[2].to_string()))
}

/// DDL dari migrasi ORM pada baris yang ditambah: Rails `remove_column :t, :c`
/// / `rename_column` / `drop_table`, Alembic `op.drop_column('t', 'c')` /
/// `op.drop_table`, Knex/TypeORM `dropColumn('c')` dalam
/// `table('t')`/`alterTable('t')`; Prisma `migration.sql` sudah tertangkap
/// [`extract_sql`].
pub fn orm_ddl_changes(files: &[ChangedFile]) -> Vec<DdlChange> {
    let r = orm_rules();
    let mut out = Vec::new();
    for f in files {
        let Some(patch) = &f.patch else {
            continue;
        };
        if ext_of(&f.filename) == "sql" {
            continue;
        }
        let mut current_table: Option<String> = None;
        let lines = added_lines(patch);
        let down = down_lines(&lines);
        for (line, text) in lines {
            if down.contains(&line) {
                continue;
            }
            let mut push = |kind: DdlKind, table: &str, column: Option<&str>| {
                out.push(DdlChange {
                    file: f.filename.clone(),
                    line,
                    kind,
                    table: table.to_string(),
                    column: column.map(str::to_string),
                });
            };
            let mut matched = false;
            for (rx, kind) in r.rails.iter().chain(&r.two_args) {
                if let Some(c) = rx.captures(text) {
                    let column = c.get(2).map(|m| m.as_str());
                    push(*kind, &c[1], column);
                    matched = true;
                    break;
                }
            }
            if !matched {
                for (rx, kind) in &r.one_table {
                    if let Some(c) = rx.captures(text) {
                        push(*kind, &c[1], None);
                        matched = true;
                        break;
                    }
                }
            }
            if !matched && let Some((kind, table, column)) = alembic_alter(text) {
                push(kind, &table, Some(&column));
                matched = true;
            }
            if let Some(c) = r.knex_table.captures(text) {
                current_table = Some(c[1].to_string());
            }
            if !matched && let Some(table) = current_table.clone() {
                for (rx, kind) in &r.knex_column {
                    if let Some(c) = rx.captures(text) {
                        push(*kind, &table, Some(&c[1]));
                        break;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_strings_are_not_sql() {
        let f = file(
            "src/ui/cart.tsx",
            "@@ -0,0 +1,4 @@\n+const a = \"Delete this item?\";\n+const b = 'Update available';\n+const c = \"Select a country\";\n+const q = \"DELETE FROM cart WHERE id = ?\";\n",
        );
        let got = extract_sql(&[f]);
        let sql: Vec<&str> = got.iter().map(|s| s.sql.as_str()).collect();
        assert_eq!(sql, vec!["DELETE FROM cart WHERE id = ?"]);
    }

    #[test]
    fn down_migrations_are_not_breaking() {
        let knex = file(
            "migrations/20240101_add_flag.js",
            "@@ -0,0 +1,8 @@\n+exports.up = function (knex) {\n+  return knex.schema.alterTable('orders', (t) => {\n+    t.boolean('flag');\n+  });\n+};\n+exports.down = function (knex) {\n+  return knex.schema.alterTable('orders', (t) => { t.dropColumn('flag'); });\n+};\n",
        );
        let got = orm_ddl_changes(&[knex]);
        assert!(
            got.iter().all(|d| !d.kind.is_breaking()),
            "down step reported as breaking: {got:?}"
        );
        let alembic = file(
            "alembic/versions/1_add.py",
            "@@ -0,0 +1,4 @@\n+def upgrade():\n+    op.add_column('users', sa.Column('age', sa.Integer()))\n+def downgrade():\n+    op.drop_column('users', 'age')\n",
        );
        // ORM hanya melaporkan perubahan breaking; drop di downgrade() bukan itu
        let got = orm_ddl_changes(&[alembic]);
        assert!(got.is_empty(), "{got:?}");
        let down_sql = file(
            "db/migrations/0002_flag.down.sql",
            "@@ -0,0 +1 @@\n+ALTER TABLE orders DROP COLUMN flag;\n",
        );
        assert!(ddl_changes(&extract_sql(&[down_sql])).is_empty());
    }
    use crate::git::review::types::FileStatus;

    fn file(name: &str, patch: &str) -> ChangedFile {
        ChangedFile {
            filename: name.into(),
            old_filename: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 0,
            patch: Some(patch.into()),
        }
    }

    fn one_ddl(sql: &str) -> DdlChange {
        let snippets = vec![SqlSnippet {
            file: "m.sql".into(),
            line: 1,
            sql: sql.into(),
            kind: SqlKind::Ddl,
        }];
        let mut out = ddl_changes(&snippets);
        assert_eq!(out.len(), 1, "{sql}: {out:?}");
        out.remove(0)
    }

    #[test]
    fn sql_file_added_statements_are_split_with_line_numbers() {
        let f = file(
            "db/migrations/0012_x.sql",
            "@@ -0,0 +1,3 @@\n+ALTER TABLE orders DROP COLUMN legacy_flag;\n+CREATE INDEX ix ON orders(customer_id);\n+-- note",
        );
        let s = extract_sql(&[f]);
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!((s[0].line, s[0].kind), (1, SqlKind::Ddl));
        assert_eq!((s[1].line, s[1].kind), (2, SqlKind::Ddl));
        assert!(s[0].sql.starts_with("ALTER TABLE orders"));
        assert_eq!(s[0].file, "db/migrations/0012_x.sql");
    }

    #[test]
    fn string_literal_sql_in_code_is_found() {
        let f = file(
            "src/orders.ts",
            "+  const q = `SELECT id, total FROM orders WHERE id = $1`;\n+  log('SELECT nothing here is text');\n+  const s = \"hello SELECT\";\n+  db.all('SELECT * FROM t');",
        );
        let s = extract_sql(&[f]);
        // teks tanpa FROM bukan SQL
        assert_eq!(s.len(), 2, "{s:?}");
        assert!(s.iter().all(|x| x.kind == SqlKind::Select));
        assert_eq!(s[0].sql, "SELECT id, total FROM orders WHERE id = $1");
        assert_eq!((s[0].line, s[1].line), (1, 4));
    }

    #[test]
    fn multi_line_literal_is_joined() {
        let f = file(
            "app/repo.py",
            "@@ -10,0 +11,3 @@\n+q = \"\"\"\n+UPDATE orders SET total = 0\n+\"\"\"",
        );
        let s = extract_sql(&[f]);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].kind, SqlKind::Update);
        // baris tempat SQL dimulai, bukan baris pembuka `"""`
        assert_eq!(s[0].line, 12);
    }

    #[test]
    fn removed_lines_and_context_are_ignored() {
        let s = extract_sql(&[
            file("a.sql", "@@ -1,2 +1,1 @@\n-DELETE FROM t;\n SELECT 1"),
            file("a.ts", "-db.run('DELETE FROM t')\n db.run('SELECT 1')"),
        ]);
        assert!(s.is_empty(), "{s:?}");
    }

    #[test]
    fn snippet_caps_apply() {
        let patch: String = (0..70)
            .map(|i| format!("+q(\"SELECT {i} FROM t\");\n"))
            .collect();
        assert_eq!(extract_sql(&[file("a.ts", &patch)]).len(), MAX_SNIPPETS);
        let long = format!("+q(\"SELECT {} FROM t\");", "x".repeat(5_000));
        let s = extract_sql(&[file("b.ts", &long)]);
        assert_eq!(s.len(), 1);
        assert!(s[0].sql.chars().count() <= MAX_SNIPPET_CHARS);
    }

    #[test]
    fn migration_paths() {
        for p in [
            "db/migrate/2024_add.rb",
            "migrations/0001_init.py",
            "prisma/migrations/x/migration.sql",
            "src/main/resources/db/changelog/v2.xml",
            "alembic/versions/ab12.py",
        ] {
            assert!(is_migration_path(p), "{p}");
        }
        for p in ["src/orders.rs", "docs/migrations.md"] {
            assert!(!is_migration_path(p), "{p}");
        }
    }

    #[test]
    fn ddl_kinds_and_identifiers() {
        let d = one_ddl("ALTER TABLE `orders` DROP COLUMN IF EXISTS \"legacy_flag\"");
        assert_eq!(d.kind, DdlKind::DropColumn);
        assert_eq!(d.table, "orders");
        assert_eq!(d.column.as_deref(), Some("legacy_flag"));

        let d = one_ddl("ALTER TABLE public.orders RENAME COLUMN a TO b");
        assert_eq!(d.kind, DdlKind::RenameColumn);
        assert_eq!(d.table, "public.orders");
        assert_eq!(d.column.as_deref(), Some("a"));

        for sql in [
            "ALTER TABLE orders ALTER COLUMN total TYPE numeric(12,2)",
            "ALTER TABLE orders MODIFY total DECIMAL(12,2)",
        ] {
            let d = one_ddl(sql);
            assert_eq!(d.kind, DdlKind::AlterColumnType, "{sql}");
            assert_eq!(d.column.as_deref(), Some("total"), "{sql}");
        }

        let d = one_ddl("DROP TABLE IF EXISTS [dbo].[Audit]");
        assert_eq!(d.kind, DdlKind::DropTable);
        assert_eq!(d.table, "dbo.Audit");

        assert_eq!(
            one_ddl("ALTER TABLE orders RENAME TO orders_v2").kind,
            DdlKind::RenameTable
        );
        assert_eq!(
            one_ddl("CREATE TABLE IF NOT EXISTS items (id int)").kind,
            DdlKind::CreateTable
        );
        let d = one_ddl("CREATE UNIQUE INDEX ix ON items(a)");
        assert_eq!((d.kind, d.table.as_str()), (DdlKind::CreateIndex, "items"));
        assert_eq!(one_ddl("DROP INDEX ix ON items").kind, DdlKind::DropIndex);

        for k in [
            DdlKind::DropColumn,
            DdlKind::RenameColumn,
            DdlKind::DropTable,
            DdlKind::RenameTable,
            DdlKind::AlterColumnType,
        ] {
            assert!(k.is_breaking(), "{k:?}");
        }
        assert!(!DdlKind::AddColumn.is_breaking());
        assert!(!DdlKind::CreateIndex.is_breaking());
    }

    #[test]
    fn orm_migrations() {
        let rails = orm_ddl_changes(&[file(
            "db/migrate/1_x.rb",
            "+    remove_column :orders, :legacy_flag",
        )]);
        assert_eq!(rails.len(), 1);
        assert_eq!(rails[0].kind, DdlKind::DropColumn);
        assert_eq!(rails[0].table, "orders");
        assert_eq!(rails[0].column.as_deref(), Some("legacy_flag"));

        let alembic = orm_ddl_changes(&[file(
            "alembic/versions/ab.py",
            "+    op.drop_column('orders', 'legacy_flag')\n+    op.drop_table('audit')",
        )]);
        assert_eq!(alembic.len(), 2, "{alembic:?}");
        assert_eq!(alembic[0].kind, DdlKind::DropColumn);
        assert_eq!(alembic[0].table, "orders");
        assert_eq!(alembic[0].column.as_deref(), Some("legacy_flag"));
        assert_eq!(alembic[1].kind, DdlKind::DropTable);
        assert_eq!(alembic[1].table, "audit");
        assert_eq!(alembic[1].line, 2);

        let knex = orm_ddl_changes(&[file(
            "migrations/2_x.js",
            "+  await knex.schema.alterTable('orders', (t) => {\n+    t.dropColumn('legacy_flag');",
        )]);
        assert_eq!(knex.len(), 1, "{knex:?}");
        assert_eq!(knex[0].kind, DdlKind::DropColumn);
        assert_eq!(knex[0].table, "orders");
        assert_eq!(knex[0].column.as_deref(), Some("legacy_flag"));
    }
}
