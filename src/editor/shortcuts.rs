//! Shortcut editor yang ditangani sebelum widget teks dibangun: format,
//! komentar, lipatan/bookmark, navigasi statement, AI, explain, go to
//! definition, find/replace, dan ghost text. Dipisah dari
//! `render_advanced_editor` tanpa mengubah urutan penanganan.

use super::*;

/// Tangani shortcut frame ini. Mengembalikan true bila kursor perlu
/// di-scroll ke tampilan.
pub(super) fn handle(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
) -> bool {
    let mut request_scroll = false;
    // Shortcut: Format SQL (Cmd/Ctrl + Shift + F)
    let trigger_format_sql =
        crate::keymap::consume(ui.ctx(), &tabular.keymap, crate::keymap::Action::FormatSql);
    if trigger_format_sql {
        reformat_current_sql(tabular, ui);
        request_scroll = true;
        // Early repaint for snappy UX
        ui.ctx().request_repaint();
    }

    // Shortcut: Toggle Comment (Cmd/Ctrl + /)
    let trigger_toggle_comment = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::ToggleComment,
    );
    if trigger_toggle_comment {
        toggle_line_comment(tabular);
        request_scroll = true;
        // Early repaint for snappy UX
        ui.ctx().request_repaint();
    }

    // Lipatan dan bookmark.
    for (action, cmd) in [
        (crate::keymap::Action::ToggleFold, FoldCommand::ToggleFold),
        (crate::keymap::Action::FoldAll, FoldCommand::FoldAll),
        (crate::keymap::Action::UnfoldAll, FoldCommand::UnfoldAll),
        (
            crate::keymap::Action::ToggleBookmark,
            FoldCommand::ToggleBookmark,
        ),
        (
            crate::keymap::Action::NextBookmark,
            FoldCommand::NextBookmark,
        ),
        (
            crate::keymap::Action::PrevBookmark,
            FoldCommand::PrevBookmark,
        ),
    ] {
        if crate::keymap::consume(ui.ctx(), &tabular.keymap, action) {
            run_fold_command(tabular, cmd);
            request_scroll = true;
            ui.ctx().request_repaint();
        }
    }

    // Navigasi statement, run-and-advance, dan Go to Line.
    if crate::keymap::consume(ui.ctx(), &tabular.keymap, crate::keymap::Action::GoToLine) {
        tabular.advanced_editor.show_goto_line = true;
        tabular.advanced_editor.focus_goto_line = true;
        tabular.advanced_editor.goto_line_text.clear();
    }
    let nav_next = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::NextStatement,
    );
    let nav_prev = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::PrevStatement,
    );
    let run_advance = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::RunAndAdvance,
    );
    if nav_next || nav_prev || run_advance {
        let dialect = active_dialect(tabular).unwrap_or_default();
        let spans = statement_spans(&tabular.editor.text, dialect);
        let cursor = tabular.cursor_position.min(tabular.editor.text.len());
        if run_advance {
            let stmt = extract_query_from_cursor(tabular);
            if !stmt.trim().is_empty() {
                tabular.selected_text.clear();
                execute_query_internal(tabular, stmt);
            }
            if let Some(pos) = next_statement_start(&spans, cursor) {
                move_cursor_to(tabular, pos);
            }
        } else if nav_next {
            if let Some(pos) = next_statement_start(&spans, cursor) {
                move_cursor_to(tabular, pos);
            }
        } else if let Some(pos) = prev_statement_start(&spans, cursor) {
            move_cursor_to(tabular, pos);
        }
    }

    // Shortcut: Toggle AI Panel (Cmd/Ctrl + Shift + A)
    let trigger_toggle_ai = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::ToggleAiPanel,
    );
    if trigger_toggle_ai {
        tabular.show_ai_panel = !tabular.show_ai_panel;
        if tabular.show_ai_panel && tabular.ai_input.is_empty() {
            // Pre-fill the AI prompt with selected text or the whole editor content (capped)
            let sel = if tabular.selection_start < tabular.selection_end
                && tabular.selection_end <= tabular.editor.text.len()
            {
                tabular.editor.text[tabular.selection_start..tabular.selection_end].to_string()
            } else {
                String::new()
            };
            tabular.ai_input = if sel.is_empty() {
                String::new()
            } else {
                format!("About this SQL:\n```sql\n{sel}\n```\n")
            };
        }
        ui.ctx().request_repaint();
    }

    // Shortcut: Explain Query (Cmd/Ctrl + Shift + E)
    let trigger_explain_query = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::ExplainQuery,
    );
    if trigger_explain_query {
        let id = editor_widget_id(tabular);
        let mut direct_selected = String::new();
        if let Some(range) =
            crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
        {
            let to_byte_index = |s: &str, char_idx: usize| -> usize {
                s.char_indices()
                    .map(|(b, _)| b)
                    .chain(std::iter::once(s.len()))
                    .nth(char_idx)
                    .unwrap_or(s.len())
            };
            let start_b = to_byte_index(&tabular.editor.text, range.start);
            let end_b = to_byte_index(&tabular.editor.text, range.end);
            if start_b < end_b && end_b <= tabular.editor.text.len() {
                direct_selected = tabular.editor.text[start_b..end_b].to_string();
            }
        }
        let captured = if !direct_selected.trim().is_empty() {
            direct_selected
        } else if !tabular.selected_text.trim().is_empty() {
            tabular.selected_text.clone()
        } else {
            extract_query_from_cursor(tabular)
        };
        explain_current_query(tabular, captured);
        ui.ctx().request_repaint();
    }

    // Shortcut: Go to DDL / Declaration (F12 or Cmd/Ctrl + B)
    let mut trigger_goto_def = false;
    ui.input(|i| {
        let cmd_or_ctrl = i.modifiers.mac_cmd || i.modifiers.command || i.modifiers.ctrl;
        if i.key_pressed(egui::Key::F12) || (cmd_or_ctrl && i.key_pressed(egui::Key::B)) {
            trigger_goto_def = true;
        }
    });
    if trigger_goto_def {
        ui.ctx().input_mut(|ri| {
            ri.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::F12 | egui::Key::B,
                        pressed: true,
                        ..
                    }
                )
            });
        });
        jump_to_definition_at_cursor(tabular);
        ui.ctx().request_repaint();
    }

    // Shortcut: Find (Cmd/Ctrl + F)
    let trigger_find = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::FindReplace,
    );
    // Saat grid hasil yang terakhir diklik, ⌘F membuka Find in results.
    if trigger_find && tabular.table_recently_clicked && !tabular.current_table_headers.is_empty() {
        tabular.grid_ext.find.open = true;
        tabular.grid_ext.find.focus_request = true;
        ui.ctx().request_repaint();
    } else if trigger_find {
        tabular.advanced_editor.show_find_replace = true;
        tabular.advanced_editor.focus_find_input = true;
        if tabular.selection_start < tabular.selection_end
            && tabular.selection_end <= tabular.editor.text.len()
        {
            let sel =
                tabular.editor.text[tabular.selection_start..tabular.selection_end].to_string();
            if !sel.contains('\n') && !sel.is_empty() {
                tabular.advanced_editor.find_text = sel;
            }
            if tabular.advanced_editor.in_selection {
                tabular.advanced_editor.selection_range =
                    Some((tabular.selection_start, tabular.selection_end));
            }
        }
        ui.ctx().request_repaint();
    }

    // Shortcut: Replace (Cmd/Ctrl + H)
    let mut trigger_replace = false;
    ui.input(|i| {
        let cmd_or_ctrl = i.modifiers.mac_cmd || i.modifiers.command || i.modifiers.ctrl;
        if cmd_or_ctrl && i.key_pressed(egui::Key::H) {
            trigger_replace = true;
        }
    });
    if trigger_replace {
        ui.ctx().input_mut(|ri| {
            ri.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::H,
                        pressed: true,
                        ..
                    }
                )
            });
        });
        tabular.advanced_editor.show_find_replace = true;
        tabular.advanced_editor.show_replace_row = true;
        tabular.advanced_editor.focus_find_input = true;
        if tabular.selection_start < tabular.selection_end
            && tabular.selection_end <= tabular.editor.text.len()
        {
            let sel =
                tabular.editor.text[tabular.selection_start..tabular.selection_end].to_string();
            if !sel.contains('\n') && !sel.is_empty() {
                tabular.advanced_editor.find_text = sel;
            }
            if tabular.advanced_editor.in_selection {
                tabular.advanced_editor.selection_range =
                    Some((tabular.selection_start, tabular.selection_end));
            }
        }
        ui.ctx().request_repaint();
    }

    // Shortcut: Find Next (F3 or Cmd/Ctrl + G) & Find Previous (Shift+F3 or Cmd/Ctrl + Shift + G)
    let mut trigger_find_next_key = false;
    let mut trigger_find_prev_key = false;
    ui.input(|i| {
        let cmd_or_ctrl = i.modifiers.mac_cmd || i.modifiers.command || i.modifiers.ctrl;
        if i.key_pressed(egui::Key::F3) || (cmd_or_ctrl && i.key_pressed(egui::Key::G)) {
            if i.modifiers.shift {
                trigger_find_prev_key = true;
            } else {
                trigger_find_next_key = true;
            }
        }
    });
    if trigger_find_next_key {
        find_next_match(tabular, ui);
    }
    if trigger_find_prev_key {
        find_previous_match(tabular, ui);
    }

    // Ghost text AI inline: Tab / Cmd|Ctrl+→ / Esc ditangani sebelum logika Tab
    // editor lain, hanya saat saran sedang tampil dan popup autocomplete tertutup.
    if crate::editor_ghost::handle_keys_pre_render(tabular, ui, editor_id) {
        request_scroll = true;
    }
    request_scroll
}
