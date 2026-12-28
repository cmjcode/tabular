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

/// State lipatan milik satu tab. Region dihitung ulang hanya bila teks
/// berubah (revisi buffer atau sidik jari murah berbeda), tidak tiap frame.
#[derive(Clone, Debug, Default)]
pub struct FoldState {
    /// Baris awal region yang sedang terlipat.
    pub folded: BTreeSet<usize>,
    regions: Vec<FoldRegion>,
    /// Revisi + sidik jari teks saat region terakhir dihitung.
    stamp: u64,
    computed: bool,
    /// Awal baris (byte) teks saat region terakhir dihitung; dipakai untuk
    /// rentang tersembunyi tanpa memindai ulang teks tiap frame.
    line_starts: Vec<usize>,
}

/// Jumlah sampel dan lebar tiap sampel untuk [`text_fingerprint`].
const FINGERPRINT_SAMPLES: usize = 64;
const FINGERPRINT_WINDOW: usize = 16;

/// Sidik jari murah (O(1)) teks: panjang ditambah sampel byte yang tersebar
/// rata. Teks pendek di-hash utuh. Dipakai bersama revisi buffer untuk
/// mendeteksi perubahan tanpa meng-hash seluruh teks setiap frame.
pub fn text_fingerprint(text: &str) -> u64 {
    let bytes = text.as_bytes();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.len().hash(&mut h);
    if bytes.len() <= FINGERPRINT_SAMPLES * FINGERPRINT_WINDOW {
        bytes.hash(&mut h);
    } else {
        let step = (bytes.len() - FINGERPRINT_WINDOW) / (FINGERPRINT_SAMPLES - 1);
        for i in 0..FINGERPRINT_SAMPLES {
            let a = i * step;
            if let Some(w) = bytes.get(a..a + FINGERPRINT_WINDOW) {
                w.hash(&mut h);
            }
        }
    }
    h.finish()
}

impl FoldState {
    /// Hitung ulang region bila teks berubah; lipatan yang awalnya bukan lagi
    /// awal region dibuang supaya tidak ada yang terlipat di tempat salah.
    /// `revision` adalah revisi buffer editor (`EditorBuffer::revision`);
    /// bersama sidik jari teks, cek ini O(1) saat teks tidak berubah.
    pub fn refresh(&mut self, text: &str, revision: u64, hash_is_comment: bool) {
        let stamp = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            revision.hash(&mut h);
            text_fingerprint(text).hash(&mut h);
            hash_is_comment.hash(&mut h);
            h.finish()
        };
        if self.computed && stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        self.computed = true;
        self.regions = fold_regions(text, hash_is_comment);
        self.line_starts = line_starts(text);
        let regions = &self.regions;
        self.folded
            .retain(|l| regions.iter().any(|r| r.start_line == *l));
    }

    /// Byte range baris tersembunyi untuk `text`, dari awal baris yang
    /// di-cache saat `refresh`. Kosong (tanpa kerja) bila tidak ada lipatan.
    /// Rentang yang tidak valid untuk `text` (di luar teks atau tidak di batas
    /// karakter, mis. teks berubah setelah `refresh`) dibuang.
    pub fn hidden_bytes(&self, text: &str) -> Vec<Range<usize>> {
        if self.folded.is_empty() {
            return Vec::new();
        }
        let hidden = self.hidden_lines();
        ranges_from_starts(&self.line_starts, text.len(), &hidden)
            .into_iter()
            .filter(|r| valid_byte_range(text, r))
            .collect()
    }

    pub fn regions(&self) -> &[FoldRegion] {
        &self.regions
    }

    /// Region terluar yang dimulai di `line`.
    pub fn region_at(&self, line: usize) -> Option<FoldRegion> {
        self.regions.iter().find(|r| r.start_line == line).copied()
    }

    pub fn is_folded(&self, line: usize) -> bool {
        self.folded.contains(&line)
    }

    /// Lipat/buka region yang dimulai di `line`. `false` bila tidak ada region.
    pub fn toggle(&mut self, line: usize) -> bool {
        if self.region_at(line).is_none() {
            return false;
        }
        if !self.folded.remove(&line) {
            self.folded.insert(line);
        }
        true
    }

    /// Lipat/buka region di baris kursor, atau region terdalam yang memuatnya.
    pub fn toggle_at_cursor(&mut self, line: usize) -> bool {
        if self.toggle(line) {
            return true;
        }
        let inner = self
            .regions
            .iter()
            .filter(|r| r.start_line <= line && line <= r.end_line)
            .min_by_key(|r| r.end_line - r.start_line)
            .copied();
        match inner {
            Some(r) => self.toggle(r.start_line),
            None => false,
        }
    }

    pub fn fold_all(&mut self) {
        self.folded = self.regions.iter().map(|r| r.start_line).collect();
    }

    pub fn unfold_all(&mut self) {
        self.folded.clear();
    }

    /// Rentang baris tersembunyi (digabung). Lipatan bersarang: yang terluar menang.
    pub fn hidden_lines(&self) -> Vec<RangeInclusive<usize>> {
        let mut ranges: Vec<(usize, usize)> = self
            .folded
            .iter()
            .filter_map(|l| self.region_at(*l))
            .map(|r| (r.start_line + 1, r.end_line))
            .collect();
        ranges.sort();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (a, b) in ranges {
            match merged.last_mut() {
                Some((_, end)) if a <= *end + 1 => *end = (*end).max(b),
                _ => merged.push((a, b)),
            }
        }
        merged.into_iter().map(|(a, b)| a..=b).collect()
    }

    pub fn is_hidden(&self, line: usize) -> bool {
        self.hidden_lines().iter().any(|r| r.contains(&line))
    }

    /// Buka semua lipatan yang menyembunyikan `line` (semua leluhur).
    pub fn unfold_containing(&mut self, line: usize) -> bool {
        let regions = &self.regions;
        let before = self.folded.len();
        self.folded.retain(|s| {
            !regions
                .iter()
                .find(|r| r.start_line == *s)
                .is_some_and(|r| r.start_line < line && line <= r.end_line)
        });
        self.folded.len() != before
    }

    /// Baris terlipat untuk disimpan di sesi.
    pub fn folded_lines(&self) -> Vec<usize> {
        self.folded.iter().copied().collect()
    }

    /// Pulihkan lipatan dari sesi; dipangkas saat `refresh` berikutnya.
    pub fn restore(lines: &[usize]) -> Self {
        Self {
            folded: lines.iter().copied().collect(),
            ..Self::default()
        }
    }
}

/// Byte range baris tersembunyi. Satu rentang mencakup baris utuh termasuk
/// newline penutupnya, sehingga row yang dikempiskan tidak punya tinggi dan
/// baris pertama lipatan (beserta newline-nya) tetap tampil utuh.
pub fn hidden_byte_ranges(text: &str, hidden: &[RangeInclusive<usize>]) -> Vec<Range<usize>> {
    if hidden.is_empty() {
        return Vec::new();
    }
    ranges_from_starts(&line_starts(text), text.len(), hidden)
}

fn ranges_from_starts(
    starts: &[usize],
    text_len: usize,
    hidden: &[RangeInclusive<usize>],
) -> Vec<Range<usize>> {
    hidden
        .iter()
        .filter_map(|r| {
            let a = *starts.get(*r.start())?;
            let b = starts.get(*r.end() + 1).copied().unwrap_or(text_len);
            (b > a).then_some(a..b)
        })
        .collect()
}

/// True bila `r` tidak kosong, berada di dalam `text`, dan kedua ujungnya di
/// batas karakter UTF-8 (epaint memotong teks per section; potongan di tengah
/// karakter membuat panic).
pub fn valid_byte_range(text: &str, r: &Range<usize>) -> bool {
    r.start < r.end
        && r.end <= text.len()
        && text.is_char_boundary(r.start)
        && text.is_char_boundary(r.end)
}

/// Nomor baris (0-based) yang tampil di gutter.
pub fn visible_line_numbers(line_count: usize, hidden: &[RangeInclusive<usize>]) -> Vec<usize> {
    (0..line_count)
        .filter(|l| !hidden.iter().any(|r| r.contains(l)))
        .collect()
}

/// Baris (0-based) untuk offset byte.
pub fn line_for_byte(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    text.as_bytes()[..byte]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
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

    const PROC: &str = "begin\n  select case\n    when 1 then 2\n  end;\nend;\nselect 1;";

    fn proc_state() -> FoldState {
        let mut s = FoldState::default();
        s.refresh(PROC, 0, false);
        s
    }

    #[test]
    fn toggle_and_hidden_lines() {
        let mut s = proc_state();
        assert!(s.toggle(0));
        assert_eq!(s.hidden_lines(), vec![1..=4]);
        assert!(!s.toggle(5));
        assert!(s.toggle(0));
        assert!(s.hidden_lines().is_empty());
    }

    #[test]
    fn nested_fold_hides_outermost() {
        let mut s = proc_state();
        s.toggle(1);
        s.toggle(0);
        assert_eq!(s.hidden_lines(), vec![1..=4]);
    }

    #[test]
    fn fold_state_prunes_on_text_change() {
        let mut s = proc_state();
        s.toggle(1);
        s.refresh("select 1;\nselect 2;", 1, false);
        assert!(s.folded.is_empty());
        assert!(s.hidden_lines().is_empty());
    }

    #[test]
    fn unfold_containing_opens_all_ancestors() {
        let mut s = proc_state();
        s.toggle(0);
        s.toggle(1);
        assert!(s.unfold_containing(2));
        assert!(s.folded.is_empty());
        assert!(!s.unfold_containing(0));
    }

    #[test]
    fn restored_folds_are_pruned_on_refresh() {
        let mut s = FoldState::restore(&[0, 3]);
        s.refresh(PROC, 0, false);
        assert_eq!(s.folded_lines(), vec![0]);
    }

    #[test]
    fn cursor_in_folded_region_unfolds() {
        let mut s = proc_state();
        s.toggle(0);
        let cursor_line = line_for_byte(PROC, PROC.find("when").unwrap_or(0));
        assert!(s.is_hidden(cursor_line));
        assert!(s.unfold_containing(cursor_line));
        assert!(!s.is_hidden(cursor_line));
    }

    #[test]
    // Satu range lipatan memang disengaja (slice berisi satu `RangeInclusive`).
    #[allow(clippy::single_range_in_vec_init)]
    fn hidden_byte_ranges_cover_whole_lines() {
        let text = "a\nbb\ncc\nd";
        let r = hidden_byte_ranges(text, &[1..=2]);
        assert_eq!(r, vec![2..8]);
        assert_eq!(&text[2..8], "bb\ncc\n");
        // Baris terakhir tanpa newline penutup.
        assert_eq!(hidden_byte_ranges(text, &[3..=3]), vec![8..9]);
    }

    #[test]
    fn refresh_skips_unchanged_text_and_sees_same_length_edit() {
        let mut s = proc_state();
        s.toggle(0);
        // Revisi dan teks sama: tidak dihitung ulang, lipatan tetap.
        s.refresh(PROC, 0, false);
        assert_eq!(s.folded_lines(), vec![0]);
        // Edit dengan panjang sama tetapi revisi baru: region dihitung ulang.
        let same_len: String = "x".repeat(PROC.len());
        s.refresh(&same_len, 1, false);
        assert!(s.regions().is_empty());
        assert!(s.folded.is_empty());
    }

    #[test]
    fn hidden_bytes_drop_ranges_off_char_boundary() {
        let mut s = proc_state();
        assert!(s.toggle(0));
        assert_eq!(s.hidden_bytes(PROC), vec![6..50]);
        // Teks berubah setelah refresh dengan panjang sama: "\n " di byte 5..7
        // menjadi "é", sehingga byte 6 (awal baris yang di-cache) berada di
        // tengah karakter. Rentang itu dibuang, bukan dipotong.
        let mut bytes = PROC.as_bytes().to_vec();
        bytes[5] = 0xC3;
        bytes[6] = 0xA9;
        let edited = String::from_utf8(bytes).unwrap_or_default();
        assert_eq!(edited.len(), PROC.len());
        assert!(s.hidden_bytes(&edited).is_empty());
        // Teks lebih pendek dari rentang: dibuang.
        assert!(s.hidden_bytes("begin").is_empty());
    }

    #[test]
    fn valid_byte_range_rejects_split_chars() {
        let text = "aé\nb";
        assert!(!valid_byte_range(text, &(2..4)));
        assert!(valid_byte_range(text, &(1..3)));
        assert!(!valid_byte_range(text, &(3..9)));
        assert!(!valid_byte_range(text, &(3..3)));
    }

    #[test]
    fn fingerprint_is_cheap_and_sees_length() {
        let big = "a".repeat(10_000);
        assert_eq!(text_fingerprint(&big), text_fingerprint(&big.clone()));
        assert_ne!(text_fingerprint(&big), text_fingerprint(&big[1..]));
    }

    #[test]
    fn visible_line_numbers_skip_folded() {
        assert_eq!(visible_line_numbers(6, &[1..=2, 4..=4]), vec![0, 3, 5]);
    }
}
