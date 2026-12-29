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
