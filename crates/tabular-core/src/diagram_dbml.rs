//! DBML (dbdiagram.io): ekspor dari `ErModel` dan impor ke `ErModel`.
//! Headless: tanpa `Ui`. Impor tidak pernah panic pada input pengguna; baris
//! yang tidak dikenal dilewati dengan warning (kontrak sama dengan Mermaid).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use crate::diagram_mermaid::{ErColumn, ErEntity, ErModel, ErRelation, ParsedEr};

/// Nama polos `[A-Za-z_][A-Za-z0-9_]*` tidak perlu dikutip.
fn is_plain(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Kutip `"…"` bila perlu; `"` di dalam nama di-escape.
fn ident(name: &str) -> String {
    if is_plain(name) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// Tipe kolom: `unknown` bila kosong, dikutip bila ada spasi atau kurung.
fn column_type(ty: &str) -> String {
    let ty = ty.trim();
    if ty.is_empty() {
        "unknown".to_string()
    } else if ty.contains([' ', '(', ')', '"', ',']) {
        format!("\"{}\"", ty.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        ty.to_string()
    }
}

/// Catatan: `'…'` dengan `'` di-escape; multi-baris memakai `'''…'''`.
fn note_text(note: &str) -> String {
    if note.contains('\n') {
        format!("'''{}'''", note.replace("'''", "\\'''"))
    } else {
        format!("'{}'", note.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// DBML dari model; `table_notes` = komentar tabel (DiagramState::table_comments).
pub fn to_dbml(model: &ErModel, table_notes: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entity in &model.entities {
        let _ = writeln!(out, "Table {} {{", ident(&entity.name));
        for c in &entity.columns {
            let mut settings: Vec<&str> = Vec::new();
            if c.is_pk {
                settings.push("pk");
            }
            if c.nullable == Some(false) {
                settings.push("not null");
            }
            let _ = write!(out, "  {} {}", ident(&c.name), column_type(&c.type_name));
            if !settings.is_empty() {
                let _ = write!(out, " [{}]", settings.join(", "));
            }
            out.push('\n');
        }
        if let Some(note) = table_notes
            .get(&entity.name)
            .filter(|n| !n.trim().is_empty())
        {
            let _ = writeln!(out, "  Note: {}", note_text(note));
        }
        out.push_str("}\n\n");
        let titles = if entity.groups.is_empty() {
            entity.group.iter().collect::<Vec<_>>()
        } else {
            entity.groups.iter().collect()
        };
        for title in titles {
            groups.entry(title.as_str()).or_default().push(&entity.name);
        }
    }
    for r in &model.relations {
        let _ = write!(
            out,
            "Ref: {}.{} > {}.{}",
            ident(&r.child),
            ident(&r.child_column),
            ident(&r.parent),
            ident(&r.parent_column)
        );
        if r.inferred {
            out.push_str(" // inferred");
        }
        out.push('\n');
    }
    if !model.relations.is_empty() {
        out.push('\n');
    }
    for (title, members) in groups {
        let _ = writeln!(
            out,
            "TableGroup {} {{",
            format_args!("\"{}\"", title.replace('"', "\\\""))
        );
        for m in members {
            let _ = writeln!(out, "  {}", ident(m));
        }
        out.push_str("}\n\n");
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

// ─── Impor DBML ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// Kata polos (huruf, angka, `_`).
    Word(String),
    /// `"…"`: nama atau tipe yang dikutip.
    Quoted(String),
    /// `'…'` atau `'''…'''`.
    Str(String),
    /// `` `…` ``: ekspresi default.
    Expr(String),
    Sym(char),
    Newline,
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    line: usize,
}

/// Pecah teks DBML menjadi token. Err hanya untuk string/komentar yang tidak ditutup.
fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\n' => {
                out.push(Token {
                    tok: Tok::Newline,
                    line,
                });
                line += 1;
                i += 1;
            }
            c if c.is_whitespace() => i += 1,
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                let start = line;
                i += 2;
                loop {
                    match chars.get(i) {
                        None => {
                            return Err(format!("Unterminated comment starting at line {start}"));
                        }
                        Some('*') if chars.get(i + 1) == Some(&'/') => {
                            i += 2;
                            break;
                        }
                        Some('\n') => {
                            line += 1;
                            i += 1;
                        }
                        Some(_) => i += 1,
                    }
                }
            }
            '\'' if chars.get(i + 1) == Some(&'\'') && chars.get(i + 2) == Some(&'\'') => {
                let start = line;
                i += 3;
                let mut s = String::new();
                loop {
                    match chars.get(i) {
                        None => {
                            return Err(format!("Unterminated string starting at line {start}"));
                        }
                        Some('\\') if chars.get(i + 1).is_some() => {
                            s.push(chars[i + 1]);
                            i += 2;
                        }
                        Some('\'')
                            if chars.get(i + 1) == Some(&'\'')
                                && chars.get(i + 2) == Some(&'\'') =>
                        {
                            i += 3;
                            break;
                        }
                        Some(ch) => {
                            if *ch == '\n' {
                                line += 1;
                            }
                            s.push(*ch);
                            i += 1;
                        }
                    }
                }
                out.push(Token {
                    tok: Tok::Str(s),
                    line: start,
                });
            }
            '\'' | '"' | '`' => {
                let start = line;
                let quote = c;
                i += 1;
                let mut s = String::new();
                loop {
                    match chars.get(i) {
                        None | Some('\n') => {
                            return Err(format!("Unterminated string starting at line {start}"));
                        }
                        Some('\\') if chars.get(i + 1).is_some_and(|n| *n != '\n') => {
                            s.push(chars[i + 1]);
                            i += 2;
                        }
                        Some(ch) if *ch == quote => {
                            i += 1;
                            break;
                        }
                        Some(ch) => {
                            s.push(*ch);
                            i += 1;
                        }
                    }
                }
                let tok = match quote {
                    '"' => Tok::Quoted(s),
                    '`' => Tok::Expr(s),
                    _ => Tok::Str(s),
                };
                out.push(Token { tok, line: start });
            }
            c if c.is_alphanumeric() || c == '_' => {
                let mut s = String::new();
                while let Some(ch) = chars
                    .get(i)
                    .filter(|ch| ch.is_alphanumeric() || **ch == '_')
                {
                    s.push(*ch);
                    i += 1;
                }
                out.push(Token {
                    tok: Tok::Word(s),
                    line,
                });
            }
            _ => {
                out.push(Token {
                    tok: Tok::Sym(c),
                    line,
                });
                i += 1;
            }
        }
    }
    Ok(out)
}

/// Satu ujung relasi: (tabel tanpa schema, kolom); None bila komposit / rusak.
type Endpoint = (String, String);

struct DbmlParser {
    toks: Vec<Token>,
    pos: usize,
    warnings: Vec<String>,
}

impl DbmlParser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }

    fn peek_at(&self, n: usize) -> Option<&Tok> {
        self.toks.get(self.pos + n).map(|t| &t.tok)
    }

    fn line(&self) -> usize {
        self.toks
            .get(self.pos)
            .or_else(|| self.toks.last())
            .map_or(1, |t| t.line)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).map(|t| t.tok.clone());
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn is_sym(&self, c: char) -> bool {
        self.peek() == Some(&Tok::Sym(c))
    }

    fn eat_sym(&mut self, c: char) -> bool {
        if self.is_sym(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn skip_newlines(&mut self) {
        while self.peek() == Some(&Tok::Newline) {
            self.pos += 1;
        }
    }

    /// Lewati sampai akhir baris (newline ikut dimakan).
    fn skip_line(&mut self) {
        while let Some(t) = self.next() {
            if t == Tok::Newline {
                break;
            }
        }
    }

    /// Lewati blok `open … close` seimbang; token saat ini harus `open`.
    fn skip_balanced(&mut self, open: char, close: char) -> Result<(), String> {
        let start = self.line();
        let mut depth = 0usize;
        while let Some(t) = self.next() {
            match t {
                Tok::Sym(c) if c == open => depth += 1,
                Tok::Sym(c) if c == close => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err(format!("Unterminated block starting at line {start}"))
    }

    /// Nama (kata atau "dikutip").
    fn name(&mut self) -> Option<String> {
        match self.peek()? {
            Tok::Word(w) | Tok::Quoted(w) => {
                let w = w.clone();
                self.pos += 1;
                Some(w)
            }
            _ => None,
        }
    }

    /// Nama bertitik `a.b.c` → bagian-bagiannya.
    fn dotted(&mut self) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(first) = self.name() {
            parts.push(first);
            while self.is_sym('.') {
                self.pos += 1;
                match self.name() {
                    Some(p) => parts.push(p),
                    None => break,
                }
            }
        }
        parts
    }
}

fn word_is(tok: Option<&Tok>, word: &str) -> bool {
    matches!(tok, Some(Tok::Word(w)) if w.eq_ignore_ascii_case(word))
}

/// Arah relasi dari operator: (kiri adalah child?). `<>` = None (many-to-many).
#[derive(Clone, Copy, PartialEq)]
enum RefOp {
    LeftChild,
    RightChild,
    ManyToMany,
}

/// Tabel yang sedang dibangun beserta alias.
#[derive(Default)]
struct Collected {
    entities: Vec<ErEntity>,
    aliases: HashMap<String, String>,
    /// (child, child_col, parent, parent_col, baris)
    refs: Vec<(Endpoint, Endpoint, usize)>,
    groups: Vec<(String, Vec<String>)>,
}

impl DbmlParser {
    fn ref_op(&mut self) -> Option<RefOp> {
        match self.peek()? {
            Tok::Sym('>') => {
                self.pos += 1;
                Some(RefOp::LeftChild)
            }
            Tok::Sym('-') => {
                self.pos += 1;
                Some(RefOp::LeftChild)
            }
            Tok::Sym('<') => {
                self.pos += 1;
                if self.eat_sym('>') {
                    Some(RefOp::ManyToMany)
                } else {
                    Some(RefOp::RightChild)
                }
            }
            _ => None,
        }
    }

    /// Ujung relasi `[schema.]table.col`; komposit `(a, b)` → None + warning.
    fn endpoint(&mut self, line: usize) -> Option<Endpoint> {
        if self.is_sym('(') {
            self.warnings
                .push(format!("Line {line}: composite ref skipped"));
            return None;
        }
        let parts = self.dotted();
        if self.is_sym('(') {
            self.warnings
                .push(format!("Line {line}: composite ref skipped"));
            return None;
        }
        if parts.len() < 2 {
            self.warnings
                .push(format!("Line {line}: ref endpoint needs table.column"));
            return None;
        }
        let col = parts[parts.len() - 1].clone();
        let table = parts[parts.len() - 2].clone();
        Some((table, col))
    }

    /// `a.b OP c.d` lalu sisa baris dilewati.
    fn ref_body(&mut self, c: &mut Collected) {
        let line = self.line();
        let Some(left) = self.endpoint(line) else {
            self.skip_line();
            return;
        };
        let Some(op) = self.ref_op() else {
            self.warnings
                .push(format!("Line {line}: ref without >, < or -; skipped"));
            self.skip_line();
            return;
        };
        let Some(right) = self.endpoint(line) else {
            self.skip_line();
            return;
        };
        match op {
            RefOp::LeftChild => c.refs.push((left, right, line)),
            RefOp::RightChild => c.refs.push((right, left, line)),
            RefOp::ManyToMany => self
                .warnings
                .push(format!("Line {line}: many-to-many ref skipped")),
        }
        // Setting `[delete: cascade]` dan sisa baris tidak dipakai.
        if self.is_sym('[') && self.skip_balanced('[', ']').is_err() {
            self.warnings
                .push(format!("Line {line}: unterminated ref settings"));
        }
        if !self.is_sym('}') {
            self.skip_line();
        }
    }

    fn parse_ref(&mut self, c: &mut Collected) -> Result<(), String> {
        let start = self.line();
        self.pos += 1; // "Ref"
        // Nama opsional.
        if !self.is_sym(':') && !self.is_sym('{') {
            self.name();
        }
        if self.eat_sym(':') {
            self.ref_body(c);
            return Ok(());
        }
        if self.eat_sym('{') {
            loop {
                self.skip_newlines();
                match self.peek() {
                    None => return Err(format!("Unterminated block starting at line {start}")),
                    Some(Tok::Sym('}')) => {
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => self.ref_body(c),
                }
            }
        }
        self.warnings
            .push(format!("Line {start}: malformed Ref skipped"));
        self.skip_line();
        Ok(())
    }

    /// Tipe kolom: token sampai `[`, `}` atau akhir baris.
    fn column_type(&mut self) -> String {
        let mut ty = String::new();
        let mut prev_word = false;
        loop {
            match self.peek() {
                None | Some(Tok::Newline) | Some(Tok::Sym('[')) | Some(Tok::Sym('}')) => break,
                Some(Tok::Word(w)) => {
                    if prev_word {
                        ty.push(' ');
                    }
                    ty.push_str(w);
                    prev_word = true;
                }
                Some(Tok::Quoted(q)) | Some(Tok::Str(q)) | Some(Tok::Expr(q)) => {
                    if prev_word {
                        ty.push(' ');
                    }
                    ty.push_str(q);
                    prev_word = true;
                }
                Some(Tok::Sym(s)) => {
                    ty.push(*s);
                    prev_word = false;
                }
            }
            self.pos += 1;
        }
        ty
    }

    /// Setting kolom `[pk, not null, ref: > t.c, …]`.
    fn column_settings(
        &mut self,
        table: &str,
        column: &mut ErColumn,
        c: &mut Collected,
    ) -> Result<(), String> {
        let start = self.line();
        self.pos += 1; // "["
        loop {
            match self.peek() {
                None => return Err(format!("Unterminated settings starting at line {start}")),
                Some(Tok::Sym(']')) => {
                    self.pos += 1;
                    return Ok(());
                }
                Some(Tok::Sym(',')) | Some(Tok::Newline) => self.pos += 1,
                _ => {
                    // Satu setting: kata pertama menentukan jenisnya.
                    let first = match self.next() {
                        Some(Tok::Word(w)) => w.to_ascii_lowercase(),
                        _ => String::new(),
                    };
                    match first.as_str() {
                        "pk" => column.is_pk = true,
                        "primary" if word_is(self.peek(), "key") => {
                            self.pos += 1;
                            column.is_pk = true;
                        }
                        "not" if word_is(self.peek(), "null") => {
                            self.pos += 1;
                            column.nullable = Some(false);
                        }
                        "null" => column.nullable = Some(true),
                        "ref" if self.eat_sym(':') => {
                            let line = self.line();
                            match self.ref_op() {
                                Some(op) => {
                                    if let Some(other) = self.endpoint(line) {
                                        let me = (table.to_string(), column.name.clone());
                                        match op {
                                            RefOp::LeftChild => c.refs.push((me, other, line)),
                                            RefOp::RightChild => c.refs.push((other, me, line)),
                                            RefOp::ManyToMany => self.warnings.push(format!(
                                                "Line {line}: many-to-many ref skipped"
                                            )),
                                        }
                                    }
                                }
                                None => self
                                    .warnings
                                    .push(format!("Line {line}: inline ref without >, < or -")),
                            }
                        }
                        _ => {}
                    }
                    // Sisa setting ini (`default: …`, `note: '…'`) dilewati.
                    while !matches!(
                        self.peek(),
                        None | Some(Tok::Sym(',')) | Some(Tok::Sym(']'))
                    ) {
                        self.pos += 1;
                    }
                }
            }
        }
    }

    fn parse_table(&mut self, c: &mut Collected) -> Result<(), String> {
        let start = self.line();
        self.pos += 1; // "Table"
        let parts = self.dotted();
        let Some(name) = parts.last().cloned() else {
            self.warnings
                .push(format!("Line {start}: table without a name skipped"));
            self.skip_line();
            return Ok(());
        };
        if word_is(self.peek(), "as") {
            self.pos += 1;
            if let Some(alias) = self.name() {
                c.aliases.insert(alias, name.clone());
            }
        }
        if self.is_sym('[') {
            self.skip_balanced('[', ']')?;
        }
        self.skip_newlines();
        if !self.eat_sym('{') {
            self.warnings
                .push(format!("Line {start}: table {name} has no body; skipped"));
            self.skip_line();
            return Ok(());
        }
        let mut entity = ErEntity {
            name: name.clone(),
            ..Default::default()
        };
        loop {
            self.skip_newlines();
            match self.peek() {
                None => return Err(format!("Unterminated block starting at line {start}")),
                Some(Tok::Sym('}')) => {
                    self.pos += 1;
                    break;
                }
                Some(Tok::Word(w))
                    if (w.eq_ignore_ascii_case("indexes") || w.eq_ignore_ascii_case("note"))
                        && self.peek_at(1) == Some(&Tok::Sym('{')) =>
                {
                    self.pos += 1;
                    self.skip_balanced('{', '}')?;
                }
                Some(Tok::Word(w))
                    if w.eq_ignore_ascii_case("note")
                        && self.peek_at(1) == Some(&Tok::Sym(':')) =>
                {
                    self.skip_line();
                }
                Some(Tok::Word(_)) | Some(Tok::Quoted(_)) => {
                    let col_name = self.name().unwrap_or_default();
                    let mut column = ErColumn {
                        name: col_name,
                        type_name: self.column_type(),
                        ..Default::default()
                    };
                    if self.is_sym('[') {
                        self.column_settings(&name, &mut column, c)?;
                    }
                    // DBML: tanpa `not null` kolom boleh NULL; PK tidak pernah NULL.
                    if column.nullable.is_none() {
                        column.nullable = Some(!column.is_pk);
                    }
                    entity.columns.push(column);
                    if !self.is_sym('}') {
                        self.skip_line();
                    }
                }
                Some(_) => {
                    let line = self.line();
                    self.warnings.push(format!(
                        "Line {line}: unexpected text in table {name}; skipped"
                    ));
                    self.skip_line();
                }
            }
        }
        if c.entities.iter().any(|e| e.name == name) {
            self.warnings.push(format!(
                "Line {start}: table {name} is defined twice; the second definition is skipped"
            ));
        } else {
            c.entities.push(entity);
        }
        Ok(())
    }

    fn parse_group(&mut self, c: &mut Collected) -> Result<(), String> {
        let start = self.line();
        self.pos += 1; // "TableGroup"
        let title = self.dotted().last().cloned().unwrap_or_default();
        if self.is_sym('[') {
            self.skip_balanced('[', ']')?;
        }
        self.skip_newlines();
        if !self.eat_sym('{') {
            self.warnings
                .push(format!("Line {start}: TableGroup without a body skipped"));
            self.skip_line();
            return Ok(());
        }
        let mut members = Vec::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                None => return Err(format!("Unterminated block starting at line {start}")),
                Some(Tok::Sym('}')) => {
                    self.pos += 1;
                    break;
                }
                Some(Tok::Word(w)) if w.eq_ignore_ascii_case("note") => self.skip_line(),
                Some(Tok::Word(_)) | Some(Tok::Quoted(_)) => {
                    if let Some(m) = self.dotted().last().cloned() {
                        members.push(m);
                    }
                    if !self.is_sym('}') {
                        self.skip_line();
                    }
                }
                Some(_) => self.skip_line(),
            }
        }
        if !title.is_empty() {
            c.groups.push((title, members));
        }
        Ok(())
    }

    /// Blok top-level lain (`Enum`, `Project`, `Note`, …): lewati dengan warning.
    fn skip_unknown(&mut self) -> Result<(), String> {
        let line = self.line();
        let what = match self.peek() {
            Some(Tok::Word(w)) => w.clone(),
            _ => "text".to_string(),
        };
        self.warnings.push(format!("Line {line}: {what} skipped"));
        loop {
            match self.peek() {
                None | Some(Tok::Newline) => {
                    self.pos += 1;
                    return Ok(());
                }
                Some(Tok::Sym('{')) => return self.skip_balanced('{', '}'),
                _ => self.pos += 1,
            }
        }
    }
}

/// Parse DBML. Err hanya untuk blok atau string yang tidak ditutup (dengan
/// nomor baris); hal lain yang tidak dikenal menjadi warning.
pub fn parse_dbml(text: &str) -> Result<ParsedEr, String> {
    let mut p = DbmlParser {
        toks: tokenize(text)?,
        pos: 0,
        warnings: Vec::new(),
    };
    let mut c = Collected::default();
    loop {
        p.skip_newlines();
        let Some(tok) = p.peek() else {
            break;
        };
        if word_is(Some(tok), "table") {
            p.parse_table(&mut c)?;
        } else if word_is(Some(tok), "ref") {
            p.parse_ref(&mut c)?;
        } else if word_is(Some(tok), "tablegroup") {
            p.parse_group(&mut c)?;
        } else {
            p.skip_unknown()?;
        }
    }

    let resolve = |t: &str| c.aliases.get(t).cloned().unwrap_or_else(|| t.to_string());
    let mut relations = Vec::new();
    for ((ct, cc), (pt, pc), line) in &c.refs {
        let (child, parent) = (resolve(ct), resolve(pt));
        let known = |t: &str| c.entities.iter().any(|e| e.name == t);
        if !known(&child) || !known(&parent) {
            p.warnings.push(format!(
                "Line {line}: ref {child}.{cc} -> {parent}.{pc} names an unknown table; skipped"
            ));
            continue;
        }
        relations.push(ErRelation {
            child,
            child_column: cc.clone(),
            parent,
            parent_column: pc.clone(),
            inferred: false,
        });
    }
    let mut entities = c.entities;
    for r in &relations {
        if let Some(col) = entities
            .iter_mut()
            .find(|e| e.name == r.child)
            .and_then(|e| e.columns.iter_mut().find(|col| col.name == r.child_column))
        {
            col.is_fk = true;
        }
    }
    for (title, members) in &c.groups {
        for m in members {
            let m = resolve(m);
            if let Some(e) = entities.iter_mut().find(|e| e.name == m) {
                if !e.groups.contains(title) {
                    e.groups.push(title.clone());
                }
                if e.group.is_none() {
                    e.group = Some(title.clone());
                }
            }
        }
    }
    Ok(ParsedEr {
        model: ErModel {
            entities,
            relations,
        },
        warnings: p.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram_mermaid::{ErColumn, ErEntity, ErRelation};

    fn col(name: &str, ty: &str, pk: bool, nullable: Option<bool>) -> ErColumn {
        ErColumn {
            name: name.into(),
            type_name: ty.into(),
            is_pk: pk,
            is_fk: false,
            nullable,
        }
    }

    fn entity(name: &str, columns: Vec<ErColumn>, groups: &[&str]) -> ErEntity {
        ErEntity {
            name: name.into(),
            columns,
            groups: groups.iter().map(|g| g.to_string()).collect(),
            group: groups.first().map(|g| g.to_string()),
        }
    }

    #[test]
    fn table_with_pk_and_not_null() {
        let model = ErModel {
            entities: vec![entity(
                "users",
                vec![
                    col("id", "int", true, Some(false)),
                    col("email", "varchar", false, Some(false)),
                    col("bio", "text", false, Some(true)),
                ],
                &[],
            )],
            relations: vec![],
        };
        let out = to_dbml(&model, &HashMap::new());
        assert!(
            out.contains("Table users {\n  id int [pk, not null]\n  email varchar [not null]\n  bio text\n}\n"),
            "{out}"
        );
    }

    #[test]
    fn odd_names_are_quoted() {
        let model = ErModel {
            entities: vec![entity(
                "order items",
                vec![
                    col("unit price", "decimal(10,2)", false, None),
                    col("misc", "", false, None),
                ],
                &[],
            )],
            relations: vec![],
        };
        let out = to_dbml(&model, &HashMap::new());
        assert!(out.contains("Table \"order items\" {"), "{out}");
        assert!(
            out.contains("  \"unit price\" \"decimal(10,2)\"\n"),
            "{out}"
        );
        assert!(out.contains("  misc unknown\n"), "{out}");
    }

    #[test]
    fn relations_and_groups() {
        let model = ErModel {
            entities: vec![
                entity("customers", vec![col("id", "int", true, None)], &["Sales"]),
                entity(
                    "orders",
                    vec![
                        col("id", "int", true, None),
                        col("customer_id", "int", false, None),
                    ],
                    &["Sales"],
                ),
                entity("audit", vec![col("order_id", "int", false, None)], &[]),
            ],
            relations: vec![
                ErRelation {
                    child: "orders".into(),
                    child_column: "customer_id".into(),
                    parent: "customers".into(),
                    parent_column: "id".into(),
                    inferred: false,
                },
                ErRelation {
                    child: "audit".into(),
                    child_column: "order_id".into(),
                    parent: "orders".into(),
                    parent_column: "id".into(),
                    inferred: true,
                },
            ],
        };
        let out = to_dbml(&model, &HashMap::new());
        assert!(
            out.contains("Ref: orders.customer_id > customers.id\n"),
            "{out}"
        );
        assert!(
            out.contains("Ref: audit.order_id > orders.id // inferred\n"),
            "{out}"
        );
        assert!(
            out.contains("TableGroup \"Sales\" {\n  customers\n  orders\n}\n"),
            "{out}"
        );
    }

    #[test]
    fn notes_are_escaped() {
        let model = ErModel {
            entities: vec![entity("users", vec![col("id", "int", true, None)], &[])],
            relations: vec![],
        };
        let mut notes = HashMap::new();
        notes.insert("users".to_string(), "it's the main table".to_string());
        let out = to_dbml(&model, &notes);
        assert!(out.contains("  Note: 'it\\'s the main table'\n"), "{out}");
    }

    fn entity_of<'a>(p: &'a ParsedEr, name: &str) -> &'a ErEntity {
        p.model
            .entities
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("no entity {name}: {:?}", p.model.entities))
    }

    fn rel(p: &ParsedEr) -> Vec<String> {
        p.model
            .relations
            .iter()
            .map(|r| {
                format!(
                    "{}.{}>{}.{}",
                    r.child, r.child_column, r.parent, r.parent_column
                )
            })
            .collect()
    }

    #[test]
    fn simple_table_and_ref() {
        let p = parse_dbml(
            "Table users {\n  id int [pk]\n  email varchar(255) [not null, unique]\n}\nTable orders {\n  id int [pk, increment]\n  user_id int\n}\nRef: orders.user_id > users.id\n",
        )
        .unwrap();
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        let users = entity_of(&p, "users");
        assert_eq!(users.columns[0].name, "id");
        assert!(users.columns[0].is_pk);
        assert_eq!(users.columns[1].type_name, "varchar(255)");
        assert_eq!(users.columns[1].nullable, Some(false));
        let orders = entity_of(&p, "orders");
        assert!(orders.columns[1].is_fk);
        assert_eq!(orders.columns[1].nullable, Some(true));
        assert_eq!(rel(&p), ["orders.user_id>users.id"]);
    }

    #[test]
    fn inline_ref_settings() {
        let p = parse_dbml(
            "Table users { id int [pk] }\nTable posts {\n  id int [pk]\n  author_id int [ref: > users.id, note: 'who wrote it']\n}\nTable profiles {\n  user_id int [ref: - users.id]\n}\nTable tags {\n  id int [pk, ref: < post_tags.tag_id]\n}\nTable post_tags { tag_id int }\n",
        )
        .unwrap();
        let mut r = rel(&p);
        r.sort();
        assert_eq!(
            r,
            [
                "post_tags.tag_id>tags.id",
                "posts.author_id>users.id",
                "profiles.user_id>users.id"
            ]
        );
    }

    #[test]
    fn alias_and_schema_qualified_names() {
        let p = parse_dbml(
            "Table public.users as U {\n  id int [pk]\n}\nTable \"shop\".\"order items\" {\n  user_id int\n}\nRef: \"order items\".user_id > U.id\n",
        )
        .unwrap();
        assert!(p.model.entities.iter().any(|e| e.name == "users"));
        assert!(p.model.entities.iter().any(|e| e.name == "order items"));
        assert_eq!(rel(&p), ["order items.user_id>users.id"]);
    }

    #[test]
    fn long_form_ref_block() {
        let p = parse_dbml(
            "Table a { id int [pk] }\nTable b { a_id int }\nTable c { a_id int }\nRef fk_ab {\n  b.a_id > a.id [delete: cascade]\n  a.id < c.a_id\n}\n",
        )
        .unwrap();
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        let mut r = rel(&p);
        r.sort();
        assert_eq!(r, ["b.a_id>a.id", "c.a_id>a.id"]);
    }

    #[test]
    fn many_to_many_is_warning() {
        let p = parse_dbml(
            "Table a { id int }\nTable b { id int }\nRef: a.id <> b.id\nRef: (a.id, a.x) > b.id\n",
        )
        .unwrap();
        assert!(p.model.relations.is_empty());
        assert!(
            p.warnings.iter().any(|w| w.contains("many-to-many")),
            "{:?}",
            p.warnings
        );
        assert!(
            p.warnings.iter().any(|w| w.contains("composite")),
            "{:?}",
            p.warnings
        );
    }

    #[test]
    fn table_group_sets_groups() {
        let p = parse_dbml(
            "Table users { id int }\nTable orders { id int }\nTableGroup Sales {\n  users\n  orders\n}\nTableGroup \"All tables\" { users }\n",
        )
        .unwrap();
        let users = entity_of(&p, "users");
        assert_eq!(users.groups, ["Sales", "All tables"]);
        assert_eq!(users.group.as_deref(), Some("Sales"));
        assert_eq!(entity_of(&p, "orders").groups, ["Sales"]);
    }

    #[test]
    fn enum_project_note_skipped_with_warnings() {
        let p = parse_dbml(
            "Project shop {\n  database_type: 'PostgreSQL'\n  Note: '''\n  # Shop\n  '''\n}\nEnum status {\n  active\n  \"on hold\" [note: 'paused']\n}\nNote readme {\n  'hello'\n}\nTable users { id int }\n",
        )
        .unwrap();
        assert_eq!(p.model.entities.len(), 1);
        for what in ["Project", "Enum", "Note"] {
            assert!(
                p.warnings.iter().any(|w| w.contains(what)),
                "{what}: {:?}",
                p.warnings
            );
        }
    }

    #[test]
    fn unterminated_block_is_error_with_line() {
        let err = parse_dbml("Table ok { id int }\n\nTable users {\n  id int\n").unwrap_err();
        assert!(err.contains("line 3"), "{err}");
        let err = parse_dbml("Table t {\n  note text [note: 'oops]\n}\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
    }

    #[test]
    fn hostile_input_never_panics() {
        for text in [
            "",
            "}}}}",
            "Table",
            "Table {",
            "Ref:",
            "Ref: a.",
            "Table t [",
            "[[[[",
            "Table t { a [ref: > ] }",
            "Table t { a int [ref: }",
            "\u{0}\u{1}'''",
            "TableGroup",
            "Table t as",
        ] {
            let _ = parse_dbml(text);
        }
    }

    #[test]
    fn dbdiagram_io_sample_imports() {
        let text = r#"// Sample from dbdiagram.io
Project ecommerce {
  database_type: 'PostgreSQL'
  Note: 'Online shop'
}

Enum order_status {
  created
  shipped [note: 'on the way']
}

Table public.users as U {
  id integer [pk, increment]
  full_name varchar
  email varchar [unique, not null]
  created_at timestamp [default: `now()`]
  Note: 'Registered customers'
}

Table merchants {
  id int
  country_code int
  merchant_name varchar
  admin_id int [ref: > U.id]
  indexes {
    (id, country_code) [pk]
  }
}

Table orders [headercolor: #3498DB] {
  id int [pk]
  user_id int [not null]
  status order_status
  /* multi-line
     comment */
}

Ref order_user: orders.user_id > U.id [delete: cascade]

Ref {
  merchants.country_code > countries.code
}

Table countries {
  code int [pk]
  name varchar
}

TableGroup commerce {
  orders
  merchants
}
"#;
        let p = parse_dbml(text).unwrap();
        let mut names: Vec<&str> = p.model.entities.iter().map(|e| e.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["countries", "merchants", "orders", "users"]);
        let mut r = rel(&p);
        r.sort();
        assert_eq!(
            r,
            [
                "merchants.admin_id>users.id",
                "merchants.country_code>countries.code",
                "orders.user_id>users.id"
            ]
        );
        assert_eq!(entity_of(&p, "users").columns.len(), 4);
        assert_eq!(entity_of(&p, "merchants").columns.len(), 4);
        assert_eq!(entity_of(&p, "orders").groups, ["commerce"]);
        assert!(p.warnings.iter().any(|w| w.contains("Project")));
        assert!(p.warnings.iter().any(|w| w.contains("Enum")));
    }

    #[test]
    fn dbml_round_trip() {
        use crate::models::structs::{DiagramColumn, DiagramNode, DiagramState, ForeignKey};
        let meta = |n: &str, t: &str, pk: bool, nullable: bool| DiagramColumn {
            name: n.into(),
            type_name: t.into(),
            is_pk: pk,
            nullable: Some(nullable),
        };
        let mut state = DiagramState::default();
        state.nodes.push(DiagramNode {
            id: "users".into(),
            title: "users".into(),
            columns: vec!["id".into(), "email".into()],
            column_meta: vec![
                meta("id", "integer", true, false),
                meta("email", "varchar(255)", false, true),
            ],
            ..Default::default()
        });
        state.nodes.push(DiagramNode {
            id: "orders".into(),
            title: "orders".into(),
            columns: vec!["id".into(), "user_id".into(), "total".into()],
            column_meta: vec![
                meta("id", "bigint", true, false),
                meta("user_id", "integer", false, false),
                meta("total", "numeric(10,2)", false, true),
            ],
            foreign_keys: vec![ForeignKey {
                constraint_name: "fk".into(),
                table_name: "orders".into(),
                column_name: "user_id".into(),
                referenced_table_name: "users".into(),
                referenced_column_name: "id".into(),
            }],
            ..Default::default()
        });
        let model = ErModel::from_diagram(&state);
        let text = to_dbml(&model, &HashMap::new());
        let parsed = parse_dbml(&text).unwrap();
        assert!(parsed.warnings.is_empty(), "{:?}\n{text}", parsed.warnings);
        let key = |m: &ErModel| -> Vec<(String, Vec<(String, String, bool, Option<bool>)>)> {
            m.entities
                .iter()
                .map(|e| {
                    (
                        e.name.clone(),
                        e.columns
                            .iter()
                            .map(|c| (c.name.clone(), c.type_name.clone(), c.is_pk, c.nullable))
                            .collect(),
                    )
                })
                .collect()
        };
        assert_eq!(key(&parsed.model), key(&model), "{text}");
        assert_eq!(parsed.model.relations, model.relations, "{text}");
    }
}
