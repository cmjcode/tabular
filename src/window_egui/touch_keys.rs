//! Baris tombol di atas keyboard layar iPad: Tab, Esc, panah, simbol SQL, dan clipboard,
//! yang di keyboard iPadOS tidak ada atau butuh pindah layout berulang kali.

use eframe::egui;
use egui_icons::{MaterialIcon, icons};

use super::Tabular;
use super::style::tokens;
use crate::touch_input;

const SYMBOLS: [&str; 12] = ["(", ")", "'", "\"", ";", "*", ",", ".", "=", "_", "<", ">"];
const BUTTON: egui::Vec2 = egui::vec2(44.0, 40.0);
const SUPPRESSED: &str = "touch_keys_focus_kept";

/// Gambar barisnya bila keyboard layar tampil. `true` bila Run ditekan.
pub(crate) fn show(t: &Tabular, root_ui: &mut egui::Ui) -> bool {
    // Terminal punya baris tombol sendiri (Ctrl, Esc, panah).
    let visible =
        t.touch_key_row && !t.terminal.has_focus && touch_input::keyboard_visible(root_ui.ctx());
    if !visible {
        keep_focus(root_ui.ctx(), false);
        return false;
    }
    let mut run = false;
    let panel = egui::Panel::bottom("touch_key_row")
        .resizable(false)
        .show(root_ui, |ui| {
            egui::ScrollArea::horizontal()
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = tokens::SPACE_XS;
                    ui.horizontal(|ui| run = keys(ui));
                });
        });
    let rect = panel.response.rect;
    let over = root_ui
        .ctx()
        .input(|i| i.pointer.interact_pos().is_some_and(|p| rect.contains(p)));
    keep_focus(root_ui.ctx(), over);
    run
}

/// Ketukan di baris ini tidak boleh melepas fokus kolom teks: fokus yang hilang menutup
/// keyboard dan membuang posisi caret.
fn keep_focus(ctx: &egui::Context, keep: bool) {
    let id = egui::Id::new(SUPPRESSED);
    let saved: Option<egui::SurrenderFocusOn> = ctx.data(|d| d.get_temp(id));
    match (keep, saved) {
        (true, None) => {
            let current = ctx.options(|o| o.input_options.surrender_focus_on);
            ctx.data_mut(|d| d.insert_temp(id, current));
            ctx.options_mut(|o| {
                o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never;
            });
        }
        (false, Some(previous)) => {
            ctx.data_mut(|d| d.remove::<egui::SurrenderFocusOn>(id));
            ctx.options_mut(|o| o.input_options.surrender_focus_on = previous);
        }
        _ => {}
    }
}

fn icon(ui: &mut egui::Ui, icon: MaterialIcon, name: &str) -> bool {
    let text = egui::RichText::new(icon.codepoint).size(tokens::TEXT_HEADING);
    ui.add(egui::Button::new(text).min_size(BUTTON))
        .on_hover_text(name)
        .clicked()
}

fn keys(ui: &mut egui::Ui) -> bool {
    use egui::{Key, Modifiers};
    let ctx = ui.ctx().clone();
    let label = |ui: &mut egui::Ui, text: &str| {
        let text = egui::RichText::new(text).size(tokens::TEXT_HEADING);
        ui.add(egui::Button::new(text).min_size(BUTTON)).clicked()
    };

    let run = icon(ui, icons::ICON_PLAY_ARROW, "Run Query");
    if label(ui, "Esc") {
        touch_input::queue_key(&ctx, Key::Escape, Modifiers::NONE);
    }
    for (glyph, name, key) in [
        (icons::ICON_KEYBOARD_TAB, "Tab", Key::Tab),
        (icons::ICON_ARROW_BACK, "Left", Key::ArrowLeft),
        (icons::ICON_ARROW_UPWARD, "Up", Key::ArrowUp),
        (icons::ICON_ARROW_DOWNWARD, "Down", Key::ArrowDown),
        (icons::ICON_ARROW_FORWARD, "Right", Key::ArrowRight),
    ] {
        if icon(ui, glyph, name) {
            touch_input::queue_key(&ctx, key, Modifiers::NONE);
        }
    }
    for symbol in SYMBOLS {
        if label(ui, symbol) {
            touch_input::queue_events(&ctx, [egui::Event::Text(symbol.to_string())]);
        }
    }
    for (glyph, name, key, modifiers) in [
        (icons::ICON_UNDO, "Undo", Key::Z, Modifiers::COMMAND),
        (
            icons::ICON_REDO,
            "Redo",
            Key::Z,
            Modifiers::COMMAND | Modifiers::SHIFT,
        ),
        (
            icons::ICON_SELECT_ALL,
            "Select All",
            Key::A,
            Modifiers::COMMAND,
        ),
    ] {
        if icon(ui, glyph, name) {
            touch_input::queue_key(&ctx, key, modifiers);
        }
    }
    if icon(ui, icons::ICON_CONTENT_CUT, "Cut") {
        touch_input::queue_events(&ctx, [egui::Event::Cut]);
    }
    if icon(ui, icons::ICON_CONTENT_COPY, "Copy") {
        touch_input::queue_events(&ctx, [egui::Event::Copy]);
    }
    if icon(ui, icons::ICON_CONTENT_PASTE, "Paste") {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Satu kolom teks di bawah baris tombol, seperti di aplikasi.
    fn frame(t: &Tabular, ctx: &egui::Context, text: &mut String, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            touch_input::set_keyboard_visible(ui.ctx(), true);
            show(t, ui);
            egui::CentralPanel::default().show(ui, |ui| {
                ui.add(egui::TextEdit::singleline(text).id(egui::Id::new("field")))
            });
        });
        out.textures_delta.clear();
    }

    #[test]
    fn a_tap_types_into_the_field_and_keeps_its_focus() {
        let t = Tabular::new();
        let ctx = egui::Context::default();
        let field = egui::Id::new("field");
        let mut text = String::new();
        ctx.memory_mut(|m| m.request_focus(field));
        for _ in 0..2 {
            frame(&t, &ctx, &mut text, Vec::new());
        }
        // Simbol pertama "(" berada setelah Run, Esc, Tab dan empat panah.
        let x = 8.0 + 7.0 * (BUTTON.x + tokens::SPACE_XS) + BUTTON.x / 2.0;
        let pos = egui::pos2(x, 400.0 - 20.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &t,
            &ctx,
            &mut text,
            vec![egui::Event::PointerMoved(pos), button(true)],
        );
        frame(
            &t,
            &ctx,
            &mut text,
            vec![button(false), egui::Event::PointerGone],
        );
        frame(&t, &ctx, &mut text, Vec::new());
        assert_eq!(text, "(");
        assert!(ctx.memory(|m| m.has_focus(field)));
    }
}
