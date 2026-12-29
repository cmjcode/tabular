//! Tes headless jalur render editor: `render_advanced_editor` dijalankan di
//! `egui::Context` sungguhan dengan event tombol tiruan. Menjaga perilaku
//! penanganan tombol yang dipindah ke `pre_keys` / `shortcuts`.

use super::*;
use crate::window_egui::Tabular;

struct Harness {
    t: Tabular,
    ctx: egui::Context,
}

impl Harness {
    fn new(text: &str) -> Self {
        let mut t = Tabular::new();
        create_new_tab(&mut t, "Test".to_string(), text.to_string());
        t.editor.set_text(text.to_string());
        let ctx = egui::Context::default();
        let mut h = Self { t, ctx };
        let id = editor_widget_id(&h.t);
        h.ctx.memory_mut(|m| m.request_focus(id));
        h.frame(Vec::new());
        h.frame(Vec::new());
        h
    }

    fn text(&self) -> &str {
        &self.t.editor.text
    }

    /// Seleksi byte `a..b` (kursor di `b`) di state Tabular dan egui.
    fn select(&mut self, a: usize, b: usize) {
        self.t.cursor_position = b;
        self.t.selection_start = a;
        self.t.selection_end = b;
        let id = editor_widget_id(&self.t);
        let s = &self.t.editor.text;
        let (ca, cb) = (to_char_index(s, a), to_char_index(s, b));
        crate::editor_state_adapter::EditorStateAdapter::set_selection(&self.ctx, id, ca, cb, cb);
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let t = &mut self.t;
        let mut out = self.ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| render_advanced_editor(t, ui));
        });
        // Tanpa renderer: buang perubahan tekstur supaya epaint tidak panik.
        out.textures_delta.clear();
    }

    fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let ev = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![ev(true), ev(false)]);
    }
}

#[test]
fn forward_delete_removes_the_next_character() {
    let mut h = Harness::new("abc");
    h.select(1, 1);
    h.key(egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(h.text(), "ac");
    assert_eq!(h.t.cursor_position, 1);
}

#[test]
fn forward_delete_takes_a_whole_grapheme() {
    let mut h = Harness::new("aé b");
    h.select(1, 1);
    h.key(egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(h.text(), "a b");
}

#[test]
fn backspace_with_a_selection_removes_all_of_it() {
    let mut h = Harness::new("hello world");
    h.select(0, 6);
    h.key(egui::Key::Backspace, egui::Modifiers::NONE);
    assert_eq!(h.text(), "world");
}

#[test]
fn alt_down_moves_the_line_down() {
    let mut h = Harness::new("first\nsecond");
    h.select(0, 0);
    h.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
    assert_eq!(h.text(), "second\nfirst");
}

#[test]
fn shift_alt_down_duplicates_the_line() {
    let mut h = Harness::new("one\ntwo");
    h.select(1, 1);
    h.key(
        egui::Key::ArrowDown,
        egui::Modifiers::ALT | egui::Modifiers::SHIFT,
    );
    assert_eq!(h.text(), "one\none\ntwo");
}

#[test]
fn typing_a_quote_closes_it() {
    let mut h = Harness::new("select ");
    h.select(7, 7);
    h.frame(vec![egui::Event::Text("'".to_string())]);
    assert_eq!(h.text(), "select ''");
    assert_eq!(h.t.cursor_position, 8, "caret sits between the quotes");
}

#[test]
fn alt_up_moves_the_last_line_up_and_keeps_the_caret_on_it() {
    let mut h = Harness::new("a\nb");
    h.select(3, 3);
    h.key(egui::Key::ArrowUp, egui::Modifiers::ALT);
    assert_eq!(h.text(), "b\na");
    assert_eq!(h.t.cursor_position, 1, "caret stays after 'b'");
}

#[test]
fn alt_down_after_non_ascii_text_moves_the_right_line() {
    // Dulu indeks char egui dipakai sebagai byte: "é" (2 byte) menggeser
    // posisi sehingga baris yang salah ikut terpindah.
    let mut h = Harness::new("é\nx\ny");
    h.select(3, 3); // awal baris "x"
    h.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
    assert_eq!(h.text(), "é\ny\nx");
}

fn vim_harness(text: &str) -> Harness {
    let mut h = Harness::new(text);
    h.t.vim_mode = true;
    h
}

fn type_text(h: &mut Harness, s: &str) {
    h.frame(vec![egui::Event::Text(s.to_string())]);
}

#[test]
fn vim_normal_mode_keys_do_not_type() {
    let mut h = vim_harness("select 1");
    h.select(0, 0);
    type_text(&mut h, "w");
    assert_eq!(h.text(), "select 1");
    assert_eq!(h.t.cursor_position, 7, "w jumps to the next word");
}

#[test]
fn vim_dd_deletes_the_line() {
    let mut h = vim_harness("a\nb\nc");
    h.select(2, 2);
    type_text(&mut h, "d");
    type_text(&mut h, "d");
    assert_eq!(h.text(), "a\nc");
}

#[test]
fn vim_insert_types_and_escape_returns_to_normal_with_focus() {
    let mut h = vim_harness("ab");
    h.select(0, 0);
    type_text(&mut h, "i");
    assert_eq!(h.t.vim.mode, vim::Mode::Insert);
    type_text(&mut h, "x");
    assert_eq!(h.text(), "xab");
    h.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(h.t.vim.mode, vim::Mode::Normal);
    let id = editor_widget_id(&h.t);
    assert!(
        h.ctx.memory(|m| m.has_focus(id)),
        "Esc must not drop editor focus"
    );
    type_text(&mut h, "x");
    assert_eq!(h.text(), "ab", "back in normal mode x deletes");
}

#[test]
fn vim_off_types_normally() {
    let mut h = Harness::new("");
    type_text(&mut h, "dd");
    assert_eq!(h.text(), "dd");
}

#[test]
fn vim_visual_mode_selects_in_the_widget_and_deletes_it() {
    let mut h = vim_harness("select a");
    h.select(0, 0);
    type_text(&mut h, "v");
    type_text(&mut h, "e");
    assert_eq!(h.t.vim.mode, vim::Mode::Visual);
    let id = editor_widget_id(&h.t);
    let r = crate::editor_state_adapter::EditorStateAdapter::get_range(&h.ctx, id).unwrap();
    assert_eq!((r.start, r.end), (0, 6), "the widget shows the selection");
    assert_eq!(h.t.selected_text, "select");
    h.frame(Vec::new());
    assert_eq!(h.t.vim.mode, vim::Mode::Visual, "an idle frame keeps it");
    type_text(&mut h, "d");
    assert_eq!(h.text(), " a");
    assert_eq!(h.t.vim.mode, vim::Mode::Normal);
}

#[test]
fn vim_visual_mode_ends_when_the_selection_changes_outside_vim() {
    let mut h = vim_harness("select a");
    h.select(0, 0);
    type_text(&mut h, "v");
    h.select(3, 3); // mis. klik mouse
    type_text(&mut h, "x");
    assert_eq!(h.t.vim.mode, vim::Mode::Normal);
    assert_eq!(
        h.text(),
        "selct a",
        "x acts in normal mode at the new caret"
    );
}

#[test]
fn vim_u_undoes_through_the_text_edit_undoer() {
    let mut h = vim_harness("a\nb\nc");
    h.select(2, 2);
    // Beri undoer waktu untuk mencatat keadaan awal.
    for _ in 0..3 {
        h.frame(Vec::new());
    }
    type_text(&mut h, "d");
    type_text(&mut h, "d");
    assert_eq!(h.text(), "a\nc");
    for _ in 0..3 {
        h.frame(Vec::new());
    }
    type_text(&mut h, "u");
    h.frame(Vec::new());
    assert_eq!(h.text(), "a\nb\nc", "u restores the deleted line");
}

fn two_carets(text: &str, a: usize, b: usize) -> Harness {
    let mut h = Harness::new(text);
    h.select(a, a);
    h.t.multi_selection.add_collapsed(a);
    h.t.multi_selection.add_collapsed(b);
    h
}

#[test]
fn multi_cursor_typing_inserts_at_every_caret() {
    let mut h = two_carets("a\nb", 1, 3);
    type_text(&mut h, "x");
    assert_eq!(h.text(), "ax\nbx");
}

#[test]
fn multi_cursor_backspace_deletes_at_every_caret() {
    let mut h = two_carets("ab\ncd", 2, 5);
    h.key(egui::Key::Backspace, egui::Modifiers::NONE);
    assert_eq!(h.text(), "a\nc");
}

#[test]
fn escape_clears_extra_carets() {
    let mut h = two_carets("a\nb", 1, 3);
    h.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(h.t.multi_selection.caret_positions().len() <= 1);
    type_text(&mut h, "x");
    assert_eq!(h.text().matches('x').count(), 1, "typing goes to one caret");
}
