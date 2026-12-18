//! Penampil diff side-by-side / unified untuk tab Git dan Merge Review.
//!
//! Baris digambar langsung dengan painter di dalam `ScrollArea::show_rows`
//! sehingga hanya baris yang terlihat yang diproses; diff ribuan baris tetap
//! ringan. Teks memakai `FontId::monospace` langsung (painter tidak terkena
//! `override_font_id` tema).

use std::collections::BTreeSet;

use eframe::egui;

use super::style;
use crate::git::diff::{DiffRow, RowKind};
use crate::git::patch::LineSel;

const FONT_SIZE: f32 = 12.5;
const GUTTER_CHARS: usize = 5;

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
        painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            cell.mark,
            font.clone(),
            cell.mark_color,
        );
        painter.with_clip_rect(rect).text(
            egui::pos2(x + char_w * 1.5, y),
            egui::Align2::LEFT_CENTER,
            expand_tabs(text),
            font,
            pal.text,
        );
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
}

/// Interaksi pengguna dengan diff, dikumpulkan selama satu frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffViewEvent {
    ShowAll,
    HunkButton {
        hunk: usize,
        button: usize,
    },
    LineClick {
        sel: LineSel,
        shift: bool,
        toggle: bool,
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
    };
    render_diff_with(ui, id_salt, rows, &opts, &mut events);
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
    opts: &DiffViewOpts,
    events: &mut Vec<DiffViewEvent>,
) {
    let side_by_side = opts.side_by_side;
    let pal = palette(ui.ctx());
    let info = style::theme_info(ui.ctx());
    let font = egui::FontId::monospace(FONT_SIZE);
    let (char_w, row_h) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 4.0));
    let gutter_w = char_w * GUTTER_CHARS as f32 + 8.0;
    let lines = if side_by_side {
        Vec::new()
    } else {
        unified_lines(rows)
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
    let shown = opts.limit.map_or(total, |l| l.min(total));
    let hidden = total - shown;
    let selection = opts.selection;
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
    scroll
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
                    if selection.is_some() {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    },
                );
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let painter = ui.painter().clone();
                if side_by_side {
                    let row = &rows[i];
                    paint_side_by_side(&painter, rect, row, &pal, char_w);
                    if row.kind == RowKind::Hunk {
                        hunk_row = Some(header_hunk[i]);
                    } else if row.kind == RowKind::Change && selection.is_some() {
                        let mid = rect.center().x;
                        let l =
                            egui::Rect::from_min_max(rect.min, egui::pos2(mid - 0.5, rect.max.y));
                        let r =
                            egui::Rect::from_min_max(egui::pos2(mid + 0.5, rect.min.y), rect.max);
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
                    paint_unified(&painter, rect, line, &pal, char_w);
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
                if let (Some(hunk), false) = (hunk_row, opts.hunk_buttons.is_empty()) {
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
                            for (b, label) in opts.hunk_buttons.iter().enumerate().rev() {
                                if ui.small_button(*label).clicked() {
                                    events.push(DiffViewEvent::HunkButton { hunk, button: b });
                                }
                            }
                        },
                    );
                }
            }
        });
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
    row: &DiffRow,
    pal: &Palette,
    char_w: f32,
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
    let mid = rect.center().x;
    let l = egui::Rect::from_min_max(rect.min, egui::pos2(mid - 0.5, rect.max.y));
    let r = egui::Rect::from_min_max(egui::pos2(mid + 0.5, rect.min.y), rect.max);
    paint_cell(painter, l, &left, pal, char_w);
    paint_cell(painter, r, &right, pal, char_w);
    painter.vline(mid, rect.y_range(), egui::Stroke::new(1.0, pal.divider));
}

fn paint_unified(
    painter: &egui::Painter,
    rect: egui::Rect,
    line: Line<'_>,
    pal: &Palette,
    char_w: f32,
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
    painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_CENTER,
        mark,
        font.clone(),
        mark_color,
    );
    painter.text(
        egui::pos2(x + char_w * 1.5, y),
        egui::Align2::LEFT_CENTER,
        expand_tabs(text),
        font,
        pal.text,
    );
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
