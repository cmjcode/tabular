//! Penanganan tombol sebelum widget teks dibangun (tanpa pinjaman aktif ke
//! teks editor): tutup kutip otomatis, hapus seleksi, delete maju, Home/End,
//! pindah/duplikat baris. Dipisah dari `render_advanced_editor`; urutan
//! pemanggilan di sana tidak berubah.

use super::*;

/// Tutup kutip otomatis dan overtype untuk ' dan ". Mengembalikan true bila kursor perlu di-scroll ke tampilan.
pub(super) fn auto_close_quotes(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
) -> bool {
    let mut scroll = false;
    if !tabular.show_add_view_dialog && tabular.multi_selection.len() <= 1 {
        // Kutip dan kurung pembuka ditutup otomatis; penutup yang sudah ada
        // di depan kursor di-overtype; dengan seleksi aktif, seleksinya
        // dibungkus ('teks', (teks), [teks], {teks}).
        let typed = ui.input(|i| {
            i.events.iter().find_map(|ev| match ev {
                egui::Event::Text(text)
                    if matches!(
                        text.as_str(),
                        "'" | "\"" | "(" | "[" | "{" | ")" | "]" | "}"
                    ) =>
                {
                    Some(text.clone())
                }
                _ => None,
            })
        });

        if let Some(quote_char) = typed {
            let closer = match quote_char.as_str() {
                "(" => Some(")"),
                "[" => Some("]"),
                "{" => Some("}"),
                "'" => Some("'"),
                "\"" => Some("\""),
                _ => None,
            };
            let text_len = tabular.editor.text.len();
            let safe_cursor = clamp_char_boundary_left(
                &tabular.editor.text,
                tabular.cursor_position.min(text_len),
            );
            let next_char = tabular.editor.text[safe_cursor..].chars().next();
            // Auto-close hanya bila di akhir, sebelum spasi, atau sebelum penutup.
            let should_autoclose = match next_char {
                None => true,
                Some(c) => c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';'),
            };
            let is_overtype = next_char.is_some_and(|c| c.to_string() == quote_char);
            let (sel_a, sel_b) = (
                tabular.selection_start.min(tabular.selection_end),
                tabular.selection_start.max(tabular.selection_end),
            );
            let has_selection = sel_a < sel_b
                && sel_b <= text_len
                && tabular.editor.text.is_char_boundary(sel_a)
                && tabular.editor.text.is_char_boundary(sel_b);

            let mut handled = false;

            if let Some(close) = closer
                && has_selection
            {
                let inner = tabular.editor.text[sel_a..sel_b].to_string();
                let wrapped = format!("{}{}{}", quote_char, inner, close);
                tabular.editor.apply_single_replace(sel_a..sel_b, &wrapped);
                tabular.cursor_position = sel_a + wrapped.len();
                tabular.selection_start = tabular.cursor_position;
                tabular.selection_end = tabular.cursor_position;
                handled = true;
                scroll = true;
            } else if is_overtype {
                // Just move cursor forward
                tabular.cursor_position = safe_cursor + quote_char.len();
                tabular.selection_start = tabular.cursor_position;
                tabular.selection_end = tabular.cursor_position;
                handled = true;
                scroll = true;
                log::debug!("Overtyped '{}'", quote_char);
            } else if let Some(close) = closer
                && should_autoclose
            {
                let pair = format!("{}{}", quote_char, close);
                tabular
                    .editor
                    .apply_single_replace(safe_cursor..safe_cursor, &pair);
                // Move cursor between them
                tabular.cursor_position = safe_cursor + quote_char.len();
                tabular.selection_start = tabular.cursor_position;
                tabular.selection_end = tabular.cursor_position;
                handled = true;
                log::debug!("Auto-closed '{}'", quote_char);
            }

            if handled {
                // Sync egui state
                let id = editor_id;

                // FORCE UPDATE of egui TextEdit state immediately
                // We must update the internal state so TextEdit knows the cursor moved
                if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), id) {
                    let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(ci),
                        )));
                    state.store(ui.ctx(), id);
                } else {
                    // Fallback if state doesn't exist yet (first frame?)
                    let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                    crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
                }

                // Consume the text event so TextEdit doesn't insert another quote
                ui.ctx().input_mut(|ri| {
                    let mut consumed = false;
                    ri.events.retain(|e| {
                        if !consumed {
                            match e {
                                egui::Event::Text(t) if t == &quote_char => {
                                    consumed = true;
                                    return false;
                                }
                                _ => {}
                            }
                        }
                        true
                    });
                });

                // Mark modified
                if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                    tab.content = tabular.editor.text.clone();
                    tab.is_modified = true;
                } else {
                    tabular.editor.mark_text_modified();
                }

                ui.ctx().request_repaint();
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
    }
    scroll
}

/// Delete/Backspace saat ada seleksi: hapus seluruh seleksi, bukan satu karakter. Mengembalikan `(scroll ke kursor, edit multi-kursor sudah diterapkan)`.
pub(super) fn delete_selection(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
) -> (bool, bool) {
    let mut scroll = false;
    let mut multi_applied = false;
    if !tabular.show_add_view_dialog && tabular.spreadsheet_state.editing_cell.is_none() {
        let id = editor_id;
        let mut do_delete_selection = false;
        let mut del_key_consumed = false;
        let mut has_selection = false;

        // Check for key presses first
        let (pressed_bs, pressed_del) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Backspace),
                i.key_pressed(egui::Key::Delete),
            )
        });

        if pressed_bs || pressed_del {
            // Method 1: Check egui state selection (char indices)
            if let Some(rng) =
                crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
                && rng.start != rng.end
            {
                has_selection = true;
                log::debug!(
                    "Selection detected via egui state: {} to {}",
                    rng.start,
                    rng.end
                );
            }

            // Method 2: Fallback to stored selection state (byte indices)
            if !has_selection && tabular.selection_start != tabular.selection_end {
                has_selection = true;
                log::debug!(
                    "Selection detected via stored state: {} to {}",
                    tabular.selection_start,
                    tabular.selection_end
                );
            }

            // Method 3: Check if there's selected text
            if !has_selection && !tabular.selected_text.is_empty() {
                has_selection = true;
                log::debug!(
                    "Selection detected via selected_text: '{}'",
                    tabular.selected_text
                );
            }

            // Only intercept and handle deletion if there's actually a selection
            // If no selection, let egui TextEdit handle normal Delete/Backspace behavior
            if has_selection {
                do_delete_selection = true;
                del_key_consumed = true;
                log::debug!(
                    "Will delete selection on {} key",
                    if pressed_del { "Delete" } else { "Backspace" }
                );

                // Remove the key event so TextEdit doesn't do additional mutation
                ui.ctx().input_mut(|ri| {
                    ri.events.retain(|e| {
                        !matches!(
                            e,
                            egui::Event::Key {
                                key: egui::Key::Backspace,
                                pressed: true,
                                ..
                            }
                        ) && !matches!(
                            e,
                            egui::Event::Key {
                                key: egui::Key::Delete,
                                pressed: true,
                                ..
                            }
                        )
                    });
                });
            } else {
                // No selection - let egui TextEdit handle normal Delete/Backspace
                log::debug!(
                    "No selection detected, letting TextEdit handle {} key normally",
                    if pressed_del { "Delete" } else { "Backspace" }
                );
                // Proactively request a repaint to avoid any visual lag/stale frame (outside locks)
                ui.ctx().request_repaint();
            }
        }

        if do_delete_selection {
            let mut handled_multi_delete = false;
            if tabular.multi_selection.len() > 1 {
                if tabular.multi_selection.has_expanded_ranges() {
                    log::debug!(
                        "[multi] Deleting {} expanded selections via {} key",
                        tabular.multi_selection.len(),
                        if del_key_consumed {
                            "Delete"
                        } else {
                            "Backspace"
                        }
                    );
                    tabular
                        .multi_selection
                        .apply_replace_selected(&mut tabular.editor.text, "");
                } else if pressed_del {
                    log::debug!(
                        "[multi] Forward delete across {} carets",
                        tabular.multi_selection.len()
                    );
                    tabular
                        .multi_selection
                        .apply_delete_forward(&mut tabular.editor.text);
                } else {
                    log::debug!(
                        "[multi] Backspace across {} carets",
                        tabular.multi_selection.len()
                    );
                    tabular
                        .multi_selection
                        .apply_backspace(&mut tabular.editor.text);
                }

                if let Some((start, caret)) = tabular.multi_selection.primary_range() {
                    tabular.selection_start = start;
                    tabular.selection_end = caret;
                    tabular.cursor_position = caret;
                    tabular.pending_cursor_set = Some(caret);
                } else {
                    let caret = tabular.cursor_position.min(tabular.editor.text.len());
                    tabular.selection_start = caret;
                    tabular.selection_end = caret;
                    tabular.cursor_position = caret;
                    tabular.pending_cursor_set = Some(caret);
                }
                tabular.selected_text.clear();
                tabular.selection_force_clear = true;
                let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
                ui.memory_mut(|m| m.request_focus(id));
                tabular.editor_focus_boost_frames = 10;
                scroll = true;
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
                handled_multi_delete = true;
                multi_applied = true;
            } else {
                let mut start_b = 0;
                let mut end_b = 0;

                // Try to get selection range from egui state first
                if let Some(rng) =
                    crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
                    && rng.start != rng.end
                {
                    start_b = to_byte_index(&tabular.editor.text, rng.start);
                    end_b = to_byte_index(&tabular.editor.text, rng.end);
                }

                // Fallback to stored selection
                if start_b == end_b {
                    start_b = tabular.selection_start;
                    end_b = tabular.selection_end;
                }

                if start_b < end_b && end_b <= tabular.editor.text.len() {
                    let selected_text = &tabular.editor.text[start_b..end_b];
                    log::debug!(
                        "Deleting selection from {} to {}: '{}'",
                        start_b,
                        end_b,
                        selected_text
                    );

                    tabular.editor.apply_single_replace(start_b..end_b, "");
                    tabular.cursor_position = start_b;
                    tabular.selection_start = start_b;
                    tabular.selection_end = start_b;
                    tabular.pending_cursor_set = Some(start_b);
                    tabular.selected_text.clear();
                    // Mark for hard selection clear enforcement next frame
                    tabular.selection_force_clear = true;

                    // Sync egui caret to collapsed at start
                    let ci = to_char_index(&tabular.editor.text, start_b);
                    crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);

                    // CRITICAL: Ensure editor maintains focus and cursor stays active for immediate typing
                    ui.memory_mut(|m| m.request_focus(id));
                    scroll = true;

                    // Set focus boost to keep editor focused for several frames
                    tabular.editor_focus_boost_frames = 10;

                    // Mark tab as modified
                    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                        tab.content = tabular.editor.text.clone();
                        tab.is_modified = true;
                    }

                    log::debug!(
                        "Selection deleted successfully, cursor now at {} with focus maintained",
                        start_b
                    );
                    // Log remaining text preview
                    {
                        let s = &tabular.editor.text;
                        let mut end = s.len();
                        for (count, (i, _)) in s.char_indices().enumerate() {
                            if count >= 200 {
                                end = i;
                                break;
                            }
                        }
                        let rem = if end < s.len() {
                            format!("{}… (len={})", s[..end].escape_debug(), s.len())
                        } else {
                            s.escape_debug().to_string()
                        };
                        log::debug!("Remaining text after selection delete: {}", rem);
                    }
                }
            }

            // If we consumed the key, request a repaint so UI reflects the change immediately
            if del_key_consumed && !handled_multi_delete {
                ui.ctx().request_repaint();
                // Double focus request to ensure it sticks
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
    }
    (scroll, multi_applied)
}

/// Delete maju tanpa seleksi: hapus grapheme di kanan kursor (Fn+Delete di macOS).
pub(super) fn forward_delete(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
) {
    {
        let id = editor_id;
        let del_pressed_no_sel = ui.input(|i| i.key_pressed(egui::Key::Delete));
        if del_pressed_no_sel {
            // Determine if there's an active selection via egui state first, otherwise via stored state
            let mut has_selection = false;
            if let Some(rng) =
                crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
            {
                has_selection = rng.start != rng.end;
            } else if tabular.selection_start != tabular.selection_end {
                has_selection = true;
            }
            if !has_selection {
                // No selection: perform forward-delete of the next grapheme cluster
                let pos_b = tabular.cursor_position.min(tabular.editor.text.len());
                if pos_b < tabular.editor.text.len() {
                    use unicode_segmentation::UnicodeSegmentation;
                    let tail = &tabular.editor.text[pos_b..];
                    if let Some((_, first_gr)) = tail.grapheme_indices(true).next() {
                        let end_b = pos_b + first_gr.len();
                        let deleted_dbg = &tabular.editor.text[pos_b..end_b];
                        log::debug!(
                            "Forward Delete (no selection): removing '{}' at [{}..{}]",
                            deleted_dbg.escape_debug(),
                            pos_b,
                            end_b
                        );
                        tabular.editor.apply_single_replace(pos_b..end_b, "");
                        // Caret stays at pos_b
                        tabular.cursor_position = pos_b;
                        tabular.selection_start = pos_b;
                        tabular.selection_end = pos_b;
                        tabular.selected_text.clear();

                        // Sync egui caret to collapsed at pos_b (convert byte -> char)
                        let ci = {
                            let s = &tabular.editor.text;
                            let b = pos_b.min(s.len());
                            s[..b].chars().count()
                        };
                        crate::editor_state_adapter::EditorStateAdapter::set_single(
                            ui.ctx(),
                            id,
                            ci,
                        );

                        // Keep focus and mark modified
                        ui.memory_mut(|m| m.request_focus(id));
                        tabular.editor_focus_boost_frames = 6;
                        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                            tab.content = tabular.editor.text.clone();
                            tab.is_modified = true;
                        } else {
                            tabular.editor.mark_text_modified();
                        }

                        // Consume the Delete key event so TextEdit doesn't also process it
                        let mut consumed_delete_event = false;
                        ui.ctx().input_mut(|ri| {
                            let before = ri.events.len();
                            let mut kept = Vec::with_capacity(before);
                            for ev in ri.events.drain(..) {
                                if !consumed_delete_event
                                    && let egui::Event::Key {
                                        key: egui::Key::Delete,
                                        pressed: true,
                                        ..
                                    } = ev
                                {
                                    consumed_delete_event = true;
                                    continue;
                                }
                                kept.push(ev);
                            }
                            ri.events = kept;
                        });
                        if consumed_delete_event {
                            ui.ctx().request_repaint();
                        }
                        // Log remaining text preview
                        {
                            let s = &tabular.editor.text;
                            let mut end = s.len();
                            for (count, (i, _)) in s.char_indices().enumerate() {
                                if count >= 200 {
                                    end = i;
                                    break;
                                }
                            }
                            let rem = if end < s.len() {
                                format!("{}… (len={})", s[..end].escape_debug(), s.len())
                            } else {
                                s.escape_debug().to_string()
                            };
                            log::debug!("Remaining text after forward delete: {}", rem);
                        }
                    }
                } else if pos_b == tabular.editor.text.len() && pos_b > 0 {
                    // At end-of-text: treat Delete as Backspace (delete previous grapheme to the left)
                    use unicode_segmentation::UnicodeSegmentation;
                    let head = &tabular.editor.text[..pos_b];
                    // Find previous grapheme boundary by scanning the last grapheme in head
                    if let Some((start_off, prev_gr)) = head.grapheme_indices(true).next_back() {
                        let start_b = start_off;
                        let end_b = pos_b;
                        log::debug!(
                            "Delete at end -> backspace: removing '{}' at [{}..{}]",
                            prev_gr.escape_debug(),
                            start_b,
                            end_b
                        );
                        tabular.editor.apply_single_replace(start_b..end_b, "");
                        // Move caret left to start_b
                        tabular.cursor_position = start_b;
                        tabular.selection_start = start_b;
                        tabular.selection_end = start_b;
                        tabular.selected_text.clear();

                        // Sync egui caret to start_b
                        let ci = {
                            let s = &tabular.editor.text;
                            let b = start_b.min(s.len());
                            s[..b].chars().count()
                        };
                        crate::editor_state_adapter::EditorStateAdapter::set_single(
                            ui.ctx(),
                            id,
                            ci,
                        );
                        ui.memory_mut(|m| m.request_focus(id));
                        tabular.editor_focus_boost_frames = 6;
                        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                            tab.content = tabular.editor.text.clone();
                            tab.is_modified = true;
                        } else {
                            tabular.editor.mark_text_modified();
                        }
                        // Consume the Delete event
                        let mut consumed_delete_event = false;
                        ui.ctx().input_mut(|ri| {
                            let mut kept = Vec::with_capacity(ri.events.len());
                            for ev in ri.events.drain(..) {
                                if !consumed_delete_event
                                    && let egui::Event::Key {
                                        key: egui::Key::Delete,
                                        pressed: true,
                                        ..
                                    } = ev
                                {
                                    consumed_delete_event = true;
                                    continue;
                                }
                                kept.push(ev);
                            }
                            ri.events = kept;
                        });
                        if consumed_delete_event {
                            ui.ctx().request_repaint();
                        }
                        // Log remaining text preview
                        {
                            let s = &tabular.editor.text;
                            let mut end = s.len();
                            for (count, (i, _)) in s.char_indices().enumerate() {
                                if count >= 200 {
                                    end = i;
                                    break;
                                }
                            }
                            let rem = if end < s.len() {
                                format!("{}… (len={})", s[..end].escape_debug(), s.len())
                            } else {
                                s.escape_debug().to_string()
                            };
                            log::debug!("Remaining text after delete-at-end/backspace: {}", rem);
                        }
                    }
                }
            }
        }
    }
}

/// Home/End kursor tunggal (dengan Shift: perluas seleksi). Mengembalikan true bila kursor perlu di-scroll ke tampilan.
pub(super) fn single_cursor_home_end(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
    single_nav_home: bool,
    single_nav_end: bool,
    single_nav_home_extend: bool,
    single_nav_end_extend: bool,
) -> bool {
    let mut scroll = false;
    if single_nav_home || single_nav_end || single_nav_home_extend || single_nav_end_extend {
        let id = editor_id;
        let text = &tabular.editor.text;
        let len = text.len();
        let range_opt = crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id);
        let (start_char, end_char, primary_char) = if let Some(r) = range_opt {
            (r.start, r.end, r.primary)
        } else {
            let caret_b = tabular.cursor_position.min(len);
            let caret_ci = to_char_index(text, caret_b);
            (caret_ci, caret_ci, caret_ci)
        };
        let caret_b = to_byte_index(text, primary_char);
        let anchor_char = if start_char == end_char || primary_char == end_char {
            start_char
        } else {
            end_char
        };
        let anchor_b = to_byte_index(text, anchor_char).min(len);
        let (line_start, line_end, _) = line_bounds(text, caret_b);
        let target_b = if single_nav_home || single_nav_home_extend {
            line_start
        } else {
            line_end
        };
        let (new_anchor_b, new_head_b) = if single_nav_home_extend || single_nav_end_extend {
            (anchor_b, target_b.min(len))
        } else {
            let clamped = target_b.min(len);
            (clamped, clamped)
        };
        let new_anchor_b = new_anchor_b.min(len);
        let new_head_b = new_head_b.min(len);
        tabular.cursor_position = new_head_b;
        tabular.selection_start = new_anchor_b.min(new_head_b);
        tabular.selection_end = new_anchor_b.max(new_head_b);
        if tabular.selection_start < tabular.selection_end && tabular.selection_end <= text.len() {
            tabular.selected_text =
                text[tabular.selection_start..tabular.selection_end].to_string();
        } else {
            tabular.selected_text.clear();
        }
        tabular.multi_selection.clear();
        tabular.selection_force_clear = false;
        tabular.pending_cursor_set = None;

        let anchor_ci = to_char_index(text, new_anchor_b);
        let head_ci = to_char_index(text, new_head_b);
        if single_nav_home_extend || single_nav_end_extend {
            crate::editor_state_adapter::EditorStateAdapter::set_selection(
                ui.ctx(),
                id,
                anchor_ci.min(head_ci),
                anchor_ci.max(head_ci),
                head_ci,
            );
        } else {
            crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, head_ci);
        }
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
        tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);
        scroll = true;
    }
    scroll
}

/// Pindah/duplikat baris (Alt+↑/↓, Shift+Alt+↑/↓). Perhitungannya murni di
/// `text_index::line_edit`. Mengembalikan true bila kursor perlu di-scroll.
pub(super) fn move_or_duplicate_line(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
    move_line_up: bool,
    move_line_down: bool,
    dup_line_up: bool,
    dup_line_down: bool,
) -> bool {
    use super::text_index::{LineOp, line_edit};
    let op = if move_line_up {
        LineOp::MoveUp
    } else if move_line_down {
        LineOp::MoveDown
    } else if dup_line_up {
        LineOp::DuplicateUp
    } else if dup_line_down {
        LineOp::DuplicateDown
    } else {
        return false;
    };
    let text = &tabular.editor.text;
    let len = text.len();
    // Rentang egui dalam char; editor bekerja dalam byte. Arah seleksi dijaga
    // lewat `primary` supaya kursor tetap di ujung yang sama.
    let (anchor, caret) =
        match crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), editor_id) {
            Some(r) => {
                let other = if r.primary == r.start { r.end } else { r.start };
                (to_byte_index(text, other), to_byte_index(text, r.primary))
            }
            None => (
                tabular.selection_start.min(len),
                tabular.cursor_position.min(len),
            ),
        };
    // Tetap di bawah: tombol sudah dikonsumsi, jadi scroll dan fokus tetap
    // diminta walau tidak ada baris tetangga (perilaku lama).
    if let Some(edit) = line_edit(text, anchor, caret, op) {
        tabular
            .editor
            .apply_single_replace(edit.range, &edit.replacement);
        let (new_anchor, new_caret) = edit.selection;
        let text = &tabular.editor.text;
        let (a_ci, c_ci) = (
            to_char_index(text, new_anchor),
            to_char_index(text, new_caret),
        );
        crate::editor_state_adapter::EditorStateAdapter::set_selection(
            ui.ctx(),
            editor_id,
            a_ci.min(c_ci),
            a_ci.max(c_ci),
            c_ci,
        );
        tabular.selection_start = new_anchor.min(new_caret);
        tabular.selection_end = new_anchor.max(new_caret);
        tabular.cursor_position = new_caret;
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            tab.content = tabular.editor.text.clone();
            tab.is_modified = true;
        }
    }
    ui.memory_mut(|m| m.request_focus(editor_id));
    true
}
