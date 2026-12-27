//! Completion GraphQL berbasis posisi kursor. Murni (tanpa I/O): memindai
//! teks sebelum kursor, menentukan konteks (selection set tipe apa, argumen
//! field apa, type condition), lalu menyusun daftar saran dari skema.
//! Teks setengah jadi atau kurung tak seimbang tidak boleh membuat panik.

use super::{GqlKind, GqlSchema};

#[derive(Clone, Debug, PartialEq)]
pub enum GqlContext {
    /// Di luar kurung kurawal: kata kunci operasi.
    Root,
    /// Di dalam selection set tipe ini.
    Selection {
        type_name: String,
    },
    Arguments {
        type_name: String,
        field: String,
    },
    /// Setelah "... on " / "fragment X on ".
    TypeCondition,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub insert: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completions {
    pub items: Vec<CompletionItem>,
    /// Rentang byte awalan yang akan diganti saat item dipilih.
    pub replace: std::ops::Range<usize>,
}

/// Posisi token sebelumnya yang relevan untuk spread/fragment/type condition.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Prev {
    Other,
    Spread,
    SpreadOn,
    Fragment,
    FragmentName,
    FragmentOn,
}

/// Kurung `(` yang sedang terbuka.
#[derive(Clone, Debug)]
struct Paren {
    /// `Some((tipe, field))` bila argumen sebuah field; `None` untuk definisi
    /// variabel operasi atau argumen directive.
    field: Option<(String, String)>,
    /// Kedalaman `{`/`[` di dalam nilai argumen.
    nest: usize,
    /// Setelah `:` (sedang menulis nilai, bukan nama argumen).
    after_colon: bool,
}

struct Scanner<'a> {
    schema: &'a GqlSchema,
    stack: Vec<String>,
    last_field: Option<String>,
    type_cond: Option<String>,
    op_kind: Option<String>,
    prev: Prev,
    paren: Option<Paren>,
    directive_pending: bool,
    /// Teks berakhir di dalam string atau komentar.
    inside_literal: bool,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Indeks byte dijepit ke panjang teks dan ke batas karakter.
fn clamp(query: &str, cursor: usize) -> usize {
    let mut c = cursor.min(query.len());
    while c > 0 && !query.is_char_boundary(c) {
        c -= 1;
    }
    c
}

/// Awal identifier yang sedang diketik tepat sebelum `end`.
fn prefix_start(query: &str, end: usize) -> usize {
    let mut start = end;
    for (i, c) in query[..end].char_indices().rev() {
        if is_ident_char(c) {
            start = i;
        } else {
            break;
        }
    }
    start
}

impl<'a> Scanner<'a> {
    fn new(schema: &'a GqlSchema) -> Self {
        Self {
            schema,
            stack: Vec::new(),
            last_field: None,
            type_cond: None,
            op_kind: None,
            prev: Prev::Other,
            paren: None,
            directive_pending: false,
            inside_literal: false,
        }
    }

    fn root_type(&self) -> String {
        let s = self.schema;
        match self.op_kind.as_deref() {
            Some("mutation") => s.mutation_type.clone(),
            Some("subscription") => s.subscription_type.clone(),
            _ => s.query_type.clone(),
        }
        .unwrap_or_default()
    }

    fn field_type(&self, field: &str) -> String {
        let Some(top) = self.stack.last().filter(|t| !t.is_empty()) else {
            return String::new();
        };
        self.schema
            .field(top, field)
            .map(|f| f.ty.named().to_string())
            .unwrap_or_default()
    }

    fn scan(&mut self, text: &str) {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i].1;
            if c.is_whitespace() || (c == ',' && self.paren.is_none()) {
                i += 1;
                continue;
            }
            match c {
                '#' => {
                    // Komentar sampai akhir baris.
                    while i < chars.len() && chars[i].1 != '\n' {
                        i += 1;
                    }
                    if i >= chars.len() {
                        self.inside_literal = true;
                    }
                }
                '"' => {
                    i = self.skip_string(&chars, i);
                    self.value_done();
                    continue;
                }
                '.' => {
                    let spread = chars.get(i + 1).is_some_and(|x| x.1 == '.')
                        && chars.get(i + 2).is_some_and(|x| x.1 == '.');
                    if spread {
                        if self.paren.is_none() {
                            self.prev = Prev::Spread;
                            self.type_cond = None;
                        }
                        i += 3;
                        continue;
                    }
                }
                '$' | '@' => {
                    let mut j = i + 1;
                    while j < chars.len() && is_ident_char(chars[j].1) {
                        j += 1;
                    }
                    if c == '@' && self.paren.is_none() {
                        self.directive_pending = true;
                    } else {
                        self.value_done();
                    }
                    i = j;
                    continue;
                }
                c if is_ident_start(c) || c.is_ascii_digit() || c == '-' => {
                    let mut j = i + 1;
                    // Angka boleh memuat `.` (1.5); identifier tidak.
                    let number = !is_ident_start(c);
                    while j < chars.len()
                        && (is_ident_char(chars[j].1) || (number && chars[j].1 == '.'))
                    {
                        j += 1;
                    }
                    let start = chars[i].0;
                    let end = chars.get(j).map(|x| x.0).unwrap_or(text.len());
                    let word = &text[start..end];
                    if is_ident_start(c) {
                        self.ident(word);
                    } else {
                        self.value_done();
                    }
                    i = j;
                    continue;
                }
                _ => {}
            }
            if i < chars.len() {
                self.punct(chars[i].1);
            }
            i += 1;
        }
    }

    /// Lewati string biasa atau block string mulai di `i`; kembalikan indeks
    /// setelah penutup. Tanpa penutup → teks berakhir di dalam string.
    fn skip_string(&mut self, chars: &[(usize, char)], i: usize) -> usize {
        let is_q = |k: usize| chars.get(k).is_some_and(|x| x.1 == '"');
        if is_q(i + 1) && is_q(i + 2) {
            let mut k = i + 3;
            while k < chars.len() {
                if chars[k].1 == '\\' && is_q(k + 1) && is_q(k + 2) && is_q(k + 3) {
                    k += 4;
                    continue;
                }
                if is_q(k) && is_q(k + 1) && is_q(k + 2) {
                    return k + 3;
                }
                k += 1;
            }
            self.inside_literal = true;
            return chars.len();
        }
        let mut k = i + 1;
        while k < chars.len() {
            match chars[k].1 {
                '\\' => k += 2,
                '"' => return k + 1,
                _ => k += 1,
            }
        }
        self.inside_literal = true;
        chars.len()
    }

    /// Satu nilai argumen selesai: berikutnya boleh nama argumen lagi.
    fn value_done(&mut self) {
        if let Some(p) = self.paren.as_mut()
            && p.nest == 0
        {
            p.after_colon = false;
        }
    }

    fn ident(&mut self, word: &str) {
        if let Some(p) = self.paren.as_mut() {
            // Nilai selesai, atau nama argumen yang menunggu `:`; keduanya
            // bukan posisi nilai.
            if p.nest == 0 {
                p.after_colon = false;
            }
            return;
        }
        match self.prev {
            Prev::Spread if word == "on" => {
                self.prev = Prev::SpreadOn;
                return;
            }
            Prev::SpreadOn | Prev::FragmentOn => {
                self.type_cond = Some(word.to_string());
                self.prev = Prev::Other;
                return;
            }
            Prev::Spread => {
                // Spread fragment bernama (`...UserFields`).
                self.prev = Prev::Other;
                self.last_field = None;
                return;
            }
            Prev::Fragment => {
                self.prev = Prev::FragmentName;
                return;
            }
            Prev::FragmentName => {
                self.prev = if word == "on" {
                    Prev::FragmentOn
                } else {
                    Prev::Other
                };
                return;
            }
            Prev::Other => {}
        }
        if self.stack.is_empty() {
            match word {
                "query" | "mutation" | "subscription" => self.op_kind = Some(word.to_string()),
                "fragment" => self.prev = Prev::Fragment,
                _ => {}
            }
            return;
        }
        self.last_field = Some(word.to_string());
        self.type_cond = None;
    }

    fn punct(&mut self, c: char) {
        if let Some(p) = self.paren.as_mut() {
            match c {
                '{' | '[' => p.nest += 1,
                '}' | ']' => {
                    p.nest = p.nest.saturating_sub(1);
                    if p.nest == 0 {
                        p.after_colon = false;
                    }
                }
                ':' if p.nest == 0 => p.after_colon = true,
                ',' if p.nest == 0 => p.after_colon = false,
                ')' if p.nest == 0 => {
                    self.paren = None;
                    self.directive_pending = false;
                }
                _ => {}
            }
            return;
        }
        match c {
            '{' => {
                let ty = if self.stack.is_empty() {
                    self.type_cond.take().unwrap_or_else(|| self.root_type())
                } else if let Some(t) = self.type_cond.take() {
                    t
                } else {
                    match self.last_field.take() {
                        Some(f) => self.field_type(&f),
                        None => String::new(),
                    }
                };
                self.stack.push(ty);
                self.last_field = None;
                self.prev = Prev::Other;
                self.directive_pending = false;
            }
            '}' => {
                self.stack.pop();
                self.last_field = None;
                self.type_cond = None;
                self.prev = Prev::Other;
                self.directive_pending = false;
                if self.stack.is_empty() {
                    self.op_kind = None;
                }
            }
            '(' => {
                let field = if self.directive_pending {
                    None
                } else {
                    match (self.stack.last(), self.last_field.as_ref()) {
                        (Some(top), Some(f)) if !top.is_empty() => Some((top.clone(), f.clone())),
                        _ => None,
                    }
                };
                self.paren = Some(Paren {
                    field,
                    nest: 0,
                    after_colon: false,
                });
            }
            _ => {}
        }
    }

    fn context(&self) -> GqlContext {
        if self.inside_literal {
            return GqlContext::Unknown;
        }
        if let Some(p) = &self.paren {
            return match &p.field {
                Some((t, f)) if p.nest == 0 && !p.after_colon => GqlContext::Arguments {
                    type_name: t.clone(),
                    field: f.clone(),
                },
                _ => GqlContext::Unknown,
            };
        }
        match self.prev {
            Prev::SpreadOn | Prev::FragmentOn => return GqlContext::TypeCondition,
            Prev::Spread | Prev::Fragment | Prev::FragmentName => return GqlContext::Unknown,
            Prev::Other => {}
        }
        match self.stack.last() {
            None => GqlContext::Root,
            Some(t) if t.is_empty() => GqlContext::Unknown,
            Some(t) => GqlContext::Selection {
                type_name: t.clone(),
            },
        }
    }
}

/// Konteks dan awal awalan identifier di posisi kursor.
fn analyse(schema: &GqlSchema, query: &str, cursor: usize) -> (GqlContext, usize, usize) {
    let end = clamp(query, cursor);
    let start = prefix_start(query, end);
    // Awalan setelah `$`/`@` adalah variabel/directive, bukan field.
    if query[..start].ends_with('$') || query[..start].ends_with('@') {
        return (GqlContext::Unknown, start, end);
    }
    let mut s = Scanner::new(schema);
    s.scan(&query[..start]);
    (s.context(), start, end)
}

pub fn context_at(schema: &GqlSchema, query: &str, cursor: usize) -> GqlContext {
    analyse(schema, query, cursor).0
}

fn item(
    label: impl Into<String>,
    detail: impl Into<String>,
    insert: impl Into<String>,
) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        detail: detail.into(),
        insert: insert.into(),
    }
}

fn kind_of<'a>(schema: &'a GqlSchema, name: &str) -> Option<&'a GqlKind> {
    schema.types.get(name).map(|t| &t.kind)
}

fn items_for(schema: &GqlSchema, ctx: &GqlContext) -> Vec<CompletionItem> {
    match ctx {
        GqlContext::Root => ["query", "mutation", "subscription", "fragment"]
            .iter()
            .map(|k| item(*k, "keyword", format!("{k} ")))
            .collect(),
        GqlContext::Selection { type_name } => {
            let Some(t) = schema.types.get(type_name) else {
                return Vec::new();
            };
            let mut fields: Vec<_> = t.fields.iter().collect();
            // Field deprecated di akhir, urutan lain tetap.
            fields.sort_by_key(|f| f.deprecated);
            let mut out: Vec<CompletionItem> = fields
                .into_iter()
                .map(|f| {
                    let args = if f.args.is_empty() {
                        String::new()
                    } else {
                        let list: Vec<String> = f
                            .args
                            .iter()
                            .map(|a| format!("{}: {}", a.name, a.ty.display()))
                            .collect();
                        format!("({})", list.join(", "))
                    };
                    let mut detail = format!("{}{}: {}", f.name, args, f.ty.display());
                    if f.deprecated {
                        detail.push_str(" (deprecated)");
                    }
                    // Tipe komposit butuh selection set.
                    let composite = matches!(
                        kind_of(schema, f.ty.named()),
                        Some(GqlKind::Object | GqlKind::Interface | GqlKind::Union)
                    );
                    let insert = if composite {
                        format!("{} {{ }}", f.name)
                    } else {
                        f.name.clone()
                    };
                    item(f.name.clone(), detail, insert)
                })
                .collect();
            out.push(item("__typename", "__typename: String!", "__typename"));
            if matches!(t.kind, GqlKind::Interface | GqlKind::Union) {
                out.push(item("... on", "inline fragment", "... on "));
            }
            out
        }
        GqlContext::Arguments { type_name, field } => schema
            .field(type_name, field)
            .map(|f| {
                f.args
                    .iter()
                    .map(|a| {
                        let mut detail = a.ty.display();
                        if let Some(d) = &a.default {
                            detail.push_str(&format!(" = {d}"));
                        }
                        item(a.name.clone(), detail, format!("{}: ", a.name))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        GqlContext::TypeCondition => schema
            .user_types()
            .filter(|t| {
                matches!(
                    t.kind,
                    GqlKind::Object | GqlKind::Interface | GqlKind::Union
                )
            })
            .map(|t| {
                let kind = match t.kind {
                    GqlKind::Interface => "interface",
                    GqlKind::Union => "union",
                    _ => "type",
                };
                item(t.name.clone(), kind, t.name.clone())
            })
            .collect(),
        GqlContext::Unknown => Vec::new(),
    }
}

/// Saring dengan awalan: cocok di depan (tanpa beda huruf besar) dulu, lalu
/// yang mengandung awalan.
fn filter(items: Vec<CompletionItem>, prefix: &str) -> Vec<CompletionItem> {
    if prefix.is_empty() {
        return items;
    }
    let p = prefix.to_ascii_lowercase();
    let (mut head, rest): (Vec<_>, Vec<_>) = items
        .into_iter()
        .filter(|i| i.label.to_ascii_lowercase().contains(&p))
        .partition(|i| i.label.to_ascii_lowercase().starts_with(&p));
    head.extend(rest);
    head
}

pub fn complete(schema: &GqlSchema, query: &str, cursor: usize) -> Completions {
    let (ctx, start, end) = analyse(schema, query, cursor);
    let items = filter(items_for(schema, &ctx), &query[start..end]);
    Completions {
        items,
        replace: start..end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphql::tests::fixture;

    fn labels(c: &Completions) -> Vec<&str> {
        c.items.iter().map(|i| i.label.as_str()).collect()
    }

    /// Kursor di posisi `|` dalam teks.
    fn at(text: &str) -> (String, usize) {
        let pos = text.find('|').expect("cursor marker");
        (text.replacen('|', "", 1), pos)
    }

    #[test]
    fn root_offers_operation_keywords() {
        let s = fixture();
        let c = complete(&s, "", 0);
        assert_eq!(
            labels(&c),
            vec!["query", "mutation", "subscription", "fragment"]
        );
        let (q, pos) = at("mu|");
        let c = complete(&s, &q, pos);
        assert_eq!(labels(&c), vec!["mutation"]);
        assert_eq!(c.replace, 0..2);
    }

    #[test]
    fn top_level_selection_offers_query_fields() {
        let s = fixture();
        let (q, pos) = at("{ us|");
        let c = complete(&s, &q, pos);
        assert_eq!(labels(&c)[0], "user");
        assert!(labels(&c).contains(&"users"));
        assert_eq!(c.replace, 2..4);
        assert_eq!(&q[c.replace.clone()], "us");
        assert_eq!(c.items[0].insert, "user { }");
        assert_eq!(c.items[0].detail, "user(id: ID!): User");
    }

    #[test]
    fn nested_selection_uses_field_type() {
        let s = fixture();
        let (q, pos) = at("{ user(id: 1) { po| } }");
        assert_eq!(
            context_at(&s, &q, pos),
            GqlContext::Selection {
                type_name: "User".into()
            }
        );
        let c = complete(&s, &q, pos);
        assert_eq!(labels(&c), vec!["posts"]);
        // Alias tetap memakai nama field sebenarnya.
        let (q, pos) = at("query { me: user(id: \"1\") { posts { ti| } } }");
        assert_eq!(labels(&complete(&s, &q, pos)), vec!["title"]);
        // Deprecated paling akhir; skalar tanpa `{ }`.
        let (q, pos) = at("{ user { |");
        let c = complete(&s, &q, pos);
        let l = labels(&c);
        assert_eq!(l[l.len() - 2], "legacyName");
        assert_eq!(l[l.len() - 1], "__typename");
        assert_eq!(c.items[1].insert, "name");
    }

    #[test]
    fn arguments_offer_arg_names() {
        let s = fixture();
        let (q, pos) = at("{ user(| ");
        assert_eq!(
            context_at(&s, &q, pos),
            GqlContext::Arguments {
                type_name: "Query".into(),
                field: "user".into()
            }
        );
        let c = complete(&s, &q, pos);
        assert_eq!(labels(&c), vec!["id"]);
        assert_eq!(c.items[0].insert, "id: ");
        // Posisi nilai bukan nama argumen.
        let (q, pos) = at("{ user(id: |");
        assert_eq!(context_at(&s, &q, pos), GqlContext::Unknown);
        // Definisi variabel operasi bukan argumen field.
        let (q, pos) = at("query Q(|");
        assert_eq!(context_at(&s, &q, pos), GqlContext::Unknown);
    }

    #[test]
    fn mutation_uses_mutation_type() {
        let s = fixture();
        let (q, pos) = at("mutation { cr|");
        assert_eq!(labels(&complete(&s, &q, pos)), vec!["createUser"]);
        // Setelah operasi selesai, operasi berikutnya kembali ke Query.
        let (q, pos) = at("mutation { createUser(name: \"a\") { id } }\n{ us|");
        assert_eq!(labels(&complete(&s, &q, pos))[0], "user");
    }

    #[test]
    fn type_condition_offers_types() {
        let s = fixture();
        let (q, pos) = at("{ node(id: 1) { ... on |");
        assert_eq!(context_at(&s, &q, pos), GqlContext::TypeCondition);
        let l: Vec<String> = complete(&s, &q, pos)
            .items
            .into_iter()
            .map(|i| i.label)
            .collect();
        assert!(l.contains(&"User".to_string()));
        assert!(l.contains(&"Node".to_string()));
        assert!(!l.contains(&"Role".to_string()));
        assert!(!l.iter().any(|n| n.starts_with("__")));
        // Inline fragment membuka selection tipe itu.
        let (q, pos) = at("{ node(id: 1) { ... on Post { ti| } } }");
        assert_eq!(labels(&complete(&s, &q, pos)), vec!["title"]);
        // Interface menawarkan inline fragment.
        let (q, pos) = at("{ node(id: 1) { |");
        assert!(labels(&complete(&s, &q, pos)).contains(&"... on"));
        // Definisi fragment.
        let (q, pos) = at("fragment F on |");
        assert_eq!(context_at(&s, &q, pos), GqlContext::TypeCondition);
        let (q, pos) = at("fragment F on User { na|");
        // `__typename` juga cocok dengan "na"; field tipe itu tetap di depan.
        let done = complete(&s, &q, pos);
        let got = labels(&done);
        assert_eq!(got[..2], ["name", "legacyName"]);
    }

    #[test]
    fn context_ignores_strings_and_comments() {
        let s = fixture();
        let (q, pos) = at("{ user(id: \"x{|");
        assert_eq!(context_at(&s, &q, pos), GqlContext::Unknown);
        let (q, pos) = at("{ user(id: \"\"\"a { |");
        assert_eq!(context_at(&s, &q, pos), GqlContext::Unknown);
        let (q, pos) = at("{ # user { |");
        assert_eq!(context_at(&s, &q, pos), GqlContext::Unknown);
        // `# {` tidak menambah tingkat selection.
        let (q, pos) = at("{ # user {\n us|");
        assert_eq!(labels(&complete(&s, &q, pos))[0], "user");
        // Kurung kurawal di dalam string tidak dihitung.
        let (q, pos) = at("{ user(id: \"}{\") { po|");
        assert_eq!(labels(&complete(&s, &q, pos)), vec!["posts"]);
    }

    #[test]
    fn unbalanced_input_is_safe() {
        let s = fixture();
        for text in [
            "}}}{",
            "{ user(id: \"x{\" ",
            "",
            ")))(((",
            "{ user(id: {a: [1, {b: 2}]}) { ",
            "...",
            "@",
            "$",
        ] {
            for cursor in 0..=text.len() + 3 {
                let _ = complete(&s, text, cursor);
            }
        }
        // Lewat akhir teks dijepit.
        let c = complete(&s, "{ us", 99);
        assert_eq!(c.replace, 2..4);
        // Batas karakter multi-byte.
        let _ = complete(&s, "{ \"é\" ", 4);
        assert_eq!(
            context_at(&s, "}}}{", 4),
            GqlContext::Selection {
                type_name: "Query".into()
            }
        );
        // Field tak dikenal → Unknown.
        assert_eq!(context_at(&s, "{ nope { ", 9), GqlContext::Unknown);
    }
}
