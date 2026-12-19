//! Lipatan dan bookmark di editor SQL: format "baris kempis" untuk layouter,
//! chevron dan bookmark di gutter, badge di ujung baris pertama lipatan, dan
//! buka-otomatis saat kursor masuk ke region terlipat. Logika murni ada di
//! `crate::editor_folding` dan `crate::editor_bookmarks`.

use std::ops::Range;

use eframe::egui;

use super::Tabular;
use super::style::tokens;

/// Lebar kolom chevron lipat di sisi kanan gutter.
pub(crate) const FOLD_COLUMN: f32 = 14.0;
/// Lebar kolom bookmark di kanan penanda diagnostik.
pub(crate) const BOOKMARK_COLUMN: f32 = 12.0;
/// X kolom bookmark dari tepi kiri gutter (penanda diagnostik di +7).
const BOOKMARK_X: f32 = 19.0;

/// Aksi dari gutter/badge yang diterapkan setelah render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FoldClick {
    Toggle(usize),
    ToggleBookmark(usize),
}

/// Ubah section `job` pada byte range tersembunyi menjadi baris tanpa tinggi:
/// `line_height` 0, font sangat kecil, warna transparan. Teks tidak berubah.
/// Rentang di luar `job.text` atau tidak di batas karakter (teks berubah sejak
/// rentang dihitung) dilewati: epaint memotong teks per section dan akan panic.
pub(crate) fn collapse_job(job: &mut egui::text::LayoutJob, hidden: &[Range<usize>]) {
    let valid: Vec<Range<usize>> = hidden
        .iter()
        .filter(|r| crate::editor_folding::valid_byte_range(&job.text, r))
        .cloned()
        .collect();
    if valid.is_empty() {
        return;
    }
    let hidden = &valid;
    let mut out: Vec<egui::text::LayoutSection> = Vec::with_capacity(job.sections.len() + 4);
    for section in job.sections.drain(..) {
        let mut cursor = section.byte_range.start.0;
        let end = section.byte_range.end.0;
        for h in hidden {
            if h.end <= cursor || h.start >= end {
                continue;
            }
            let a = h.start.max(cursor);
            let b = h.end.min(end);
            if a > cursor {
                out.push(egui::text::LayoutSection {
                    leading_space: if cursor == section.byte_range.start.0 {
                        section.leading_space
                    } else {
                        0.0
                    },
                    byte_range: bi(cursor)..bi(a),
                    format: section.format.clone(),
                });
            }
            out.push(egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: bi(a)..bi(b),
                format: collapsed_format(&section.format),
            });
            cursor = b;
        }
        if cursor < end {
            out.push(egui::text::LayoutSection {
                leading_space: if cursor == section.byte_range.start.0 {
                    section.leading_space
                } else {
                    0.0
                },
                byte_range: bi(cursor)..bi(end),
                format: section.format,
            });
        }
    }
    job.sections = out;
}

fn bi(i: usize) -> egui::text::ByteIndex {
    egui::text::ByteIndex(i)
}

fn collapsed_format(base: &egui::TextFormat) -> egui::TextFormat {
    egui::TextFormat {
        font_id: egui::FontId::new(0.1, base.font_id.family.clone()),
        color: egui::Color32::TRANSPARENT,
        background: egui::Color32::TRANSPARENT,
        line_height: Some(0.0),
        ..base.clone()
    }
}

/// Baris (0-based) tiap row galley: row ke-i milik baris `lines[i]`, dan
/// `starts[i]` true bila row itu row pertama barisnya.
fn row_lines(galley: &egui::Galley) -> Vec<(usize, bool)> {
    let mut line = 0usize;
    let mut first = true;
    galley
        .rows
        .iter()
        .map(|row| {
            let item = (line, first);
            if row.ends_with_newline {
                line += 1;
                first = true;
            } else {
                first = false;
            }
            item
        })
        .collect()
}

/// Gambar chevron lipat, bookmark, dan badge lipatan. Mengembalikan klik
/// yang harus diterapkan pemanggil.
pub(crate) fn paint(
    tabular: &Tabular,
    ui: &egui::Ui,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    clip: egui::Rect,
    gutter: Option<egui::Rect>,
) -> Option<FoldClick> {
    let folds = &tabular.editor_folds;
    let bookmarks = &tabular.editor_bookmarks;
    if folds.regions().is_empty() && bookmarks.is_empty() {
        return None;
    }
    let mut click = None;
    let painter = ui.painter().with_clip_rect(clip);
    let weak = ui.visuals().weak_text_color();
    let accent = ui.visuals().selection.bg_fill;
    let gutter_hovered = gutter.is_some_and(|g| ui.rect_contains_pointer(g));
    // Dari awal baris yang di-cache `FoldState::refresh`; kosong tanpa lipatan.
    let hidden_bytes = folds.hidden_bytes(&tabular.editor.text);

    for (row_idx, (line, first)) in row_lines(galley).into_iter().enumerate() {
        if !first {
            continue;
        }
        let Some(row) = galley.rows.get(row_idx) else {
            break;
        };
        let rect = row.rect().translate(galley_pos.to_vec2());
        if rect.height() < 1.0 {
            continue; // baris di dalam lipatan
        }
        if rect.top() > clip.bottom() + 20.0 {
            break;
        }
        if rect.bottom() < clip.top() {
            continue;
        }
        let folded = folds.is_folded(line);

        if let Some(g) = gutter {
            let gpainter = ui.painter().with_clip_rect(g);
            // Bookmark: klik slot untuk memasang/melepas.
            let mark_center = egui::pos2(g.left() + BOOKMARK_X, rect.center().y);
            let mark_hit = egui::Rect::from_center_size(
                mark_center,
                egui::vec2(BOOKMARK_COLUMN, rect.height()),
            );
            let marked = bookmarks.contains(&line);
            let mark_resp = ui.interact(
                mark_hit,
                ui.id().with(("bookmark_gutter", line)),
                egui::Sense::click(),
            );
            if marked || mark_resp.hovered() {
                gpainter.text(
                    mark_center,
                    egui::Align2::CENTER_CENTER,
                    egui_icons::icons::ICON_BOOKMARK.codepoint,
                    egui::FontId::proportional(tokens::TEXT_CAPTION),
                    if marked { accent } else { weak },
                );
            }
            if mark_resp.clicked() {
                click = Some(FoldClick::ToggleBookmark(line));
            }

            if folds.region_at(line).is_some() {
                let center = egui::pos2(g.right() - FOLD_COLUMN / 2.0, rect.center().y);
                let hit =
                    egui::Rect::from_center_size(center, egui::vec2(FOLD_COLUMN, rect.height()));
                let resp = ui.interact(
                    hit,
                    egui::Id::new(("fold_gutter", line)),
                    egui::Sense::click(),
                );
                if folded || gutter_hovered {
                    let icon = if folded {
                        egui_icons::icons::ICON_CHEVRON_RIGHT.codepoint
                    } else {
                        egui_icons::icons::ICON_EXPAND_MORE.codepoint
                    };
                    gpainter.text(
                        center,
                        egui::Align2::CENTER_CENTER,
                        icon,
                        egui::FontId::proportional(tokens::TEXT_TITLE),
                        if resp.hovered() { accent } else { weak },
                    );
                }
                if resp.clicked() {
                    click = Some(FoldClick::Toggle(line));
                }
            }
        }

        if folded && let Some(region) = folds.region_at(line) {
            // Badge "…" di ujung baris pertama lipatan; klik = buka.
            let badge = egui::Rect::from_min_size(
                egui::pos2(rect.right() + tokens::SPACE_SM, rect.top() + 1.0),
                egui::vec2(
                    tokens::SPACE_XL + tokens::SPACE_MD,
                    (rect.height() - 2.0).max(8.0),
                ),
            );
            let resp = ui.interact(
                badge,
                egui::Id::new(("fold_badge", line)),
                egui::Sense::click(),
            );
            let fill = if resp.hovered() {
                ui.visuals().widgets.hovered.bg_fill
            } else {
                ui.visuals().widgets.inactive.bg_fill
            };
            painter.rect_filled(badge, tokens::RADIUS_SM, fill);
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                egui_icons::icons::ICON_MORE_HORIZ.codepoint,
                egui::FontId::proportional(tokens::TEXT_SMALL),
                weak,
            );
            // Diagnostik di baris tersembunyi pindah ke titik di badge.
            if let Some(color) =
                hidden_diagnostic_color(tabular, ui.ctx(), &hidden_bytes, line, region.end_line)
            {
                painter.circle_filled(
                    egui::pos2(badge.right() + tokens::SPACE_XS, badge.center().y),
                    3.0,
                    color,
                );
            }
            let resp = resp.on_hover_text(format!(
                "{} folded lines. Click to unfold.",
                region.end_line - region.start_line
            ));
            if resp.clicked() {
                click = Some(FoldClick::Toggle(line));
            }
        }
    }
    click
}

/// Warna diagnostik terparah yang span-nya berada di baris tersembunyi
/// milik lipatan `start..=end`.
fn hidden_diagnostic_color(
    tabular: &Tabular,
    ctx: &egui::Context,
    hidden: &[Range<usize>],
    start: usize,
    end: usize,
) -> Option<egui::Color32> {
    use crate::query_tools::LintSeverity;
    let text = &tabular.editor.text;
    let worst = tabular
        .diagnostics
        .items
        .iter()
        .filter_map(|m| m.span.as_ref().map(|s| (m, s.start)))
        .filter(|(_, b)| hidden.iter().any(|h| h.contains(b)))
        .filter(|(_, b)| {
            let l = crate::editor_folding::line_for_byte(text, *b);
            l > start && l <= end
        })
        .map(|(m, _)| match m.severity {
            LintSeverity::Error => 2,
            LintSeverity::Warning => 1,
            LintSeverity::Info => 0,
        })
        .max()?;
    Some(match worst {
        2 => super::style::theme_danger(ctx),
        1 => super::style::theme_warning(ctx),
        _ => super::style::theme_info(ctx),
    })
}

/// Baris kursor (0-based) dari index karakter egui.
pub(crate) fn line_for_char(text: &str, char_index: usize) -> usize {
    let byte = text
        .char_indices()
        .nth(char_index)
        .map(|(b, _)| b)
        .unwrap_or(text.len());
    crate::editor_folding::line_for_byte(text, byte)
}

/// Bila kursor berada di baris tersembunyi, buka lipatan yang menutupinya.
pub(crate) fn unfold_at_cursor(tabular: &mut Tabular, char_index: usize, ctx: &egui::Context) {
    if tabular.editor_folds.folded.is_empty() {
        return;
    }
    let line = line_for_char(&tabular.editor.text, char_index);
    if tabular.editor_folds.is_hidden(line) && tabular.editor_folds.unfold_containing(line) {
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn collapse_job_splits_sections_at_hidden_ranges() {
        let mut job = egui::text::LayoutJob::default();
        job.append("a\nbb\ncc\nd", 0.0, egui::TextFormat::default());
        collapse_job(&mut job, &[2..8]);
        let ranges: Vec<_> = job
            .sections
            .iter()
            .map(|s| s.byte_range.start.0..s.byte_range.end.0)
            .collect();
        assert_eq!(ranges, vec![0..2, 2..8, 8..9]);
        assert_eq!(job.sections[1].format.line_height, Some(0.0));
        assert_eq!(job.sections[0].format.line_height, None);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn collapse_job_skips_ranges_inside_a_char() {
        let mut job = egui::text::LayoutJob::default();
        // "é" = byte 1..3: byte 2 bukan batas karakter.
        job.append("a\u{e9}\nb", 0.0, egui::TextFormat::default());
        collapse_job(&mut job, &[2..4, 3..99]);
        let ranges: Vec<_> = job
            .sections
            .iter()
            .map(|s| s.byte_range.start.0..s.byte_range.end.0)
            .collect();
        assert_eq!(ranges, vec![0..5]);
        assert_eq!(job.sections[0].format.line_height, None);
    }

    #[test]
    fn line_for_char_counts_multibyte() {
        assert_eq!(line_for_char("é\nb", 2), 1);
        assert_eq!(line_for_char("é\nb", 0), 0);
    }
}
