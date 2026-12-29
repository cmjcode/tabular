//! Multi-cursor editor SQL sebelum `TextEdit` dibangun: menangkap ketikan,
//! tempel, Backspace/Delete, menyalin/memotong semua seleksi, lalu menerapkan
//! edit ke setiap kursor. Dipisah dari `render_advanced_editor`.

use super::*;

/// Masukan yang dicegat dari `TextEdit` untuk semua kursor frame ini.
#[derive(Default)]
pub(super) struct MultiInput {
    pub texts: Vec<String>,
    pub pastes: Vec<String>,
    pub backspace: bool,
    pub delete: bool,
}

/// Cegat ketikan, tempel, Backspace dan Delete bila ada lebih dari satu kursor.
pub(super) fn capture(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) -> MultiInput {
    let mut input = MultiInput::default();
    if !tabular.show_add_view_dialog && tabular.multi_selection.len() > 1 {
        ui.ctx().input_mut(|ri| {
            let mut kept_multi = Vec::with_capacity(ri.events.len());
            for ev in ri.events.drain(..) {
                match ev {
                    egui::Event::Text(text) => {
                        log::debug!("[multi] queue text event '{}'", text.escape_debug());
                        input.texts.push(text);
                    }
                    egui::Event::Paste(text) => {
                        log::debug!("[multi] queue paste event len={}", text.len());
                        input.pastes.push(text);
                    }
                    egui::Event::Key {
                        key: egui::Key::Backspace,
                        pressed: true,
                        modifiers,
                        ..
                    } if !tabular.multi_selection.has_expanded_ranges()
                        && !modifiers.command
                        && !modifiers.ctrl
                        && !modifiers.alt =>
                    {
                        log::debug!("[multi] queue Backspace event");
                        input.backspace = true;
                    }
                    egui::Event::Key {
                        key: egui::Key::Delete,
                        pressed: true,
                        modifiers,
                        ..
                    } if !tabular.multi_selection.has_expanded_ranges()
                        && !modifiers.command
                        && !modifiers.ctrl
                        && !modifiers.alt =>
                    {
                        log::debug!("[multi] queue Delete event");
                        input.delete = true;
                    }
                    other => kept_multi.push(other),
                }
            }
            ri.events = kept_multi;
        });
    }
    input
}

/// Salin (atau potong) teks semua seleksi multi-cursor, atau seleksi tunggal.
pub(super) fn copy_or_cut(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
    cut_requested: bool,
) -> bool {
    let mut multi_edit_pre_applied = false;
    let text_snapshot = tabular.editor.text.clone();
    let text_len = text_snapshot.len();
    let multi_mode = tabular.multi_selection.len() > 1;
    let mut collected_segments: Vec<String> = Vec::new();
    let mut collected_ranges: Vec<(usize, usize)> = Vec::new();
    let mut multi_cut_has_content = false;

    if multi_mode {
        for region in tabular.multi_selection.regions() {
            let raw_start = region.min().min(text_len);
            let raw_end = region.max().min(text_len);
            if let Some((start, end, segment)) =
                slice_on_char_boundaries(&text_snapshot, raw_start, raw_end)
            {
                if cut_requested && start < end {
                    multi_cut_has_content = true;
                }
                collected_ranges.push((start, end));
                collected_segments.push(segment);
            } else {
                collected_ranges.push((raw_start, raw_start));
                collected_segments.push(String::new());
            }
        }
    } else {
        let raw_start = tabular.selection_start.min(text_len);
        let raw_end = tabular.selection_end.min(text_len);
        if raw_start < raw_end {
            if let Some((start, end, segment)) =
                slice_on_char_boundaries(&text_snapshot, raw_start, raw_end)
            {
                collected_ranges.push((start, end));
                collected_segments.push(segment);
            }
        } else if !tabular.selected_text.is_empty() {
            collected_segments.push(tabular.selected_text.clone());
        }
    }

    if !collected_segments.is_empty() {
        let clipboard_payload = if collected_segments.len() == 1 {
            collected_segments[0].clone()
        } else {
            collected_segments.join("\n")
        };
        ui.ctx().copy_text(clipboard_payload);
    }

    if multi_mode {
        if collected_segments.is_empty() {
            tabular.clipboard_multi_segments = None;
        } else {
            tabular.clipboard_multi_segments = Some(collected_segments.clone());
        }
        if !cut_requested && collected_segments.len() == tabular.multi_selection.len() {
            tabular.clipboard_multi_regions = Some(tabular.multi_selection.regions().to_vec());
            tabular.clipboard_multi_version = Some(tabular.multi_selection.version());
        } else {
            tabular.clipboard_multi_regions = None;
            tabular.clipboard_multi_version = None;
        }
    } else {
        tabular.clipboard_multi_segments = None;
        tabular.clipboard_multi_regions = None;
        tabular.clipboard_multi_version = None;
    }

    let mut cut_performed = false;
    if cut_requested {
        if multi_mode && multi_cut_has_content {
            tabular
                .multi_selection
                .apply_replace_selected(&mut tabular.editor.text, "");
            cut_performed = true;
            multi_edit_pre_applied = true;
        } else if !multi_mode && collected_ranges.len() == 1 {
            let (start, end) = collected_ranges[0];
            if end > start {
                tabular.editor.apply_single_replace(start..end, "");
                tabular.cursor_position = start;
                tabular.selection_start = start;
                tabular.selection_end = start;
                tabular.selected_text.clear();
                cut_performed = true;
            }
        }

        if cut_performed {
            tabular.editor.mark_text_modified();
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                let new_owned = tabular.editor.text.clone();
                tabular.editor.set_text(new_owned.clone());
                tab.content = new_owned;
                tab.is_modified = true;
            }

            let id = editor_id;
            if multi_mode {
                if let Some((start, caret)) = tabular.multi_selection.primary_range() {
                    tabular.selection_start = start;
                    tabular.selection_end = caret;
                    tabular.cursor_position = caret;
                } else {
                    let caret = tabular.cursor_position.min(tabular.editor.text.len());
                    tabular.selection_start = caret;
                    tabular.selection_end = caret;
                    tabular.cursor_position = caret;
                }
            } else {
                let caret = tabular.cursor_position.min(tabular.editor.text.len());
                tabular.selection_start = caret;
                tabular.selection_end = caret;
            }
            tabular.selected_text.clear();
            let caret_ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
            crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, caret_ci);
            tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
        }
    }
    multi_edit_pre_applied
}

/// Terapkan masukan yang dicegat ke setiap kursor supaya `TextEdit` frame ini
/// sudah menampilkan hasil akhirnya.
pub(super) fn apply(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
    mut input: MultiInput,
) -> bool {
    let mut multi_edit_pre_applied = false;
    if tabular.multi_selection.len() > 1
        && (!input.texts.is_empty() || !input.pastes.is_empty() || input.backspace || input.delete)
    {
        let mut multi_applied_in_frame = false;
        for text in input.texts.drain(..) {
            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, &text);
            } else {
                tabular
                    .multi_selection
                    .apply_insert_text(&mut tabular.editor.text, &text);
            }
            log::debug!(
                "[multi] applied text '{}' across {} carets",
                text.escape_debug(),
                tabular.multi_selection.len()
            );
            multi_applied_in_frame = true;
        }
        for text in input.pastes.drain(..) {
            let mut handled_segmented_paste = false;
            if tabular.multi_selection.len() > 1
                && let Some(segments) = tabular.clipboard_multi_segments.as_ref()
                && segments.len() == tabular.multi_selection.len()
            {
                let expected: Cow<'_, str> = if segments.len() == 1 {
                    Cow::Borrowed(segments[0].as_str())
                } else {
                    Cow::Owned(segments.join("\n"))
                };
                if expected.as_ref() == text {
                    let had_expanded = tabular.multi_selection.has_expanded_ranges();
                    if had_expanded {
                        tabular
                            .multi_selection
                            .apply_replace_segments(&mut tabular.editor.text, segments);
                    } else {
                        tabular
                            .multi_selection
                            .apply_insert_segments(&mut tabular.editor.text, segments);
                    }
                    log::debug!(
                        "[multi] applied segmented paste segments={} has_expanded={}",
                        segments.len(),
                        had_expanded
                    );
                    multi_applied_in_frame = true;
                    handled_segmented_paste = true;
                }
            }

            if handled_segmented_paste {
                continue;
            }

            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, &text);
            } else {
                tabular
                    .multi_selection
                    .apply_insert_text(&mut tabular.editor.text, &text);
            }
            log::debug!(
                "[multi] applied paste len={} across {} carets (uniform)",
                text.len(),
                tabular.multi_selection.len()
            );
            multi_applied_in_frame = true;
        }
        if input.backspace {
            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, "");
            } else {
                tabular
                    .multi_selection
                    .apply_backspace(&mut tabular.editor.text);
            }
            multi_applied_in_frame = true;
        }
        if input.delete {
            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, "");
            } else {
                tabular
                    .multi_selection
                    .apply_delete_forward(&mut tabular.editor.text);
            }
            multi_applied_in_frame = true;
        }

        if multi_applied_in_frame {
            multi_edit_pre_applied = true;
            if let Some((start, caret)) = tabular.multi_selection.primary_range() {
                tabular.selection_start = start;
                tabular.selection_end = caret;
                tabular.cursor_position = caret;
            } else {
                let caret = tabular.cursor_position.min(tabular.editor.text.len());
                tabular.selection_start = caret;
                tabular.selection_end = caret;
                tabular.cursor_position = caret;
            }
            tabular.selected_text.clear();
            let id = editor_id;
            let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
            crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
            tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                let new_owned = tabular.editor.text.clone();
                tabular.editor.set_text(new_owned.clone());
                tab.content = new_owned;
                tab.is_modified = true;
            } else {
                tabular.editor.mark_text_modified();
            }
            editor_autocomplete::update_autocomplete(tabular);
            ui.ctx().request_repaint();
        }
    }
    multi_edit_pre_applied
}
