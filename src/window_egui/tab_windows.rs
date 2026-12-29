//! Tab di jendela sendiri (View > Move Tab to New Window): tab pane-capable
//! (HTTP, diagram, Git, Compare, Tests, Audit, Migrations, Mock Server, File
//! Viewer) digambar di viewport native lewat `split_view::render_pane_body`,
//! sehingga bisa dipindah ke layar lain. Tab tetap di tab bar; di panel utama
//! tampil penanda dengan tombol kembalikan / fokus. Menutup jendela
//! mengembalikan tab. Tidak disimpan ke sesi.

use super::{Tabular, split_view, style};
use eframe::egui;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabWindow {
    pub tab_id: usize,
    /// Minta fokus OS pada frame berikutnya.
    focus: bool,
}

fn viewport_id(tab_id: usize) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("tab_window", tab_id))
}

pub(crate) fn is_detached(t: &Tabular, tab_id: usize) -> bool {
    t.tab_windows.iter().any(|w| w.tab_id == tab_id)
}

/// Perintah "View: Move Tab to New Window" untuk tab aktif.
pub(crate) fn move_active_to_window(t: &mut Tabular) {
    let Some(tab) = t.query_tabs.get(t.active_tab_index) else {
        return;
    };
    let tab_id = tab.id;
    if !split_view::pane_capable(tab) {
        t.toasts.info(
            "Only HTTP, diagram, Git, compare, test, audit, migration, mock server \
             and file tabs can open in their own window. Use View > Open Result in \
             New Window for query results.",
        );
        return;
    }
    detach(t, tab_id);
}

/// Pindahkan tab ke jendela sendiri (atau fokuskan jendelanya bila sudah).
pub(crate) fn detach(t: &mut Tabular, tab_id: usize) {
    if let Some(w) = t.tab_windows.iter_mut().find(|w| w.tab_id == tab_id) {
        w.focus = true;
        return;
    }
    // Tab yang sama tidak tampil di panel kanan sekaligus.
    if t.split
        .as_ref()
        .is_some_and(|s| s.secondary_tab_id == tab_id)
    {
        t.split = None;
    }
    t.tab_windows.push(TabWindow {
        tab_id,
        focus: true,
    });
}

/// Kembalikan tab ke jendela utama; jendelanya tertutup pada frame ini.
pub(crate) fn bring_back(t: &mut Tabular, tab_id: usize) {
    t.tab_windows.retain(|w| w.tab_id != tab_id);
}

/// Gambar semua jendela tab; dipanggil sekali per frame dari `App::ui`.
pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    // Tab yang sudah ditutup ikut menutup jendelanya.
    let tabs = &t.query_tabs;
    t.tab_windows.retain(|w| {
        tabs.iter()
            .any(|q| q.id == w.tab_id && split_view::pane_capable(q))
    });
    if t.tab_windows.is_empty() {
        return;
    }
    let ids: Vec<usize> = t.tab_windows.iter().map(|w| w.tab_id).collect();
    let mut closed = Vec::new();
    for tab_id in ids {
        let Some(idx) = t.query_tabs.iter().position(|q| q.id == tab_id) else {
            continue;
        };
        let vid = viewport_id(tab_id);
        let title = format!("{} — Tabular", t.query_tabs[idx].title);
        let builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([420.0, 300.0]);
        let mut close = false;
        ctx.show_viewport_immediate(vid, builder, |ui, class| {
            if class == egui::ViewportClass::Immediate
                && ui.input(|i| i.viewport().close_requested())
            {
                close = true;
            }
            egui::CentralPanel::default().show(ui, |ui| {
                // Index bisa bergeser bila tab lain ditutup frame ini.
                if let Some(idx) = t.query_tabs.iter().position(|q| q.id == tab_id) {
                    ui.push_id(("tab_window", tab_id), |ui| {
                        split_view::render_pane_body(t, ui, idx);
                    });
                }
            });
        });
        if let Some(w) = t.tab_windows.iter_mut().find(|w| w.tab_id == tab_id)
            && std::mem::take(&mut w.focus)
        {
            ctx.send_viewport_cmd_to(vid, egui::ViewportCommand::Focus);
        }
        if close {
            closed.push(tab_id);
        }
    }
    t.tab_windows.retain(|w| !closed.contains(&w.tab_id));
}

/// Panel utama untuk tab aktif yang ada di jendela sendiri. `true` bila
/// penanda yang digambar (isi tab tidak digambar dua kali).
pub(crate) fn render_placeholder(t: &mut Tabular, ui: &mut egui::Ui) -> bool {
    let Some(tab) = t.query_tabs.get(t.active_tab_index) else {
        return false;
    };
    let tab_id = tab.id;
    if !is_detached(t, tab_id) {
        return false;
    }
    let title = tab.title.clone();
    let mut back = false;
    let mut focus = false;
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.3);
        ui.label(
            egui::RichText::new(egui_icons::icons::ICON_OPEN_IN_NEW.codepoint)
                .size(style::tokens::ICON_EMPTY_STATE)
                .color(style::theme_muted_text(ui.ctx())),
        );
        ui.add_space(style::tokens::SPACE_SM);
        ui.label(
            egui::RichText::new(format!("\"{title}\" is open in its own window"))
                .size(style::tokens::TEXT_TITLE)
                .strong(),
        );
        ui.add_space(style::tokens::SPACE_MD);
        ui.horizontal(|ui| {
            let w = 300.0;
            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
            if ui
                .add(style::btn_primary_ctx(ui.ctx(), "Bring Back"))
                .clicked()
            {
                back = true;
            }
            if ui.add(style::btn_secondary("Show Window")).clicked() {
                focus = true;
            }
        });
    });
    if back {
        bring_back(t, tab_id);
    } else if focus {
        detach(t, tab_id);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_egui::split_view::tests::{Kind, add, fresh};

    fn frame(t: &mut Tabular, ctx: &egui::Context) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| render(t, ui.ctx()));
        out.textures_delta.clear();
    }

    #[test]
    fn only_pane_capable_tabs_move_to_a_window() {
        let mut t = fresh();
        let q = add(&mut t, Kind::Sql);
        t.active_tab_index = q;
        move_active_to_window(&mut t);
        assert!(t.tab_windows.is_empty());
        let h = add(&mut t, Kind::Http);
        t.active_tab_index = h;
        move_active_to_window(&mut t);
        assert_eq!(t.tab_windows.len(), 1);
        assert!(is_detached(&t, t.query_tabs[h].id));
        assert!(split_view::is_tab_visible(&t, t.query_tabs[h].id));
    }

    #[test]
    fn detaching_the_split_tab_ends_the_split_and_split_brings_it_back() {
        let mut t = fresh();
        let a = add(&mut t, Kind::Http);
        let b = add(&mut t, Kind::Http);
        t.active_tab_index = a;
        let b_id = t.query_tabs[b].id;
        split_view::open_to_side(&mut t, b_id);
        assert!(t.split.is_some());
        detach(&mut t, b_id);
        assert!(t.split.is_none());
        split_view::open_to_side(&mut t, b_id);
        assert!(!is_detached(&t, b_id), "split takes the tab back");
    }

    #[test]
    fn closed_tabs_drop_their_window_and_render_runs_embedded() {
        let mut t = fresh();
        let h = add(&mut t, Kind::Http);
        let id = t.query_tabs[h].id;
        detach(&mut t, id);
        let ctx = egui::Context::default();
        for _ in 0..2 {
            frame(&mut t, &ctx);
        }
        assert_eq!(t.tab_windows.len(), 1);
        t.query_tabs.remove(h);
        frame(&mut t, &ctx);
        assert!(t.tab_windows.is_empty());
    }
}
