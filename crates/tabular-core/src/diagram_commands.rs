//! Lapisan perintah diagram. Keyboard, toolbar, menu bar dan command palette
//! memakai perintah yang sama. Perintah dari luar kanvas (menu/palette)
//! diantrekan di `DiagramState::pending_commands` dan dijalankan
//! `render_diagram` sekali per frame; perintah murni diterapkan langsung ke
//! state, perintah yang butuh aplikasi dikembalikan sebagai `DiagramAction`.
//!
//! Modul ini headless: tidak mengimpor `window_egui` dan tidak menyentuh
//! `Tabular`.

use crate::diagram_arrange::{DiagramAction, DiagramImageFormat, DiagramImportFormat};
use crate::diagram_layout::LayoutDirection;
use crate::diagram_selection::{Align, Axis};
use crate::models::structs::DiagramState;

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
    /// Tata berlapis mengikuti relasi: seleksi (>= 2 tabel) atau seluruh diagram.
    ArrangeByRelations(LayoutDirection),
    /// Auto Arrange lama (smart layout) untuk seluruh diagram.
    AutoArrange,
    /// Nyalakan/matikan notasi crow's foot.
    ToggleCrowsFoot,
    /// Tampilan kolom untuk seleksi (atau semua tabel host bila seleksi kosong):
    /// `keys_only` true = hanya PK/FK; false = tampilkan semua kolom lagi.
    ColumnView {
        keys_only: bool,
    },
    /// Tampilkan/sembunyikan minimap.
    ToggleMinimap,
    /// Ekspor diagram sebagai PNG atau PDF (aplikasi memilih berkas).
    ExportImage(DiagramImageFormat),
    /// Ekspor diagram sebagai DBML (dbdiagram.io).
    ExportDbml,
    /// Ekspor data dictionary (aplikasi memilih berkas dan format).
    ExportDataDictionary,
    /// Buka editor design untuk tabel baru di tengah tampilan.
    NewTable,
    /// Buka editor design tabel ini.
    EditDesign(String),
    /// Buat skrip DDL dari design (aplikasi membukanya di tab SQL).
    GenerateDdl,
    /// Buang semua design (satu langkah undo).
    DiscardAllDesigns,
    /// Impor tabel dan relasi dari DBML atau SQL DDL (aplikasi memilih berkas).
    ImportFile(DiagramImportFormat),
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
pub fn apply(state: &mut DiagramState, cmd: DiagramCommand, view_size: emath::Vec2) -> Applied {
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
        DiagramCommand::ArrangeByRelations(dir) => arrange_by_relations(state, dir, view_size),
        DiagramCommand::ToggleCrowsFoot => {
            use crate::diagram_notation::RelationNotation;
            state.relation_notation = match state.relation_notation {
                RelationNotation::Dots => RelationNotation::CrowsFoot,
                RelationNotation::CrowsFoot => RelationNotation::Dots,
            };
            state.save_requested = true;
            Applied::Done
        }
        DiagramCommand::ColumnView { keys_only } => {
            let chosen = &state.selected_nodes;
            let mut changed = false;
            for node in state.nodes.iter_mut() {
                if crate::diagram_links::is_linked_id(&node.id)
                    || (!chosen.is_empty() && !chosen.contains(&node.id))
                {
                    continue;
                }
                node.keys_only = keys_only;
                if !keys_only {
                    node.hidden_columns.clear();
                }
                changed = true;
            }
            if changed {
                state.save_requested = true;
                Applied::Done
            } else {
                Applied::NotApplicable("No tables to change")
            }
        }
        DiagramCommand::ToggleMinimap => {
            state.show_minimap = !state.show_minimap;
            state.save_requested = true;
            Applied::Done
        }
        DiagramCommand::ExportImage(format) => {
            if state.nodes.is_empty() {
                Applied::NotApplicable("No tables to export")
            } else {
                Applied::App(DiagramAction::ExportImage(format))
            }
        }
        DiagramCommand::ExportDbml => {
            if state.nodes.is_empty() {
                Applied::NotApplicable("No tables to export")
            } else {
                Applied::App(DiagramAction::ExportDbml)
            }
        }
        DiagramCommand::NewTable => {
            // Tengah tampilan dalam koordinat diagram.
            let centre = (view_size / 2.0 - state.pan) / state.zoom.max(0.01);
            state.design_editor = Some(crate::diagram_design::DesignDraft::for_new(
                state,
                emath::pos2(centre.x, centre.y),
            ));
            Applied::Done
        }
        DiagramCommand::EditDesign(table) => {
            match crate::diagram_design::DesignDraft::for_existing(state, &table) {
                Some(draft) => {
                    state.design_editor = Some(draft);
                    Applied::Done
                }
                None => Applied::NotApplicable("This table cannot be designed here"),
            }
        }
        DiagramCommand::GenerateDdl => {
            if crate::diagram_design::has_designs(state) {
                Applied::App(DiagramAction::GenerateDdl)
            } else {
                Applied::NotApplicable("No table designs to generate")
            }
        }
        DiagramCommand::DiscardAllDesigns => {
            if crate::diagram_design::discard_all(state) > 0 {
                Applied::Done
            } else {
                Applied::NotApplicable("No table designs to discard")
            }
        }
        DiagramCommand::ExportDataDictionary => {
            if state.nodes.is_empty() {
                Applied::NotApplicable("No tables to export")
            } else {
                Applied::App(DiagramAction::ExportDataDictionary)
            }
        }
        DiagramCommand::ImportFile(format) => Applied::App(DiagramAction::ImportFile(format)),
        DiagramCommand::AutoArrange => {
            if state.nodes.is_empty() {
                Applied::NotApplicable("No tables to arrange")
            } else {
                crate::diagram_arrange::auto_arrange(state);
                state.save_requested = true;
                Applied::Done
            }
        }
    };
    state.history = history;
    result
}

/// Tata tabel berlapis mengikuti FK dan relasi virtual. Seleksi >= 2 tabel:
/// hanya tabel itu, viewport tetap. Selain itu semua tabel host; kontainer
/// link database dijajarkan ulang di kanan, lalu viewport menampilkan semuanya.
fn arrange_by_relations(
    state: &mut DiagramState,
    dir: LayoutDirection,
    view_size: emath::Vec2,
) -> Applied {
    let pairs = crate::diagram_layout::relation_pairs(state);
    let chosen: std::collections::BTreeSet<String> = state
        .selected_nodes
        .iter()
        .filter(|id| !crate::diagram_links::is_linked_id(id))
        .cloned()
        .collect();
    if chosen.len() >= 2 {
        crate::diagram_layout::hierarchical_layout(&mut state.nodes, &pairs, Some(&chosen), dir);
    } else {
        if !state
            .nodes
            .iter()
            .any(|n| !crate::diagram_links::is_linked_id(&n.id))
        {
            return Applied::NotApplicable("No tables to arrange");
        }
        crate::diagram_layout::hierarchical_layout_grouped(
            &mut state.nodes,
            &pairs,
            dir,
            (
                crate::diagram_arrange::GROUP_SIDE_PAD,
                crate::diagram_arrange::GROUP_TOP_PAD,
            ),
        );
        if !state.linked_databases.is_empty() {
            crate::diagram_links::restack_links(state);
        }
        crate::diagram_arrange::fit_diagram(state, view_size);
    }
    state.save_requested = true;
    Applied::Done
}

/// Terapkan perintah dan ubah hasilnya menjadi aksi untuk aplikasi:
/// `NotApplicable` menjadi `DiagramAction::Notice` (toast info, bukan sukses).
pub fn apply_to_action(
    state: &mut DiagramState,
    cmd: DiagramCommand,
    view_size: emath::Vec2,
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
        "Diagram: Arrange by Relations (Top to Bottom)" => {
            Some(DiagramCommand::ArrangeByRelations(LayoutDirection::TopDown))
        }
        "Diagram: Arrange by Relations (Left to Right)" => Some(
            DiagramCommand::ArrangeByRelations(LayoutDirection::LeftRight),
        ),
        "Diagram: Auto Arrange" => Some(DiagramCommand::AutoArrange),
        "Diagram: Crow's Foot Notation" => Some(DiagramCommand::ToggleCrowsFoot),
        "Diagram: Show Keys Only" => Some(DiagramCommand::ColumnView { keys_only: true }),
        "Diagram: Show All Columns" => Some(DiagramCommand::ColumnView { keys_only: false }),
        "Diagram: Minimap" => Some(DiagramCommand::ToggleMinimap),
        "Diagram: Export as PNG…" => Some(DiagramCommand::ExportImage(DiagramImageFormat::Png)),
        "Diagram: Export as PDF…" => Some(DiagramCommand::ExportImage(DiagramImageFormat::Pdf)),
        "Diagram: Export as DBML…" => Some(DiagramCommand::ExportDbml),
        "Diagram: Data Dictionary…" => Some(DiagramCommand::ExportDataDictionary),
        "Diagram: New Table…" => Some(DiagramCommand::NewTable),
        "Diagram: Generate DDL from Design…" => Some(DiagramCommand::GenerateDdl),
        "Diagram: Discard All Designs" => Some(DiagramCommand::DiscardAllDesigns),
        "Diagram: Import DBML…" => Some(DiagramCommand::ImportFile(DiagramImportFormat::Dbml)),
        "Diagram: Import SQL DDL…" => Some(DiagramCommand::ImportFile(DiagramImportFormat::Ddl)),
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
        let size = emath::vec2(800.0, 600.0);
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
                pos: emath::pos2(x, x),
                ..Default::default()
            });
        }
        let size = emath::vec2(800.0, 600.0);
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

    /// `orders -> users`, `items -> orders`, plus satu tabel tanpa relasi.
    fn arrange_fixture() -> DiagramState {
        let mut state = DiagramState::default();
        for (id, x, y) in [
            ("items", 0.0, 0.0),
            ("orders", 600.0, 0.0),
            ("users", 300.0, 900.0),
            ("misc", 2000.0, 2000.0),
        ] {
            state.nodes.push(DiagramNode {
                id: id.into(),
                pos: emath::pos2(x, y),
                ..Default::default()
            });
        }
        let fk = |child: &str, parent: &str| crate::models::structs::ForeignKey {
            constraint_name: format!("fk_{child}"),
            table_name: child.into(),
            column_name: format!("{parent}_id"),
            referenced_table_name: parent.into(),
            referenced_column_name: "id".into(),
        };
        state.nodes[0].foreign_keys.push(fk("items", "orders"));
        state.nodes[1].foreign_keys.push(fk("orders", "users"));
        state
    }

    fn pos(state: &DiagramState, id: &str) -> emath::Pos2 {
        state.nodes.iter().find(|n| n.id == id).expect("node").pos
    }

    #[test]
    fn arrange_command_lays_out_selection_only() {
        let mut state = arrange_fixture();
        state.selected_nodes = ["orders", "users"].iter().map(|s| s.to_string()).collect();
        let (items, misc) = (pos(&state, "items"), pos(&state, "misc"));
        let (pan, zoom) = (state.pan, state.zoom);
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ArrangeByRelations(LayoutDirection::TopDown),
                size
            ),
            Applied::Done
        );
        assert!(state.save_requested);
        assert_eq!(pos(&state, "items"), items);
        assert_eq!(pos(&state, "misc"), misc);
        assert!(pos(&state, "users").y < pos(&state, "orders").y);
        // Viewport tidak berubah saat hanya seleksi yang ditata.
        assert_eq!((state.pan, state.zoom), (pan, zoom));
    }

    #[test]
    fn arrange_command_without_selection_lays_out_all_and_requests_save() {
        let mut state = arrange_fixture();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ArrangeByRelations(LayoutDirection::LeftRight),
                size
            ),
            Applied::Done
        );
        assert!(state.save_requested);
        let (u, o, i) = (
            pos(&state, "users"),
            pos(&state, "orders"),
            pos(&state, "items"),
        );
        assert!(u.x < o.x && o.x < i.x, "{u:?} {o:?} {i:?}");
        assert!(!crate::diagram_arrange::check_nodes_overlap(
            &state.nodes,
            0.0
        ));
    }

    #[test]
    fn arrange_with_no_tables_is_not_applicable() {
        let mut state = DiagramState::default();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ArrangeByRelations(LayoutDirection::TopDown),
                size
            ),
            Applied::NotApplicable("No tables to arrange")
        );
        assert!(!state.save_requested);
    }

    #[test]
    fn arrange_keeps_linked_container_to_the_right() {
        let mut state = crate::diagram_links::tests::host_with_link();
        state.nodes.push(DiagramNode {
            id: "customers".into(),
            pos: emath::pos2(5000.0, 0.0),
            ..Default::default()
        });
        let linked_before: Vec<emath::Vec2> = state
            .nodes
            .iter()
            .filter(|n| crate::diagram_links::is_linked_id(&n.id))
            .map(|n| n.pos - state.linked_databases[0].offset)
            .collect();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ArrangeByRelations(LayoutDirection::TopDown),
                size
            ),
            Applied::Done
        );
        let host = crate::diagram_links::host_rect(&state).expect("host");
        let link = &state.linked_databases[0];
        let container = crate::diagram_links::container_rect(&state, link);
        assert!(container.min.x > host.max.x, "{container:?} {host:?}");
        // Tata letak di dalam kontainer tidak berubah (ikut offset saja).
        let linked_after: Vec<emath::Vec2> = state
            .nodes
            .iter()
            .filter(|n| crate::diagram_links::is_linked_id(&n.id))
            .map(|n| n.pos - link.offset)
            .collect();
        assert_eq!(linked_before, linked_after);
    }

    /// Group dengan relasi silang: tanpa penanganan group, anggotanya tersebar
    /// di lapis yang sama dan kotak group saling menumpuk.
    #[test]
    fn arrange_keeps_group_frames_apart() {
        let mut state = DiagramState::default();
        for id in ["a1", "a2", "b1", "b2", "solo"] {
            state.nodes.push(DiagramNode {
                id: id.into(),
                ..Default::default()
            });
        }
        let fk = |child: &str, parent: &str| crate::models::structs::ForeignKey {
            constraint_name: format!("fk_{child}"),
            table_name: child.into(),
            column_name: format!("{parent}_id"),
            referenced_table_name: parent.into(),
            referenced_column_name: "id".into(),
        };
        state.nodes[2].foreign_keys.push(fk("b1", "a1"));
        state.nodes[3].foreign_keys.push(fk("b2", "a2"));
        state.nodes[4].foreign_keys.push(fk("solo", "a1"));
        for (gid, members) in [("g1", ["a1", "b2"]), ("g2", ["a2", "b1"])] {
            state.groups.push(crate::models::structs::DiagramGroup {
                id: gid.into(),
                title: gid.into(),
                color: ecolor::Color32::BLUE,
                manual_pos: None,
                repo_url: None,
            });
            for m in members {
                let n = state.nodes.iter_mut().find(|n| n.id == m).unwrap();
                n.add_to_group(gid.into());
            }
        }
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ArrangeByRelations(LayoutDirection::TopDown),
                size
            ),
            Applied::Done
        );
        assert!(!crate::diagram_arrange::check_groups_overlap(
            &state.nodes,
            0.0
        ));
        assert!(!crate::diagram_arrange::check_nodes_overlap(
            &state.nodes,
            0.0
        ));
    }

    #[test]
    fn auto_arrange_command_requests_save() {
        let mut state = arrange_fixture();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::AutoArrange, size),
            Applied::Done
        );
        assert!(state.save_requested);
    }

    #[test]
    fn palette_keys_map_arrange_commands() {
        assert_eq!(
            from_palette_key("Diagram: Arrange by Relations (Top to Bottom)"),
            Some(DiagramCommand::ArrangeByRelations(LayoutDirection::TopDown))
        );
        assert_eq!(
            from_palette_key("Diagram: Arrange by Relations (Left to Right)"),
            Some(DiagramCommand::ArrangeByRelations(
                LayoutDirection::LeftRight
            ))
        );
        assert_eq!(
            from_palette_key("Diagram: Auto Arrange"),
            Some(DiagramCommand::AutoArrange)
        );
    }

    #[test]
    fn toggle_crows_foot_command_flips_and_saves() {
        use crate::diagram_notation::RelationNotation;
        let mut state = DiagramState::default();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(state.relation_notation, RelationNotation::Dots);
        assert_eq!(
            apply(&mut state, DiagramCommand::ToggleCrowsFoot, size),
            Applied::Done
        );
        assert_eq!(state.relation_notation, RelationNotation::CrowsFoot);
        assert!(state.save_requested);
        state.save_requested = false;
        assert_eq!(
            apply(&mut state, DiagramCommand::ToggleCrowsFoot, size),
            Applied::Done
        );
        assert_eq!(state.relation_notation, RelationNotation::Dots);
        assert!(state.save_requested);
        assert_eq!(
            from_palette_key("Diagram: Crow's Foot Notation"),
            Some(DiagramCommand::ToggleCrowsFoot)
        );
    }

    fn column_view_state() -> DiagramState {
        let mut state = DiagramState::default();
        for id in ["a", "b", "lnk_abcd1234::users"] {
            state.nodes.push(DiagramNode {
                id: id.into(),
                columns: vec!["id".into(), "note".into()],
                ..Default::default()
            });
        }
        state
    }

    #[test]
    fn keys_only_command_applies_to_selection() {
        let mut state = column_view_state();
        state.selected_nodes = ["a".to_string()].into();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ColumnView { keys_only: true },
                size
            ),
            Applied::Done
        );
        assert!(state.nodes[0].keys_only);
        assert!(!state.nodes[1].keys_only);
        assert!(state.save_requested);
        assert_eq!(
            from_palette_key("Diagram: Show Keys Only"),
            Some(DiagramCommand::ColumnView { keys_only: true })
        );
    }

    #[test]
    fn keys_only_command_without_selection_applies_to_all_but_linked() {
        let mut state = column_view_state();
        let size = emath::vec2(800.0, 600.0);
        apply(
            &mut state,
            DiagramCommand::ColumnView { keys_only: true },
            size,
        );
        assert!(state.nodes[0].keys_only);
        assert!(state.nodes[1].keys_only);
        assert!(!state.nodes[2].keys_only, "linked tables are left alone");
        assert!(state.save_requested);
    }

    #[test]
    fn show_all_clears_hidden_columns() {
        let mut state = column_view_state();
        state.nodes[0].keys_only = true;
        state.nodes[0].hidden_columns = vec!["note".into()];
        state.nodes[1].hidden_columns = vec!["note".into()];
        state.selected_nodes = ["a".to_string()].into();
        let size = emath::vec2(800.0, 600.0);
        apply(
            &mut state,
            DiagramCommand::ColumnView { keys_only: false },
            size,
        );
        assert!(!state.nodes[0].keys_only);
        assert!(state.nodes[0].hidden_columns.is_empty());
        assert_eq!(state.nodes[1].hidden_columns, ["note"], "outside selection");
        assert!(state.save_requested);
        assert_eq!(
            from_palette_key("Diagram: Show All Columns"),
            Some(DiagramCommand::ColumnView { keys_only: false })
        );
    }

    #[test]
    fn toggle_minimap_command_flips_and_saves() {
        let mut state = DiagramState::default();
        assert!(state.show_minimap);
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::ToggleMinimap, size),
            Applied::Done
        );
        assert!(!state.show_minimap);
        assert!(state.save_requested);
        assert_eq!(
            from_palette_key("Diagram: Minimap"),
            Some(DiagramCommand::ToggleMinimap)
        );
    }

    #[test]
    fn export_image_command_returns_app_action() {
        let size = emath::vec2(800.0, 600.0);
        let mut empty = DiagramState::default();
        assert_eq!(
            apply(
                &mut empty,
                DiagramCommand::ExportImage(DiagramImageFormat::Png),
                size
            ),
            Applied::NotApplicable("No tables to export")
        );
        let mut state = DiagramState::default();
        state.nodes.push(DiagramNode {
            id: "a".into(),
            ..Default::default()
        });
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ExportImage(DiagramImageFormat::Pdf),
                size
            ),
            Applied::App(DiagramAction::ExportImage(DiagramImageFormat::Pdf))
        );
        assert!(!state.save_requested, "export does not change the diagram");
        assert_eq!(
            from_palette_key("Diagram: Export as PNG…"),
            Some(DiagramCommand::ExportImage(DiagramImageFormat::Png))
        );
        assert_eq!(
            from_palette_key("Diagram: Export as PDF…"),
            Some(DiagramCommand::ExportImage(DiagramImageFormat::Pdf))
        );
        assert_eq!(
            apply(&mut state, DiagramCommand::ExportDbml, size),
            Applied::App(DiagramAction::ExportDbml)
        );
        assert_eq!(
            from_palette_key("Diagram: Export as DBML…"),
            Some(DiagramCommand::ExportDbml)
        );
        assert_eq!(
            apply(&mut state, DiagramCommand::ExportDataDictionary, size),
            Applied::App(DiagramAction::ExportDataDictionary)
        );
        assert_eq!(
            from_palette_key("Diagram: Data Dictionary…"),
            Some(DiagramCommand::ExportDataDictionary)
        );
    }

    #[test]
    fn import_command_returns_app_action_even_on_empty_diagram() {
        let mut state = DiagramState::default();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(
                &mut state,
                DiagramCommand::ImportFile(DiagramImportFormat::Dbml),
                size
            ),
            Applied::App(DiagramAction::ImportFile(DiagramImportFormat::Dbml))
        );
        assert_eq!(
            from_palette_key("Diagram: Import DBML…"),
            Some(DiagramCommand::ImportFile(DiagramImportFormat::Dbml))
        );
        assert_eq!(
            from_palette_key("Diagram: Import SQL DDL…"),
            Some(DiagramCommand::ImportFile(DiagramImportFormat::Ddl))
        );
    }

    #[test]
    fn new_table_command_opens_draft_at_view_centre() {
        let mut state = DiagramState {
            pan: emath::vec2(100.0, 50.0),
            zoom: 2.0,
            ..Default::default()
        };
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::NewTable, size),
            Applied::Done
        );
        let draft = state.design_editor.as_ref().expect("draft");
        assert!(draft.is_new);
        assert_eq!(draft.pos, emath::pos2(150.0, 125.0));
        assert_eq!(
            from_palette_key("Diagram: New Table…"),
            Some(DiagramCommand::NewTable)
        );
    }

    #[test]
    fn generate_ddl_without_designs_is_not_applicable() {
        let mut state = DiagramState::default();
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::GenerateDdl, size),
            Applied::NotApplicable("No table designs to generate")
        );
    }

    #[test]
    fn generate_ddl_command_returns_app_action() {
        let mut state = DiagramState::default();
        crate::diagram_design::new_table(&mut state, "t", emath::Pos2::ZERO, "integer")
            .expect("new");
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::GenerateDdl, size),
            Applied::App(DiagramAction::GenerateDdl)
        );
        assert_eq!(
            from_palette_key("Diagram: Generate DDL from Design…"),
            Some(DiagramCommand::GenerateDdl)
        );
    }

    #[test]
    fn discard_all_designs_removes_new_tables() {
        let mut state = DiagramState::default();
        state.nodes.push(DiagramNode {
            id: "live".into(),
            ..Default::default()
        });
        crate::diagram_design::new_table(&mut state, "t", emath::Pos2::ZERO, "integer")
            .expect("new");
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(
            apply(&mut state, DiagramCommand::DiscardAllDesigns, size),
            Applied::Done
        );
        assert_eq!(state.nodes.len(), 1);
        assert_eq!(
            apply(&mut state, DiagramCommand::DiscardAllDesigns, size),
            Applied::NotApplicable("No table designs to discard")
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
        let size = emath::vec2(800.0, 600.0);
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
        let size = emath::vec2(800.0, 600.0);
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
        state.nodes[0].pos = emath::pos2(30.0, 0.0);
        let snap = state.clone();
        state.history.observe(&snap, true, false);
        let size = emath::vec2(800.0, 600.0);
        assert_eq!(apply(&mut state, DiagramCommand::Undo, size), Applied::Done);
        assert_eq!(state.nodes[0].pos, emath::pos2(0.0, 0.0));
        assert_eq!(apply(&mut state, DiagramCommand::Redo, size), Applied::Done);
        assert_eq!(state.nodes[0].pos, emath::pos2(30.0, 0.0));
    }
}
