//! Jendela perbandingan dua respons HTTP dari riwayat. Diff dihitung di
//! thread latar (`http_response_diff::diff`), jendela hanya merender hasil.

use crate::window_egui::style::WindowFit as _;
use std::sync::Arc;

use eframe::egui;

use super::Tabular;
use super::style::{self, Tone, tokens};
use crate::ai_query_fix::DiffKind;
use crate::http_history::HistoryEntry;
use crate::http_response_diff::{DiffRow, ResponseDiff, fold_unchanged};

/// Jendela diff yang sedang terbuka.
pub(crate) struct DiffWindow {
    /// Waktu respons lama dan baru (label relatif).
    pub older: String,
    pub newer: String,
    pub diff: ResponseDiff,
    pub only_changes: bool,
    /// Baris tampilan (judul bagian + baris diff) untuk nilai `only_changes`
    /// tertentu; dihitung ulang hanya saat toggle berubah.
    rows: Option<(bool, Vec<Item>)>,
}

/// Satu baris di jendela diff.
enum Item {
    Section(&'static str),
    Row(DiffRow),
}

fn build_items(diff: &ResponseDiff, only_changes: bool) -> Vec<Item> {
    let mut items = vec![Item::Section("Headers")];
    items.extend(
        fold_unchanged(&diff.headers, only_changes)
            .into_iter()
            .map(Item::Row),
    );
    items.push(Item::Section("Body"));
    items.extend(
        fold_unchanged(&diff.body, only_changes)
            .into_iter()
            .map(Item::Row),
    );
    items
}

/// Hitung diff di latar lalu buka jendelanya.
pub(crate) fn open(t: &mut Tabular, older: Arc<HistoryEntry>, newer: Arc<HistoryEntry>) {
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                let now = chrono::Utc::now().timestamp_millis();
                DiffWindow {
                    older: crate::http_client::relative_when(older.at_ms, now),
                    newer: crate::http_client::relative_when(newer.at_ms, now),
                    diff: crate::http_response_diff::diff(&older, &newer),
                    only_changes: false,
                    rows: None,
                }
            })
            .await
            .map_err(|e| e.to_string())
        },
        |t, result: Result<DiffWindow, String>| match result {
            Ok(win) => t.http_diff = Some(win),
            Err(e) => t.toasts.error(format!("Could not compare responses: {e}")),
        },
    );
}

/// Perintah "HTTP: Compare Last Two Responses" untuk tab yang difokuskan.
pub(crate) fn compare_last_two(t: &mut Tabular) {
    match super::http_history_jobs::last_two(t) {
        Some((older, newer)) => open(t, older, newer),
        None => t
            .toasts
            .warning("Send this request twice to compare responses"),
    }
}

fn render_item(ui: &mut egui::Ui, item: &Item) {
    let ctx = ui.ctx().clone();
    match item {
        Item::Section(title) => {
            ui.label(egui::RichText::new(*title).strong());
        }
        Item::Row(DiffRow::Line(line)) => {
            let (prefix, color) = match line.kind {
                DiffKind::Removed => ("-", Some(style::tone_color(&ctx, Tone::Danger))),
                DiffKind::Added => ("+", Some(style::tone_color(&ctx, Tone::Success))),
                DiffKind::Same => (" ", None),
            };
            let mut text = egui::RichText::new(format!("{prefix} {}", line.text))
                .family(egui::FontFamily::Monospace)
                .size(tokens::TEXT_SMALL);
            if let Some(c) = color {
                text = text.color(c);
            }
            ui.add(egui::Label::new(text).extend());
        }
        Item::Row(DiffRow::Folded(n)) => {
            ui.label(
                egui::RichText::new(match n {
                    1 => "… 1 unchanged line".to_string(),
                    n => format!("… {n} unchanged lines"),
                })
                .size(tokens::TEXT_SMALL)
                .italics()
                .color(style::tone_color(&ctx, Tone::Muted)),
            );
        }
    }
}

pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    let Some(mut win) = t.http_diff.take() else {
        return;
    };
    let mut open = true;
    egui::Window::new("Compare Responses")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("http_response_diff_window"))
        .default_size([720.0, 480.0])
        .resizable(true)
        .collapsible(false)
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                "Compare Responses",
                &mut header_close,
            );
            if header_close {
                open = false;
            }

            let muted = style::tone_color(ctx, Tone::Muted);
            ui.horizontal(|ui| {
                ui.label(egui_icons::icons::ICON_DIFFERENCE.codepoint);
                ui.label(
                    egui::RichText::new(format!(
                        "{}  {}  {}",
                        win.older,
                        egui_icons::icons::ICON_ARROW_FORWARD.codepoint,
                        win.newer
                    ))
                    .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut win.only_changes, "Show only changes");
                });
            });
            ui.add_space(tokens::SPACE_SM);
            let status_text = match win.diff.status {
                Some((a, b)) => format!("Status: {a} changed to {b}"),
                None => "Status: unchanged".to_string(),
            };
            ui.label(
                egui::RichText::new(status_text)
                    .size(tokens::TEXT_SMALL)
                    .color(if win.diff.status.is_some() {
                        style::tone_color(ctx, Tone::Warning)
                    } else {
                        muted
                    }),
            );
            if win.diff.too_large {
                ui.label(
                    egui::RichText::new(
                        "These responses are too large for a precise diff: every old line is shown as removed and every new line as added.",
                    )
                    .size(tokens::TEXT_SMALL)
                    .color(style::tone_color(ctx, Tone::Warning)),
                );
            }
            if win.diff.lines_shortened {
                ui.label(
                    egui::RichText::new(format!(
                        "Lines longer than {} characters are shortened.",
                        crate::http_response_diff::MAX_LINE_CHARS
                    ))
                    .size(tokens::TEXT_SMALL)
                    .color(muted),
                );
            }
            if win.diff.identical {
                ui.add_space(tokens::SPACE_MD);
                style::empty_state(
                    ui,
                    egui_icons::icons::ICON_DIFFERENCE.codepoint,
                    "The responses are identical",
                    "Status, headers and body match (JSON key order is ignored).",
                );
                return;
            }
            if win
                .rows
                .as_ref()
                .is_none_or(|(o, _)| *o != win.only_changes)
            {
                win.rows = Some((win.only_changes, build_items(&win.diff, win.only_changes)));
            }
            let Some((_, items)) = &win.rows else {
                return;
            };
            let row_height = ui.text_style_height(&egui::TextStyle::Body) + tokens::SPACE_2XS;
            ui.add_space(tokens::SPACE_SM);
            // Hanya baris yang terlihat yang dirender (body bisa ribuan baris).
            egui::ScrollArea::both()
                .id_salt("http_response_diff_scroll")
                .auto_shrink([false; 2])
                .show_rows(ui, row_height, items.len(), |ui, range| {
                    for item in &items[range] {
                        render_item(ui, item);
                    }
                });
        });
    if open {
        t.http_diff = Some(win);
    }
}
