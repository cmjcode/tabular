//! Penampil diff side-by-side / unified untuk tab Git dan Merge Review.
//!
//! Baris digambar langsung dengan painter di dalam `ScrollArea::show_rows`
//! sehingga hanya baris yang terlihat yang diproses; diff ribuan baris tetap
//! ringan. Teks memakai `FontId::monospace` langsung (painter tidak terkena
//! `override_font_id` tema).
//!
//! Warna sintaks dan tanda kata yang berubah dihitung hanya untuk baris yang
//! terlihat dan di-cache per tab di [`DiffDecor`].

use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use eframe::egui;

use super::style;
use crate::file_viewer::CodeLang;
use crate::git::diff::{DiffRow, RowKind};
use crate::git::patch::LineSel;
use crate::git::review::DiffSide;
use crate::git::review::search::find_ci;
use crate::git::word_diff::{WordSpans, word_spans};

const FONT_SIZE: f32 = 12.5;
const GUTTER_CHARS: usize = 5;

/// Baris lebih panjang dari ini digambar polos (tanpa sintaks/tanda kata)
/// supaya baris minified raksasa tidak membuat frame macet.
pub const MAX_DECOR_LINE_BYTES: usize = 2_000;

/// Batas galley yang di-cache; lewat dari ini cache dikosongkan.
const MAX_CACHED_GALLEYS: usize = 4_000;

/// Cache dekorasi diff per tab: tanda kata per pasangan baris dan galley
/// berwarna per (baris, sisi kanan). Dikosongkan saat `key` berubah.
#[derive(Default)]
pub struct DiffDecor {
    words: HashMap<usize, Option<WordSpans>>,
    jobs: HashMap<(usize, bool), Arc<egui::Galley>>,
    key: u64,
}

// Cache tidak ikut di-clone: salinan state mulai dengan cache kosong.
impl Clone for DiffDecor {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for DiffDecor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiffDecor")
            .field("words", &self.words.len())
            .field("galleys", &self.jobs.len())
            .finish()
    }
}

/// Pengaturan tampilan diff dari Preferences > Git.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffLook {
    pub syntax: bool,
    pub words: bool,
}

impl Default for DiffLook {
    fn default() -> Self {
        Self {
            syntax: true,
            words: true,
        }
    }
}

impl DiffLook {
    pub fn from_settings(s: &crate::git::repos::GitSettings) -> Self {
        Self {
            syntax: s.diff_syntax,
            words: s.diff_words,
        }
    }
}

impl DiffDecor {
    /// Kosongkan cache (mis. saat patch baru dimuat).
    pub fn clear(&mut self) {
        self.words.clear();
        self.jobs.clear();
        self.key = 0;
    }
}

/// Baris boleh didekorasi (sintaks/tanda kata) bila tidak terlalu panjang.
pub fn decor_allowed(line: &str) -> bool {
    line.len() <= MAX_DECOR_LINE_BYTES
}

/// Kolom karakter (tab = 4) sebelum byte `at` di `raw`.
fn column_at(raw: &str, at: usize) -> usize {
    let mut at = at.min(raw.len());
    while !raw.is_char_boundary(at) {
        at -= 1;
    }
    raw[..at]
        .chars()
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Petakan rentang byte teks mentah ke rentang kolom karakter setelah tab
/// jadi 4 spasi.
pub fn display_columns(raw: &str, r: Range<usize>) -> Range<usize> {
    column_at(raw, r.start)..column_at(raw, r.end)
}

/// Warna latar kata berubah: warna tanda +/- dengan alpha lebih kuat.
fn word_bg(mark: egui::Color32, dark: bool) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(mark.r(), mark.g(), mark.b(), if dark { 70 } else { 60 })
}

/// LayoutJob berwarna untuk satu baris; semua section memakai font
/// monospace diff (painter tidak terkena `override_font_id`).
fn syntax_job(raw: &str, lang: CodeLang, dark: bool) -> egui::text::LayoutJob {
    let text = expand_tabs(raw);
    let mut job =
        crate::syntax_ts::highlight_line(&text, crate::syntax_ts::LanguageKind::Code(lang), dark);
    for sec in &mut job.sections {
        sec.format.font_id = egui::FontId::monospace(FONT_SIZE);
    }
    job.wrap.max_width = f32::INFINITY;
    job
}

/// Dekorasi satu sel: rentang kata berubah (byte teks mentah) dan galley
/// berwarna bila ada.
#[derive(Default)]
struct CellDecor {
    words: Vec<Range<usize>>,
    galley: Option<Arc<egui::Galley>>,
    word_color: egui::Color32,
    /// Kemunculan kueri pencarian (rentang byte teks mentah).
    hits: Vec<Range<usize>>,
    hit_color: egui::Color32,
}

/// Kemunculan kueri di satu baris; baris sangat panjang dilewati.
fn search_hits(text: Option<&str>, search: Option<&str>) -> Vec<Range<usize>> {
    match (text, search) {
        (Some(t), Some(q)) if decor_allowed(t) => find_ci(t, q),
        _ => Vec::new(),
    }
}

/// Penghitung dekorasi selama satu frame.
struct Decorator<'d> {
    decor: &'d mut DiffDecor,
    lang: Option<CodeLang>,
    syntax: bool,
    words: bool,
    dark: bool,
}

impl Decorator<'_> {
    fn spans(&mut self, id: usize, old: &str, new: &str) -> Option<WordSpans> {
        if !self.words || !decor_allowed(old) || !decor_allowed(new) {
            return None;
        }
        self.decor
            .words
            .entry(id)
            .or_insert_with(|| word_spans(old, new))
            .clone()
    }

    fn galley(
        &mut self,
        painter: &egui::Painter,
        id: (usize, bool),
        raw: &str,
    ) -> Option<Arc<egui::Galley>> {
        let lang = self.lang.filter(|_| self.syntax)?;
        if !decor_allowed(raw) {
            return None;
        }
        if let Some(g) = self.decor.jobs.get(&id) {
            return Some(g.clone());
        }
        if self.decor.jobs.len() >= MAX_CACHED_GALLEYS {
            self.decor.jobs.clear();
        }
        let g = painter.layout_job(syntax_job(raw, lang, self.dark));
        self.decor.jobs.insert(id, g.clone());
        Some(g)
    }
}

/// Gambar latar kata berubah dan hasil pencarian di bawah teks.
fn paint_word_marks(
    painter: &egui::Painter,
    rect: egui::Rect,
    text_x: f32,
    raw: &str,
    d: &CellDecor,
    char_w: f32,
) {
    let words = d.words.iter().map(|r| (r, d.word_color));
    let hits = d.hits.iter().map(|r| (r, d.hit_color));
    for (r, color) in words.chain(hits) {
        let cols = display_columns(raw, r.clone());
        if cols.is_empty() {
            continue;
        }
        let mark = egui::Rect::from_min_max(
            egui::pos2(text_x + cols.start as f32 * char_w, rect.top() + 1.0),
            egui::pos2(text_x + cols.end as f32 * char_w, rect.bottom() - 1.0),
        );
        painter.rect_filled(mark, 2.0, color);
    }
}

/// Teks baris: galley berwarna bila ada, selain itu teks polos.
fn paint_text(
    painter: &egui::Painter,
    pos: egui::Pos2,
    raw: &str,
    d: &CellDecor,
    color: egui::Color32,
) {
    match &d.galley {
        Some(g) => painter.galley(
            egui::pos2(pos.x, pos.y - g.size().y / 2.0),
            g.clone(),
            color,
        ),
        None => {
            painter.text(
                pos,
                egui::Align2::LEFT_CENTER,
                expand_tabs(raw),
                egui::FontId::monospace(FONT_SIZE),
                color,
            );
        }
    }
}

struct Palette {
    add_bg: egui::Color32,
    del_bg: egui::Color32,
    empty_bg: egui::Color32,
    hunk_bg: egui::Color32,
    hunk_fg: egui::Color32,
    gutter_fg: egui::Color32,
    text: egui::Color32,
    add_mark: egui::Color32,
    del_mark: egui::Color32,
    divider: egui::Color32,
}

fn palette(ctx: &egui::Context) -> Palette {
    let dark = ctx.global_style().visuals.dark_mode;
    if dark {
        Palette {
            add_bg: egui::Color32::from_rgba_unmultiplied(46, 160, 67, 46),
            del_bg: egui::Color32::from_rgba_unmultiplied(248, 81, 73, 46),
            empty_bg: egui::Color32::from_rgba_unmultiplied(128, 128, 128, 14),
            hunk_bg: egui::Color32::from_rgba_unmultiplied(56, 139, 253, 30),
            hunk_fg: egui::Color32::from_rgb(121, 170, 238),
            gutter_fg: egui::Color32::from_gray(110),
            text: egui::Color32::from_gray(215),
            add_mark: egui::Color32::from_rgb(63, 185, 80),
            del_mark: egui::Color32::from_rgb(248, 81, 73),
            divider: egui::Color32::from_gray(55),
        }
    } else {
        Palette {
            add_bg: egui::Color32::from_rgb(218, 251, 225),
            del_bg: egui::Color32::from_rgb(255, 235, 233),
            empty_bg: egui::Color32::from_gray(246),
            hunk_bg: egui::Color32::from_rgb(221, 244, 255),
            hunk_fg: egui::Color32::from_rgb(9, 105, 218),
            gutter_fg: egui::Color32::from_gray(140),
            text: egui::Color32::from_gray(36),
            add_mark: egui::Color32::from_rgb(26, 127, 55),
            del_mark: egui::Color32::from_rgb(207, 34, 46),
            divider: egui::Color32::from_gray(215),
        }
    }
}

fn expand_tabs(s: &str) -> String {
    if s.contains('\t') {
        s.replace('\t', "    ")
    } else {
        s.to_string()
    }
}

/// Satu sisi (kiri/kanan) baris side-by-side, atau baris unified.
struct Cell<'a> {
    num: Option<u32>,
    text: Option<&'a str>,
    mark: &'static str,
    bg: egui::Color32,
    mark_color: egui::Color32,
}

fn paint_cell(
    painter: &egui::Painter,
    rect: egui::Rect,
    cell: &Cell<'_>,
    pal: &Palette,
    char_w: f32,
    d: &CellDecor,
) {
    painter.rect_filled(rect, 0.0, cell.bg);
    let font = egui::FontId::monospace(FONT_SIZE);
    let gutter_w = char_w * GUTTER_CHARS as f32 + 8.0;
    let y = rect.center().y;
    if let Some(n) = cell.num {
        painter.text(
            egui::pos2(rect.left() + gutter_w - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            n.to_string(),
            font.clone(),
            pal.gutter_fg,
        );
    }
    if let Some(text) = cell.text {
        let x = rect.left() + gutter_w + 4.0;
        let text_x = x + char_w * 1.5;
        let clip = painter.with_clip_rect(rect);
        paint_word_marks(&clip, rect, text_x, text, d, char_w);
        painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            cell.mark,
            font,
            cell.mark_color,
        );
        paint_text(&clip, egui::pos2(text_x, y), text, d, pal.text);
    }
}

/// Opsi tampilan diff interaktif.
pub struct DiffViewOpts<'a> {
    pub side_by_side: bool,
    pub limit: Option<usize>,
    /// Label tombol di header hunk; kosong = tanpa tombol.
    pub hunk_buttons: &'a [&'static str],
    /// None = baris tidak bisa dipilih.
    pub selection: Option<&'a BTreeSet<LineSel>>,
    /// Bahasa untuk warna sintaks; None = teks polos.
    pub lang: Option<CodeLang>,
    /// Warna sintaks aktif.
    pub syntax: bool,
    /// Tandai kata yang berubah di pasangan baris hapus/tambah.
    pub words: bool,
    /// Cache dekorasi; None = tanpa sintaks dan tanda kata.
    pub decor: Option<&'a mut DiffDecor>,
    /// Penanda komentar per baris (indeks baris side-by-side + sisi).
    pub marks: &'a [RowMark],
    /// Gutter menampilkan tombol "tambah komentar" saat hover.
    pub commentable: bool,
    /// Kueri pencarian (huruf kecil) yang disorot di baris.
    pub search: Option<&'a str>,
    /// Bagian lebar sisi kiri (side-by-side) yang bisa digeser pengguna;
    /// `None` = dibagi dua tanpa pegangan.
    pub split: Option<f32>,
}

/// Jumlah komentar pada satu baris diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowMark {
    /// Indeks di `rows` (tampilan side-by-side).
    pub row: usize,
    pub side: DiffSide,
    pub count: usize,
}

/// Interaksi pengguna dengan diff, dikumpulkan selama satu frame.
#[derive(Debug, Clone, PartialEq)]
pub enum DiffViewEvent {
    ShowAll,
    /// Pemisah kiri/kanan digeser ke bagian lebar ini.
    Split(f32),
    HunkButton {
        hunk: usize,
        button: usize,
    },
    LineClick {
        sel: LineSel,
        shift: bool,
        toggle: bool,
    },
    /// Klik gutter baris (tambah komentar / buka utas).
    Gutter {
        row: usize,
        side: DiffSide,
    },
}

/// Baris tampilan unified.
#[derive(Clone, Copy)]
enum Line<'a> {
    /// Header hunk dan indeks hunk-nya.
    Hunk(&'a str, usize),
    Context(Option<u32>, Option<u32>, &'a str),
    Removed(Option<u32>, &'a str, Option<LineSel>),
    Added(Option<u32>, &'a str, Option<LineSel>),
}

fn sel_of(hunk: Option<usize>, line: Option<usize>) -> Option<LineSel> {
    Some(LineSel {
        hunk: hunk?,
        line: line?,
    })
}

fn unified_lines(rows: &[DiffRow]) -> Vec<Line<'_>> {
    let mut out = Vec::with_capacity(rows.len() + rows.len() / 4);
    let mut i = 0;
    let mut hunk_no = 0;
    while i < rows.len() {
        let r = &rows[i];
        match r.kind {
            RowKind::Hunk => {
                out.push(Line::Hunk(&r.hunk_header, hunk_no));
                hunk_no += 1;
                i += 1;
            }
            RowKind::Context => {
                out.push(Line::Context(
                    r.left_num,
                    r.right_num,
                    r.left.as_deref().unwrap_or(""),
                ));
                i += 1;
            }
            RowKind::Change => {
                // Satu blok perubahan: semua baris hapus dulu, lalu semua tambah.
                let start = i;
                while i < rows.len() && rows[i].kind == RowKind::Change {
                    i += 1;
                }
                let block = &rows[start..i];
                out.extend(block.iter().filter_map(|b| {
                    b.left
                        .as_deref()
                        .map(|t| Line::Removed(b.left_num, t, sel_of(b.hunk, b.left_line)))
                }));
                out.extend(block.iter().filter_map(|b| {
                    b.right
                        .as_deref()
                        .map(|t| Line::Added(b.right_num, t, sel_of(b.hunk, b.right_line)))
                }));
            }
        }
    }
    out
}

/// Pasangan baris unified: baris hapus ke-k dalam satu blok berpasangan
/// dengan baris tambah ke-k di blok yang sama (dua arah).
fn unified_partners(lines: &[Line<'_>]) -> Vec<Option<usize>> {
    let mut out = vec![None; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let rs = i;
        while i < lines.len() && matches!(lines[i], Line::Removed(..)) {
            i += 1;
        }
        let a_start = i;
        while i < lines.len() && matches!(lines[i], Line::Added(..)) {
            i += 1;
        }
        let (nr, na) = (a_start - rs, i - a_start);
        for k in 0..nr.min(na) {
            out[rs + k] = Some(a_start + k);
            out[a_start + k] = Some(rs + k);
        }
        if i == rs {
            i += 1;
        }
    }
    out
}

/// Untuk tiap baris unified: indeks baris side-by-side asalnya dan sisinya
/// (`None` untuk header hunk). Urutannya sama persis dengan [`unified_lines`].
fn unified_row_refs(rows: &[DiffRow]) -> Vec<(usize, Option<DiffSide>)> {
    let mut out = Vec::with_capacity(rows.len() + rows.len() / 4);
    let mut i = 0;
    while i < rows.len() {
        match rows[i].kind {
            RowKind::Hunk => {
                out.push((i, None));
                i += 1;
            }
            RowKind::Context => {
                out.push((i, Some(DiffSide::Right)));
                i += 1;
            }
            RowKind::Change => {
                let start = i;
                while i < rows.len() && rows[i].kind == RowKind::Change {
                    i += 1;
                }
                out.extend(
                    (start..i)
                        .filter(|&k| rows[k].left.is_some())
                        .map(|k| (k, Some(DiffSide::Left))),
                );
                out.extend(
                    (start..i)
                        .filter(|&k| rows[k].right.is_some())
                        .map(|k| (k, Some(DiffSide::Right))),
                );
            }
        }
    }
    out
}

/// Sel side-by-side yang bisa dikomentari pada satu baris.
fn comment_cells(
    row: &DiffRow,
    index: usize,
    rect: egui::Rect,
    left_share: f32,
) -> Vec<(egui::Rect, usize, DiffSide)> {
    let (l, r) = halves(rect, left_share);
    match row.kind {
        RowKind::Hunk => Vec::new(),
        // Baris konteks: satu anchor (kedua nomor), di sisi kanan.
        RowKind::Context => vec![(rect, index, DiffSide::Right)],
        RowKind::Change => {
            let mut v = Vec::new();
            if row.left.is_some() {
                v.push((l, index, DiffSide::Left));
            }
            if row.right.is_some() {
                v.push((r, index, DiffSide::Right));
            }
            v
        }
    }
}

/// Sel kiri dan kanan baris side-by-side, dengan celah 1 px di antaranya.
fn halves(rect: egui::Rect, left_share: f32) -> (egui::Rect, egui::Rect) {
    let mid = rect.left() + rect.width() * left_share;
    (
        egui::Rect::from_min_max(rect.min, egui::pos2(mid - 0.5, rect.max.y)),
        egui::Rect::from_min_max(egui::pos2(mid + 0.5, rect.min.y), rect.max),
    )
}

/// Baris yang bisa dipilih (+/- saja) dalam urutan tampilan.
pub fn selectable_order(rows: &[DiffRow], side_by_side: bool) -> Vec<LineSel> {
    if side_by_side {
        rows.iter()
            .filter(|r| r.kind == RowKind::Change)
            .flat_map(|r| [sel_of(r.hunk, r.left_line), sel_of(r.hunk, r.right_line)])
            .flatten()
            .collect()
    } else {
        unified_lines(rows)
            .iter()
            .filter_map(|l| match l {
                Line::Removed(_, _, s) | Line::Added(_, _, s) => *s,
                _ => None,
            })
            .collect()
    }
}

/// Terapkan satu klik ke pilihan baris. `shift` = rentang dari anchor
/// menurut `order`; `toggle` (Cmd/Ctrl) = tambah/hapus satu baris; klik
/// biasa = hanya baris ini.
pub fn apply_click(
    sel: &mut BTreeSet<LineSel>,
    anchor: &mut Option<LineSel>,
    order: &[LineSel],
    click: LineSel,
    shift: bool,
    toggle: bool,
) {
    if shift {
        let pos = |x: LineSel| order.iter().position(|o| *o == x);
        if let Some((i, j)) = anchor.and_then(pos).zip(pos(click)) {
            sel.clear();
            sel.extend(order[i.min(j)..=i.max(j)].iter().copied());
            return;
        }
    }
    if toggle {
        if !sel.remove(&click) {
            sel.insert(click);
        }
    } else {
        sel.clear();
        sel.insert(click);
    }
    *anchor = Some(click);
}

/// Render diff. `limit` membatasi jumlah baris yang ditampilkan (sisanya
/// diringkas dengan tombol "Show all"). Mengembalikan `true` bila user
/// meminta semua baris ditampilkan.
pub fn render_diff(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    rows: &[DiffRow],
    side_by_side: bool,
    limit: Option<usize>,
) -> bool {
    let mut events = Vec::new();
    let opts = DiffViewOpts {
        side_by_side,
        limit,
        hunk_buttons: &[],
        selection: None,
        lang: None,
        syntax: false,
        words: false,
        decor: None,
        marks: &[],
        commentable: false,
        search: None,
        split: None,
    };
    render_diff_with(ui, id_salt, rows, opts, &mut events);
    events.contains(&DiffViewEvent::ShowAll)
}

/// Tandai sel yang dipilih: latar lebih terang dan garis 1 px warna info.
fn paint_selected(painter: &egui::Painter, rect: egui::Rect, info: egui::Color32) {
    painter.rect_filled(rect, 0.0, info.gamma_multiply(0.18));
    painter.rect_stroke(
        rect.shrink(0.5),
        0.0,
        egui::Stroke::new(1.0, info),
        egui::StrokeKind::Inside,
    );
}

/// Seperti [`render_diff`], dengan tombol di header hunk dan pemilihan
/// baris. Interaksi dikumpulkan ke `events`; pemanggil yang mengubah state.
pub fn render_diff_with(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    rows: &[DiffRow],
    opts: DiffViewOpts<'_>,
    events: &mut Vec<DiffViewEvent>,
) {
    let DiffViewOpts {
        side_by_side,
        limit,
        hunk_buttons,
        selection,
        lang,
        syntax,
        words,
        decor,
        marks,
        commentable,
        search,
        split,
    } = opts;
    let left_share = split.unwrap_or(0.5);
    let pal = palette(ui.ctx());
    let dark = ui.visuals().dark_mode;
    let mut deco = decor.map(|decor| {
        // Cache berlaku untuk kombinasi isi, bahasa, tema dan mode ini saja.
        let mut h = std::collections::hash_map::DefaultHasher::new();
        rows.len().hash(&mut h);
        rows.first().map(|r| (&r.left, &r.right)).hash(&mut h);
        rows.last().map(|r| (&r.left, &r.right)).hash(&mut h);
        (lang, dark, syntax, words, side_by_side).hash(&mut h);
        ui.ctx().pixels_per_point().to_bits().hash(&mut h);
        let key = h.finish();
        if decor.key != key {
            decor.clear();
            decor.key = key;
        }
        Decorator {
            decor,
            lang,
            syntax,
            words,
            dark,
        }
    });
    let info = style::theme_info(ui.ctx());
    let hit_color = style::search_hit_bg(ui.ctx());
    let font = egui::FontId::monospace(FONT_SIZE);
    let (char_w, row_h) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 4.0));
    let gutter_w = char_w * GUTTER_CHARS as f32 + 8.0;
    let lines = if side_by_side {
        Vec::new()
    } else {
        unified_lines(rows)
    };
    let partners = if deco.is_some() {
        unified_partners(&lines)
    } else {
        Vec::new()
    };
    let comments_on = commentable || !marks.is_empty();
    let line_refs = if side_by_side || !comments_on {
        Vec::new()
    } else {
        unified_row_refs(rows)
    };
    // Indeks hunk untuk tiap baris header side-by-side.
    let header_hunk: Vec<usize> = if side_by_side {
        let mut n = 0;
        rows.iter()
            .map(|r| {
                let h = n;
                if r.kind == RowKind::Hunk {
                    n += 1;
                }
                h
            })
            .collect()
    } else {
        Vec::new()
    };
    let total = if side_by_side {
        rows.len()
    } else {
        lines.len()
    };
    let shown = limit.map_or(total, |l| l.min(total));
    let hidden = total - shown;
    let is_sel =
        |s: Option<LineSel>| s.is_some_and(|s| selection.is_some_and(|set| set.contains(&s)));

    // Lebar konten unified mengikuti baris terpanjang supaya bisa digeser.
    let longest = lines[..shown.min(lines.len())]
        .iter()
        .map(|l| match l {
            Line::Hunk(t, _)
            | Line::Context(_, _, t)
            | Line::Removed(_, t, _)
            | Line::Added(_, t, _) => t.len(),
        })
        .max()
        .unwrap_or(0);

    let scroll = if side_by_side {
        egui::ScrollArea::vertical()
    } else {
        egui::ScrollArea::both()
    };
    let split_id = ui.id().with("diff_split");
    // Lebar baris yang tergambar: dasar posisi pemisah kiri/kanan.
    let mut row_x: Option<egui::Rangef> = None;
    let out = scroll
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .show_rows(ui, row_h, shown + usize::from(hidden > 0), |ui, range| {
            let full_w = if side_by_side {
                ui.available_width()
            } else {
                ui.available_width()
                    .max(gutter_w * 2.0 + char_w * (longest as f32 + 6.0))
            };
            for i in range {
                if i >= shown {
                    ui.horizontal(|ui| {
                        ui.label(format!("{hidden} more lines not shown."));
                        if ui.button("Show all").clicked() {
                            events.push(DiffViewEvent::ShowAll);
                        }
                    });
                    continue;
                }
                // Sel yang bisa diklik di baris ini: (rect, LineSel).
                let mut cells: Vec<(egui::Rect, LineSel)> = Vec::new();
                let mut hunk_row: Option<usize> = None;
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(full_w, row_h),
                    if selection.is_some() || comments_on {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    },
                );
                row_x = Some(rect.x_range());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let painter = ui.painter().clone();
                if side_by_side {
                    let row = &rows[i];
                    let (mut ld, mut rd) = (CellDecor::default(), CellDecor::default());
                    if let (Some(d), false) = (deco.as_mut(), row.kind == RowKind::Hunk) {
                        ld.galley = row
                            .left
                            .as_deref()
                            .and_then(|t| d.galley(&painter, (i, false), t));
                        rd.galley = row
                            .right
                            .as_deref()
                            .and_then(|t| d.galley(&painter, (i, true), t));
                        if let (RowKind::Change, Some(l), Some(r)) =
                            (row.kind, row.left.as_deref(), row.right.as_deref())
                        {
                            if let Some(sp) = d.spans(i, l, r) {
                                ld.words = sp.old;
                                rd.words = sp.new;
                            }
                        }
                        ld.word_color = word_bg(pal.del_mark, dark);
                        rd.word_color = word_bg(pal.add_mark, dark);
                    }
                    ld.hits = search_hits(row.left.as_deref(), search);
                    rd.hits = search_hits(row.right.as_deref(), search);
                    (ld.hit_color, rd.hit_color) = (hit_color, hit_color);
                    paint_side_by_side(&painter, rect, left_share, row, &pal, char_w, &ld, &rd);
                    if row.kind == RowKind::Hunk {
                        hunk_row = Some(header_hunk[i]);
                    } else if row.kind == RowKind::Change && selection.is_some() {
                        let (l, r) = halves(rect, left_share);
                        let ls = sel_of(row.hunk, row.left_line);
                        let rs = sel_of(row.hunk, row.right_line);
                        for (cell, s) in [(l, ls), (r, rs)] {
                            if let Some(s) = s {
                                if is_sel(Some(s)) {
                                    paint_selected(&painter, cell, info);
                                }
                                cells.push((cell, s));
                            }
                        }
                    }
                } else {
                    let line = lines[i];
                    let mut cd = CellDecor::default();
                    if let Some(d) = deco.as_mut() {
                        let partner = partners.get(i).copied().flatten().map(|p| lines[p]);
                        match (line, partner) {
                            (Line::Removed(_, t, _), Some(Line::Added(_, nt, _))) => {
                                if let Some(sp) = d.spans(i, t, nt) {
                                    cd.words = sp.old;
                                }
                                cd.word_color = word_bg(pal.del_mark, dark);
                            }
                            (Line::Added(_, t, _), Some(Line::Removed(_, ot, _))) => {
                                let p = partners[i].unwrap_or(i);
                                if let Some(sp) = d.spans(p, ot, t) {
                                    cd.words = sp.new;
                                }
                                cd.word_color = word_bg(pal.add_mark, dark);
                            }
                            _ => {}
                        }
                        cd.galley = match line {
                            Line::Context(_, _, t)
                            | Line::Removed(_, t, _)
                            | Line::Added(_, t, _) => d.galley(&painter, (i, false), t),
                            Line::Hunk(..) => None,
                        };
                    }
                    if let Line::Context(_, _, t) | Line::Removed(_, t, _) | Line::Added(_, t, _) =
                        line
                    {
                        cd.hits = search_hits(Some(t), search);
                        cd.hit_color = hit_color;
                    }
                    paint_unified(&painter, rect, line, &pal, char_w, &cd);
                    match line {
                        Line::Hunk(_, h) => hunk_row = Some(h),
                        Line::Removed(_, _, Some(s)) | Line::Added(_, _, Some(s))
                            if selection.is_some() =>
                        {
                            if is_sel(Some(s)) {
                                paint_selected(&painter, rect, info);
                            }
                            cells.push((rect, s));
                        }
                        _ => {}
                    }
                }
                if let Some(pos) = resp.hover_pos() {
                    if let Some((_, s)) = cells.iter().find(|(c, _)| c.contains(pos)) {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            let m = ui.input(|inp| inp.modifiers);
                            events.push(DiffViewEvent::LineClick {
                                sel: *s,
                                shift: m.shift,
                                toggle: m.command,
                            });
                        }
                    }
                }
                if comments_on {
                    // Sel yang bisa dikomentari pada baris tampilan ini.
                    let ccells: Vec<(egui::Rect, usize, DiffSide)> = if side_by_side {
                        comment_cells(&rows[i], i, rect, left_share)
                    } else {
                        match line_refs.get(i) {
                            Some((row, Some(side))) => vec![(rect, *row, *side)],
                            _ => Vec::new(),
                        }
                    };
                    let hover = resp.hover_pos();
                    for (cell, row, side) in ccells {
                        let gutter = egui::Rect::from_min_size(
                            cell.min,
                            egui::vec2(gutter_w.min(cell.width()), cell.height()),
                        );
                        let count = opts
                            .marks
                            .iter()
                            .find(|m| m.row == row && m.side == side)
                            .map_or(0, |m| m.count);
                        let hovered = hover.is_some_and(|p| cell.contains(p));
                        let icon_font = egui::FontId::proportional(FONT_SIZE);
                        if count > 0 {
                            painter.rect_filled(gutter, 0.0, info.gamma_multiply(0.22));
                            painter.text(
                                egui::pos2(gutter.left() + 2.0, gutter.center().y),
                                egui::Align2::LEFT_CENTER,
                                format!("{}{count}", egui_icons::icons::ICON_COMMENT.codepoint),
                                icon_font,
                                info,
                            );
                        } else if hovered && commentable {
                            painter.text(
                                egui::pos2(gutter.left() + 2.0, gutter.center().y),
                                egui::Align2::LEFT_CENTER,
                                egui_icons::icons::ICON_ADD_COMMENT.codepoint,
                                icon_font,
                                info,
                            );
                        }
                        if hover.is_some_and(|p| gutter.contains(p)) && (count > 0 || commentable) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                events.push(DiffViewEvent::Gutter { row, side });
                            }
                        }
                    }
                }
                if let (Some(hunk), false) = (hunk_row, hunk_buttons.is_empty()) {
                    // Tombol rata kanan di bagian yang terlihat dari baris header.
                    let right = rect.max.x.min(ui.clip_rect().max.x) - style::tokens::SPACE_XS;
                    let area = egui::Rect::from_min_max(
                        egui::pos2((right - 360.0).max(rect.min.x), rect.min.y),
                        egui::pos2(right, rect.max.y),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(area)
                            .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        |ui| {
                            for (b, label) in hunk_buttons.iter().enumerate().rev() {
                                if ui.small_button(*label).clicked() {
                                    events.push(DiffViewEvent::HunkButton { hunk, button: b });
                                }
                            }
                        },
                    );
                }
            }
        });
    if let (true, Some(share), Some(x)) = (side_by_side, split, row_x) {
        let y = out.inner_rect.y_range();
        split_handle(ui, split_id, x, y, share, events);
    }
}

/// Pegangan di garis tengah side-by-side; mengirim [`DiffViewEvent::Split`].
fn split_handle(
    ui: &mut egui::Ui,
    id: egui::Id,
    x: egui::Rangef,
    y: egui::Rangef,
    left_share: f32,
    events: &mut Vec<DiffViewEvent>,
) {
    let mid = x.min + x.span() * left_share;
    let handle = egui::Rect::from_x_y_ranges(mid - 2.5..=mid + 2.5, y);
    let resp = ui
        .interact(handle, id, egui::Sense::drag())
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if resp.hovered() || resp.dragged() {
        ui.painter()
            .vline(mid, y, egui::Stroke::new(2.0, style::theme_info(ui.ctx())));
    }
    if resp.dragged()
        && let Some(p) = resp.interact_pointer_pos()
        && x.span() > 0.0
    {
        events.push(DiffViewEvent::Split((p.x - x.min) / x.span()));
    }
}

fn paint_hunk(painter: &egui::Painter, rect: egui::Rect, header: &str, pal: &Palette) {
    painter.rect_filled(rect, 0.0, pal.hunk_bg);
    painter.with_clip_rect(rect).text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        header,
        egui::FontId::monospace(FONT_SIZE),
        pal.hunk_fg,
    );
}

fn paint_side_by_side(
    painter: &egui::Painter,
    rect: egui::Rect,
    left_share: f32,
    row: &DiffRow,
    pal: &Palette,
    char_w: f32,
    ld: &CellDecor,
    rd: &CellDecor,
) {
    if row.kind == RowKind::Hunk {
        paint_hunk(painter, rect, &row.hunk_header, pal);
        return;
    }
    let change = row.kind == RowKind::Change;
    let left = Cell {
        num: row.left_num,
        text: row.left.as_deref(),
        mark: if change && row.left.is_some() {
            "-"
        } else {
            " "
        },
        bg: match (change, row.left.is_some()) {
            (true, true) => pal.del_bg,
            (true, false) => pal.empty_bg,
            _ => egui::Color32::TRANSPARENT,
        },
        mark_color: pal.del_mark,
    };
    let right = Cell {
        num: row.right_num,
        text: row.right.as_deref(),
        mark: if change && row.right.is_some() {
            "+"
        } else {
            " "
        },
        bg: match (change, row.right.is_some()) {
            (true, true) => pal.add_bg,
            (true, false) => pal.empty_bg,
            _ => egui::Color32::TRANSPARENT,
        },
        mark_color: pal.add_mark,
    };
    let (l, r) = halves(rect, left_share);
    paint_cell(painter, l, &left, pal, char_w, ld);
    paint_cell(painter, r, &right, pal, char_w, rd);
    painter.vline(
        r.left() - 0.5,
        rect.y_range(),
        egui::Stroke::new(1.0, pal.divider),
    );
}

fn paint_unified(
    painter: &egui::Painter,
    rect: egui::Rect,
    line: Line<'_>,
    pal: &Palette,
    char_w: f32,
    d: &CellDecor,
) {
    let (old, new, mark, text, bg, mark_color) = match line {
        Line::Hunk(h, _) => {
            paint_hunk(painter, rect, h, pal);
            return;
        }
        Line::Context(o, n, t) => (o, n, " ", t, egui::Color32::TRANSPARENT, pal.text),
        Line::Removed(o, t, _) => (o, None, "-", t, pal.del_bg, pal.del_mark),
        Line::Added(n, t, _) => (None, n, "+", t, pal.add_bg, pal.add_mark),
    };
    let font = egui::FontId::monospace(FONT_SIZE);
    let gutter_w = char_w * GUTTER_CHARS as f32 + 8.0;
    let y = rect.center().y;
    painter.rect_filled(rect, 0.0, bg);
    for (i, num) in [old, new].into_iter().enumerate() {
        if let Some(n) = num {
            painter.text(
                egui::pos2(rect.left() + gutter_w * (i as f32 + 1.0) - 4.0, y),
                egui::Align2::RIGHT_CENTER,
                n.to_string(),
                font.clone(),
                pal.gutter_fg,
            );
        }
    }
    let x = rect.left() + gutter_w * 2.0 + 4.0;
    let text_x = x + char_w * 1.5;
    paint_word_marks(painter, rect, text_x, text, d, char_w);
    painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_CENTER,
        mark,
        font,
        mark_color,
    );
    paint_text(painter, egui::pos2(text_x, y), text, d, pal.text);
}

/// Ringkasan "+a −d" berwarna.
pub fn stat_label(ui: &mut egui::Ui, additions: u64, deletions: u64) {
    let pal = palette(ui.ctx());
    ui.label(
        egui::RichText::new(format!("+{additions}"))
            .color(pal.add_mark)
            .size(11.5),
    );
    ui.label(
        egui::RichText::new(format!("−{deletions}"))
            .color(pal.del_mark)
            .size(11.5),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::diff::parse_patch;
    use std::collections::BTreeSet;

    const PATCH: &str = "diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n@@ -1,4 +1,5 @@\n a\n-b\n-c\n+B\n+C\n+D\n d\n@@ -10,2 +11,1 @@ fn z\n x\n-y\n";

    fn ls(hunk: usize, line: usize) -> LineSel {
        LineSel { hunk, line }
    }

    #[test]
    fn apply_click_plain_shift_toggle() {
        let (a, b, c, d) = (ls(0, 1), ls(0, 2), ls(0, 3), ls(0, 4));
        let order = [a, b, c, d];
        let mut sel = BTreeSet::new();
        let mut anchor = None;
        apply_click(&mut sel, &mut anchor, &order, b, false, false);
        assert_eq!(sel, BTreeSet::from([b]));
        assert_eq!(anchor, Some(b));
        apply_click(&mut sel, &mut anchor, &order, d, true, false);
        assert_eq!(sel, BTreeSet::from([b, c, d]));
        apply_click(&mut sel, &mut anchor, &order, c, false, true);
        assert_eq!(sel, BTreeSet::from([b, d]));
        // Shift ke atas dari anchor juga mengambil rentangnya.
        apply_click(&mut sel, &mut anchor, &order, a, true, false);
        assert_eq!(sel, BTreeSet::from([a, b, c]));
    }

    #[test]
    fn ranges_follow_tab_expansion() {
        assert_eq!(display_columns("\tab", 1..3), 4..6);
        assert_eq!(display_columns("a\tb", 2..3), 5..6);
    }

    #[test]
    fn utf8_columns() {
        assert_eq!(display_columns("é x", 3..4), 2..3);
        // Byte di tengah karakter dibulatkan ke batas sebelumnya.
        assert_eq!(display_columns("é x", 1..2), 0..1);
    }

    #[test]
    fn long_lines_skip_decor() {
        assert!(decor_allowed(&"a".repeat(MAX_DECOR_LINE_BYTES)));
        assert!(!decor_allowed(&"a".repeat(2_001)));
    }

    #[test]
    fn unified_pairs_removed_with_added() {
        let rows = parse_patch(PATCH);
        let lines = unified_lines(&rows);
        let p = unified_partners(&lines);
        // Hunk 0: a, -b, -c, +B, +C, +D, d → -b↔+B, -c↔+C, +D tanpa pasangan.
        let idx = |want: &str| {
            lines
                .iter()
                .position(|l| match l {
                    Line::Removed(_, t, _) | Line::Added(_, t, _) => *t == want,
                    _ => false,
                })
                .expect("baris")
        };
        assert_eq!(p[idx("b")], Some(idx("B")));
        assert_eq!(p[idx("C")], Some(idx("c")));
        assert_eq!(p[idx("D")], None);
    }

    #[test]
    fn unified_row_refs_match_unified_lines() {
        let rows = parse_patch(PATCH);
        let refs = unified_row_refs(&rows);
        assert_eq!(refs.len(), unified_lines(&rows).len());
        for (line, (row, side)) in unified_lines(&rows).iter().zip(&refs) {
            let r = &rows[*row];
            match line {
                Line::Hunk(..) => assert!(side.is_none()),
                Line::Removed(n, _, _) => {
                    assert_eq!(*side, Some(DiffSide::Left));
                    assert_eq!(*n, r.left_num);
                }
                Line::Added(n, _, _) => {
                    assert_eq!(*side, Some(DiffSide::Right));
                    assert_eq!(*n, r.right_num);
                }
                Line::Context(_, n, _) => {
                    assert_eq!(*side, Some(DiffSide::Right));
                    assert_eq!(*n, r.right_num);
                }
            }
        }
    }

    #[test]
    fn selectable_order_skips_context_and_headers() {
        let rows = parse_patch(PATCH);
        assert_eq!(
            selectable_order(&rows, false),
            vec![ls(0, 1), ls(0, 2), ls(0, 3), ls(0, 4), ls(0, 5), ls(1, 1)]
        );
        assert_eq!(
            selectable_order(&rows, true),
            vec![ls(0, 1), ls(0, 3), ls(0, 2), ls(0, 4), ls(0, 5), ls(1, 1)]
        );
    }
}
