//! Deteksi region lipat (code folding) untuk editor SQL dan state lipatan per
//! tab. Modul ini murni (tanpa egui): editor memakai hasilnya untuk
//! mengecilkan baris yang tersembunyi di layouter dan menggambar chevron di
//! gutter. Melipat tidak pernah mengubah teks buffer.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::ops::{Range, RangeInclusive};

/// Jenis region lipat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FoldKind {
    Statement,
    Block,
    Parens,
    Comment,
}

/// Satu region lipat. Baris 0-based, `end_line` inklusif, selalu
/// `end_line > start_line`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldRegion {
    pub start_line: usize,
    pub end_line: usize,
    pub kind: FoldKind,
}

/// Kata kunci pembuka blok untuk pencocokan dengan END.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opener {
    Begin,
    Case,
    If,
    Loop,
    While,
    Repeat,
}

/// Kata (di luar string/komentar) beserta barisnya.
struct Word {
    upper: String,
    line: usize,
}

/// Hasil pemindaian teks: kata, kurung, dan komentar beserta barisnya.
#[derive(Default)]
struct Scan {
    words: Vec<Word>,
    /// (baris buka, baris tutup) untuk tiap pasangan kurung.
    parens: Vec<(usize, usize)>,
    /// (baris awal, baris akhir) komentar blok `/* … */`.
    block_comments: Vec<(usize, usize)>,
    /// Baris yang isinya hanya komentar baris (`--` atau `#`).
    comment_only_lines: BTreeSet<usize>,
    /// Indeks kata yang langsung diikuti `;` (untuk `BEGIN;`).
    word_before_semicolon: BTreeSet<usize>,
}

fn skip_to_eol(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn scan(text: &str, hash_is_comment: bool) -> Scan {
    let bytes = text.as_bytes();
    let mut out = Scan::default();
    let mut line = 0usize;
    let mut line_has_code = false;
    let mut open_parens: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'\n' => {
                line += 1;
                line_has_code = false;
                i += 1;
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                if !line_has_code {
                    out.comment_only_lines.insert(line);
                }
                i = skip_to_eol(bytes, i);
            }
            b'#' if hash_is_comment => {
                if !line_has_code {
                    out.comment_only_lines.insert(line);
                }
                i = skip_to_eol(bytes, i);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let start = line;
                i += 2;
                while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.block_comments.push((start, line));
                line_has_code = true;
            }
            b'\'' | b'"' | b'`' => {
                line_has_code = true;
                let quote = c;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    if bytes[i] == b'\\' && quote == b'\'' {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            line += 1;
                        }
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        // Kutip ganda ('') adalah escape di SQL.
                        if bytes.get(i + 1) == Some(&quote) {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'$' => {
                line_has_code = true;
                // Dollar quoting PostgreSQL: $tag$ … $tag$
                let tag_end = bytes[i + 1..]
                    .iter()
                    .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
                    .map(|p| i + 1 + p);
                match tag_end {
                    Some(end) if bytes[end] == b'$' => {
                        let tag = &text[i..=end];
                        let body_start = end + 1;
                        match text[body_start..].find(tag) {
                            Some(rel) => {
                                let close = body_start + rel;
                                line += text[i..close].matches('\n').count();
                                i = close + tag.len();
                            }
                            None => {
                                line += text[i..].matches('\n').count();
                                i = bytes.len();
                            }
                        }
                    }
                    _ => i += 1,
                }
            }
            b'(' => {
                line_has_code = true;
                open_parens.push(line);
                i += 1;
            }
            b')' => {
                line_has_code = true;
                if let Some(open) = open_parens.pop() {
                    out.parens.push((open, line));
                }
                i += 1;
            }
            b';' => {
                line_has_code = true;
                if let Some(last) = out.words.len().checked_sub(1) {
                    out.word_before_semicolon.insert(last);
                }
                i += 1;
            }
            _ if c.is_ascii_alphabetic() || c == b'_' => {
                line_has_code = true;
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.words.push(Word {
                    upper: text[start..i].to_ascii_uppercase(),
                    line,
                });
            }
            _ => {
                if !c.is_ascii_whitespace() {
                    line_has_code = true;
                }
                i += 1;
            }
        }
    }
    out
}

/// Region BEGIN/CASE/IF/LOOP/WHILE … END dari daftar kata. Pencocokan
/// toleran: `IF` yang tidak pernah ditutup (mis. `IF EXISTS`) dibuang saat
/// `END` biasa menutup `BEGIN`/`CASE` di bawahnya.
fn block_regions(scan: &Scan, out: &mut Vec<FoldRegion>) {
    let words = &scan.words;
    let mut stack: Vec<(Opener, usize)> = Vec::new();
    let mut i = 0usize;
    while i < words.len() {
        let w = &words[i];
        let next = words.get(i + 1).filter(|n| n.line == w.line);
        match w.upper.as_str() {
            "BEGIN" => {
                let is_transaction = scan.word_before_semicolon.contains(&i)
                    || next.is_some_and(|n| {
                        matches!(
                            n.upper.as_str(),
                            "TRANSACTION" | "TRAN" | "WORK" | "DISTRIBUTED"
                        )
                    });
                if !is_transaction {
                    stack.push((Opener::Begin, w.line));
                }
            }
            "CASE" => stack.push((Opener::Case, w.line)),
            "IF" => stack.push((Opener::If, w.line)),
            "LOOP" => stack.push((Opener::Loop, w.line)),
            "WHILE" => stack.push((Opener::While, w.line)),
            "REPEAT" => stack.push((Opener::Repeat, w.line)),
            "END" => {
                let target = next.and_then(|n| match n.upper.as_str() {
                    "IF" => Some(Opener::If),
                    "LOOP" => Some(Opener::Loop),
                    "WHILE" => Some(Opener::While),
                    "REPEAT" => Some(Opener::Repeat),
                    "CASE" => Some(Opener::Case),
                    _ => None,
                });
                let found = match target {
                    Some(kind) => stack.iter().rposition(|(k, _)| *k == kind),
                    None => stack
                        .iter()
                        .rposition(|(k, _)| matches!(k, Opener::Begin | Opener::Case)),
                };
                if let Some(pos) = found {
                    let (_, start) = stack[pos];
                    stack.truncate(pos);
                    if w.line > start {
                        out.push(FoldRegion {
                            start_line: start,
                            end_line: w.line,
                            kind: FoldKind::Block,
                        });
                    }
                }
                if target.is_some() {
                    // Lewati kata IF/LOOP/… milik END ini supaya tidak jadi pembuka.
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    starts
}

fn line_of(line_starts: &[usize], byte: usize) -> usize {
    match line_starts.binary_search(&byte) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
}

fn push_comment_run(run: Option<(usize, usize)>, out: &mut Vec<FoldRegion>) {
    if let Some((a, b)) = run
        && b >= a + 2
    {
        out.push(FoldRegion {
            start_line: a,
            end_line: b,
            kind: FoldKind::Comment,
        });
    }
}

/// Semua region lipat di `text`, urut menurut `start_line`, lalu region yang
/// lebih panjang lebih dulu. Duplikat (awal dan akhir sama) dibuang.
pub fn fold_regions(text: &str, hash_is_comment: bool) -> Vec<FoldRegion> {
    let mut out = Vec::new();
    let starts = line_starts(text);

    for span in crate::connection::sql::split_sql_spans(text, hash_is_comment) {
        if span.body.is_empty() {
            continue;
        }
        let a = line_of(&starts, span.body.start);
        let b = line_of(&starts, span.body.end.saturating_sub(1));
        if b > a {
            out.push(FoldRegion {
                start_line: a,
                end_line: b,
                kind: FoldKind::Statement,
            });
        }
    }

    let scanned = scan(text, hash_is_comment);
    block_regions(&scanned, &mut out);

    for &(open, close) in &scanned.parens {
        if close >= open + 2 {
            out.push(FoldRegion {
                start_line: open,
                end_line: close,
                kind: FoldKind::Parens,
            });
        }
    }
    for &(a, b) in &scanned.block_comments {
        if b > a {
            out.push(FoldRegion {
                start_line: a,
                end_line: b,
                kind: FoldKind::Comment,
            });
        }
    }
    // Deretan >= 3 baris komentar baris berurutan menjadi satu region.
    let mut run: Option<(usize, usize)> = None;
    for &l in &scanned.comment_only_lines {
        run = match run {
            Some((a, b)) if l == b + 1 => Some((a, l)),
            other => {
                push_comment_run(other, &mut out);
                Some((l, l))
            }
        };
    }
    push_comment_run(run, &mut out);

    out.sort_by(|x, y| {
        x.start_line
            .cmp(&y.start_line)
            .then(y.end_line.cmp(&x.end_line))
            .then(x.kind.cmp(&y.kind))
    });
    out.dedup_by(|b, a| a.start_line == b.start_line && a.end_line == b.end_line);
    out
}

/// Baris (0-based) untuk offset byte.
pub fn line_for_byte(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    text.as_bytes()[..byte].iter().filter(|b| **b == b'\n').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn has(regions: &[FoldRegion], a: usize, b: usize, kind: FoldKind) -> bool {
        regions
            .iter()
            .any(|r| r.start_line == a && r.end_line == b && r.kind == kind)
    }

    #[test]
    fn statement_regions_cover_multiline_statements() {
        let text = "select 1;\nselect a,\n  b\nfrom t;\nselect 2;";
        let r = fold_regions(text, false);
        assert!(has(&r, 1, 3, FoldKind::Statement));
        assert!(!r.iter().any(|x| x.start_line == 0));
    }

    #[test]
    fn begin_end_and_case_nest() {
        let text = "create procedure p()\nbegin\n  select case\n    when 1 then 2\n  end;\nend";
        let r = fold_regions(text, false);
        assert!(has(&r, 1, 5, FoldKind::Block));
        assert!(has(&r, 2, 4, FoldKind::Block));
    }

    #[test]
    fn fold_regions_ignore_strings_and_comments() {
        let text = "select 'BEGIN' ,\n '(' ,\n 'x'\n-- END\nfrom t";
        let r = fold_regions(text, false);
        assert!(!r.iter().any(|x| x.kind == FoldKind::Block));
        assert!(!r.iter().any(|x| x.kind == FoldKind::Parens));
        assert!(has(&r, 0, 4, FoldKind::Statement));
    }

    #[test]
    fn paren_region_needs_three_lines() {
        let two = "select (\n1)";
        assert!(
            !fold_regions(two, false)
                .iter()
                .any(|x| x.kind == FoldKind::Parens)
        );
        let inner = "select *\nfrom t where id in (\n 1,\n 2\n)";
        assert!(has(&fold_regions(inner, false), 1, 4, FoldKind::Parens));
    }

    #[test]
    fn line_comment_run_is_one_region() {
        let text = "-- a\n-- b\n-- c\nselect 1;";
        assert!(has(&fold_regions(text, false), 0, 2, FoldKind::Comment));
        let short = "-- a\n-- b\nselect 1;";
        assert!(
            !fold_regions(short, false)
                .iter()
                .any(|x| x.kind == FoldKind::Comment)
        );
    }

    #[test]
    fn plpgsql_end_if_closes_if() {
        let body = "begin\n  if x then\n    y := 1;\n  end if;\nend;";
        let r = fold_regions(body, false);
        assert!(has(&r, 1, 3, FoldKind::Block));
        assert!(has(&r, 0, 4, FoldKind::Block));
    }

    #[test]
    fn begin_transaction_is_not_a_block() {
        let text = "begin;\nupdate t set a = 1;\ncommit;";
        assert!(
            !fold_regions(text, false)
                .iter()
                .any(|x| x.kind == FoldKind::Block)
        );
    }
}
