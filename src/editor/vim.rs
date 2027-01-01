//! Mode Vim untuk editor SQL: mesin keadaan murni (teks + kursor byte →
//! efek), tanpa egui. Yang didukung:
//! - gerak `h j k l w b e 0 ^ $ gg G` (dengan hitungan);
//! - edit `x X dd D cc C yy Y p P J r`, operator `d c y` dengan gerak
//!   (termasuk `j k G gg` per baris) dan text object `iw aw i" a" i' i( a(
//!   i[ i{ ib iB` dst.;
//! - masuk insert `i a I A o O`, `u` / Ctrl-R;
//! - visual `v` / `V`: gerak memperluas seleksi, lalu `d x c s y p u U ~ r J o`
//!   (huruf besar `D X C S Y` per baris);
//! - register `"a`–`"z` (huruf besar menambah), `"0` yank terakhir, `"_`
//!   dibuang, `"+` / `"*` clipboard sistem (lewat `Effect::copy` dan
//!   `set_clipboard`);
//! - `.` mengulang perubahan terakhir dari normal mode, termasuk teks yang
//!   diketik di insert mode bila diketik maju tanpa berpindah.
//!
//! Integrasi ke widget ada di `vim_input`.

use super::text_index::line_bounds;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}

impl Mode {
    pub fn is_visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::VisualLine)
    }
}

/// Masukan yang sudah diterjemahkan dari event egui.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input {
    Char(char),
    Esc,
    Redo,
}

/// Seleksi visual dalam byte; `primary_at_end` = kursor di ujung kanan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    pub range: Range<usize>,
    pub primary_at_end: bool,
}

/// Akibat satu masukan. `cursor` dan `selection` berlaku pada teks setelah `edit`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Effect {
    pub edit: Option<(Range<usize>, String)>,
    pub cursor: Option<usize>,
    pub selection: Option<Selection>,
    /// Teks untuk clipboard sistem (register `+` / `*`).
    pub copy: Option<String>,
    pub undo: bool,
    pub redo: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Reg {
    text: String,
    linewise: bool,
}

/// Perintah yang belum lengkap: `"a2d3i` dst.
#[derive(Clone, Debug, Default)]
struct Pending {
    /// Tombol mentah untuk indikator mode.
    typed: String,
    await_reg: bool,
    reg: Option<char>,
    count1: Option<usize>,
    op: Option<char>,
    count2: Option<usize>,
    /// `g`, `r`, atau `i` / `a` (text object).
    prefix: Option<char>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.typed.is_empty()
    }

    fn count(&self) -> Option<usize> {
        match (self.count1, self.count2) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(1).saturating_mul(b.unwrap_or(1))),
        }
    }

    fn slot(&mut self) -> &mut Option<usize> {
        if self.op.is_some() {
            &mut self.count2
        } else {
            &mut self.count1
        }
    }

    fn push_digit(&mut self, d: u32) {
        let slot = self.slot();
        *slot = Some(
            slot.unwrap_or(0)
                .saturating_mul(10)
                .saturating_add(d as usize),
        );
    }
}

/// Perubahan terakhir untuk `.`.
#[derive(Clone, Debug)]
struct Change {
    keys: Vec<Input>,
    inserted: Option<String>,
}

/// Perintah yang masuk insert mode; teks ketikan dihitung saat Esc.
#[derive(Clone, Debug)]
struct InsertRec {
    keys: Vec<Input>,
    start: usize,
    len_after: usize,
}

#[derive(Debug, Default)]
pub struct Vim {
    pub mode: Mode,
    p: Pending,
    regs: HashMap<char, Reg>,
    /// Register untuk perintah yang sedang dijalankan.
    cur_reg: Option<char>,
    copy: Option<String>,
    /// Visual: ujung tetap dan kursor (byte).
    anchor: usize,
    vcur: usize,
    /// Seleksi (indeks karakter) yang terakhir dipasang di widget; bila widget
    /// berbeda (klik mouse), visual mode dilepas oleh `vim_input`.
    pub(crate) shown: Option<(usize, usize)>,
    cmd_keys: Vec<Input>,
    insert_rec: Option<InsertRec>,
    last_change: Option<Change>,
    replaying: bool,
    did_repeat: bool,
}

impl Vim {
    /// Teks pending untuk indikator mode (mis. "2d").
    pub fn pending(&self) -> &str {
        &self.p.typed
    }

    /// True bila masukan ini akan menempel dari register clipboard sistem;
    /// pemanggil lalu mengisi `set_clipboard` sebelum `feed`.
    pub(crate) fn wants_clipboard(&self, input: Input) -> bool {
        self.mode != Mode::Insert
            && matches!(self.p.reg, Some('+' | '*'))
            && self.p.op.is_none()
            && self.p.prefix.is_none()
            && matches!(input, Input::Char('p' | 'P'))
    }

    pub(crate) fn set_clipboard(&mut self, text: String) {
        let linewise = text.ends_with('\n');
        let text = if linewise {
            text.trim_end_matches('\n').to_string()
        } else {
            text
        };
        self.regs.insert('+', Reg { text, linewise });
    }

    /// Keluar dari visual tanpa efek (mis. seleksi diubah dengan mouse).
    pub(crate) fn leave_visual(&mut self) {
        if self.mode.is_visual() {
            self.mode = Mode::Normal;
            self.p = Pending::default();
            self.shown = None;
        }
    }

    pub(crate) fn feed(&mut self, text: &str, cursor: usize, input: Input) -> Effect {
        let cursor = cursor.min(text.len());
        let was = self.mode;
        let mut eff = self.step(text, cursor, input);
        if let Some(c) = self.copy.take() {
            eff.copy = Some(c);
        }
        if !self.replaying {
            self.record(text, cursor, was, input, &eff);
        }
        eff
    }

    fn step(&mut self, text: &str, cursor: usize, input: Input) -> Effect {
        let mut eff = match self.mode {
            Mode::Insert => {
                if input == Input::Esc {
                    self.mode = Mode::Normal;
                    let (ls, _, _) = line_bounds(text, cursor);
                    let pos = if cursor > ls {
                        prev_char(text, cursor)
                    } else {
                        cursor
                    };
                    return move_to(pos);
                }
                return Effect::default();
            }
            Mode::Visual | Mode::VisualLine => self.visual(text, input),
            Mode::Normal => match input {
                Input::Esc => {
                    self.p = Pending::default();
                    Effect::default()
                }
                Input::Redo => {
                    self.p = Pending::default();
                    Effect {
                        redo: true,
                        ..Default::default()
                    }
                }
                Input::Char(c) => self.normal(text, cursor, c),
            },
        };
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

    /// Catat perintah untuk `.`.
    fn record(&mut self, text: &str, cursor: usize, was: Mode, input: Input, eff: &Effect) {
        match was {
            Mode::Insert => {
                if input == Input::Esc
                    && let Some(rec) = self.insert_rec.take()
                {
                    self.last_change = typed_since(text, cursor, &rec).map(|inserted| Change {
                        keys: rec.keys,
                        inserted: Some(inserted),
                    });
                }
            }
            Mode::Normal => {
                self.cmd_keys.push(input);
                if !self.p.is_empty() {
                    return;
                }
                let keys = std::mem::take(&mut self.cmd_keys);
                if std::mem::take(&mut self.did_repeat) {
                    return;
                }
                match self.mode {
                    Mode::Insert => {
                        let len_after = match &eff.edit {
                            Some((r, s)) => text.len() - r.len() + s.len(),
                            None => text.len(),
                        };
                        self.insert_rec = Some(InsertRec {
                            keys,
                            start: eff.cursor.unwrap_or(cursor),
                            len_after,
                        });
                    }
                    Mode::Normal if eff.edit.is_some() => {
                        self.last_change = Some(Change {
                            keys,
                            inserted: None,
                        });
                    }
                    _ => {}
                }
            }
            Mode::Visual | Mode::VisualLine => {
                // Perubahan dari visual tidak diulang oleh `.`.
                self.cmd_keys.clear();
                self.insert_rec = None;
            }
        }
    }

    /// Tombol yang hanya mengisi `Pending`; `true` bila sudah ditangani.
    fn take_pending_key(&mut self, c: char) -> bool {
        if c.is_ascii_digit() && (c != '0' || self.p.slot().is_some()) {
            self.p.push_digit(c.to_digit(10).unwrap_or(0));
            return true;
        }
        if c == '"' && self.p.op.is_none() {
            self.p.await_reg = true;
            return true;
        }
        false
    }

    /// Tangani `"x` yang menunggu nama register. `Some` bila sudah ditangani.
    fn take_register_name(&mut self, c: char) -> Option<Effect> {
        if !self.p.await_reg {
            return None;
        }
        self.p.await_reg = false;
        if c.is_ascii_alphanumeric() || matches!(c, '"' | '_' | '+' | '*' | '-') {
            self.p.reg = Some(c);
        } else {
            self.p = Pending::default();
        }
        Some(Effect::default())
    }

    fn normal(&mut self, text: &str, cursor: usize, c: char) -> Effect {
        self.p.typed.push(c);
        if let Some(eff) = self.take_register_name(c) {
            return eff;
        }
        if let Some(pre) = self.p.prefix {
            let p = std::mem::take(&mut self.p);
            let n = p.count().unwrap_or(1).max(1);
            self.cur_reg = p.reg;
            return match (pre, p.op) {
                ('r', None) => replace_char(text, cursor, c),
                ('g', None) if c == 'g' => move_to(goto_line(text, p.count().unwrap_or(1))),
                ('g', Some(op)) if c == 'g' => {
                    let target = goto_line(text, p.count().unwrap_or(1));
                    self.linewise_between(text, cursor, target, op)
                }
                ('i' | 'a', Some(op)) => match text_object(text, cursor, pre, c, n) {
                    Some(r) => self.charwise_op(text, r, op),
                    None => Effect::default(),
                },
                _ => Effect::default(),
            };
        }
        if self.take_pending_key(c) {
            return Effect::default();
        }
        if let Some(op) = self.p.op {
            if matches!(c, 'i' | 'a' | 'g') {
                self.p.prefix = Some(c);
                return Effect::default();
            }
            let p = std::mem::take(&mut self.p);
            let n = p.count().unwrap_or(1).max(1);
            self.cur_reg = p.reg;
            if c == op {
                return self.linewise_op(text, cursor, op, n);
            }
            match c {
                'j' => {
                    return self.linewise_between(
                        text,
                        cursor,
                        vertical(text, cursor, true, n),
                        op,
                    );
                }
                'k' => {
                    return self.linewise_between(
                        text,
                        cursor,
                        vertical(text, cursor, false, n),
                        op,
                    );
                }
                'G' => {
                    let line = p.count().unwrap_or(usize::MAX);
                    return self.linewise_between(text, cursor, goto_line(text, line), op);
                }
                _ => {}
            }
            let Some((target, inclusive)) = operator_motion(text, cursor, c, n, op) else {
                return Effect::default();
            };
            let (a, mut b) = (cursor.min(target), cursor.max(target));
            if inclusive && b < text.len() {
                b = next_char(text, b);
            }
            return self.charwise_op(text, a.min(text.len())..b, op);
        }
        if matches!(c, 'd' | 'c' | 'y') {
            self.p.op = Some(c);
            return Effect::default();
        }
        if matches!(c, 'g' | 'r') {
            self.p.prefix = Some(c);
            return Effect::default();
        }

        let p = std::mem::take(&mut self.p);
        let count_given = p.count().is_some();
        let n = p.count().unwrap_or(1).max(1);
        self.cur_reg = p.reg;
        match c {
            '.' => self.repeat(text, cursor, n),
            'v' | 'V' => {
                self.mode = if c == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                self.anchor = cursor;
                self.vcur = cursor;
                self.selection_effect(text)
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

    // ── Visual mode ─────────────────────────────────────────────────────

    fn visual(&mut self, text: &str, input: Input) -> Effect {
        self.vcur = self.vcur.min(text.len());
        self.anchor = self.anchor.min(text.len());
        let c = match input {
            Input::Esc => {
                self.p = Pending::default();
                self.mode = Mode::Normal;
                return move_to(self.vcur);
            }
            Input::Redo => return self.selection_effect(text),
            Input::Char(c) => c,
        };
        self.p.typed.push(c);
        if self.take_register_name(c).is_some() {
            return self.selection_effect(text);
        }
        if let Some(pre) = self.p.prefix {
            let p = std::mem::take(&mut self.p);
            let n = p.count().unwrap_or(1).max(1);
            match pre {
                'g' if c == 'g' => self.vcur = goto_line(text, p.count().unwrap_or(1)),
                'i' | 'a' => {
                    if let Some(r) = text_object(text, self.vcur, pre, c, n)
                        && !r.is_empty()
                    {
                        self.mode = Mode::Visual;
                        self.anchor = r.start;
                        self.vcur = prev_char(text, r.end);
                    }
                }
                'r' => {
                    let r = self.selected(text);
                    let out: String = text[r.clone()]
                        .chars()
                        .map(|ch| if ch == '\n' { ch } else { c })
                        .collect();
                    self.mode = Mode::Normal;
                    return Effect {
                        edit: Some((r.clone(), out)),
                        cursor: Some(r.start),
                        ..Default::default()
                    };
                }
                _ => {}
            }
            return self.selection_effect(text);
        }
        if self.take_pending_key(c) {
            return self.selection_effect(text);
        }
        if matches!(c, 'g' | 'i' | 'a' | 'r') {
            self.p.prefix = Some(c);
            return self.selection_effect(text);
        }
        let p = std::mem::take(&mut self.p);
        let n = p.count().unwrap_or(1).max(1);
        self.cur_reg = p.reg;
        let line_mode = self.mode == Mode::VisualLine;
        match c {
            'v' | 'V' => {
                let want = if c == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                if self.mode == want {
                    self.mode = Mode::Normal;
                    return move_to(self.vcur);
                }
                self.mode = want;
            }
            'o' => std::mem::swap(&mut self.anchor, &mut self.vcur),
            'd' | 'x' => return self.visual_op(text, 'd', line_mode),
            'X' | 'D' => return self.visual_op(text, 'd', true),
            'c' | 's' => return self.visual_op(text, 'c', line_mode),
            'C' | 'S' | 'R' => return self.visual_op(text, 'c', true),
            'y' => return self.visual_op(text, 'y', line_mode),
            'Y' => return self.visual_op(text, 'y', true),
            'p' | 'P' => return self.visual_paste(text),
            'u' | 'U' | '~' => {
                let r = self.selected(text);
                let s = &text[r.clone()];
                let out: String = match c {
                    'u' => s.to_lowercase(),
                    'U' => s.to_uppercase(),
                    _ => s.chars().map(toggle_case).collect(),
                };
                self.mode = Mode::Normal;
                return Effect {
                    edit: Some((r.clone(), out)),
                    cursor: Some(r.start),
                    ..Default::default()
                };
            }
            'J' => {
                let lo = self.anchor.min(self.vcur);
                let joins = self.selected_lines(text).saturating_sub(1).max(1);
                let mut t = text.to_string();
                let mut cur = lo;
                for _ in 0..joins {
                    let e = join_lines(&t, cur);
                    let Some((r, s)) = e.edit else { break };
                    t.replace_range(r, &s);
                    cur = e.cursor.unwrap_or(cur);
                }
                self.mode = Mode::Normal;
                return Effect {
                    edit: diff(text, &t),
                    cursor: Some(cur),
                    ..Default::default()
                };
            }
            'G' => {
                let line = p.count().unwrap_or(usize::MAX);
                self.vcur = goto_line(text, line);
            }
            _ => {
                if let Some(pos) = motion(text, self.vcur, c, n) {
                    self.vcur = pos;
                }
            }
        }
        self.selection_effect(text)
    }

    /// Rentang byte seleksi visual saat ini.
    fn selected(&self, text: &str) -> Range<usize> {
        let lo = self.anchor.min(self.vcur).min(text.len());
        let hi = self.anchor.max(self.vcur).min(text.len());
        if self.mode == Mode::VisualLine {
            line_bounds(text, lo).0..line_bounds(text, hi).1
        } else {
            lo..next_char(text, hi)
        }
    }

    fn selected_lines(&self, text: &str) -> usize {
        let lo = self.anchor.min(self.vcur).min(text.len());
        let hi = self.anchor.max(self.vcur).min(text.len());
        lines_between(text, lo, hi)
    }

    fn selection_effect(&self, text: &str) -> Effect {
        Effect {
            selection: Some(Selection {
                range: self.selected(text),
                primary_at_end: self.vcur >= self.anchor,
            }),
            ..Default::default()
        }
    }

    fn visual_op(&mut self, text: &str, op: char, linewise: bool) -> Effect {
        let lo = self.anchor.min(self.vcur).min(text.len());
        let hi = self.anchor.max(self.vcur).min(text.len());
        self.mode = Mode::Normal;
        if linewise {
            let ls = line_bounds(text, lo).0;
            let mut e = self.linewise_op(text, ls, op, lines_between(text, lo, hi));
            if op == 'y' {
                e.cursor = Some(ls);
            }
            e
        } else {
            let mut e = self.charwise_op(text, lo..next_char(text, hi), op);
            if e.cursor.is_none() {
                e.cursor = Some(lo);
            }
            e
        }
    }

    fn visual_paste(&mut self, text: &str) -> Effect {
        let line_mode = self.mode == Mode::VisualLine;
        let range = self.selected(text);
        self.mode = Mode::Normal;
        let Some(reg) = self.paste_source() else {
            return move_to(range.start);
        };
        let replacement = if reg.linewise && !line_mode {
            format!("\n{}\n", reg.text)
        } else {
            reg.text
        };
        // Teks yang diganti masuk register tanpa nama, seperti Vim.
        self.store(text[range.clone()].to_string(), line_mode, false);
        Effect {
            edit: Some((range.clone(), replacement)),
            cursor: Some(range.start),
            ..Default::default()
        }
    }

    // ── Register, `.` ───────────────────────────────────────────────────

    /// Simpan teks hasil hapus/yank ke register sesuai `"x` perintah ini.
    fn store(&mut self, text: String, linewise: bool, yank: bool) {
        let v = Reg { text, linewise };
        match self.cur_reg.take() {
            Some('_') => {}
            Some(r) if r.is_ascii_uppercase() => {
                let e = self.regs.entry(r.to_ascii_lowercase()).or_default();
                if e.linewise && !e.text.is_empty() {
                    e.text.push('\n');
                }
                e.text.push_str(&v.text);
                e.linewise |= v.linewise;
                let merged = e.clone();
                self.regs.insert('"', merged);
            }
            Some('+' | '*') => {
                self.copy = Some(if v.linewise {
                    format!("{}\n", v.text)
                } else {
                    v.text.clone()
                });
                self.regs.insert('+', v.clone());
                self.regs.insert('"', v);
            }
            Some(r) => {
                self.regs.insert(r, v.clone());
                self.regs.insert('"', v);
            }
            None => {
                if yank {
                    self.regs.insert('0', v.clone());
                }
                self.regs.insert('"', v);
            }
        }
    }

    fn paste_source(&mut self) -> Option<Reg> {
        let key = match self.cur_reg.take() {
            None => '"',
            Some('*') => '+',
            Some(r) => r.to_ascii_lowercase(),
        };
        self.regs.get(&key).cloned()
    }

    /// `.`: jalankan ulang tombol perubahan terakhir pada salinan teks, lalu
    /// kembalikan selisihnya sebagai satu edit.
    fn repeat(&mut self, text: &str, cursor: usize, n: usize) -> Effect {
        self.did_repeat = true;
        let Some(change) = self.last_change.clone() else {
            return Effect::default();
        };
        self.replaying = true;
        let mut t = text.to_string();
        let mut cur = cursor;
        let mut copy = None;
        let mut apply = |vim: &mut Vim, t: &mut String, cur: &mut usize, input: Input| {
            let e = vim.feed(t, *cur, input);
            if let Some((r, s)) = e.edit {
                t.replace_range(r, &s);
            }
            if let Some(c) = e.cursor {
                *cur = c.min(t.len());
            }
            if e.copy.is_some() {
                copy = e.copy;
            }
        };
        for _ in 0..n.max(1) {
            for &k in &change.keys {
                apply(self, &mut t, &mut cur, k);
            }
            if self.mode == Mode::Insert {
                if let Some(s) = &change.inserted {
                    t.insert_str(cur, s);
                    cur += s.len();
                }
                apply(self, &mut t, &mut cur, Input::Esc);
            }
        }
        self.replaying = false;
        self.mode = Mode::Normal;
        self.p = Pending::default();
        Effect {
            edit: diff(text, &t),
            cursor: Some(cur),
            copy,
            ..Default::default()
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
            self.cur_reg = None;
            return Effect::default();
        }
        self.store(text[range.clone()].to_string(), false, op == 'y');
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

    /// Operator per baris dari baris `a` sampai baris `b` (urutan bebas).
    fn linewise_between(&mut self, text: &str, a: usize, b: usize, op: char) -> Effect {
        let (lo, hi) = (a.min(b), a.max(b));
        let ls = line_bounds(text, lo).0;
        let mut e = self.linewise_op(text, ls, op, lines_between(text, lo, hi));
        if op == 'y' {
            e.cursor = Some(first_non_blank(text, ls));
        }
        e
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
        self.store(text[ls..le].to_string(), true, op == 'y');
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
        let Some(Reg {
            text: reg,
            linewise,
        }) = self.paste_source()
        else {
            return Effect::default();
        };
        if reg.is_empty() && !linewise {
            return Effect::default();
        }
        if linewise {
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
            let cur = at + prev_char_in(&reg, reg.len());
            Effect {
                edit: Some((at..at, reg)),
                cursor: Some(cur),
                ..Default::default()
            }
        }
    }
}

/// Teks yang diketik di insert mode sejak `rec`, bila diketik maju tanpa
/// berpindah (kursor tepat di ujung sisipan).
fn typed_since(text: &str, cursor: usize, rec: &InsertRec) -> Option<String> {
    let added = text.len().checked_sub(rec.len_after)?;
    let end = rec.start + added;
    (end == cursor && text.is_char_boundary(rec.start) && text.is_char_boundary(end))
        .then(|| text[rec.start..end].to_string())
}

/// Selisih dua teks sebagai satu penggantian (awalan dan akhiran sama dibuang).
fn diff(a: &str, b: &str) -> Option<(Range<usize>, String)> {
    if a == b {
        return None;
    }
    let mut pre = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(pre) || !b.is_char_boundary(pre) {
        pre -= 1;
    }
    let max_suf = (a.len() - pre).min(b.len() - pre);
    let mut suf = a
        .bytes()
        .rev()
        .zip(b.bytes().rev())
        .take(max_suf)
        .take_while(|(x, y)| x == y)
        .count();
    while !a.is_char_boundary(a.len() - suf) || !b.is_char_boundary(b.len() - suf) {
        suf -= 1;
    }
    Some((pre..a.len() - suf, b[pre..b.len() - suf].to_string()))
}

/// Jumlah baris dari baris `lo` sampai baris `hi` (inklusif).
fn lines_between(text: &str, lo: usize, hi: usize) -> usize {
    let a = line_bounds(text, lo).0;
    let b = line_bounds(text, hi).0;
    text[a..b].matches('\n').count() + 1
}

fn toggle_case(c: char) -> char {
    if c.is_lowercase() {
        c.to_uppercase().next().unwrap_or(c)
    } else if c.is_uppercase() {
        c.to_lowercase().next().unwrap_or(c)
    } else {
        c
    }
}

/// Text object `i` / `a` + `w W " ' ` ( ) b [ ] { } B < >` di sekitar `pos`.
fn text_object(text: &str, pos: usize, kind: char, obj: char, n: usize) -> Option<Range<usize>> {
    let inner = kind == 'i';
    match obj {
        'w' | 'W' => word_object(text, pos, inner),
        '"' | '\'' | '`' => quote_object(text, pos, obj, inner),
        '(' | ')' | 'b' => bracket_object(text, pos, b'(', b')', inner, n),
        '[' | ']' => bracket_object(text, pos, b'[', b']', inner, n),
        '{' | '}' | 'B' => bracket_object(text, pos, b'{', b'}', inner, n),
        '<' | '>' => bracket_object(text, pos, b'<', b'>', inner, n),
        _ => None,
    }
}

fn word_object(text: &str, pos: usize, inner: bool) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let (ls, le, _) = line_bounds(text, pos);
    if ls == le {
        return None;
    }
    let pos = pos.min(prev_char(text, le)).max(ls);
    let k = class(char_at(text, pos)?);
    let run = |mut a: usize, mut b: usize, k: u8| {
        while a > ls && char_at(text, prev_char(text, a)).is_some_and(|c| class(c) == k) {
            a = prev_char(text, a);
        }
        while b < le && char_at(text, b).is_some_and(|c| class(c) == k) {
            b = next_char(text, b);
        }
        (a, b)
    };
    let (mut a, mut b) = run(pos, pos, k);
    if inner {
        return Some(a..b);
    }
    if k == 0 {
        // `aw` di atas spasi: spasi + kata sesudahnya.
        if b < le {
            let k2 = class(char_at(text, b)?);
            b = run(b, b, k2).1;
        }
    } else if b < le && char_at(text, b).is_some_and(|c| class(c) == 0) {
        b = run(b, b, 0).1;
    } else if a > ls && char_at(text, prev_char(text, a)).is_some_and(|c| class(c) == 0) {
        a = run(a, a, 0).0;
    }
    Some(a..b)
}

fn quote_object(text: &str, pos: usize, q: char, inner: bool) -> Option<Range<usize>> {
    let (ls, le, _) = line_bounds(text, pos);
    let line = &text[ls..le];
    let mut quotes = Vec::new();
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == q {
            quotes.push(ls + i);
        }
    }
    let pair = quotes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| (p[0], p[1]))
        .find(|&(s, e)| s <= pos && pos <= e)
        .or_else(|| {
            quotes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| (p[0], p[1]))
                .find(|&(s, _)| s > pos)
        })?;
    let qlen = q.len_utf8();
    Some(if inner {
        pair.0 + qlen..pair.1
    } else {
        pair.0..pair.1 + qlen
    })
}

/// Pasangan kurung yang melingkupi `pos` (tingkat ke-`n`); kurung ASCII
/// sehingga aman dipindai per byte.
fn bracket_object(
    text: &str,
    pos: usize,
    open: u8,
    close: u8,
    inner: bool,
    n: usize,
) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let pos = pos.min(bytes.len().saturating_sub(1));
    if bytes.is_empty() {
        return None;
    }
    // Kursor di atas kurung buka/tutup dihitung di dalam pasangan itu.
    let mut start = if bytes[pos] == close { pos } else { pos + 1 };
    let mut found = None;
    for _ in 0..n.max(1) {
        let mut depth = 0usize;
        let mut i = start;
        let mut open_at = None;
        while i > 0 {
            i -= 1;
            if bytes[i] == close && i != pos {
                depth += 1;
            } else if bytes[i] == open {
                if depth == 0 {
                    open_at = Some(i);
                    break;
                }
                depth -= 1;
            }
        }
        let o = open_at?;
        let mut depth = 0usize;
        let mut close_at = None;
        for (j, &b) in bytes.iter().enumerate().skip(o + 1) {
            if b == open {
                depth += 1;
            } else if b == close {
                if depth == 0 {
                    close_at = Some(j);
                    break;
                }
                depth -= 1;
            }
        }
        let c = close_at?;
        found = Some((o, c));
        start = o;
    }
    let (o, c) = found?;
    Some(if inner { o + 1..c } else { o..c + 1 })
}

fn move_to(pos: usize) -> Effect {
    Effect {
        cursor: Some(pos),
        ..Default::default()
    }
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
        // Di ujung kata `e` melompat ke kata berikutnya; `cw` tetap di kata ini.
        'w' if op == 'c' && char_at(text, pos).is_some_and(|ch| class(ch) != 0) => {
            let k = char_at(text, pos).map(class);
            let at_end = char_at(text, next_char(text, pos)).map(class) != k;
            let mut p = pos;
            for _ in 0..if at_end { n - 1 } else { n } {
                p = word_end(text, p);
            }
            Some((p, true))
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
        assert_eq!(
            show(&run("|a b", "cwx⎋")),
            "|x b",
            "cw on a one-letter word"
        );
        assert_eq!(show(&run("|a b c", "2cwx⎋")), "|x c");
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
    fn visual_charwise_delete_yank_change() {
        assert_eq!(show(&run("|select a from t", "ved")), "| a from t");
        assert_eq!(show(&run("|select a", "vey$p")), "select aselec|t");
        let r = run("|select a", "vecupdate⎋");
        assert_eq!(show(&r), "updat|e a");
        assert_eq!(r.2, Mode::Normal);
        assert_eq!(run("|ab", "v").2, Mode::Visual);
        assert_eq!(run("|ab", "vv").2, Mode::Normal);
        assert_eq!(run("|ab", "v⎋").2, Mode::Normal);
    }

    #[test]
    fn visual_reports_the_selection() {
        let mut v = Vim::default();
        let e = v.feed("select a", 0, Input::Char('v'));
        assert_eq!(e.selection.unwrap().range, 0..1);
        let e = v.feed("select a", 0, Input::Char('e'));
        let sel = e.selection.unwrap();
        assert_eq!(sel.range, 0..6);
        assert!(sel.primary_at_end);
        let e = v.feed("select a", 0, Input::Char('o'));
        assert!(!e.selection.unwrap().primary_at_end);
    }

    #[test]
    fn visual_line_and_uppercase_variants() {
        assert_eq!(show(&run("a\n|b\nc\nd", "Vjd")), "a\n|d");
        assert_eq!(show(&run("a\n|b\nc", "VyP")), "a\n|b\nb\nc");
        assert_eq!(show(&run("a\nb|cd\ne", "vD")), "a\n|e");
        assert_eq!(show(&run("|a b\nc", "VJ")), "a b| c");
    }

    #[test]
    fn visual_case_and_replace() {
        assert_eq!(show(&run("|select a", "veU")), "|SELECT a");
        assert_eq!(show(&run("|SELECT a", "veu")), "|select a");
        assert_eq!(show(&run("|aB", "v$~")), "|Ab");
        assert_eq!(show(&run("|abc", "vlrx")), "|xxc");
    }

    #[test]
    fn visual_paste_replaces_and_keeps_the_old_text() {
        // yank "one", pilih "two", tempel → "two" masuk register tanpa nama.
        assert_eq!(show(&run("|one two", "yewvep0P")), "tw|oone one");
    }

    #[test]
    fn text_objects_under_operators() {
        assert_eq!(show(&run("select ab|c from t", "diw")), "select | from t");
        assert_eq!(show(&run("select ab|c from t", "daw")), "select |from t");
        assert_eq!(show(&run("where a = 'x|yz'", "di'")), "where a = '|'");
        assert_eq!(show(&run("where a = 'x|yz'", "da'")), "where a =| ");
        assert_eq!(
            show(&run("count(a, (b|))", "di(")),
            "count(a, (|))",
            "innermost pair"
        );
        assert_eq!(show(&run("count(a, (b|))", "d2i(")), "count(|)");
        assert_eq!(show(&run("f|(a)", "dab")), "|f");
        let r = run("in (1, |2)", "ci(9⎋");
        assert_eq!(show(&r), "in (|9)");
        assert_eq!(
            show(&run("|x = \"q\"", "di\"")),
            "x = \"|\"",
            "first pair after the cursor"
        );
    }

    #[test]
    fn text_objects_in_visual_mode() {
        assert_eq!(show(&run("f(a, |b)", "vi(d")), "f(|)");
        assert_eq!(show(&run("ab|c d", "viwy$p")), "abc dab|c");
    }

    #[test]
    fn linewise_motions_under_operators() {
        assert_eq!(show(&run("|a\nb\nc", "dj")), "|c");
        assert_eq!(show(&run("a\nb\n|c", "dk")), "|a");
        assert_eq!(show(&run("a\n|b\nc", "dG")), "|a");
        assert_eq!(show(&run("a\nb\n|c", "dgg")), "|");
        assert_eq!(show(&run("a\n|b\nc", "yjP")), "a\n|b\nc\nb\nc");
    }

    #[test]
    fn named_registers() {
        assert_eq!(show(&run("|a\nb", "\"ayyjdd\"ap")), "a\n|a");
        assert_eq!(show(&run("|ab", "\"ayl\"Aylx\"ap")), "ba|a");
        // yank "0 bertahan setelah hapus.
        assert_eq!(show(&run("|ab cd", "yewdw\"0P")), "aba|b ");
        // "_ tidak menimpa register.
        assert_eq!(show(&run("|ab", "yl\"_xp")), "b|a");
    }

    #[test]
    fn clipboard_register_round_trip() {
        let mut v = Vim::default();
        for c in ['"', '+', 'y'] {
            v.feed("sel", 0, Input::Char(c));
        }
        let e = v.feed("sel", 0, Input::Char('w'));
        assert_eq!(e.copy.as_deref(), Some("sel"));
        v.feed("sel", 0, Input::Char('"'));
        v.feed("sel", 0, Input::Char('+'));
        assert!(v.wants_clipboard(Input::Char('p')));
        v.set_clipboard("X".into());
        let e = v.feed("sel", 0, Input::Char('P'));
        assert_eq!(e.edit, Some((0..0, "X".to_string())));
    }

    #[test]
    fn dot_repeats_the_last_change() {
        assert_eq!(show(&run("|a\nb\nc\nd", "dd.")), "|c\nd");
        assert_eq!(show(&run("|abcd", "x2.")), "|d");
        assert_eq!(show(&run("|a b c", "cwx⎋w.")), "x |x c");
        assert_eq!(show(&run("|a\nb", "Ayz⎋j.")), "ayz\nby|z");
        assert_eq!(
            show(&run("|a\nb", "ddu.")),
            "|",
            "u is not a change (this harness does not undo)"
        );
        assert_eq!(
            show(&run("|abc", "vd.")),
            "|bc",
            "visual changes are not repeated"
        );
    }

    #[test]
    fn escape_clears_a_pending_operator() {
        assert_eq!(show(&run("|abc", "d⎋x")), "|bc");
    }
}
