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

/// Snapshot dokumen dengan ukuran node dinolkan: ukuran adalah hasil
/// hitung tampilan, bukan isi yang diubah pengguna.
fn snapshot_without_sizes(state: &DiagramState) -> Option<Snapshot> {
    let mut doc = DiagramDoc::capture(state);
    for n in &mut doc.nodes {
        n.size = eframe::egui::Vec2::ZERO;
    }
    serde_json::to_vec(&doc).ok().map(Into::into)
}

/// Tumpukan undo/redo terbatas. Tidak diserialisasi; `Clone` hanya
/// menyalin `Arc`, jadi murah walau state di-clone tiap simpan.
#[derive(Clone, Debug)]
pub struct DiagramHistory {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    /// Snapshot dokumen saat ini (yang terakhir dicommit).
    baseline: Option<Snapshot>,
    /// Ada perubahan yang belum dicommit (menunggu tidak sibuk).
    dirty: bool,
    /// Total ukuran snapshot di `undo`.
    bytes: usize,
    /// Undo/redo baru saja diterapkan: snapshot tanpa ukuran node dari state
    /// hasil restore. Pada `observe` berikutnya, bila yang berbeda hanya
    /// ukuran node (dihitung ulang dari metrik font), baseline diambil ulang
    /// tanpa langkah supaya redo tidak terbuang; perubahan lain tetap dicatat.
    restored: Option<Snapshot>,
    max_steps: usize,
    max_bytes: usize,
}

impl Default for DiagramHistory {
    fn default() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            baseline: None,
            dirty: false,
            bytes: 0,
            restored: None,
            max_steps: MAX_STEPS,
            max_bytes: MAX_BYTES,
        }
    }
}

impl DiagramHistory {
    /// Riwayat dengan batas kecil untuk tes.
    #[cfg(test)]
    fn with_limits(max_steps: usize, max_bytes: usize) -> Self {
        Self {
            max_steps,
            max_bytes,
            ..Self::default()
        }
    }

    /// Dipanggil sekali per frame setelah render. `changed` = frame ini meminta simpan;
    /// `busy` = ada drag atau field teks fokus. Commit hanya saat dirty && !busy.
    pub fn observe(&mut self, state: &DiagramState, changed: bool, busy: bool) {
        if self.baseline.is_none() {
            self.baseline = snapshot(state);
            self.dirty = false;
            return;
        }
        if let Some(restored) = self.restored.take()
            && snapshot_without_sizes(state).as_deref() == Some(&*restored)
        {
            self.dirty = false;
            if let Some(current) = snapshot(state) {
                self.baseline = Some(current);
            }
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

    /// Commit perubahan yang belum tercatat (masih "sibuk" atau mutasi tanpa
    /// `save_requested`) sebagai satu langkah, supaya undo/redo tidak
    /// membuangnya diam-diam.
    fn commit_pending(&mut self, state: &DiagramState) {
        self.dirty = false;
        let Some(current) = snapshot(state) else {
            return;
        };
        match &self.baseline {
            None => {
                self.baseline = Some(current);
                return;
            }
            Some(base) if **base == *current => return,
            Some(_) => {}
        }
        if let Some(prev) = self.baseline.replace(current) {
            self.push_undo(prev);
        }
        self.redo.clear();
    }

    fn push_undo(&mut self, snap: Snapshot) {
        if snap.len() > self.max_bytes {
            log::warn!(
                "[DIAGRAM] A diagram snapshot of {} bytes is over the undo budget of {} bytes; this step cannot be undone",
                snap.len(),
                self.max_bytes
            );
        }
        self.bytes += snap.len();
        self.undo.push_back(snap);
        while self.undo.len() > self.max_steps || self.bytes > self.max_bytes {
            let over_bytes = self.bytes > self.max_bytes;
            match self.undo.pop_front() {
                Some(old) => {
                    self.bytes -= old.len();
                    if over_bytes {
                        log::warn!(
                            "[DIAGRAM] Undo history is over {} bytes: dropped the oldest step ({} bytes)",
                            self.max_bytes,
                            old.len()
                        );
                    }
                }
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
        self.commit_pending(state);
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
        self.restored = snapshot_without_sizes(state);
        state.save_requested = true;
        true
    }

    /// Kebalikan `undo`.
    pub fn redo(&mut self, state: &mut DiagramState) -> bool {
        self.commit_pending(state);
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
        self.restored = snapshot_without_sizes(state);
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

    /// Perubahan yang belum dicommit (field fokus terus / mutasi tanpa
    /// save_requested) dicommit dulu saat undo: hanya perubahan itu yang
    /// dibatalkan, dan redo mengembalikannya.
    #[test]
    fn undo_commits_pending_change_first() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        // Perubahan kedua tertahan karena "sibuk".
        s.nodes[1].pos = pos2(5.0, 5.0);
        h.observe(&s, true, true);
        assert!(h.undo(&mut s));
        assert_eq!(pos_of(&s, "b"), pos2(0.0, 0.0));
        assert_eq!(
            pos_of(&s, "a"),
            pos2(50.0, 0.0),
            "only the pending change is undone"
        );
        assert!(h.redo(&mut s));
        assert_eq!(pos_of(&s, "b"), pos2(5.0, 5.0));
        assert_eq!(pos_of(&s, "a"), pos2(50.0, 0.0));
    }

    #[test]
    fn undo_commits_unflagged_change_first() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        // Mutasi langsung tanpa save_requested dan tanpa observe.
        s.nodes[1].pos = pos2(7.0, 0.0);
        assert!(h.undo(&mut s));
        assert_eq!(pos_of(&s, "b"), pos2(0.0, 0.0));
        assert_eq!(pos_of(&s, "a"), pos2(50.0, 0.0));
    }

    /// Ukuran node dihitung ulang setelah restore: tidak boleh menjadi
    /// langkah baru yang membuang redo.
    #[test]
    fn no_phantom_step_after_undo() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        assert!(h.undo(&mut s));
        s.nodes[0].size = eframe::egui::vec2(123.0, 45.0);
        h.observe(&s, true, false);
        assert!(h.can_redo(), "redo survives the frame after an undo");
        assert!(!h.can_undo());
        // Perubahan nyata berikutnya tetap tercatat.
        s.nodes[1].pos = pos2(9.0, 9.0);
        h.observe(&s, true, false);
        assert!(h.can_undo());
    }

    /// Batas byte: langkah tertua dibuang lebih dulu; snapshot tunggal yang
    /// lebih besar dari batas tidak disimpan sama sekali.
    #[test]
    fn history_drops_oldest_over_byte_budget() {
        let mut s = fixture();
        let one = serde_json::to_vec(&DiagramDoc::capture(&s)).unwrap().len();
        let mut h = DiagramHistory::with_limits(MAX_STEPS, one * 3 + one / 2);
        h.observe(&s, false, false);
        for i in 1..=10 {
            s.nodes[0].pos = pos2(i as f32, 0.0);
            h.observe(&s, true, false);
        }
        let mut n = 0;
        while h.undo(&mut s) {
            n += 1;
        }
        assert_eq!(n, 3, "only three snapshots fit the byte budget");
        assert_eq!(pos_of(&s, "a"), pos2(7.0, 0.0));

        let mut s = fixture();
        let mut h = DiagramHistory::with_limits(MAX_STEPS, one / 2);
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(1.0, 0.0);
        h.observe(&s, true, false);
        assert!(!h.can_undo(), "a snapshot over the budget is not kept");
    }

    /// Perubahan nyata pada frame setelah undo tetap jadi langkah (bukan
    /// ditelan sebagai baseline) dan membuang redo.
    #[test]
    fn real_change_right_after_undo_is_recorded() {
        let mut s = fixture();
        let mut h = DiagramHistory::default();
        h.observe(&s, false, false);
        s.nodes[0].pos = pos2(50.0, 0.0);
        h.observe(&s, true, false);
        assert!(h.undo(&mut s));
        s.nodes[1].pos = pos2(5.0, 5.0);
        h.observe(&s, true, false);
        assert!(!h.can_redo());
        assert!(h.undo(&mut s));
        assert_eq!(pos_of(&s, "b"), pos2(0.0, 0.0));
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
