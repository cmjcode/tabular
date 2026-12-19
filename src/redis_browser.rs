use std::collections::HashMap;

use eframe::egui;

use crate::models::structs::{RedisBrowserState, RedisBrowserTypeFilter};
use crate::redis_ops::RedisEdit;
use crate::window_egui::style::{self, tokens};

#[derive(Clone, Debug)]
pub enum RedisBrowserAction {
    Refresh,
    SelectKeyspace {
        database_name: String,
    },
    SelectKey {
        key_name: String,
        key_type: String,
    },
    SearchServer {
        search_text: String,
    },
    /// Terapkan perubahan berurutan (satu perubahan baris bisa dua command,
    /// mis. ganti nama field hash = HSET baru lalu HDEL lama). Dinilai
    /// Safety mode lebih dulu; Confirm/destruktif membuka dialog.
    Edit(Vec<RedisEdit>),
    /// Perubahan yang sudah dikonfirmasi user di dialog.
    ConfirmEdit(Vec<RedisEdit>),
    /// Muat halaman nilai berikutnya.
    LoadMore {
        key: String,
    },
    /// Buka Pub/Sub Monitor untuk koneksi ini.
    OpenPubSub,
}

/// Teks hover kontrol edit yang nonaktif di koneksi read-only.
pub const READ_ONLY_HINT: &str = "Read-only connection";

/// Batas `GETRANGE` preview string; nilai yang lebih panjang tidak diedit
/// dari browser (isi editor tidak lengkap).
const STRING_PREVIEW_BYTES: u64 = 65_536;

/// Kontrol edit aktif: koneksi tidak read-only, preview dengan halaman
/// sudah dimuat, dan tidak ada perubahan yang sedang dikirim.
pub fn can_edit(state: &RedisBrowserState) -> bool {
    !state.read_only
        && !state.preview_loading
        && !state.edit_in_flight
        && state.preview.as_ref().is_some_and(|p| p.page.is_some())
}

/// Kolom yang bisa diisi saat edit/tambah baris per tipe key.
fn editable_columns(key_type: &str) -> usize {
    match key_type.to_ascii_lowercase().as_str() {
        "hash" | "zset" | "sorted_set" => 2,
        "list" | "set" | "string" => 1,
        // Stream: field dan nilai satu pasangan untuk XADD.
        "stream" => 2,
        _ => 0,
    }
}

/// Perubahan satu baris halaman menjadi command. `before`/`after` mengikuti
/// kolom halaman (`Field, Value`; `Index, Value`; `Member`; `Member, Score`).
/// Hasil kosong = tidak ada perubahan atau isian tidak valid (skor bukan angka).
pub fn edits_for_row_change(
    key_type: &str,
    key: &str,
    before: &[String],
    after: &[String],
) -> Vec<RedisEdit> {
    if before == after {
        return Vec::new();
    }
    let key = key.to_string();
    let at = |row: &[String], i: usize| row.get(i).cloned().unwrap_or_default();
    match key_type.to_ascii_lowercase().as_str() {
        "string" => vec![RedisEdit::SetString {
            key,
            value: at(after, 0),
            keep_ttl: true,
        }],
        "hash" => {
            let (old_field, field, value) = (at(before, 0), at(after, 0), at(after, 1));
            if old_field == field {
                vec![RedisEdit::HashSet { key, field, value }]
            } else {
                vec![
                    RedisEdit::HashSet {
                        key: key.clone(),
                        field,
                        value,
                    },
                    RedisEdit::HashDelete {
                        key,
                        field: old_field,
                    },
                ]
            }
        }
        "list" => match at(before, 0).parse::<i64>() {
            Ok(index) => vec![RedisEdit::ListSet {
                key,
                index,
                value: at(after, 1),
            }],
            Err(_) => Vec::new(),
        },
        "set" => {
            let (old, member) = (at(before, 0), at(after, 0));
            vec![
                RedisEdit::SetAdd {
                    key: key.clone(),
                    member,
                },
                RedisEdit::SetRemove { key, member: old },
            ]
        }
        "zset" | "sorted_set" => {
            let Ok(score) = at(after, 1).trim().parse::<f64>() else {
                return Vec::new();
            };
            let (old, member) = (at(before, 0), at(after, 0));
            if old == member {
                vec![RedisEdit::ZAdd { key, member, score }]
            } else {
                vec![
                    RedisEdit::ZAdd {
                        key: key.clone(),
                        member,
                        score,
                    },
                    RedisEdit::ZRemove { key, member: old },
                ]
            }
        }
        _ => Vec::new(),
    }
}

/// Hapus satu baris halaman.
pub fn edit_for_row_remove(key_type: &str, key: &str, row: &[String]) -> Option<RedisEdit> {
    let key = key.to_string();
    let first = row.first().cloned()?;
    match key_type.to_ascii_lowercase().as_str() {
        "hash" => Some(RedisEdit::HashDelete { key, field: first }),
        // LREM count 1: kemunculan pertama dari nilai itu.
        "list" => Some(RedisEdit::ListRemove {
            key,
            value: row.get(1).cloned().unwrap_or_default(),
            count: 1,
        }),
        "set" => Some(RedisEdit::SetRemove { key, member: first }),
        "zset" | "sorted_set" => Some(RedisEdit::ZRemove { key, member: first }),
        "stream" => Some(RedisEdit::StreamDelete { key, id: first }),
        _ => None,
    }
}

/// Tambah satu baris dari isian (`new_row`). `None` bila isian tidak valid.
pub fn edit_for_row_add(key_type: &str, key: &str, input: &[String]) -> Option<RedisEdit> {
    let key = key.to_string();
    let at = |i: usize| input.get(i).cloned().unwrap_or_default();
    match key_type.to_ascii_lowercase().as_str() {
        "hash" if !at(0).is_empty() => Some(RedisEdit::HashSet {
            key,
            field: at(0),
            value: at(1),
        }),
        "list" => Some(RedisEdit::ListPush {
            key,
            value: at(0),
            left: false,
        }),
        "set" => Some(RedisEdit::SetAdd { key, member: at(0) }),
        "zset" | "sorted_set" => at(1)
            .trim()
            .parse::<f64>()
            .ok()
            .map(|score| RedisEdit::ZAdd {
                key,
                member: at(0),
                score,
            }),
        "stream" if !at(0).is_empty() => Some(RedisEdit::StreamAdd {
            key,
            fields: vec![(at(0), at(1))],
        }),
        _ => None,
    }
}

/// Tombol yang nonaktif (dengan hover "Read-only connection") bila `enabled` false.
fn edit_button(ui: &mut egui::Ui, enabled: bool, read_only: bool, label: String) -> egui::Response {
    let response = ui.add_enabled(enabled, egui::Button::new(label));
    if read_only {
        response.on_disabled_hover_text(READ_ONLY_HINT)
    } else {
        response
    }
}

/// Toolbar key: TTL, Rename, Delete.
fn render_key_toolbar(
    ui: &mut egui::Ui,
    state: &mut RedisBrowserState,
    key: &str,
    action: &mut Option<RedisBrowserAction>,
) {
    use egui_icons::icons;
    let enabled = can_edit(state);
    let read_only = state.read_only;
    ui.horizontal_wrapped(|ui| {
        ui.label("TTL (s)");
        ui.add_enabled(
            enabled,
            egui::TextEdit::singleline(&mut state.ttl_input)
                .desired_width(72.0)
                .hint_text("seconds"),
        );
        let seconds = state
            .ttl_input
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|s| *s > 0);
        if edit_button(
            ui,
            enabled && seconds.is_some(),
            read_only,
            "Apply".to_string(),
        )
        .on_hover_text("Set the time to live (EXPIRE)")
        .clicked()
            && let Some(seconds) = seconds
        {
            *action = Some(RedisBrowserAction::Edit(vec![RedisEdit::Expire {
                key: key.to_string(),
                seconds,
            }]));
        }
        if edit_button(ui, enabled, read_only, "Persist".to_string())
            .on_hover_text("Remove the time to live (PERSIST)")
            .clicked()
        {
            *action = Some(RedisBrowserAction::Edit(vec![RedisEdit::Persist {
                key: key.to_string(),
            }]));
        }
        ui.separator();
        if edit_button(
            ui,
            enabled,
            read_only,
            format!("{} Rename…", icons::ICON_EDIT.codepoint),
        )
        .clicked()
        {
            state.rename_input = Some(key.to_string());
        }
        if edit_button(
            ui,
            enabled,
            read_only,
            format!("{} Delete…", icons::ICON_DELETE.codepoint),
        )
        .clicked()
        {
            *action = Some(RedisBrowserAction::Edit(vec![RedisEdit::Delete {
                key: key.to_string(),
            }]));
        }
    });
    let mut close_rename = false;
    if let Some(new_key) = &mut state.rename_input {
        ui.horizontal(|ui| {
            ui.label("New name");
            ui.add(egui::TextEdit::singleline(new_key).desired_width(240.0));
            let valid = !new_key.is_empty() && new_key != key;
            if ui
                .add_enabled(valid && enabled, egui::Button::new("Rename"))
                .on_hover_text("Renames only when no key with the new name exists (RENAMENX)")
                .clicked()
            {
                *action = Some(RedisBrowserAction::Edit(vec![RedisEdit::Rename {
                    key: key.to_string(),
                    new_key: new_key.clone(),
                }]));
                close_rename = true;
            }
            if ui.add(style::btn_secondary("Cancel")).clicked() {
                close_rename = true;
            }
        });
    }
    if close_rename {
        state.rename_input = None;
    }
}

/// Editor nilai string: teks multi-baris dengan Save/Revert.
fn render_string_editor(
    ui: &mut egui::Ui,
    state: &mut RedisBrowserState,
    key: &str,
    action: &mut Option<RedisBrowserAction>,
) {
    let enabled = can_edit(state);
    let read_only = state.read_only;
    let Some(page) = state.preview.as_ref().and_then(|p| p.page.as_ref()) else {
        return;
    };
    let current = page
        .rows
        .first()
        .and_then(|r| r.first())
        .cloned()
        .unwrap_or_default();
    let too_long = page.total.is_some_and(|n| n > STRING_PREVIEW_BYTES);
    if too_long {
        ui.label(
            egui::RichText::new(
                "Showing the first 64 KiB. Edit longer values from the query editor.",
            )
            .color(style::tone_color(ui.ctx(), style::Tone::Muted)),
        );
    }
    match &mut state.edit_buffer {
        Some(buffer) => {
            ui.add(
                egui::TextEdit::multiline(buffer)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .desired_rows(8),
            );
            let mut done = false;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(enabled && *buffer != current, egui::Button::new("Save"))
                    .clicked()
                {
                    *action = Some(RedisBrowserAction::Edit(vec![RedisEdit::SetString {
                        key: key.to_string(),
                        value: buffer.clone(),
                        keep_ttl: true,
                    }]));
                    done = true;
                }
                if ui.add(style::btn_secondary("Revert")).clicked() {
                    done = true;
                }
            });
            if done {
                state.edit_buffer = None;
            }
        }
        None => {
            ui.add(
                egui::Label::new(egui::RichText::new(&current).family(egui::FontFamily::Monospace))
                    .wrap()
                    .selectable(true),
            );
            ui.add_space(tokens::SPACE_XS);
            if edit_button(
                ui,
                enabled && !too_long,
                read_only,
                "Edit value".to_string(),
            )
            .clicked()
            {
                state.edit_buffer = Some(current);
            }
        }
    }
}

/// Tabel halaman nilai (hash, list, set, zset, stream) dengan edit per baris,
/// hapus baris, tambah baris, dan "Load more".
fn render_page_table(
    ui: &mut egui::Ui,
    state: &mut RedisBrowserState,
    key: &str,
    key_type: &str,
    action: &mut Option<RedisBrowserAction>,
) {
    use egui_icons::icons;
    let enabled = can_edit(state);
    let read_only = state.read_only;
    let Some(page) = state.preview.as_ref().and_then(|p| p.page.clone()) else {
        return;
    };
    let is_stream = key_type.eq_ignore_ascii_case("stream");
    let is_list = key_type.eq_ignore_ascii_case("list");
    let editable = editable_columns(key_type);
    if let Some(total) = page.total {
        ui.label(
            egui::RichText::new(format!("Showing {} of {}", page.rows.len(), total))
                .size(tokens::TEXT_SMALL)
                .color(style::tone_color(ui.ctx(), style::Tone::Muted)),
        );
    }
    let mut start_edit = None;
    let mut finish_edit = false;
    egui::ScrollArea::vertical()
        .id_salt("redis_page_table")
        .max_height((ui.available_height() - 72.0).max(120.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("redis_page_grid")
                .striped(true)
                .num_columns(page.columns.len() + 1)
                .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
                .show(ui, |ui| {
                    for column in &page.columns {
                        ui.label(
                            egui::RichText::new(column)
                                .strong()
                                .size(tokens::TEXT_SMALL),
                        );
                    }
                    ui.label("");
                    ui.end_row();
                    for (i, row) in page.rows.iter().enumerate() {
                        let editing = state.row_edit.as_ref().is_some_and(|(r, _)| *r == i);
                        if editing && let Some((_, cells)) = &mut state.row_edit {
                            for (c, cell) in row.iter().enumerate() {
                                // Indeks list tidak diubah; hanya nilainya.
                                let fixed = is_list && c == 0;
                                if fixed {
                                    ui.label(cell);
                                } else if let Some(value) = cells.get_mut(c) {
                                    ui.add(egui::TextEdit::singleline(value).desired_width(180.0));
                                }
                            }
                            ui.horizontal(|ui| {
                                let edits = edits_for_row_change(key_type, key, row, &cells[..]);
                                if style::ai_icon_button(ui, icons::ICON_CHECK.codepoint, "Save")
                                    .clicked()
                                    && enabled
                                {
                                    if !edits.is_empty() {
                                        *action = Some(RedisBrowserAction::Edit(edits));
                                    }
                                    finish_edit = true;
                                }
                                if style::ai_icon_button(ui, icons::ICON_CLOSE.codepoint, "Cancel")
                                    .clicked()
                                {
                                    finish_edit = true;
                                }
                            });
                        } else {
                            for cell in row {
                                ui.add(
                                    egui::Label::new(crate::redis_browser::elide_middle(cell, 96))
                                        .selectable(true),
                                )
                                .on_hover_text(cell);
                            }
                            ui.horizontal(|ui| {
                                ui.add_enabled_ui(enabled, |ui| {
                                    if !is_stream {
                                        let r = style::ai_icon_button(
                                            ui,
                                            icons::ICON_EDIT.codepoint,
                                            "Edit",
                                        );
                                        let r = if read_only {
                                            r.on_disabled_hover_text(READ_ONLY_HINT)
                                        } else {
                                            r
                                        };
                                        if r.clicked() {
                                            start_edit = Some((i, row.clone()));
                                        }
                                    }
                                    let r = style::ai_icon_button(
                                        ui,
                                        icons::ICON_DELETE.codepoint,
                                        "Remove",
                                    );
                                    let r = if read_only {
                                        r.on_disabled_hover_text(READ_ONLY_HINT)
                                    } else {
                                        r
                                    };
                                    if r.clicked()
                                        && let Some(edit) = edit_for_row_remove(key_type, key, row)
                                    {
                                        *action = Some(RedisBrowserAction::Edit(vec![edit]));
                                    }
                                });
                            });
                        }
                        ui.end_row();
                    }
                });
        });
    if let Some(edit) = start_edit {
        state.row_edit = Some(edit);
    }
    if finish_edit {
        state.row_edit = None;
    }
    if page.cursor.is_some() {
        ui.horizontal(|ui| {
            if state.page_loading {
                ui.spinner();
            }
            if ui
                .add_enabled(!state.page_loading, egui::Button::new("Load more"))
                .clicked()
            {
                *action = Some(RedisBrowserAction::LoadMore {
                    key: key.to_string(),
                });
            }
        });
    }
    if editable > 0 {
        ui.add_space(tokens::SPACE_XS);
        state.new_row.resize(editable, String::new());
        let hints: &[&str] = match key_type.to_ascii_lowercase().as_str() {
            "hash" | "stream" => &["field", "value"],
            "zset" | "sorted_set" => &["member", "score"],
            _ => &["value"],
        };
        ui.horizontal(|ui| {
            for (value, hint) in state.new_row.iter_mut().zip(hints) {
                ui.add_enabled(
                    enabled,
                    egui::TextEdit::singleline(value)
                        .hint_text(*hint)
                        .desired_width(160.0),
                );
            }
            let edit = edit_for_row_add(key_type, key, &state.new_row);
            if edit_button(
                ui,
                enabled && edit.is_some(),
                read_only,
                format!("{} Add", icons::ICON_ADD.codepoint),
            )
            .clicked()
                && let Some(edit) = edit
            {
                *action = Some(RedisBrowserAction::Edit(vec![edit]));
                state.new_row.iter_mut().for_each(String::clear);
            }
        });
    }
}

/// Dialog konfirmasi untuk perubahan yang tertunda.
fn render_pending_confirm(
    ui: &mut egui::Ui,
    state: &mut RedisBrowserState,
) -> Option<RedisBrowserAction> {
    let edits = state.pending_confirm.clone()?;
    let body = state.pending_confirm_reason.clone().unwrap_or_else(|| {
        edits
            .iter()
            .map(|e| crate::redis_ops::render_command(&e.argv()))
            .collect::<Vec<_>>()
            .join("\n")
    });
    let deleting = edits.iter().any(|e| matches!(e, RedisEdit::Delete { .. }));
    let (title, label) = if deleting {
        ("Delete key?", "Delete")
    } else {
        ("Apply change?", "Apply")
    };
    match style::confirm_dialog(ui.ctx(), "redis_edit_confirm", title, &body, label) {
        style::ConfirmChoice::Pending => None,
        style::ConfirmChoice::Confirmed => {
            state.pending_confirm = None;
            state.pending_confirm_reason = None;
            Some(RedisBrowserAction::ConfirmEdit(edits))
        }
        style::ConfirmChoice::Cancelled => {
            state.pending_confirm = None;
            state.pending_confirm_reason = None;
            None
        }
    }
}

fn display_key_type(key_type: &str) -> &str {
    match key_type.to_ascii_lowercase().as_str() {
        "string" => "STRING",
        "hash" => "HASH",
        "list" => "LIST",
        "set" => "SET",
        "zset" | "sorted_set" => "ZSET",
        "stream" => "STREAM",
        _ => "OTHER",
    }
}

pub(crate) fn elide_middle(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    if max_chars <= 3 {
        return "...".to_string();
    }

    let lead = (max_chars - 3) / 2;
    let tail = max_chars - 3 - lead;
    let prefix: String = text.chars().take(lead).collect();
    let suffix: String = text
        .chars()
        .rev()
        .take(tail)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{}...{}", prefix, suffix)
}

fn filtered_key_indices(state: &RedisBrowserState) -> Vec<usize> {
    let query = crate::search_match::SearchQuery::new(&state.filter_text);
    state
        .keys
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            state.type_filter.matches_type(&entry.key_type)
                && query.matches_any([entry.key_name.as_str(), entry.key_type.as_str()])
        })
        .map(|(index, _)| index)
        .collect()
}

/// Apakah ada key lokal yang mengandung filter secara persis. Dipakai untuk
/// memutuskan pencarian ke server (SCAN MATCH), yang hanya mengenal pola.
fn has_exact_local_match(state: &RedisBrowserState) -> bool {
    let needle = state.filter_text.trim().to_ascii_lowercase();
    state.keys.iter().any(|entry| {
        state.type_filter.matches_type(&entry.key_type)
            && (entry.key_name.to_ascii_lowercase().contains(&needle)
                || entry.key_type.to_ascii_lowercase().contains(&needle))
    })
}

fn render_json_preview(ui: &mut egui::Ui, json_text: &str) {
    let dark = ui.visuals().dark_mode;
    let available_size = ui.available_size();
    let line_count = json_text.lines().count().max(1);
    let gutter_width = ((line_count as f32).log10().floor() as usize + 1) as f32 * 8.0 + 20.0;
    let mut cache: HashMap<u64, egui::text::LayoutJob> = HashMap::new();

    let frame_fill = if dark {
        egui::Color32::from_rgb(18, 10, 10)
    } else {
        egui::Color32::from_rgb(255, 246, 246)
    };
    let gutter_fill = if dark {
        egui::Color32::from_rgb(28, 14, 14)
    } else {
        egui::Color32::from_rgb(252, 236, 236)
    };
    let gutter_text = if dark {
        egui::Color32::from_rgb(180, 120, 120)
    } else {
        egui::Color32::from_rgb(150, 96, 96)
    };

    let mut job = crate::syntax_ts::highlight_text_cached(
        json_text,
        crate::syntax_ts::LanguageKind::Redis,
        dark,
        &mut cache,
    );
    // Highlighter tidak menyetel font; samakan dengan gutter (monospace 12pt).
    crate::syntax_ts::apply_font(&mut job, &egui::FontId::monospace(12.0));
    job.wrap.max_width = f32::INFINITY;

    egui::Frame::new()
        .fill(frame_fill)
        .stroke(egui::Stroke::NONE)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(0))
        .show(ui, |ui| {
            ui.set_min_size(available_size);
            egui::ScrollArea::both()
                .id_salt("redis_json_preview_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        egui::Frame::new()
                            .fill(gutter_fill)
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(gutter_width);
                                ui.vertical(|ui| {
                                    for line_number in 1..=line_count {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{:>width$}",
                                                line_number,
                                                width = line_count.to_string().len()
                                            ))
                                            .family(egui::FontFamily::Monospace)
                                            .size(12.0)
                                            .color(gutter_text),
                                        );
                                    }
                                });
                            });

                        ui.add_space(8.0);
                        ui.label(job.clone());
                    });
                });
        });
}

pub fn render_redis_browser(
    ui: &mut egui::Ui,
    state: &mut RedisBrowserState,
) -> Option<RedisBrowserAction> {
    let mut action = None;
    ui.style_mut().visuals.selection.bg_fill = crate::window_egui::style::theme_accent(ui.ctx());
    ui.style_mut().visuals.selection.stroke.color = egui::Color32::TRANSPARENT;

    let filtered = filtered_key_indices(state);
    let trimmed_filter = state.filter_text.trim().to_string();
    if trimmed_filter.is_empty() {
        state.last_remote_search = None;
        state.remote_search_in_progress = false;
    } else if !has_exact_local_match(state)
        && !state.remote_search_in_progress
        && state.last_remote_search.as_deref() != Some(trimmed_filter.as_str())
    {
        state.remote_search_in_progress = true;
        action = Some(RedisBrowserAction::SearchServer {
            search_text: trimmed_filter.clone(),
        });
    }

    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Total: {}", state.keys.len())).strong());
            if !state.available_keyspaces.is_empty() {
                ui.separator();
                let mut selected_keyspace = state.keyspace_label.clone();
                egui::ComboBox::from_id_salt("redis_browser_keyspace")
                    .selected_text(selected_keyspace.clone())
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for keyspace in &state.available_keyspaces {
                            ui.selectable_value(&mut selected_keyspace, keyspace.clone(), keyspace);
                        }
                    });
                if selected_keyspace != state.keyspace_label {
                    action = Some(RedisBrowserAction::SelectKeyspace {
                        database_name: selected_keyspace,
                    });
                }
            }
            if !state.status_text.is_empty() {
                ui.separator();
                ui.label(state.status_text.clone());
            }
            if state.remote_search_in_progress {
                ui.separator();
                ui.label("Searching Redis server...");
            }
            ui.separator();
            ui.label(format!("Visible: {}", filtered.len()));
            ui.separator();
            if ui
                .checkbox(&mut state.auto_refresh_enabled, "Auto Refresh")
                .changed()
            {
                state.auto_refresh_last_run = None;
            }
            let mut selected_interval = state.auto_refresh_interval_seconds.max(1);
            egui::ComboBox::from_id_salt("redis_browser_auto_refresh_interval")
                .selected_text(format!("{}s", selected_interval))
                .width(72.0)
                .show_ui(ui, |ui| {
                    for seconds in [1_u32, 2, 5, 10, 15, 30, 60, 120, 300] {
                        ui.selectable_value(
                            &mut selected_interval,
                            seconds,
                            format!("{}s", seconds),
                        );
                    }
                });
            if selected_interval != state.auto_refresh_interval_seconds.max(1) {
                state.auto_refresh_interval_seconds = selected_interval;
                state.auto_refresh_last_run = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    action = Some(RedisBrowserAction::Refresh);
                }
                if ui
                    .button("Pub/Sub")
                    .on_hover_text("Open the Pub/Sub monitor for this connection")
                    .clicked()
                {
                    action = Some(RedisBrowserAction::OpenPubSub);
                }
            });
        });

        ui.add_space(4.0);

        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("redis_browser_type_filter")
                .selected_text(state.type_filter.label())
                .width(160.0)
                .show_ui(ui, |ui| {
                    for filter in [
                        RedisBrowserTypeFilter::All,
                        RedisBrowserTypeFilter::String,
                        RedisBrowserTypeFilter::Hash,
                        RedisBrowserTypeFilter::List,
                        RedisBrowserTypeFilter::Set,
                        RedisBrowserTypeFilter::SortedSet,
                        RedisBrowserTypeFilter::Stream,
                        RedisBrowserTypeFilter::Other,
                    ] {
                        ui.selectable_value(&mut state.type_filter, filter.clone(), filter.label());
                    }
                });

            crate::window_egui::style::render_search_field(
                ui,
                &mut state.filter_text,
                "Filter by key name or pattern",
                f32::INFINITY,
            );
        });

        ui.add_space(8.0);

        ui.columns(2, |columns| {
            let (left_slice, right_slice) = columns.split_at_mut(1);
            let left = &mut left_slice[0];
            let right = &mut right_slice[0];

            left.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Type").strong().size(11.0));
                    ui.add_space(48.0);
                    ui.label(egui::RichText::new("Key").strong().size(11.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new("Size").strong().size(11.0));
                        ui.add_space(36.0);
                        ui.label(egui::RichText::new("TTL").strong().size(11.0));
                    });
                });
                ui.separator();

                egui::ScrollArea::vertical()
                    .id_salt("redis_browser_left")
                    .show(ui, |ui| {
                        for index in filtered {
                            let entry = &state.keys[index];
                            let is_selected =
                                state.selected_key.as_deref() == Some(&entry.key_name);
                            let dark = ui.visuals().dark_mode;
                            let fill = if is_selected {
                                if dark {
                                    egui::Color32::from_rgb(70, 70, 70)
                                } else {
                                    egui::Color32::from_rgb(200, 200, 200)
                                }
                            } else {
                                egui::Color32::TRANSPARENT
                            };

                            egui::Frame::new()
                                .fill(fill)
                                .corner_radius(egui::CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let badge =
                                            egui::RichText::new(display_key_type(&entry.key_type))
                                                .size(10.0)
                                                .color(egui::Color32::WHITE)
                                                .background_color(
                                                    crate::window_egui::style::theme_accent(
                                                        ui.ctx(),
                                                    ),
                                                )
                                                .strong();
                                        ui.label(badge);

                                        let display_key = elide_middle(&entry.key_name, 72);
                                        let response = ui.selectable_label(
                                            false,
                                            egui::RichText::new(display_key).size(13.0),
                                        );
                                        let response = response.on_hover_text(&entry.key_name);
                                        if response.clicked() {
                                            action = Some(RedisBrowserAction::SelectKey {
                                                key_name: entry.key_name.clone(),
                                                key_type: entry.key_type.clone(),
                                            });
                                        }

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(entry.size_label.clone());
                                                ui.add_space(24.0);
                                                ui.label(entry.ttl_label.clone());
                                            },
                                        );
                                    });
                                });
                            ui.add_space(2.0);
                        }
                    });
            });

            right.vertical(|ui| {
                if state.preview_loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Loading key…");
                    });
                }
                if let Some(preview) = state.preview.clone() {
                    ui.horizontal(|ui| {
                        let badge = egui::RichText::new(display_key_type(&preview.key_type))
                            .size(10.0)
                            .color(egui::Color32::WHITE)
                            .background_color(crate::window_egui::style::theme_accent(ui.ctx()))
                            .strong();
                        ui.label(badge);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(preview.key_name.clone())
                                    .heading()
                                    .strong(),
                            )
                            .wrap(),
                        )
                        .on_hover_text(&preview.key_name);
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("Keyspace: {}", preview.database_name));
                        ui.separator();
                        ui.label(format!("Length: {}", preview.length_label));
                        ui.separator();
                        ui.label(format!("TTL: {}", preview.ttl_label));
                        ui.separator();
                        ui.label(format!("Size: {}", preview.size_label));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Copy JSON").clicked() {
                                ui.ctx().copy_text(preview.json_text.clone());
                            }
                        });
                    });
                    ui.separator();
                    let key = preview.key_name.clone();
                    let key_type = preview.key_type.to_ascii_lowercase();
                    let mut edit_action = None;
                    render_key_toolbar(ui, state, &key, &mut edit_action);
                    ui.add_space(tokens::SPACE_XS);
                    if preview.page.is_none() {
                        let preview_size = ui.available_size();
                        ui.allocate_ui(preview_size, |ui| {
                            render_json_preview(ui, &preview.json_text);
                        });
                    } else if key_type == "string" {
                        render_string_editor(ui, state, &key, &mut edit_action);
                    } else {
                        render_page_table(ui, state, &key, &key_type, &mut edit_action);
                    }
                    if edit_action.is_some() {
                        action = edit_action;
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label("Select a Redis key to preview its JSON value.");
                    });
                }

                if let Some(error) = &state.last_error {
                    ui.add_space(8.0);
                    ui.colored_label(crate::window_egui::style::theme_danger(ui.ctx()), error);
                }
            });
        });
    });

    if let Some(confirmed) = render_pending_confirm(ui, state) {
        action = Some(confirmed);
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::RedisBrowserPreview;
    use crate::redis_ops::RedisValuePage;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn hash_field_rename_is_set_then_delete() {
        let edits = edits_for_row_change("hash", "h", &s(&["old", "v"]), &s(&["new", "v"]));
        assert_eq!(
            edits,
            vec![
                RedisEdit::HashSet {
                    key: "h".into(),
                    field: "new".into(),
                    value: "v".into()
                },
                RedisEdit::HashDelete {
                    key: "h".into(),
                    field: "old".into()
                },
            ]
        );
        let value_only = edits_for_row_change("hash", "h", &s(&["f", "1"]), &s(&["f", "2"]));
        assert_eq!(
            value_only,
            vec![RedisEdit::HashSet {
                key: "h".into(),
                field: "f".into(),
                value: "2".into()
            }]
        );
        assert!(edits_for_row_change("hash", "h", &s(&["f", "1"]), &s(&["f", "1"])).is_empty());
    }

    #[test]
    fn zset_score_change_is_zadd() {
        let edits = edits_for_row_change("zset", "z", &s(&["m", "1"]), &s(&["m", "2.5"]));
        assert_eq!(
            edits,
            vec![RedisEdit::ZAdd {
                key: "z".into(),
                member: "m".into(),
                score: 2.5
            }]
        );
        // Skor bukan angka: tidak ada perubahan yang dikirim.
        assert!(edits_for_row_change("zset", "z", &s(&["m", "1"]), &s(&["m", "x"])).is_empty());
    }

    #[test]
    fn list_value_change_is_lset_with_index() {
        let edits = edits_for_row_change("list", "l", &s(&["7", "a"]), &s(&["7", "b c"]));
        assert_eq!(
            edits,
            vec![RedisEdit::ListSet {
                key: "l".into(),
                index: 7,
                value: "b c".into()
            }]
        );
        assert_eq!(
            edit_for_row_remove("stream", "s", &s(&["1-0", "{}"])),
            Some(RedisEdit::StreamDelete {
                key: "s".into(),
                id: "1-0".into()
            })
        );
        assert_eq!(edit_for_row_add("zset", "z", &s(&["m", "nope"])), None);
    }

    #[test]
    fn read_only_state_disables_edit_actions() {
        let mut state = RedisBrowserState {
            preview: Some(RedisBrowserPreview {
                key_name: "k".into(),
                key_type: "hash".into(),
                page: Some(RedisValuePage {
                    columns: s(&["Field", "Value"]),
                    rows: vec![s(&["f", "v"])],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(can_edit(&state));
        state.read_only = true;
        assert!(!can_edit(&state));
        state.read_only = false;
        state.edit_in_flight = true;
        assert!(!can_edit(&state));
        state.edit_in_flight = false;
        state.preview.as_mut().unwrap().page = None;
        assert!(!can_edit(&state));
    }
}
