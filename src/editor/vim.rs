//! Mode Vim untuk editor SQL: mesin keadaan murni (teks + kursor byte →
//! efek), tanpa egui. Subset yang didukung: gerak `h j k l w b e 0 ^ $ gg G`
//! (dengan hitungan), edit `x X dd D cc C yy Y p P J r`, operator `d c y`
//! dengan gerak, masuk insert `i a I A o O`, `u` / Ctrl-R. Visual mode belum.
//! Integrasi ke widget ada di `vim_input`.

use super::text_index::line_bounds;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
}

/// Masukan yang sudah diterjemahkan dari event egui.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input {
    Char(char),
    Esc,
    Redo,
}

/// Akibat satu masukan. `cursor` berlaku pada teks setelah `edit`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Effect {
    pub edit: Option<(Range<usize>, String)>,
    pub cursor: Option<usize>,
    pub undo: bool,
    pub redo: bool,
}

#[derive(Debug, Default)]
pub struct Vim {
    pub mode: Mode,
    /// Hitungan, operator, dan awalan (`g`, `r`) yang belum lengkap.
    pending: String,
    register: String,
    register_linewise: bool,
}

impl Vim {
    /// Teks pending untuk indikator mode (mis. "2d").
    pub fn pending(&self) -> &str {
        &self.pending
    }

    pub(crate) fn feed(&mut self, text: &str, cursor: usize, input: Input) -> Effect {
        let cursor = cursor.min(text.len());
        match self.mode {
            Mode::Insert => {
                if input == Input::Esc {
                    self.mode = Mode::Normal;
                    let (ls, _, _) = line_bounds(text, cursor);
                    let pos = if cursor > ls {
                        prev_char(text, cursor)
                    } else {
                        cursor
                    };
                    return Effect {
                        cursor: Some(pos),
                        ..Default::default()
                    };
                }
                Effect::default()
            }
            Mode::Normal => match input {
                Input::Esc => {
                    self.pending.clear();
                    Effect::default()
                }
                Input::Redo => {
                    self.pending.clear();
                    Effect {
                        redo: true,
                        ..Default::default()
                    }
                }
                Input::Char(c) => {
                    let mut eff = self.normal(text, cursor, c);
                    if self.mode == Mode::Normal
                        && let Some(pos) = eff.cursor
                    {
                        // Kursor normal duduk di atas karakter, bukan sesudah ujung baris.
                        let after = match &eff.edit {
                            Some((r, s)) => {
                                let mut t = text.to_string();
                                t.replace_range(r.clone(), s);
                                clamp_normal(&t, pos)
                            }
                            None => clamp_normal(text, pos),
                        };
                        eff.cursor = Some(after);
                    }
                    eff
                }
            },
        }
    }

    fn normal(&mut self, text: &str, cursor: usize, c: char) -> Effect {
        // Awalan dua tombol.
        if self.pending.ends_with('r') && !self.pending.ends_with("dr") {
            self.pending.clear();
            return replace_char(text, cursor, c);
        }
        if c.is_ascii_digit()
            && (c != '0'
                || self
                    .pending
                    .chars()
                    .last()
                    .is_some_and(|p| p.is_ascii_digit()))
        {
            self.pending.push(c);
            return Effect::default();
        }
        let (count, op) = split_pending(&self.pending);
        let count_given = count.is_some();
        let n = count.unwrap_or(1).max(1);

        if let Some(op) = op {
            if op == 'g' {
                self.pending.clear();
                if c == 'g' {
                    let line = if count_given { n } else { 1 };
                    return move_to(goto_line(text, line));
                }
                return Effect::default();
            }
            // Operator d / c / y.
            self.pending.clear();
            if c == op {
                return self.linewise_op(text, cursor, op, n);
            }
            let Some((target, inclusive)) = operator_motion(text, cursor, c, n, op) else {
                return Effect::default();
            };
            let (mut a, mut b) = (cursor.min(target), cursor.max(target));
            if inclusive && b < text.len() {
                b = next_char(text, b);
            }
            if a > text.len() {
                a = text.len();
            }
            return self.charwise_op(text, a..b, op);
        }

        match c {
            'd' | 'c' | 'y' | 'g' | 'r' => {
                self.pending.push(c);
                Effect::default()
            }
            'i' => self.insert_at(cursor),
            'a' => {
                let (_, le, _) = line_bounds(text, cursor);
                self.insert_at(if cursor < le {
                    next_char(text, cursor)
                } else {
                    cursor
                })
            }
            'I' => self.insert_at(first_non_blank(text, cursor)),
            'A' => {
                let (_, le, _) = line_bounds(text, cursor);
                self.insert_at(le)
            }
            'o' => {
                let (ls, le, _) = line_bounds(text, cursor);
                let indent = indent_of(text, ls);
                self.mode = Mode::Insert;
                Effect {
                    edit: Some((le..le, format!("\n{indent}"))),
                    cursor: Some(le + 1 + indent.len()),
                    ..Default::default()
                }
            }
            'O' => {
                let (ls, _, _) = line_bounds(text, cursor);
                let indent = indent_of(text, ls);
                self.mode = Mode::Insert;
                Effect {
                    edit: Some((ls..ls, format!("{indent}\n"))),
                    cursor: Some(ls + indent.len()),
                    ..Default::default()
                }
            }
            'x' => {
                let (_, le, _) = line_bounds(text, cursor);
                let mut b = cursor;
                for _ in 0..n {
                    if b < le {
                        b = next_char(text, b);
                    }
                }
                self.charwise_op(text, cursor..b, 'd')
            }
            'X' => {
                let (ls, _, _) = line_bounds(text, cursor);
                let mut a = cursor;
                for _ in 0..n {
                    if a > ls {
                        a = prev_char(text, a);
                    }
                }
                self.charwise_op(text, a..cursor, 'd')
            }
            'D' | 'C' => {
                let (_, le, _) = line_bounds(text, cursor);
                self.charwise_op(text, cursor..le, if c == 'D' { 'd' } else { 'c' })
            }
            'Y' => self.linewise_op(text, cursor, 'y', n),
            'p' | 'P' => self.paste(text, cursor, c == 'p'),
            'J' => join_lines(text, cursor),
            'u' => Effect {
                undo: true,
                ..Default::default()
            },
            'G' => {
                let line = if count_given { n } else { usize::MAX };
                move_to(goto_line(text, line))
            }
            _ => match motion(text, cursor, c, n) {
                Some(pos) => move_to(pos),
                None => Effect::default(),
            },
        }
    }

    fn insert_at(&mut self, pos: usize) -> Effect {
        self.mode = Mode::Insert;
        Effect {
            cursor: Some(pos),
            ..Default::default()
        }
    }

    fn charwise_op(&mut self, text: &str, range: Range<usize>, op: char) -> Effect {
        let range = range.start.min(text.len())..range.end.min(text.len());
        if range.is_empty() && op != 'c' {
            return Effect::default();
        }
        self.register = text[range.clone()].to_string();
        self.register_linewise = false;
        match op {
            'y' => move_to(range.start),
            'c' => {
                self.mode = Mode::Insert;
                Effect {
                    edit: Some((range.clone(), String::new())),
                    cursor: Some(range.start),
                    ..Default::default()
                }
            }
            _ => Effect {
                edit: Some((range.clone(), String::new())),
                cursor: Some(range.start),
                ..Default::default()
            },
        }
    }

    /// `dd`, `cc`, `yy` (dan `Y`) untuk `n` baris mulai baris kursor.
    fn linewise_op(&mut self, text: &str, cursor: usize, op: char, n: usize) -> Effect {
        let (ls, mut le, _) = line_bounds(text, cursor);
        for _ in 1..n {
            if le >= text.len() {
                break;
            }
            le = line_bounds(text, le + 1).1;
        }
        self.register = text[ls..le].to_string();
        self.register_linewise = true;
        match op {
            'y' => Effect::default(),
            'c' => {
                let indent = indent_of(text, ls);
                self.mode = Mode::Insert;
                Effect {
                    edit: Some((ls..le, indent.clone())),
                    cursor: Some(ls + indent.len()),
                    ..Default::default()
                }
            }
            _ => {
                // Hapus beserta satu newline: yang sesudah, atau sebelum bila baris terakhir.
                let range = if le < text.len() {
                    ls..le + 1
                } else if ls > 0 {
                    ls - 1..le
                } else {
                    ls..le
                };
                let mut after = text.to_string();
                after.replace_range(range.clone(), "");
                let anchor = range.start.min(after.len());
                let (nls, _, _) = line_bounds(&after, anchor);
                Effect {
                    edit: Some((range, String::new())),
                    cursor: Some(first_non_blank(&after, nls)),
                    ..Default::default()
                }
            }
        }
    }

    fn paste(&mut self, text: &str, cursor: usize, after: bool) -> Effect {
        if self.register.is_empty() && !self.register_linewise {
            return Effect::default();
        }
        let reg = self.register.clone();
        if self.register_linewise {
            let (ls, le, _) = line_bounds(text, cursor);
            if after {
                Effect {
                    edit: Some((le..le, format!("\n{reg}"))),
                    cursor: Some(le + 1),
                    ..Default::default()
                }
            } else {
                Effect {
                    edit: Some((ls..ls, format!("{reg}\n"))),
                    cursor: Some(ls),
                    ..Default::default()
                }
            }
        } else {
            let (_, le, _) = line_bounds(text, cursor);
            let at = if after && cursor < le {
                next_char(text, cursor)
            } else {
                cursor
            };
            // Kursor di karakter terakhir yang ditempel.
            let cur = if reg.is_empty() {
                at
            } else {
                at + prev_char_in(&reg, reg.len())
            };
            Effect {
                edit: Some((at..at, reg)),
                cursor: Some(cur),
                ..Default::default()
            }
        }
    }
}

fn move_to(pos: usize) -> Effect {
    Effect {
        cursor: Some(pos),
        ..Default::default()
    }
}

/// `"12d"` → (Some(12), Some('d')).
fn split_pending(p: &str) -> (Option<usize>, Option<char>) {
    let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
    let count = digits.parse().ok();
    let op = p[digits.len()..].chars().last();
    (count, op)
}

fn next_char(text: &str, pos: usize) -> usize {
    text[pos..]
        .chars()
        .next()
        .map(|c| pos + c.len_utf8())
        .unwrap_or(text.len())
}

fn prev_char(text: &str, pos: usize) -> usize {
    prev_char_in(text, pos)
}

fn prev_char_in(text: &str, pos: usize) -> usize {
    text[..pos]
        .chars()
        .next_back()
        .map(|c| pos - c.len_utf8())
        .unwrap_or(0)
}

/// Posisi kursor normal: tidak sesudah karakter terakhir baris yang berisi.
fn clamp_normal(text: &str, pos: usize) -> usize {
    let pos = pos.min(text.len());
    let (ls, le, _) = line_bounds(text, pos);
    if pos >= le && le > ls {
        prev_char(text, le)
    } else {
        pos
    }
}

fn first_non_blank(text: &str, pos: usize) -> usize {
    let (ls, le, _) = line_bounds(text, pos);
    text[ls..le]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, _)| ls + i)
        .unwrap_or(ls)
}

fn indent_of(text: &str, line_start: usize) -> String {
    let (_, le, _) = line_bounds(text, line_start);
    text[line_start..le]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// Awal baris ke-`line` (1-based, dijepit), di karakter non-spasi pertama.
fn goto_line(text: &str, line: usize) -> usize {
    let mut start = 0;
    for _ in 1..line {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => break,
        }
    }
    first_non_blank(text, start)
}

/// 0 spasi, 1 kata (alnum/_), 2 tanda baca.
fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn char_at(text: &str, pos: usize) -> Option<char> {
    text[pos..].chars().next()
}

fn word_forward(text: &str, mut pos: usize) -> usize {
    if let Some(c) = char_at(text, pos) {
        let k = class(c);
        if k != 0 {
            while let Some(c) = char_at(text, pos) {
                if class(c) != k {
                    break;
                }
                pos = next_char(text, pos);
            }
        }
    }
    while let Some(c) = char_at(text, pos) {
        if class(c) != 0 {
            break;
        }
        pos = next_char(text, pos);
    }
    pos
}

fn word_backward(text: &str, mut pos: usize) -> usize {
    while pos > 0 {
        let p = prev_char(text, pos);
        if class(char_at(text, p).unwrap_or(' ')) != 0 {
            break;
        }
        pos = p;
    }
    if pos == 0 {
        return 0;
    }
    let k = class(char_at(text, prev_char(text, pos)).unwrap_or(' '));
    while pos > 0 {
        let p = prev_char(text, pos);
        if class(char_at(text, p).unwrap_or(' ')) != k {
            break;
        }
        pos = p;
    }
    pos
}

fn word_end(text: &str, pos: usize) -> usize {
    let mut p = next_char(text, pos);
    while let Some(c) = char_at(text, p) {
        if class(c) != 0 {
            break;
        }
        p = next_char(text, p);
    }
    let Some(c) = char_at(text, p) else {
        return text.len();
    };
    let k = class(c);
    loop {
        let q = next_char(text, p);
        match char_at(text, q) {
            Some(c) if class(c) == k => p = q,
            _ => return p,
        }
    }
}

fn vertical(text: &str, pos: usize, down: bool, n: usize) -> usize {
    let (ls, _, _) = line_bounds(text, pos);
    let col = text[ls..pos].chars().count();
    let mut line_start = ls;
    for _ in 0..n {
        if down {
            let (_, le, _) = line_bounds(text, line_start);
            if le >= text.len() {
                break;
            }
            line_start = le + 1;
        } else {
            if line_start == 0 {
                break;
            }
            line_start = line_bounds(text, line_start - 1).0;
        }
    }
    let (_, le, _) = line_bounds(text, line_start);
    let offset: usize = text[line_start..le]
        .chars()
        .take(col)
        .map(char::len_utf8)
        .sum();
    line_start + offset
}

/// Gerak kursor biasa (tanpa operator).
fn motion(text: &str, pos: usize, c: char, n: usize) -> Option<usize> {
    let (ls, le, _) = line_bounds(text, pos);
    let mut p = pos;
    match c {
        'h' => {
            for _ in 0..n {
                if p > ls {
                    p = prev_char(text, p);
                }
            }
        }
        'l' | ' ' => {
            for _ in 0..n {
                let q = next_char(text, p);
                if q < le {
                    p = q;
                }
            }
        }
        'j' => p = vertical(text, p, true, n),
        'k' => p = vertical(text, p, false, n),
        'w' => {
            for _ in 0..n {
                p = word_forward(text, p);
            }
        }
        'b' => {
            for _ in 0..n {
                p = word_backward(text, p);
            }
        }
        'e' => {
            for _ in 0..n {
                p = word_end(text, p);
            }
        }
        '0' => p = ls,
        '^' => p = first_non_blank(text, pos),
        '$' => p = le,
        _ => return None,
    }
    Some(p)
}

/// Target gerak di bawah operator dan apakah karakter target ikut.
fn operator_motion(text: &str, pos: usize, c: char, n: usize, op: char) -> Option<(usize, bool)> {
    let (_, le, _) = line_bounds(text, pos);
    match c {
        // `cw` di atas kata berlaku seperti `ce` (perilaku Vim).
        'w' if op == 'c' && char_at(text, pos).is_some_and(|ch| class(ch) != 0) => {
            motion(text, pos, 'e', n).map(|p| (p, true))
        }
        // `dw` tidak menyeberang ke baris berikutnya.
        'w' => motion(text, pos, 'w', n).map(|p| (p.min(le.max(pos)), false)),
        'e' => motion(text, pos, 'e', n).map(|p| (p, true)),
        '$' => Some((le, false)),
        'h' | 'l' | 'b' | '0' | '^' => motion(text, pos, c, n).map(|p| (p, false)),
        _ => None,
    }
}

fn replace_char(text: &str, pos: usize, c: char) -> Effect {
    let (_, le, _) = line_bounds(text, pos);
    if pos >= le {
        return Effect::default();
    }
    let end = next_char(text, pos);
    Effect {
        edit: Some((pos..end, c.to_string())),
        cursor: Some(pos),
        ..Default::default()
    }
}

fn join_lines(text: &str, pos: usize) -> Effect {
    let (_, le, _) = line_bounds(text, pos);
    if le >= text.len() {
        return Effect::default();
    }
    let next_start = le + 1;
    let fnb = first_non_blank(text, next_start);
    let (_, next_end, _) = line_bounds(text, next_start);
    let sep = if fnb >= next_end { "" } else { " " };
    Effect {
        edit: Some((le..fnb, sep.to_string())),
        cursor: Some(le),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Jalankan urutan tombol; `|` di teks awal menandai kursor.
    fn run(start: &str, keys: &str) -> (String, usize, Mode) {
        let mut text = start.replace('|', "");
        let mut cur = start.find('|').unwrap_or(0);
        let mut vim = Vim::default();
        for k in keys.chars() {
            // Di insert mode widget teks yang mengetik; tiru di sini.
            if vim.mode == Mode::Insert && k != '⎋' {
                text.insert(cur, k);
                cur += k.len_utf8();
                continue;
            }
            let input = match k {
                '⎋' => Input::Esc,
                c => Input::Char(c),
            };
            let eff = vim.feed(&text, cur, input);
            if let Some((r, s)) = eff.edit {
                text.replace_range(r, &s);
            }
            if let Some(c) = eff.cursor {
                cur = c;
            }
        }
        (text, cur, vim.mode)
    }

    fn show(t: &(String, usize, Mode)) -> String {
        let mut s = t.0.clone();
        s.insert(t.1, '|');
        s
    }

    #[test]
    fn hjkl_and_counts() {
        assert_eq!(show(&run("|select 1", "3l")), "sel|ect 1");
        assert_eq!(show(&run("ab|c", "5h")), "|abc");
        assert_eq!(
            show(&run("ab|c\nxy", "j")),
            "abc\nx|y",
            "column clamps to the line"
        );
        assert_eq!(show(&run("abc\nx|y", "k")), "a|bc\nxy");
        assert_eq!(
            show(&run("|abc", "$")),
            "ab|c",
            "normal cursor sits on the last char"
        );
    }

    #[test]
    fn word_motions() {
        assert_eq!(
            show(&run("|select a.id from t", "w")),
            "select |a.id from t"
        );
        assert_eq!(
            show(&run("|select a.id from t", "ww")),
            "select a|.id from t"
        );
        assert_eq!(
            show(&run("select a.id |from t", "b")),
            "select a.|id from t"
        );
        assert_eq!(show(&run("|select a", "e")), "selec|t a");
        assert_eq!(show(&run("  |  x", "^")), "    |x");
    }

    #[test]
    fn gg_and_g_go_to_lines() {
        assert_eq!(show(&run("a\nb\n  |c", "gg")), "|a\nb\n  c");
        assert_eq!(show(&run("|a\nb\n  c", "G")), "a\nb\n  |c");
        assert_eq!(show(&run("|a\nb\nc", "2G")), "a\n|b\nc");
    }

    #[test]
    fn delete_and_change() {
        assert_eq!(show(&run("|abc", "x")), "|bc");
        assert_eq!(show(&run("ab|c", "X")), "a|c");
        assert_eq!(show(&run("|select a from t", "dw")), "|a from t");
        assert_eq!(
            show(&run("select |a", "dw")),
            "select| ",
            "dw stops at the line end"
        );
        assert_eq!(show(&run("sel|ect", "D")), "se|l");
        let c = run("|select a", "cwupdate⎋");
        assert_eq!(show(&c), "updat|e a");
        assert_eq!(c.2, Mode::Normal);
    }

    #[test]
    fn dd_yy_and_paste() {
        assert_eq!(show(&run("a\n|b\nc", "dd")), "a\n|c");
        assert_eq!(
            show(&run("a\nb\n|c", "dd")),
            "a\n|b",
            "last line takes the newline before it"
        );
        assert_eq!(show(&run("|a\nb\nc", "2dd")), "|c");
        assert_eq!(show(&run("|a\nb", "yyp")), "a\n|a\nb");
        assert_eq!(show(&run("a\n|b", "ddP")), "|b\na");
        assert_eq!(show(&run("|abc", "xp")), "b|ac");
    }

    #[test]
    fn insert_commands_and_escape() {
        let r = run("|ab", "ix⎋");
        assert_eq!(show(&r), "|xab");
        assert_eq!(r.2, Mode::Normal);
        assert_eq!(show(&run("|ab", "A")), "ab|");
        assert_eq!(show(&run("  |ab", "o")), "  ab\n  |");
        assert_eq!(show(&run("  |ab", "O")), "  |\n  ab");
        assert_eq!(run("|ab", "a").2, Mode::Insert);
    }

    #[test]
    fn replace_and_join() {
        assert_eq!(show(&run("|abc", "rz")), "|zbc");
        assert_eq!(show(&run("|select\n    1", "J")), "select| 1");
    }

    #[test]
    fn multibyte_text_stays_on_char_boundaries() {
        let r = run("|é€x", "lx");
        assert_eq!(show(&r), "é|x");
        let r = run("|é\n€a", "jl");
        assert_eq!(show(&r), "é\n€|a");
    }

    #[test]
    fn undo_and_redo_are_delegated() {
        let mut v = Vim::default();
        assert!(v.feed("a", 0, Input::Char('u')).undo);
        assert!(v.feed("a", 0, Input::Redo).redo);
    }

    #[test]
    fn escape_clears_a_pending_operator() {
        assert_eq!(show(&run("|abc", "d⎋x")), "|bc");
    }
}
