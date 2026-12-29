//! Halaman Preferences > Labs: fitur baru atau yang masih berubah, mati secara
//! default. Satu tempat untuk menyalakan/mematikan semuanya; tiap fitur tetap
//! punya pengaturan aslinya (Editor, AI, View) dan nilainya sama.

use eframe::egui;

use super::Tabular;
use super::preferences::{hint, section, toggle_row};

pub(crate) fn render(t: &mut Tabular, ui: &mut egui::Ui) {
    hint(
        ui,
        "Features that are new or still changing. They are off by default and \
         may change between releases.",
    );
    ui.add_space(8.0);
    section(ui, "Experimental features", |ui| {
        let mut vim = t.vim_mode;
        if toggle_row(
            ui,
            &mut vim,
            "Vim keybindings",
            Some(
                "Modal editing in the SQL editor (Normal, Insert, Visual). Esc returns to Normal mode.",
            ),
        ) {
            crate::editor::vim_input::toggle(t);
            t.save_prefs_now();
        }
        let mut ghost = t.ai_inline_suggestions;
        if toggle_row(
            ui,
            &mut ghost,
            "Inline AI completions",
            Some("Ghost-text completions while typing SQL. Uses the configured API provider."),
        ) {
            t.ai_inline_suggestions = ghost;
            if !ghost {
                t.ghost.clear();
            }
            t.save_prefs_now();
        }
        let mut perf = t.show_perf_overlay;
        if toggle_row(
            ui,
            &mut perf,
            "Performance overlay",
            Some("Frame time p50/p95/max against the 50 ms budget, shown over the window."),
        ) {
            super::perf_overlay::toggle(t);
            t.save_prefs_now();
        }
    });
}
