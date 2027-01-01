//! Kotak komentar Merge Review: tab Write/Preview, toolbar Markdown, dan
//! Cmd/Ctrl+Enter untuk mengirim. Dipakai kotak komentar MR dan panel komentar
//! per baris.

use eframe::egui;
use egui_icons::icons as i;

use super::style::tokens;
use crate::md_edit::{self, MdKind};

const BUTTONS: [(MdKind, &str, &str); 6] = [
    (MdKind::Bold, i::ICON_FORMAT_BOLD.codepoint, "Bold"),
    (MdKind::Italic, i::ICON_FORMAT_ITALIC.codepoint, "Italic"),
    (MdKind::Code, i::ICON_CODE.codepoint, "Inline code"),
    (
        MdKind::CodeBlock,
        i::ICON_DATA_OBJECT.codepoint,
        "Code block",
    ),
    (
        MdKind::List,
        i::ICON_FORMAT_LIST_BULLETED.codepoint,
        "Bulleted list",
    ),
    (MdKind::Link, i::ICON_LINK.codepoint, "Link"),
];

/// Nama pintasan kirim untuk teks petunjuk.
pub(crate) fn submit_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd+Enter"
    } else {
        "Ctrl+Enter"
    }
}

pub(crate) struct CommentEditor<'a> {
    pub id: egui::Id,
    pub text: &'a mut String,
    pub preview: &'a mut bool,
    pub md_cache: &'a mut egui_commonmark::CommonMarkCache,
    pub hint: &'a str,
    /// Tinggi kotak teks.
    pub height: f32,
    /// Aksi yang sedang berjalan; ditampilkan di samping toolbar.
    pub busy: Option<&'a str>,
}

/// Tinggi kotak teks editor `id`: mengikuti isi (baris terbungkus ikut
/// dihitung, dari frame sebelumnya), antara `floor` dan `cap`.
pub(crate) fn fitted_height(ctx: &egui::Context, id: egui::Id, floor: f32, cap: f32) -> f32 {
    let content: f32 = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    content.max(floor).min(cap.max(floor.min(cap)))
}

impl CommentEditor<'_> {
    /// Render editor. `true` = pengguna menekan Cmd/Ctrl+Enter dan komentar
    /// boleh dikirim.
    pub fn show(self, ui: &mut egui::Ui) -> bool {
        let Self {
            id,
            text,
            preview,
            md_cache,
            hint,
            height,
            busy,
        } = self;
        let editor_id = id.with("text");
        ui.horizontal(|ui| {
            ui.selectable_value(preview, false, "Write");
            ui.selectable_value(preview, true, "Preview");
            ui.separator();
            for (kind, icon, tip) in BUTTONS {
                let button = egui::Button::new(egui::RichText::new(icon).size(tokens::ICON_INLINE))
                    .frame(false);
                if ui.add(button).on_hover_text(tip).clicked() {
                    *preview = false;
                    format_selection(ui.ctx(), editor_id, text, kind);
                }
            }
            if let Some(b) = busy {
                ui.spinner();
                ui.label(b);
            }
        });
        // Dikonsumsi sebelum TextEdit supaya tidak menyisipkan baris baru.
        let submit = ui.memory(|m| m.has_focus(editor_id))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
            && busy.is_none()
            && !text.trim().is_empty();
        let scroll = egui::ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height);
        if *preview {
            scroll.id_salt(id.with("preview")).show(ui, |ui| {
                ui.set_min_size(egui::vec2(ui.available_width(), height));
                egui_commonmark::CommonMarkViewer::new().show(ui, md_cache, text);
            });
        } else {
            scroll.id_salt(id.with("write")).show(ui, |ui| {
                let out = egui::TextEdit::multiline(text)
                    .id(editor_id)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY)
                    .desired_rows(1)
                    .min_size(egui::vec2(0.0, height))
                    .show(ui);
                let content = out.galley.rect.height() + 2.0 * tokens::SPACE_SM;
                ui.data_mut(|d| d.insert_temp(id, content));
            });
        }
        submit
    }
}

/// Terapkan `kind` pada pilihan editor `id`, lalu kembalikan fokus ke editor
/// dengan pilihan barunya.
fn format_selection(ctx: &egui::Context, id: egui::Id, text: &mut String, kind: MdKind) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    // Belum pernah difokuskan: sisipkan di akhir teks.
    let sel = state.cursor.char_range().map_or_else(
        || {
            let end = text.chars().count();
            end..end
        },
        |r| {
            let [a, b] = r.sorted_cursors();
            a.index.0..b.index.0
        },
    );
    let (new, sel) = md_edit::apply(text, sel, kind);
    *text = new;
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(sel.start),
            egui::text::CCursor::new(sel.end),
        )));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Harness {
        ctx: egui::Context,
        text: String,
        preview: bool,
        cache: egui_commonmark::CommonMarkCache,
        busy: bool,
    }

    impl Harness {
        fn new(text: &str) -> Self {
            let ctx = egui::Context::default();
            ctx.add_font(egui_icons::font_insert());
            ctx.add_font(egui_icons::font_insert_mdi());
            let mut h = Self {
                ctx,
                text: text.into(),
                preview: false,
                cache: Default::default(),
                busy: false,
            };
            h.frame(Vec::new());
            h
        }

        fn id() -> egui::Id {
            egui::Id::new("t")
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> bool {
            let mut submit = false;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 300.0),
                )),
                events,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let mut out = ctx.run_ui(input, |ui| {
                submit |= CommentEditor {
                    id: Self::id(),
                    text: &mut self.text,
                    preview: &mut self.preview,
                    md_cache: &mut self.cache,
                    hint: "",
                    height: 60.0,
                    busy: self.busy.then_some("Posting"),
                }
                .show(ui);
            });
            out.textures_delta.clear();
            submit
        }

        fn focus(&mut self) {
            self.ctx
                .memory_mut(|m| m.request_focus(Self::id().with("text")));
            self.frame(Vec::new());
        }
    }

    fn submit_key() -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }]
    }

    #[test]
    fn shortcut_submits_without_inserting_a_newline() {
        let mut h = Harness::new("hello");
        assert!(!h.frame(submit_key()), "only while the editor has focus");
        h.focus();
        assert!(h.frame(submit_key()));
        assert_eq!(h.text, "hello");
    }

    #[test]
    fn shortcut_needs_text_and_an_idle_tab() {
        let mut h = Harness::new("  ");
        h.focus();
        assert!(!h.frame(submit_key()));
        h.text = "x".into();
        h.busy = true;
        assert!(!h.frame(submit_key()));
    }

    #[test]
    fn height_follows_content_between_floor_and_cap() {
        let mut h = Harness::new("one");
        let fit = |h: &Harness, floor, cap| fitted_height(&h.ctx, Harness::id(), floor, cap);
        assert_eq!(fit(&h, 60.0, 200.0), 60.0);
        h.text = "line\n".repeat(8);
        h.frame(Vec::new());
        let eight = fit(&h, 60.0, 1000.0);
        assert!(eight > 90.0 && eight < 200.0, "{eight}");
        assert_eq!(fit(&h, 60.0, 80.0), 80.0);
        // Baris panjang yang terbungkus ikut menambah tinggi.
        h.text = "word ".repeat(400);
        h.frame(Vec::new());
        assert!(fit(&h, 60.0, 1000.0) > 90.0);
    }

    #[test]
    fn toolbar_format_keeps_typing_position() {
        let mut h = Harness::new("a b");
        let id = Harness::id().with("text");
        format_selection(&h.ctx.clone(), id, &mut h.text, MdKind::Bold);
        assert_eq!(h.text, "a b**bold text**");
        h.frame(Vec::new());
        // Mengetik langsung menggantikan teks contoh yang terpilih.
        h.frame(vec![egui::Event::Text("x".into())]);
        assert_eq!(h.text, "a b**x**");
    }
}
