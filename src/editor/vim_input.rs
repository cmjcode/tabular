//! Jembatan mode Vim ke widget editor: event egui frame ini diterjemahkan ke
//! `vim::Input` sebelum handler editor lain dan `TextEdit` melihatnya, lalu
//! efeknya diterapkan ke buffer dan kursor. Shortcut Cmd/Ctrl aplikasi dan
//! tombol panah tetap diteruskan.

use super::vim::{Input, Mode};
use super::*;

/// Tombol yang tetap diteruskan ke widget di normal mode.
fn passthrough_in_normal(key: egui::Key) -> bool {
    use egui::Key::*;
    matches!(
        key,
        ArrowLeft | ArrowRight | ArrowUp | ArrowDown | Home | End | PageUp | PageDown
    ) || is_function_key(key)
}

fn is_function_key(key: egui::Key) -> bool {
    let name = key.name();
    name.len() > 1 && name.starts_with('F') && name[1..].chars().all(|c| c.is_ascii_digit())
}

/// Tangani mode Vim frame ini. Mengembalikan true bila kursor perlu di-scroll.
pub(super) fn handle(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    editor_id: egui::Id,
) -> bool {
    if !tabular.vim_mode {
        return false;
    }
    // egui melepas fokus widget saat Esc di awal frame (sebelum kode UI
    // berjalan). Bila editor fokus di frame lalu dan Esc-lah penyebabnya,
    // ambil kembali fokusnya sebelum TextEdit dibangun: di Vim, Esc milik editor.
    let focused = ui.memory(|m| m.has_focus(editor_id));
    let esc_took_focus = !focused
        && ui.memory(|m| m.had_focus_last_frame(editor_id))
        && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if esc_took_focus {
        ui.memory_mut(|m| m.request_focus(editor_id));
    } else if !focused {
        return false;
    }
    let mode = tabular.vim.mode;
    let mut inputs: Vec<Input> = Vec::new();
    ui.ctx().input_mut(|i| {
        i.events.retain(|e| match e {
            egui::Event::Text(t) if mode == Mode::Normal => {
                inputs.extend(t.chars().map(Input::Char));
                false
            }
            egui::Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } => {
                // TextEdit melepas fokus saat Esc; Esc selalu dimakan di sini
                // (popup autocomplete ditutup di bawah, seperti VS Code Vim).
                if *key == egui::Key::Escape {
                    if *pressed {
                        inputs.push(Input::Esc);
                    }
                    return false;
                }
                if mode == Mode::Insert {
                    return true;
                }
                // macOS: Ctrl-R (tanpa Cmd) = redo. Di Windows/Linux Ctrl adalah
                // tombol perintah, jadi Ctrl+R tetap milik aplikasi (Refresh).
                if modifiers.ctrl && !modifiers.command && *key == egui::Key::R {
                    if *pressed {
                        inputs.push(Input::Redo);
                    }
                    return false;
                }
                if modifiers.command || modifiers.mac_cmd || modifiers.ctrl || modifiers.alt {
                    return true;
                }
                if passthrough_in_normal(*key) {
                    return true;
                }
                if *pressed {
                    match key {
                        egui::Key::Backspace => inputs.push(Input::Char('h')),
                        egui::Key::Enter => inputs.push(Input::Char('j')),
                        egui::Key::Delete => inputs.push(Input::Char('x')),
                        _ => {}
                    }
                }
                // Tombol huruf dll. menghasilkan event Text yang sudah ditangkap.
                false
            }
            egui::Event::Paste(_) | egui::Event::Cut | egui::Event::Copy => true,
            _ => true,
        });
    });
    if inputs.is_empty() {
        return false;
    }

    if inputs.contains(&Input::Esc) {
        tabular.show_autocomplete = false;
    }
    let mut scroll = false;
    let mut history: Vec<egui::Modifiers> = Vec::new();
    for input in inputs {
        let text = &tabular.editor.text;
        let cursor =
            crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), editor_id)
                .map(|r| to_byte_index(text, r.primary))
                .unwrap_or(tabular.cursor_position)
                .min(text.len());
        let effect = tabular.vim.feed(text, cursor, input);
        if effect.undo {
            history.push(egui::Modifiers::COMMAND);
        }
        if effect.redo {
            history.push(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
        }
        if let Some((range, replacement)) = effect.edit {
            tabular.editor.apply_single_replace(range, &replacement);
            tabular.show_autocomplete = false;
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                tab.content = tabular.editor.text.clone();
                tab.is_modified = true;
            }
        }
        if let Some(pos) = effect.cursor {
            let pos = pos.min(tabular.editor.text.len());
            tabular.cursor_position = pos;
            tabular.selection_start = pos;
            tabular.selection_end = pos;
            tabular.selected_text.clear();
            let ci = to_char_index(&tabular.editor.text, pos);
            crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), editor_id, ci);
            scroll = true;
        }
    }
    // Undo/redo milik TextEdit: kirim ulang sebagai Cmd+Z / Cmd+Shift+Z.
    if !history.is_empty() {
        ui.ctx().input_mut(|i| {
            for modifiers in history {
                for pressed in [true, false] {
                    i.events.push(egui::Event::Key {
                        key: egui::Key::Z,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    });
                }
            }
        });
    }
    scroll
}

/// Teks indikator mode untuk status bar; `None` bila mode Vim mati.
pub(crate) fn mode_label(tabular: &window_egui::Tabular) -> Option<String> {
    if !tabular.vim_mode {
        return None;
    }
    let base = match tabular.vim.mode {
        Mode::Normal => "NORMAL",
        Mode::Insert => "INSERT",
    };
    let pending = tabular.vim.pending();
    Some(if pending.is_empty() {
        base.to_string()
    } else {
        format!("{base} {pending}")
    })
}

/// Nyalakan/matikan mode Vim (menu, palette, Preferences).
pub(crate) fn toggle(tabular: &mut window_egui::Tabular) {
    tabular.vim_mode = !tabular.vim_mode;
    tabular.vim = Default::default();
    tabular.prefs_dirty = true;
}
