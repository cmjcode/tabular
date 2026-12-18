//! Lapisan perintah diagram. Keyboard, toolbar, menu bar dan command palette
//! memakai perintah yang sama. Perintah dari luar kanvas (menu/palette)
//! diantrekan di `DiagramState::pending_commands` dan dijalankan
//! `render_diagram` sekali per frame; perintah murni diterapkan langsung ke
//! state, perintah yang butuh aplikasi dikembalikan sebagai `DiagramAction`.
//!
//! Modul ini headless: tidak mengimpor `window_egui` dan tidak menyentuh
//! `Tabular`.

use crate::diagram_selection::{Align, Axis};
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
    /// Sejajarkan tabel terpilih.
    Align(Align),
    /// Ratakan jarak tabel terpilih.
    Distribute(Axis),
}

/// Jarak minimum antar tabel saat align memisahkan yang bertumpuk (sama dengan
/// padding `resolve_all_overlaps`).
const ALIGN_GAP: f32 = 20.0;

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
        DiagramCommand::Align(how) => {
            if crate::diagram_selection::align(
                &mut state.nodes,
                &state.selected_nodes,
                how,
                ALIGN_GAP,
            ) {
                state.save_requested = true;
                Applied::Done
            } else {
                Applied::NotApplicable("Select at least two tables")
            }
        }
        DiagramCommand::Distribute(axis) => {
            if crate::diagram_selection::distribute(&mut state.nodes, &state.selected_nodes, axis) {
                state.save_requested = true;
                Applied::Done
            } else {
                Applied::NotApplicable("Select at least three tables")
            }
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
        "Diagram: Select All Tables" => Some(DiagramCommand::SelectAll),
        "Diagram: Align Left" => Some(DiagramCommand::Align(Align::Left)),
        "Diagram: Align Center" => Some(DiagramCommand::Align(Align::CenterH)),
        "Diagram: Align Right" => Some(DiagramCommand::Align(Align::Right)),
        "Diagram: Align Top" => Some(DiagramCommand::Align(Align::Top)),
        "Diagram: Align Middle" => Some(DiagramCommand::Align(Align::Middle)),
        "Diagram: Align Bottom" => Some(DiagramCommand::Align(Align::Bottom)),
        "Diagram: Distribute Horizontally" => Some(DiagramCommand::Distribute(Axis::Horizontal)),
        "Diagram: Distribute Vertically" => Some(DiagramCommand::Distribute(Axis::Vertical)),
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
    fn align_and_distribute_need_enough_tables_and_request_save() {
        let mut state = DiagramState::default();
        for (id, x) in [("a", 10.0), ("b", 300.0), ("c", 700.0)] {
            state.nodes.push(DiagramNode {
                id: id.into(),
                pos: egui::pos2(x, x),
                ..Default::default()
            });
        }
        let size = egui::vec2(800.0, 600.0);
        state.selected_nodes = ["a".to_string()].into();
        assert_eq!(
            apply(&mut state, DiagramCommand::Align(Align::Left), size),
            Applied::NotApplicable("Select at least two tables")
        );
        state.selected_nodes = ["a".to_string(), "b".to_string()].into();
        assert_eq!(
            apply(&mut state, DiagramCommand::Distribute(Axis::Vertical), size),
            Applied::NotApplicable("Select at least three tables")
        );
        assert!(!state.save_requested);
        assert_eq!(
            apply(&mut state, DiagramCommand::Align(Align::Left), size),
            Applied::Done
        );
        assert!(state.save_requested);
        assert_eq!(state.nodes[1].pos.x, 10.0);
        state.save_requested = false;
        state.selected_nodes = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::Distribute(Axis::Horizontal),
                size
            ),
            Applied::Done
        );
        assert!(state.save_requested);
    }

    #[test]
    fn palette_keys_map_selection_commands() {
        assert_eq!(
            from_palette_key("Diagram: Select All Tables"),
            Some(DiagramCommand::SelectAll)
        );
        assert_eq!(
            from_palette_key("Diagram: Align Center"),
            Some(DiagramCommand::Align(Align::CenterH))
        );
        assert_eq!(
            from_palette_key("Diagram: Distribute Vertically"),
            Some(DiagramCommand::Distribute(Axis::Vertical))
        );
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
