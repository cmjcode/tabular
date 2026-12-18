//! Riwayat undo/redo diagram berbasis snapshot.
//!
//! Bukan log operasi: setiap perubahan yang "tenang" (tidak ada drag, tidak
//! ada field teks fokus) diserialisasi menjadi snapshot JSON dari bagian
//! dokumen diagram (`DiagramDoc`). Snapshot sebelumnya didorong ke tumpukan
//! undo. Situs mutasi tidak perlu tahu soal undo; cukup kontrak lama:
//! perubahan yang harus disimpan menyetel `DiagramState::save_requested`.
//!
//! Modul ini headless: tidak mengimpor `window_egui` dan tidak menyentuh
//! `Tabular`.

use crate::diagram_links::is_linked_id;
use crate::models::structs::{
    DiagramEdge, DiagramGroup, DiagramNode, DiagramNote, DiagramState, EndpointLink, FlowCard,
    VirtualRelation,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Arc;

/// Jumlah langkah undo maksimum.
pub const MAX_STEPS: usize = 100;
/// Total ukuran snapshot di tumpukan undo maksimum.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

/// Bagian state yang bisa di-undo. Tampilan (pan/zoom/toggle tampil) dan
/// field runtime sengaja tidak ikut. Item hasil materialisasi link
/// (kontainer database lain) juga tidak ikut: isinya milik diagram sumber.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiagramDoc {
    pub nodes: Vec<DiagramNode>,
    /// Edge FK milik host (kedua ujungnya bukan item link). Ikut supaya
    /// undo impor JSON tidak menyisakan edge dari file yang diimpor.
    pub edges: Vec<DiagramEdge>,
    pub groups: Vec<DiagramGroup>,
    pub deleted_group_ids: Vec<String>,
    pub virtual_relations: Vec<VirtualRelation>,
    pub notes: Vec<DiagramNote>,
    pub endpoint_links: Vec<EndpointLink>,
    pub flow_cards: Vec<FlowCard>,
    pub diagram_title: Option<String>,
}

fn is_linked_edge(e: &DiagramEdge) -> bool {
    is_linked_id(&e.source) || is_linked_id(&e.target)
}

impl DiagramDoc {
    pub fn capture(state: &DiagramState) -> Self {
        Self {
            nodes: state
                .nodes
                .iter()
                .filter(|n| !is_linked_id(&n.id))
                .cloned()
                .collect(),
            edges: state
                .edges
                .iter()
                .filter(|e| !is_linked_edge(e))
                .cloned()
                .collect(),
            groups: state
                .groups
                .iter()
                .filter(|g| !is_linked_id(&g.id))
                .cloned()
                .collect(),
            deleted_group_ids: state.deleted_group_ids.clone(),
            virtual_relations: state.virtual_relations.clone(),
            notes: state
                .notes
                .iter()
                .filter(|n| !is_linked_id(n.anchor.id()))
                .cloned()
                .collect(),
            endpoint_links: state.endpoint_links.clone(),
            flow_cards: state.flow_cards.clone(),
            diagram_title: state.diagram_title.clone(),
        }
    }

    /// Tulis dokumen ke state. Node/group/edge/note milik link yang ada di
    /// state dipertahankan (diletakkan setelah item host).
    pub fn apply(self, state: &mut DiagramState) {
        let linked_nodes: Vec<DiagramNode> = state
            .nodes
            .drain(..)
            .filter(|n| is_linked_id(&n.id))
            .collect();
        state.nodes = self.nodes;
        state.nodes.extend(linked_nodes);

        let linked_edges: Vec<DiagramEdge> = state.edges.drain(..).filter(is_linked_edge).collect();
        state.edges = self.edges;
        state.edges.extend(linked_edges);

        let linked_groups: Vec<DiagramGroup> = state
            .groups
            .drain(..)
            .filter(|g| is_linked_id(&g.id))
            .collect();
        state.groups = self.groups;
        state.groups.extend(linked_groups);

        let linked_notes: Vec<DiagramNote> = state
            .notes
            .drain(..)
            .filter(|n| is_linked_id(n.anchor.id()))
            .collect();
        state.notes = self.notes;
        state.notes.extend(linked_notes);

        state.deleted_group_ids = self.deleted_group_ids;
        state.virtual_relations = self.virtual_relations;
        state.endpoint_links = self.endpoint_links;
        state.flow_cards = self.flow_cards;
        state.diagram_title = self.diagram_title;

        // Pilihan berbasis indeks bisa menunjuk ke luar daftar setelah undo.
        if state
            .selected_virtual
            .is_some_and(|i| i >= state.virtual_relations.len())
        {
            state.selected_virtual = None;
        }
        // Drag yang tertinggal tidak boleh menggeser node hasil undo.
        state.dragging_node = None;
    }
}

type Snapshot = Arc<[u8]>;

fn snapshot(state: &DiagramState) -> Option<Snapshot> {
    match serde_json::to_vec(&DiagramDoc::capture(state)) {
        Ok(bytes) => Some(bytes.into()),
        Err(e) => {
            log::warn!("[DIAGRAM] Failed to capture undo snapshot: {e}");
            None
        }
    }
}

/// Tumpukan undo/redo terbatas. Tidak diserialisasi; `Clone` hanya
/// menyalin `Arc`, jadi murah walau state di-clone tiap simpan.
#[derive(Clone, Debug, Default)]
pub struct DiagramHistory {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    /// Snapshot dokumen saat ini (yang terakhir dicommit).
    baseline: Option<Snapshot>,
    /// Ada perubahan yang belum dicommit (menunggu tidak sibuk).
    dirty: bool,
    /// Total ukuran snapshot di `undo`.
    bytes: usize,
}

impl DiagramHistory {
    /// Dipanggil sekali per frame setelah render. `changed` = frame ini meminta simpan;
    /// `busy` = ada drag atau field teks fokus. Commit hanya saat dirty && !busy.
    pub fn observe(&mut self, state: &DiagramState, changed: bool, busy: bool) {
        if self.baseline.is_none() {
            self.baseline = snapshot(state);
            self.dirty = false;
            return;
        }
        if changed {
            self.dirty = true;
        }
        if !self.dirty || busy {
            return;
        }
        self.dirty = false;
        let Some(current) = snapshot(state) else {
            return;
        };
        if self.baseline.as_deref() == Some(&*current) {
            return;
        }
        if let Some(prev) = self.baseline.replace(current) {
            self.push_undo(prev);
        }
        self.redo.clear();
    }

    fn push_undo(&mut self, snap: Snapshot) {
        self.bytes += snap.len();
        self.undo.push_back(snap);
        while self.undo.len() > MAX_STEPS || self.bytes > MAX_BYTES {
            match self.undo.pop_front() {
                Some(old) => self.bytes -= old.len(),
                None => break,
            }
        }
    }

    fn pop_undo(&mut self) -> Option<Snapshot> {
        let snap = self.undo.pop_back()?;
        self.bytes -= snap.len();
        Some(snap)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// true bila state berubah. Menandai state.save_requested = true.
    pub fn undo(&mut self, state: &mut DiagramState) -> bool {
        let Some(target) = self.pop_undo() else {
            return false;
        };
        if !restore(&target, state) {
            return false;
        }
        if let Some(cur) = self.baseline.replace(target) {
            self.redo.push(cur);
        }
        self.dirty = false;
        state.save_requested = true;
        true
    }

    /// Kebalikan `undo`.
    pub fn redo(&mut self, state: &mut DiagramState) -> bool {
        let Some(target) = self.redo.pop() else {
            return false;
        };
        if !restore(&target, state) {
            return false;
        }
        if let Some(cur) = self.baseline.replace(target) {
            self.push_undo(cur);
        }
        self.dirty = false;
        state.save_requested = true;
        true
    }

    /// Lupakan semua langkah; baseline diambil ulang di observe berikutnya.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Terapkan snapshot ke state. Gagal deserialisasi (seharusnya tidak pernah
/// terjadi) dicatat dan langkahnya dibuang.
fn restore(snap: &[u8], state: &mut DiagramState) -> bool {
    match serde_json::from_slice::<DiagramDoc>(snap) {
        Ok(doc) => {
            doc.apply(state);
            true
        }
        Err(e) => {
            log::warn!("[DIAGRAM] Dropped an undo step that could not be read: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::{DiagramNode, DiagramState};
    use eframe::egui::{pos2, vec2};

    fn fixture() -> DiagramState {
        let mut s = DiagramState::default();
        for id in ["a", "b"] {
            s.nodes.push(DiagramNode {
                id: id.to_string(),
                pos: pos2(0.0, 0.0),
                ..Default::default()
            });
        }
        s
    }

    fn pos_of(s: &DiagramState, id: &str) -> eframe::egui::Pos2 {
        s.nodes.iter().find(|n| n.id == id).map(|n| n.pos).unwrap()
    }

    #[test]
    fn first_observe_only_sets_baseline() {
        let s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        assert!(!h.can_undo());
        assert!(!h.can_redo());
    }

    #[test]
    fn change_then_undo_restores_position() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        assert!(h.can_undo());
        assert!(h.undo(&mut s));
        assert_eq!(pos_of(&s, "a"), pos2(0.0, 0.0));
        assert!(s.save_requested);
        assert!(h.can_redo());
        s.save_requested = false;
        assert!(h.redo(&mut s));
        assert_eq!(pos_of(&s, "a"), pos2(50.0, 0.0));
        assert!(s.save_requested);
        assert!(!h.can_redo());
    }

    #[test]
    fn no_op_change_adds_no_step() {
        let s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        h.observe(&s, true, false);
        assert!(!h.can_undo());
    }

    #[test]
    fn busy_frames_coalesce_into_one_step() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        for x in [10.0, 20.0, 30.0] {
            s.nodes[0].pos = pos2(x, 0.0);
            h.observe(&s, true, true);
        }
        assert!(!h.can_undo(), "no step while busy");
        h.observe(&s, false, false);
        assert!(h.undo(&mut s));
        assert_eq!(pos_of(&s, "a"), pos2(0.0, 0.0));
        assert!(!h.can_undo(), "exactly one step");
    }

    #[test]
    fn new_change_clears_redo() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        assert!(h.undo(&mut s));
        assert!(h.can_redo());
        s.nodes[1].pos = pos2(5.0, 5.0);
        h.observe(&s, true, false);
        assert!(!h.can_redo());
        assert!(h.can_undo());
    }

    #[test]
    fn undo_keeps_view_and_runtime_fields() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        s.pan = vec2(10.0, 10.0);
        s.zoom = 2.0;
        s.relations_panel = Some("a".to_string());
        assert!(h.undo(&mut s));
        assert_eq!(pos_of(&s, "a"), pos2(0.0, 0.0));
        assert_eq!(s.pan, vec2(10.0, 10.0));
        assert_eq!(s.zoom, 2.0);
        assert_eq!(s.relations_panel.as_deref(), Some("a"));
    }

    #[test]
    fn linked_nodes_survive_undo() {
        let mut s = fixture();
        let linked = crate::diagram_links::namespaced("lnk_abcd1234", "orders");
        assert!(crate::diagram_links::is_linked_id(&linked));
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        // Kontainer link dimuat setelah langkah tercatat.
        s.nodes.push(DiagramNode {
            id: linked.clone(),
            ..Default::default()
        });
        assert!(h.undo(&mut s));
        assert_eq!(pos_of(&s, "a"), pos2(0.0, 0.0));
        assert!(s.nodes.iter().any(|n| n.id == linked));
        assert_eq!(s.nodes.len(), 3);
    }

    #[test]
    fn history_drops_oldest_over_budget() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        for i in 1..=105 {
            s.nodes[0].pos = pos2(i as f32, 0.0);
            h.observe(&s, true, false);
        }
        let mut n = 0;
        while h.undo(&mut s) {
            n += 1;
        }
        assert_eq!(n, MAX_STEPS);
        assert_eq!(pos_of(&s, "a"), pos2(5.0, 0.0));
    }
}
