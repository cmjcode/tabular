//! Lapisan perintah diagram. Keyboard, toolbar, menu bar dan command palette
//! memakai perintah yang sama. Perintah dari luar kanvas (menu/palette)
//! diantrekan di `DiagramState::pending_commands` dan dijalankan
//! `render_diagram` sekali per frame; perintah murni diterapkan langsung ke
//! state, perintah yang butuh aplikasi dikembalikan sebagai `DiagramAction`.
//!
//! Modul ini headless: tidak mengimpor `window_egui` dan tidak menyentuh
//! `Tabular`.

use crate::diagram_view::DiagramAction;
use crate::models::structs::DiagramState;
use eframe::egui;

/// Perintah diagram. Gelombang 5B-5F menambah varian di sini.
#[derive(Clone, Debug, PartialEq)]
pub enum DiagramCommand {
    Undo,
    Redo,
    /// Pilih semua tabel (kecuali tabel link).
    SelectAll,
    /// Kosongkan seleksi tabel.
    ClearSelection,
}

/// Hasil menerapkan perintah.
#[derive(Debug, PartialEq)]
pub enum Applied {
    /// State sudah diubah.
    Done,
    /// Perintah tidak berlaku saat ini; pesan untuk pengguna.
    NotApplicable(&'static str),
    /// Perintah butuh aplikasi (file, koneksi).
    App(DiagramAction),
}

/// Terapkan perintah murni ke state; perintah yang butuh app dikembalikan sebagai aksi.
pub fn apply(state: &mut DiagramState, cmd: DiagramCommand, _view_size: egui::Vec2) -> Applied {
    let mut history = std::mem::take(&mut state.history);
    let result = match cmd {
        DiagramCommand::Undo => {
            if history.undo(state) {
                Applied::Done
            } else {
                Applied::NotApplicable("Nothing to undo")
            }
        }
        DiagramCommand::Redo => {
            if history.redo(state) {
                Applied::Done
            } else {
                Applied::NotApplicable("Nothing to redo")
            }
        }
        DiagramCommand::SelectAll => {
            state.selected_nodes = state
                .nodes
                .iter()
                .filter(|n| !crate::diagram_links::is_linked_id(&n.id))
                .map(|n| n.id.clone())
                .collect();
            Applied::Done
        }
        DiagramCommand::ClearSelection => {
            state.selected_nodes.clear();
            Applied::Done
        }
    };
    state.history = history;
    result
}

/// Terapkan perintah dan ubah hasilnya menjadi aksi untuk aplikasi:
/// `NotApplicable` menjadi `DiagramAction::Notice` (toast info, bukan sukses).
pub fn apply_to_action(
    state: &mut DiagramState,
    cmd: DiagramCommand,
    view_size: egui::Vec2,
) -> Option<DiagramAction> {
    match apply(state, cmd, view_size) {
        Applied::Done => None,
        Applied::NotApplicable(msg) => Some(DiagramAction::Notice(msg.to_string())),
        Applied::App(action) => Some(action),
    }
}

/// Kunci palette "Diagram: Undo" → Undo, dst.
pub fn from_palette_key(key: &str) -> Option<DiagramCommand> {
    match key {
        "Diagram: Undo" => Some(DiagramCommand::Undo),
        "Diagram: Redo" => Some(DiagramCommand::Redo),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::DiagramNode;

    #[test]
    fn from_palette_key_maps_undo_redo() {
        assert_eq!(
            from_palette_key("Diagram: Undo"),
            Some(DiagramCommand::Undo)
        );
        assert_eq!(
            from_palette_key("Diagram: Redo"),
            Some(DiagramCommand::Redo)
        );
    }

    #[test]
    fn select_all_skips_linked_and_clear_empties() {
        let mut state = DiagramState::default();
        for id in ["a", "b", "lnk_abcd1234::users"] {
            state.nodes.push(DiagramNode {
                id: id.into(),
                ..Default::default()
            });
        }
        let size = egui::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::SelectAll, size),
            Applied::Done
        );
        let ids: Vec<&str> = state.selected_nodes.iter().map(String::as_str).collect();
        assert_eq!(ids, ["a", "b"]);
        assert!(!state.save_requested, "selection is not a document change");
        assert_eq!(
            apply(&mut state, DiagramCommand::ClearSelection, size),
            Applied::Done
        );
        assert!(state.selected_nodes.is_empty());
    }

    #[test]
    fn unknown_key_is_none() {
        assert_eq!(from_palette_key("Diagram: Fly"), None);
        assert_eq!(from_palette_key("Undo"), None);
    }

    #[test]
    fn apply_undo_without_history_is_not_applicable() {
        let mut state = DiagramState::default();
        let size = egui::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::Undo, size),
            Applied::NotApplicable("Nothing to undo")
        );
        assert_eq!(
            apply(&mut state, DiagramCommand::Redo, size),
            Applied::NotApplicable("Nothing to redo")
        );
    }

    #[test]
    fn nothing_to_undo_is_a_notice_not_a_success() {
        let mut state = DiagramState::default();
        let size = egui::vec2(800.0, 600.0);
        assert_eq!(
            apply_to_action(&mut state, DiagramCommand::Undo, size),
            Some(DiagramAction::Notice("Nothing to undo".into()))
        );
        assert_eq!(
            apply_to_action(&mut state, DiagramCommand::Redo, size),
            Some(DiagramAction::Notice("Nothing to redo".into()))
        );
    }

    #[test]
    fn apply_undo_and_redo_move_the_node_back_and_forth() {
        let mut state = DiagramState::default();
        state.nodes.push(DiagramNode {
            id: "a".into(),
            ..Default::default()
        });
        state.history.observe(&state.clone(), false, false);
        state.nodes[0].pos = egui::pos2(30.0, 0.0);
        let snap = state.clone();
        state.history.observe(&snap, true, false);
        let size = egui::vec2(800.0, 600.0);
        assert_eq!(apply(&mut state, DiagramCommand::Undo, size), Applied::Done);
        assert_eq!(state.nodes[0].pos, egui::pos2(0.0, 0.0));
        assert_eq!(apply(&mut state, DiagramCommand::Redo, size), Applied::Done);
        assert_eq!(state.nodes[0].pos, egui::pos2(30.0, 0.0));
    }
}
