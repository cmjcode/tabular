//! Laporan PDF Security Audit, ditulis sendiri tanpa crate PDF: PDF 1.4,
//! tiga font standar (Helvetica, Helvetica-Bold, Courier) dengan
//! WinAnsiEncoding, content stream terkompresi Flate dan tabel xref.
//!
//! Tata letak dua tahap: semua halaman disusun dulu sebagai daftar operasi
//! gambar (supaya "Page n of total" tahu totalnya), lalu ditulis.

use std::fmt::Write as _;
use std::io::Write as _;

use super::model::Severity;
use super::report::{
    self, CONFIDENTIAL, H_ACCEPTED, H_AI, H_APPENDIX_A, H_APPENDIX_B, H_DETAILS, H_FIXED,
    H_NOT_CHECKED, H_OVERVIEW, H_SCOPE, H_SUMMARY, NONE, OVERVIEW_COLUMNS, ReportDoc,
    ReportFinding, SEVERITY_SCALE,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Font {
    Regular,
    Bold,
    Mono,
}

impl Font {
    fn resource(self) -> &'static str {
        match self {
            Font::Regular => "F1",
            Font::Bold => "F2",
            Font::Mono => "F3",
        }
    }
}

/// A4 dalam point.
pub const PAGE: (f32, f32) = (595.0, 842.0);
pub const MARGIN: f32 = 56.0;

const CONTENT_W: f32 = PAGE.0 - 2.0 * MARGIN;
/// Batas atas isi (di bawah header) dan batas bawah (di atas footer).
const TOP: f32 = PAGE.1 - MARGIN - 6.0;
const BOTTOM: f32 = MARGIN + 6.0;

type Rgb = (f32, f32, f32);
const INK: Rgb = (0.13, 0.13, 0.13);
const WHITE: Rgb = (1.0, 1.0, 1.0);
const GREY: Rgb = (0.45, 0.47, 0.50);
const RULE: Rgb = (0.80, 0.82, 0.85);
const HEAD_FILL: Rgb = (0.90, 0.91, 0.93);
const MONO_FILL: Rgb = (0.95, 0.95, 0.96);
const COVER_BAND: Rgb = (0.11, 0.15, 0.24);
const CLEAN: Rgb = (0.18, 0.55, 0.34);

/// Lebar AFM Helvetica untuk karakter 32..=126.
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, // 32-47
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, // 48-63
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, // 64-79
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, // 80-95
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, // 96-111
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584, // 112-126
];

/// Lebar AFM Helvetica-Bold untuk karakter 32..=126.
const HELVETICA_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, // 32-47
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, // 48-63
    975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, // 64-79
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556, // 80-95
    333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, // 96-111
    611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584, // 112-126
];

fn char_width(c: char, font: Font) -> u16 {
    match font {
        Font::Mono => 600,
        Font::Regular | Font::Bold => {
            let table = if font == Font::Bold {
                &HELVETICA_BOLD
            } else {
                &HELVETICA
            };
            match c as u32 {
                n @ 32..=126 => table[(n - 32) as usize],
                _ => 556,
            }
        }
    }
}

/// Lebar teks dalam point menurut metrik AFM font standar.
pub fn text_width(text: &str, font: Font, size: f32) -> f32 {
    text.chars()
        .filter(|c| !c.is_control())
        .map(|c| char_width(c, font) as f32)
        .sum::<f32>()
        * size
        / 1000.0
}

/// Pecah teks agar muat di `max_width`; kata yang lebih panjang dari satu
/// baris dipotong per karakter. Pemisah baris di teks menjadi baris baru.
pub fn wrap(text: &str, font: Font, size: f32, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut current = String::new();
        for word in para.split([' ', '\t', '\r']).filter(|w| !w.is_empty()) {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if text_width(&candidate, font, size) <= max_width {
                current = candidate;
                continue;
            }
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            if text_width(word, font, size) <= max_width {
                current = word.to_string();
                continue;
            }
            // Token lebih panjang dari satu baris: potong per karakter.
            for c in word.chars() {
                let mut next = current.clone();
                next.push(c);
                if !current.is_empty() && text_width(&next, font, size) > max_width {
                    lines.push(std::mem::take(&mut current));
                    current.push(c);
                } else {
                    current = next;
                }
            }
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Teks ke WinAnsi: karakter di luar Latin-1 menjadi '?', kontrol dibuang.
/// Tanda baca tipografis umum dipetakan ke slot WinAnsi 0x80..0x9F.
pub fn to_win_ansi(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        let n = c as u32;
        let b = match c {
            '\u{20AC}' => 0x80,
            '\u{2026}' => 0x85,
            '\u{2018}' => 0x91,
            '\u{2019}' => 0x92,
            '\u{201C}' => 0x93,
            '\u{201D}' => 0x94,
            '\u{2022}' => 0x95,
            '\u{2013}' => 0x96,
            '\u{2014}' => 0x97,
            '\u{2122}' => 0x99,
            _ if c.is_control() => continue,
            _ if (32..=126).contains(&n) || (160..=255).contains(&n) => n as u8,
            _ => b'?',
        };
        out.push(b);
    }
    out
}

/// String literal PDF: `(`, `)`, `\` di-escape, byte non-ASCII sebagai oktal.
fn pdf_string(text: &str) -> String {
    let mut out = String::from("(");
    for b in to_win_ansi(text) {
        match b {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(b as char);
            }
            32..=126 => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:03o}");
            }
        }
    }
    out.push(')');
    out
}

// ─── Operasi gambar ─────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) enum Op {
    Text {
        x: f32,
        y: f32,
        font: Font,
        size: f32,
        color: Rgb,
        text: String,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Rgb,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: Rgb,
    },
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Page {
    pub ops: Vec<Op>,
    /// Sampul: tanpa header, footer dan nomor.
    pub cover: bool,
}

fn severity_color(s: Severity) -> Rgb {
    match s {
        Severity::Critical => (0.55, 0.07, 0.11),
        Severity::High => (0.80, 0.24, 0.13),
        Severity::Medium => (0.85, 0.55, 0.10),
        Severity::Low => (0.20, 0.45, 0.70),
        Severity::Info => (0.45, 0.50, 0.55),
    }
}

fn on_severity(s: Severity) -> Rgb {
    match s {
        Severity::Critical | Severity::High | Severity::Low => WHITE,
        Severity::Medium | Severity::Info => INK,
    }
}

fn verdict_color(v: &str) -> Rgb {
    match v {
        "At risk" => severity_color(Severity::High),
        "Attention" | "Incomplete" => severity_color(Severity::Medium),
        _ => CLEAN,
    }
}

/// Potong satu baris agar muat; sisa diganti "...".
fn fit(text: &str, font: Font, size: f32, max: f32) -> String {
    if text_width(text, font, size) <= max {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        let mut next = out.clone();
        next.push(c);
        next.push_str("...");
        if text_width(&next, font, size) > max {
            break;
        }
        out.push(c);
    }
    out.push_str("...");
    out
}

struct Layout {
    pages: Vec<Page>,
    y: f32,
}

impl Layout {
    fn new() -> Self {
        Self {
            pages: Vec::new(),
            y: TOP,
        }
    }

    fn ops(&mut self) -> &mut Vec<Op> {
        if self.pages.is_empty() {
            self.pages.push(Page::default());
        }
        &mut self.pages.last_mut().expect("page exists").ops
    }

    fn new_page(&mut self) {
        self.pages.push(Page::default());
        self.y = TOP;
    }

    fn remaining(&self) -> f32 {
        self.y - BOTTOM
    }

    /// Pastikan ada ruang `h`; bila tidak, pindah halaman. true bila pindah.
    fn ensure(&mut self, h: f32) -> bool {
        if self.pages.is_empty() || self.y - h < BOTTOM {
            self.new_page();
            return true;
        }
        false
    }

    fn text(&mut self, x: f32, y: f32, font: Font, size: f32, color: Rgb, text: &str) {
        self.ops().push(Op::Text {
            x,
            y,
            font,
            size,
            color,
            text: text.to_string(),
        });
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: Rgb) {
        self.ops().push(Op::Rect { x, y, w, h, fill });
    }

    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgb) {
        self.ops().push(Op::Line {
            x1,
            y1,
            x2,
            y2,
            width,
            color,
        });
    }

    /// Paragraf terbungkus dengan indentasi `indent`.
    fn paragraph(&mut self, text: &str, font: Font, size: f32, leading: f32, indent: f32) {
        for l in wrap(text, font, size, CONTENT_W - indent) {
            self.ensure(leading);
            let y = self.y - size;
            self.text(MARGIN + indent, y, font, size, INK, &l);
            self.y -= leading;
        }
    }

    fn body(&mut self, text: &str) {
        self.paragraph(text, Font::Regular, 10.0, 14.0, 0.0);
    }

    fn gap(&mut self, h: f32) {
        self.y -= h;
    }

    fn bullets(&mut self, items: &[String]) {
        if items.is_empty() {
            self.body(NONE);
            return;
        }
        for item in items {
            let lines = wrap(item, Font::Regular, 10.0, CONTENT_W - 14.0);
            for (i, l) in lines.iter().enumerate() {
                self.ensure(14.0);
                let y = self.y - 10.0;
                if i == 0 {
                    self.text(MARGIN + 3.0, y, Font::Regular, 10.0, INK, "\u{2022}");
                }
                self.text(MARGIN + 14.0, y, Font::Regular, 10.0, INK, l);
                self.y -= 14.0;
            }
        }
    }

    fn subheading(&mut self, text: &str) {
        self.ensure(34.0);
        self.gap(6.0);
        let y = self.y - 11.0;
        self.text(MARGIN, y, Font::Bold, 11.0, INK, text);
        self.y -= 18.0;
    }

    fn heading(&mut self, text: &str, new_page: bool) {
        if new_page {
            self.new_page();
        } else {
            self.ensure(70.0);
            self.gap(10.0);
        }
        let y = self.y - 15.0;
        self.text(
            MARGIN,
            y,
            Font::Bold,
            15.0,
            INK,
            &fit(text, Font::Bold, 15.0, CONTENT_W),
        );
        let rule = self.y - 21.0;
        self.line(MARGIN, rule, MARGIN + CONTENT_W, rule, 0.8, INK);
        self.y -= 32.0;
    }

    /// Tabel dengan baris header yang diulang setelah pindah halaman.
    fn table(&mut self, widths: &[f32], head: &[&str], rows: &[Vec<String>]) {
        const PAD: f32 = 4.0;
        const SIZE: f32 = 9.0;
        const LEAD: f32 = 11.0;
        const MAX_LINES: usize = 30;
        if rows.is_empty() {
            self.body(NONE);
            return;
        }
        let head_lines: Vec<Vec<String>> = head
            .iter()
            .zip(widths)
            .map(|(h, w)| wrap(h, Font::Bold, SIZE, w - 2.0 * PAD))
            .collect();
        let head_h = head_lines.iter().map(Vec::len).max().unwrap_or(1) as f32 * LEAD + 2.0 * PAD;
        let draw_head = |l: &mut Layout| {
            let top = l.y;
            l.rect(MARGIN, top - head_h, CONTENT_W, head_h, HEAD_FILL);
            let mut x = MARGIN;
            for (lines, w) in head_lines.iter().zip(widths) {
                for (i, t) in lines.iter().enumerate() {
                    l.text(
                        x + PAD,
                        top - PAD - SIZE - i as f32 * LEAD + 1.0,
                        Font::Bold,
                        SIZE,
                        INK,
                        t,
                    );
                }
                x += w;
            }
            l.y -= head_h;
        };
        self.ensure(head_h + LEAD + 2.0 * PAD);
        draw_head(self);
        for row in rows {
            let cells: Vec<Vec<String>> = row
                .iter()
                .zip(widths)
                .map(|(c, w)| {
                    let mut lines = wrap(c, Font::Regular, SIZE, w - 2.0 * PAD);
                    if lines.len() > MAX_LINES {
                        lines.truncate(MAX_LINES);
                        let last = lines.pop().unwrap_or_default();
                        lines.push(fit(
                            &format!("{last} ..."),
                            Font::Regular,
                            SIZE,
                            w - 2.0 * PAD,
                        ));
                    }
                    lines
                })
                .collect();
            let h = cells.iter().map(Vec::len).max().unwrap_or(1) as f32 * LEAD + 2.0 * PAD;
            if self.ensure(h) {
                draw_head(self);
            }
            let top = self.y;
            let mut x = MARGIN;
            for (lines, w) in cells.iter().zip(widths) {
                for (i, t) in lines.iter().enumerate() {
                    self.text(
                        x + PAD,
                        top - PAD - SIZE - i as f32 * LEAD + 1.0,
                        Font::Regular,
                        SIZE,
                        INK,
                        t,
                    );
                }
                x += w;
            }
            self.y -= h;
            self.line(MARGIN, self.y, MARGIN + CONTENT_W, self.y, 0.4, RULE);
        }
        self.gap(10.0);
    }
}

// ─── Blok temuan ────────────────────────────────────────────────────────────

/// Satu baris di dalam blok temuan.
struct Item {
    h: f32,
    kind: ItemKind,
}

enum ItemKind {
    Title(String),
    Pill(Severity, String),
    /// label (hanya di baris pertama), teks, font, ukuran, latar abu-abu
    Row {
        label: Option<String>,
        text: String,
        font: Font,
        size: f32,
        shaded: bool,
        ai: bool,
    },
    AiTop,
    AiCaption(String),
    AiBottom,
    Space,
}

const BLOCK_X: f32 = MARGIN + 12.0;
const LABEL_W: f32 = 92.0;

fn row_items(out: &mut Vec<Item>, label: &str, text: &str, mono: bool, ai: bool) {
    let (font, size, lead) = if mono {
        (Font::Mono, 8.5, 11.0)
    } else {
        (Font::Regular, 9.5, 13.0)
    };
    let inset = if ai { 8.0 } else { 0.0 };
    let width = PAGE.0 - MARGIN - (BLOCK_X + LABEL_W) - 2.0 * inset - if mono { 8.0 } else { 0.0 };
    for (i, l) in wrap(text, font, size, width).into_iter().enumerate() {
        out.push(Item {
            h: lead,
            kind: ItemKind::Row {
                label: (i == 0 && !label.is_empty()).then(|| label.to_string()),
                text: l,
                font,
                size,
                shaded: mono,
                ai,
            },
        });
    }
}

fn finding_items(f: &ReportFinding) -> Vec<Item> {
    let mut items = Vec::new();
    for l in wrap(
        &format!("{}  {}", f.id, f.title),
        Font::Bold,
        11.0,
        PAGE.0 - MARGIN - BLOCK_X,
    ) {
        items.push(Item {
            h: 15.0,
            kind: ItemKind::Title(l),
        });
    }
    items.push(Item {
        h: 20.0,
        kind: ItemKind::Pill(f.severity, format!("{}  ·  {}", f.check, f.status)),
    });
    row_items(&mut items, "Category", &f.category, false, false);
    row_items(&mut items, "Target", &f.target, false, false);
    row_items(&mut items, "Evidence", &f.evidence, true, false);
    row_items(&mut items, "Recommendation", &f.advice, false, false);
    row_items(&mut items, "Reference", &f.reference, false, false);
    if let Some(v) = &f.ai_verdict {
        items.push(Item {
            h: 6.0,
            kind: ItemKind::AiTop,
        });
        items.push(Item {
            h: 14.0,
            kind: ItemKind::AiCaption(format!("AI review ({v})")),
        });
        if let Some(note) = &f.ai_note {
            row_items(&mut items, "", note, false, true);
        }
        if let Some(fix) = &f.ai_fix {
            row_items(&mut items, "Suggested fix", fix, true, true);
        }
        if let Some(s) = &f.ai_severity {
            row_items(&mut items, "AI proposed severity", s, false, true);
        }
        items.push(Item {
            h: 6.0,
            kind: ItemKind::AiBottom,
        });
    }
    items.push(Item {
        h: 12.0,
        kind: ItemKind::Space,
    });
    items
}

impl Layout {
    fn finding(&mut self, f: &ReportFinding) {
        let items = finding_items(f);
        let total: f32 = items.iter().map(|i| i.h).sum();
        if total > self.remaining() && total <= TOP - BOTTOM {
            self.new_page();
        }
        let color = severity_color(f.severity);
        let ai_left = BLOCK_X;
        let ai_right = PAGE.0 - MARGIN;
        let mut bar_top = self.y;
        let mut bar_open = false;
        for item in &items {
            if self.ensure(item.h) {
                // Blok berlanjut ke halaman berikutnya: tutup bilah di halaman lama.
                let last = self.pages.len() - 2;
                if bar_open {
                    let bottom = BOTTOM;
                    self.pages[last].ops.push(Op::Rect {
                        x: MARGIN,
                        y: bottom,
                        w: 4.0,
                        h: bar_top - bottom,
                        fill: color,
                    });
                }
                bar_top = self.y;
            }
            bar_open = true;
            let top = self.y;
            match &item.kind {
                ItemKind::Title(t) => {
                    self.text(BLOCK_X, top - 11.0, Font::Bold, 11.0, INK, t);
                }
                ItemKind::Pill(s, rest) => {
                    let label = s.label();
                    let w = text_width(label, Font::Bold, 8.0) + 12.0;
                    self.rect(BLOCK_X, top - 15.0, w, 12.0, color);
                    self.text(
                        BLOCK_X + 6.0,
                        top - 12.0,
                        Font::Bold,
                        8.0,
                        on_severity(*s),
                        label,
                    );
                    let max = PAGE.0 - MARGIN - (BLOCK_X + w + 8.0);
                    self.text(
                        BLOCK_X + w + 8.0,
                        top - 12.0,
                        Font::Regular,
                        8.0,
                        GREY,
                        &fit(rest, Font::Regular, 8.0, max),
                    );
                }
                ItemKind::Row {
                    label,
                    text,
                    font,
                    size,
                    shaded,
                    ai,
                } => {
                    let inset = if *ai { 8.0 } else { 0.0 };
                    let value_x = BLOCK_X + LABEL_W + inset;
                    if *ai {
                        self.line(ai_left, top, ai_left, top - item.h, 0.6, GREY);
                        self.line(ai_right, top, ai_right, top - item.h, 0.6, GREY);
                    }
                    if *shaded {
                        let right = PAGE.0 - MARGIN - inset - 1.0;
                        self.rect(
                            value_x - 3.0,
                            top - item.h,
                            right - value_x + 3.0,
                            item.h,
                            MONO_FILL,
                        );
                    }
                    if let Some(l) = label {
                        let lx = if *ai { ai_left + 8.0 } else { BLOCK_X };
                        let max = value_x - lx - 6.0;
                        self.text(
                            lx,
                            top - 9.5,
                            Font::Bold,
                            8.5,
                            GREY,
                            &fit(l, Font::Bold, 8.5, max),
                        );
                    }
                    let x = value_x + if *shaded { 2.0 } else { 0.0 };
                    self.text(x, top - size - 1.5, *font, *size, INK, text);
                }
                ItemKind::AiTop => {
                    self.line(ai_left, top - item.h, ai_right, top - item.h, 0.6, GREY);
                }
                ItemKind::AiCaption(c) => {
                    self.line(ai_left, top, ai_left, top - item.h, 0.6, GREY);
                    self.line(ai_right, top, ai_right, top - item.h, 0.6, GREY);
                    self.text(ai_left + 8.0, top - 10.5, Font::Bold, 9.0, INK, c);
                }
                ItemKind::AiBottom => {
                    self.line(ai_left, top, ai_left, top - 2.0, 0.6, GREY);
                    self.line(ai_right, top, ai_right, top - 2.0, 0.6, GREY);
                    self.line(ai_left, top - 2.0, ai_right, top - 2.0, 0.6, GREY);
                }
                ItemKind::Space => {
                    // Bilah berakhir sebelum jarak antarblok.
                    let bottom = top;
                    self.rect(MARGIN, bottom, 4.0, bar_top - bottom, color);
                    bar_open = false;
                }
            }
            self.y -= item.h;
        }
    }
}

// ─── Susunan halaman ────────────────────────────────────────────────────────

fn cover(l: &mut Layout, doc: &ReportDoc) {
    l.pages.push(Page {
        ops: Vec::new(),
        cover: true,
    });
    let band = PAGE.1 / 3.0;
    l.rect(0.0, PAGE.1 - band, PAGE.0, band, COVER_BAND);
    let width = PAGE.0 - 2.0 * MARGIN;
    l.text(
        MARGIN,
        PAGE.1 - 150.0,
        Font::Bold,
        28.0,
        WHITE,
        &fit(&doc.title, Font::Bold, 28.0, width),
    );
    l.text(
        MARGIN,
        PAGE.1 - 180.0,
        Font::Regular,
        16.0,
        WHITE,
        &fit(&doc.project, Font::Regular, 16.0, width),
    );
    let mut y = PAGE.1 - band - 50.0;
    for line in [
        format!("Environment: {}", doc.environment),
        format!("Date: {}", doc.date),
        format!("Run {}", doc.run_id),
        format!("Prepared by {} with Tabular", doc.operator),
    ] {
        l.text(
            MARGIN,
            y,
            Font::Regular,
            11.0,
            INK,
            &fit(&line, Font::Regular, 11.0, width),
        );
        y -= 18.0;
    }
    let box_y = y - 70.0;
    l.rect(MARGIN, box_y, 220.0, 48.0, verdict_color(&doc.verdict));
    l.text(
        MARGIN + 14.0,
        box_y + 28.0,
        Font::Regular,
        9.0,
        WHITE,
        "Verdict",
    );
    l.text(
        MARGIN + 14.0,
        box_y + 10.0,
        Font::Bold,
        16.0,
        WHITE,
        &doc.verdict,
    );
    l.text(
        MARGIN,
        MARGIN,
        Font::Bold,
        10.0,
        severity_color(Severity::Critical),
        CONFIDENTIAL,
    );
}

fn executive_summary(l: &mut Layout, doc: &ReportDoc) {
    l.heading(H_SUMMARY, true);
    // Lima ubin severity.
    let gap = 8.0;
    let tile_w = (CONTENT_W - 4.0 * gap) / 5.0;
    let tile_h = 54.0;
    let top = l.y;
    for (i, (s, n)) in Severity::ALL.iter().zip(doc.counts).enumerate() {
        let x = MARGIN + i as f32 * (tile_w + gap);
        l.rect(x, top - tile_h, tile_w, tile_h, severity_color(*s));
        let count = n.to_string();
        let cw = text_width(&count, Font::Bold, 20.0);
        l.text(
            x + (tile_w - cw) / 2.0,
            top - 28.0,
            Font::Bold,
            20.0,
            on_severity(*s),
            &count,
        );
        let lw = text_width(s.label(), Font::Regular, 9.0);
        l.text(
            x + (tile_w - lw) / 2.0,
            top - 44.0,
            Font::Regular,
            9.0,
            on_severity(*s),
            s.label(),
        );
    }
    l.y -= tile_h + 12.0;
    // Bilah bertumpuk dengan proporsi yang sama.
    let total: usize = doc.counts.iter().sum();
    if total > 0 {
        let mut x = MARGIN;
        for (s, n) in Severity::ALL.iter().zip(doc.counts) {
            if n == 0 {
                continue;
            }
            let w = CONTENT_W * n as f32 / total as f32;
            l.rect(x, l.y - 10.0, w, 10.0, severity_color(*s));
            x += w;
        }
        l.y -= 22.0;
    }
    l.ensure(20.0);
    let y = l.y - 12.0;
    l.text(
        MARGIN,
        y,
        Font::Bold,
        12.0,
        verdict_color(&doc.verdict),
        &format!("Verdict: {}", doc.verdict),
    );
    l.y -= 22.0;
    for p in &doc.summary {
        l.body(p);
        l.gap(4.0);
    }
    if !doc.by_scope.is_empty() {
        let line = doc
            .by_scope
            .iter()
            .map(|(s, n)| format!("{s}: {n}"))
            .collect::<Vec<_>>()
            .join("    ");
        l.body(&format!("Open findings by scope: {line}"));
        l.gap(4.0);
    }
    l.body(&report::diff_line(doc));
    l.subheading("Top risks");
    l.bullets(&doc.top_risks);
}

pub(crate) fn layout(doc: &ReportDoc) -> Vec<Page> {
    let mut l = Layout::new();
    cover(&mut l, doc);
    executive_summary(&mut l, doc);

    l.heading(H_SCOPE, true);
    if doc.scope_items.is_empty() {
        l.body(NONE);
    }
    for (scope, items) in &doc.scope_items {
        l.subheading(scope);
        l.bullets(items);
    }
    l.subheading("Method");
    l.bullets(&doc.method);
    if !doc.ai_lines.is_empty() {
        l.gap(4.0);
        l.bullets(&doc.ai_lines);
    }
    l.subheading("Limitations");
    l.bullets(&doc.limitations);

    l.heading(H_OVERVIEW, true);
    let rows: Vec<Vec<String>> = doc.findings.iter().map(report::overview_row).collect();
    l.table(
        &[40.0, 52.0, 70.0, 150.0, 121.0, 50.0],
        &OVERVIEW_COLUMNS,
        &rows,
    );

    l.heading(H_DETAILS, true);
    if doc.findings.is_empty() {
        l.body(NONE);
    }
    for f in &doc.findings {
        l.finding(f);
    }

    l.heading(H_AI, false);
    if doc.suggestions.is_empty() {
        l.body(NONE);
    }
    for f in &doc.suggestions {
        l.finding(f);
    }

    l.heading(H_ACCEPTED, false);
    let rows: Vec<Vec<String>> = doc.accepted.iter().map(report::accepted_row).collect();
    l.table(&[233.0, 180.0, 70.0], &["Finding", "Reason", "Date"], &rows);

    l.heading(H_FIXED, false);
    l.bullets(&doc.fixed);

    l.heading(H_NOT_CHECKED, false);
    let rows: Vec<Vec<String>> = doc
        .not_checked
        .iter()
        .map(|(c, t, r)| vec![c.clone(), t.clone(), r.clone()])
        .collect();
    l.table(
        &[110.0, 153.0, 220.0],
        &["Check", "Target", "Reason"],
        &rows,
    );

    l.heading(H_APPENDIX_A, true);
    let rows: Vec<Vec<String>> = doc
        .catalogue
        .iter()
        .map(|(i, t, r)| vec![i.clone(), t.clone(), r.clone()])
        .collect();
    l.table(
        &[80.0, 243.0, 160.0],
        &["Check", "Title", "Reference"],
        &rows,
    );

    l.heading(H_APPENDIX_B, false);
    let scale: Vec<String> = SEVERITY_SCALE.iter().map(|s| s.to_string()).collect();
    l.bullets(&scale);

    // Header dan footer untuk halaman selain sampul.
    let total = l.pages.iter().filter(|p| !p.cover).count();
    let header = format!("{} \u{00B7} {}", doc.title, doc.project);
    let date_w = text_width(&doc.date, Font::Regular, 8.0);
    let header = fit(&header, Font::Regular, 8.0, CONTENT_W - date_w - 20.0);
    let mut n = 0;
    for page in l.pages.iter_mut().filter(|p| !p.cover) {
        n += 1;
        let hy = PAGE.1 - MARGIN + 14.0;
        let number = format!("Page {n} of {total}");
        let nw = text_width(&number, Font::Regular, 8.0);
        page.ops.extend([
            Op::Text {
                x: MARGIN,
                y: hy,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: header.clone(),
            },
            Op::Text {
                x: PAGE.0 - MARGIN - date_w,
                y: hy,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: doc.date.clone(),
            },
            Op::Line {
                x1: MARGIN,
                y1: hy - 5.0,
                x2: PAGE.0 - MARGIN,
                y2: hy - 5.0,
                width: 0.4,
                color: RULE,
            },
            Op::Text {
                x: MARGIN,
                y: MARGIN - 24.0,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: "Confidential".into(),
            },
            Op::Text {
                x: PAGE.0 - MARGIN - nw,
                y: MARGIN - 24.0,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: number,
            },
        ]);
    }
    l.pages
}

// ─── Penulisan berkas ───────────────────────────────────────────────────────

fn content_stream(page: &Page) -> String {
    let mut s = String::new();
    for op in &page.ops {
        match op {
            Op::Rect { x, y, w, h, fill } => {
                let _ = writeln!(
                    s,
                    "{:.3} {:.3} {:.3} rg {x:.2} {y:.2} {w:.2} {h:.2} re f",
                    fill.0, fill.1, fill.2
                );
            }
            Op::Line {
                x1,
                y1,
                x2,
                y2,
                width,
                color,
            } => {
                let _ = writeln!(
                    s,
                    "{:.3} {:.3} {:.3} RG {width:.2} w {x1:.2} {y1:.2} m {x2:.2} {y2:.2} l S",
                    color.0, color.1, color.2
                );
            }
            Op::Text {
                x,
                y,
                font,
                size,
                color,
                text,
            } => {
                let _ = writeln!(
                    s,
                    "BT /{} {size:.1} Tf {:.3} {:.3} {:.3} rg {x:.2} {y:.2} Td {} Tj ET",
                    font.resource(),
                    color.0,
                    color.1,
                    color.2,
                    pdf_string(text)
                );
            }
        }
    }
    s
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Menulis ke Vec di memori tidak gagal.
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

pub fn render(doc: &ReportDoc) -> Vec<u8> {
    render_with(doc, true)
}

pub(crate) fn render_with(doc: &ReportDoc, compress: bool) -> Vec<u8> {
    let pages = layout(doc);
    let mut out: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");

    let obj = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
        offsets.push(out.len());
        let n = offsets.len();
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };

    // 1 Catalog, 2 Pages, 3-5 font, 6 Info, lalu (Page, Content) per halaman.
    let first_page = 7;
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", first_page + 2 * i))
        .collect();
    obj(&mut out, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(
        &mut out,
        &mut offsets,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .as_bytes(),
    );
    for base in ["Helvetica", "Helvetica-Bold", "Courier"] {
        obj(
            &mut out,
            &mut offsets,
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding >>"
            )
            .as_bytes(),
        );
    }
    let created = chrono::Utc::now().format("D:%Y%m%d%H%M%SZ").to_string();
    let mut info = String::from("<< /Title ");
    info.push_str(&pdf_string(&format!("{}: {}", doc.title, doc.project)));
    info.push_str(" /Creator (Tabular) /Producer (Tabular) /CreationDate ");
    info.push_str(&pdf_string(&created));
    info.push_str(" >>");
    obj(&mut out, &mut offsets, info.as_bytes());

    for (i, page) in pages.iter().enumerate() {
        let content_id = first_page + 2 * i + 1;
        obj(
            &mut out,
            &mut offsets,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R >> >> /Contents {content_id} 0 R >>",
                PAGE.0, PAGE.1
            )
            .as_bytes(),
        );
        let raw = content_stream(page).into_bytes();
        let (data, filter) = if compress {
            (deflate(&raw), " /Filter /FlateDecode")
        } else {
            (raw, "")
        };
        let mut body = format!("<< /Length {}{filter} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        obj(&mut out, &mut offsets, &body);
    }

    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for o in &offsets {
        let _ = writeln!(table, "{o:010} 00000 n ");
    }
    let _ = write!(
        table,
        "trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    );
    out.extend_from_slice(table.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::model::{
        AiNote, AiVerdict, AuditRun, AuditSettings, Category, Finding, FindingSource, Scope,
        Severity, Skipped, fingerprint,
    };
    use crate::security_audit::report::{build, render_for_path};

    pub(super) fn sample_doc(n: usize) -> ReportDoc {
        let sev = Severity::ALL;
        let scopes = [Scope::Database, Scope::Api, Scope::Code];
        let mut run = AuditRun {
            run_id: "20261210T090000-0001".into(),
            project_id: "p1".into(),
            project_name: "Shop".into(),
            environment: Some("Staging".into()),
            started_at: "2026-12-10T09:00:00Z".into(),
            finished_at: "2026-12-10T09:01:00Z".into(),
            operator: "tester".into(),
            scopes: scopes.to_vec(),
            targets: vec![
                "db: main".into(),
                "api: https://api.test".into(),
                "code: shop @ abc123def456".into(),
            ],
            ..Default::default()
        };
        for i in 0..n {
            let check = format!("DB-ACC-{:03}", i % 7);
            let target = format!("main / user{i}@host-{i}.internal.example");
            run.findings.push(Finding {
                fingerprint: fingerprint(&check, &target),
                check,
                scope: scopes[i % 3],
                category: Category::Access,
                severity: sev[i % 5],
                title: format!("Finding number {i} with a reasonably long title to wrap"),
                target,
                evidence: "evidence text ".repeat(43).chars().take(600).collect(),
                advice: "Revoke the privilege and rotate the credential.".into(),
                reference: "OWASP ASVS 4.0 V2.1".into(),
                source: if i % 9 == 8 {
                    FindingSource::Ai
                } else {
                    FindingSource::Rule
                },
                ai: (i % 2 == 0).then(|| AiNote {
                    verdict: AiVerdict::Confirmed,
                    note: "The facts support this finding; the account can log in remotely.".into(),
                    fix: "ALTER USER 'old'@'localhost' IDENTIFIED BY '<new password>';".into(),
                    severity: Some(Severity::High),
                }),
            });
        }
        for i in 0..(n / 2) {
            run.skipped.push(Skipped {
                check: format!("facts:users{i}"),
                target: "main".into(),
                reason: "could not read the user list".into(),
            });
        }
        build(&run, &AuditSettings::default(), None)
    }

    fn empty_doc() -> ReportDoc {
        let run = AuditRun {
            run_id: "r".into(),
            project_name: "Empty".into(),
            started_at: "2026-12-10T09:00:00Z".into(),
            ..Default::default()
        };
        build(&run, &AuditSettings::default(), None)
    }

    #[test]
    fn widths_follow_the_afm_tables() {
        assert!((text_width("Hello", Font::Regular, 10.0) - 22.78).abs() < 0.01);
        assert!((text_width("Hello", Font::Mono, 10.0) - 30.0).abs() < 0.01);
        assert!(text_width("Hello", Font::Bold, 10.0) > text_width("Hello", Font::Regular, 10.0));
    }

    #[test]
    fn wrap_fits_and_breaks_long_tokens() {
        for l in wrap(
            "the quick brown fox jumps over the lazy dog "
                .repeat(8)
                .as_str(),
            Font::Regular,
            10.0,
            200.0,
        ) {
            assert!(text_width(&l, Font::Regular, 10.0) <= 200.0);
        }
        let long = "src/".to_string() + &"very_long_directory_name/".repeat(12) + "file.rs:10";
        let lines = wrap(&long, Font::Mono, 8.5, 150.0);
        assert!(lines.len() > 1 && lines.concat() == long);
        assert_eq!(wrap("", Font::Regular, 10.0, 100.0), vec![String::new()]);
    }

    #[test]
    fn win_ansi_never_panics_on_other_scripts() {
        assert_eq!(to_win_ansi("tabel_用户 é\n"), b"tabel_?? \xe9".to_vec());
        assert_eq!(
            to_win_ansi("it\u{2019}s \u{2014}"),
            b"it\x92s \x97".to_vec()
        );
    }

    #[test]
    fn pdf_has_a_valid_skeleton() {
        let bytes = render(&sample_doc(3));
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&bytes);
        let sx = text.rfind("startxref\n").unwrap();
        let offset: usize = text[sx + 10..]
            .lines()
            .next()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(&bytes[offset..offset + 4], b"xref");
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn pdf_opens_and_paginates() {
        use crate::file_viewer::decode::pdf_info;
        use std::sync::Arc;
        let small = pdf_info(Arc::new(render(&sample_doc(3)))).expect("small pdf");
        assert!(small.pages.len() >= 5, "{}", small.pages.len());
        for (w, h) in &small.pages {
            assert!(
                (w - 595.0).abs() < 0.5 && (h - 842.0).abs() < 0.5,
                "{w}x{h}"
            );
        }
        let started = std::time::Instant::now();
        let big = pdf_info(Arc::new(render(&sample_doc(400)))).expect("big pdf");
        assert!(started.elapsed().as_secs_f32() < 5.0);
        assert!(big.pages.len() > small.pages.len());
        let empty = pdf_info(Arc::new(render(&empty_doc()))).expect("empty pdf");
        assert!(empty.pages.len() >= 4);
    }

    #[test]
    fn pdf_text_is_escaped() {
        let mut doc = sample_doc(1);
        doc.findings[0].title = "a (b) \\ c".into();
        doc.findings[0].evidence = "<script>".into();
        let _ = render(&doc);
        let bytes = render_with(&doc, false);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("a \\(b\\) \\\\ c"));
        assert!(text.contains("Page 1 of"));
        assert!(text.contains("(<script>)"));
    }

    #[test]
    fn layout_keeps_text_inside_the_page() {
        for doc in [sample_doc(40), empty_doc()] {
            let pages = layout(&doc);
            for (i, page) in pages.iter().enumerate() {
                for op in &page.ops {
                    if let Op::Text {
                        x,
                        y,
                        font,
                        size,
                        text,
                        ..
                    } = op
                    {
                        assert!(*x >= 0.0 && *y >= 0.0 && *y <= PAGE.1, "page {i}: {text}");
                        let right = x + text_width(text, *font, *size);
                        assert!(
                            right <= PAGE.0 - MARGIN + 0.5,
                            "page {i}: {text} ends at {right}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn render_for_path_picks_the_format() {
        let doc = sample_doc(2);
        assert!(render_for_path("r.pdf", &doc).starts_with(b"%PDF"));
        assert!(render_for_path("R.MD", &doc).starts_with(b"# Security Audit Report"));
        assert!(render_for_path("r.json", &doc).starts_with(b"{"));
        assert!(render_for_path("r.html", &doc).starts_with(b"<!DOCTYPE html>"));
    }
}
