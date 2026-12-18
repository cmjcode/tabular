//! Pilihan beberapa tabel di kanvas diagram: hit test marquee, toggle, pangkas
//! id basi, kotak pembatas, dan geser bersama.
//!
//! Modul ini headless (tanpa `egui::Ui`, tanpa `window_egui`); hanya memakai
//! tipe geometri egui. Tabel milik link database (`diagram_links::is_linked_id`)
//! tidak pernah digeser.

use crate::diagram_links::is_linked_id;
use crate::models::structs::DiagramNode;
use eframe::egui;
use std::collections::BTreeSet;

fn node_rect(n: &DiagramNode) -> egui::Rect {
    egui::Rect::from_min_size(n.pos, n.size)
}

/// Tabel (bukan link) yang kotaknya beririsan dengan persegi marquee (koordinat diagram).
pub fn nodes_in_rect(nodes: &[DiagramNode], rect: egui::Rect) -> BTreeSet<String> {
    nodes
        .iter()
        .filter(|n| !is_linked_id(&n.id) && node_rect(n).intersects(rect))
        .map(|n| n.id.clone())
        .collect()
}

/// Tambah `id` ke pilihan, atau buang bila sudah ada.
pub fn toggle(sel: &mut BTreeSet<String>, id: &str) {
    if !sel.remove(id) {
        sel.insert(id.to_string());
    }
}

/// Id terpilih yang masih ada dan bukan link (buang id basi setelah schema sync/undo).
pub fn prune(sel: &mut BTreeSet<String>, nodes: &[DiagramNode]) {
    if sel.is_empty() {
        return;
    }
    sel.retain(|id| !is_linked_id(id) && nodes.iter().any(|n| &n.id == id));
}

/// Kotak pembatas tabel terpilih; `None` bila tidak ada yang terpilih.
pub fn bounds(nodes: &[DiagramNode], sel: &BTreeSet<String>) -> Option<egui::Rect> {
    nodes
        .iter()
        .filter(|n| sel.contains(&n.id))
        .map(node_rect)
        .reduce(|a, b| a.union(b))
}

/// Geser semua node terpilih (kecuali link) sejauh `delta`.
pub fn move_selected(nodes: &mut [DiagramNode], sel: &BTreeSet<String>, delta: egui::Vec2) {
    for n in nodes
        .iter_mut()
        .filter(|n| sel.contains(&n.id) && !is_linked_id(&n.id))
    {
        n.pos += delta;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    const LINKED: &str = "lnk_abcd1234::orders";

    pub(crate) fn node(id: &str, x: f32, y: f32, w: f32, h: f32) -> DiagramNode {
        DiagramNode {
            id: id.to_string(),
            title: id.to_string(),
            pos: pos2(x, y),
            size: vec2(w, h),
            ..Default::default()
        }
    }

    fn set(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn nodes_in_rect_uses_intersection_and_skips_linked() {
        let nodes = vec![
            node("a", 0.0, 0.0, 100.0, 100.0),
            node("b", 90.0, 90.0, 100.0, 100.0),
            node("c", 500.0, 500.0, 100.0, 100.0),
            node(LINKED, 10.0, 10.0, 100.0, 100.0),
        ];
        // Marquee hanya menyentuh pojok `b`: tetap terpilih (irisan, bukan penuh).
        let r = egui::Rect::from_min_max(pos2(-10.0, -10.0), pos2(95.0, 95.0));
        assert_eq!(nodes_in_rect(&nodes, r), set(&["a", "b"]));
    }

    #[test]
    fn toggle_adds_then_removes() {
        let mut s = BTreeSet::new();
        toggle(&mut s, "a");
        assert_eq!(s, set(&["a"]));
        toggle(&mut s, "a");
        assert!(s.is_empty());
    }

    #[test]
    fn prune_drops_missing_and_linked() {
        let nodes = vec![
            node("a", 0.0, 0.0, 10.0, 10.0),
            node(LINKED, 0.0, 0.0, 10.0, 10.0),
        ];
        let mut s = set(&["a", "gone", LINKED]);
        prune(&mut s, &nodes);
        assert_eq!(s, set(&["a"]));
    }

    #[test]
    fn bounds_of_empty_selection_is_none() {
        let nodes = vec![
            node("a", 0.0, 0.0, 10.0, 10.0),
            node("b", 50.0, 20.0, 10.0, 30.0),
        ];
        assert_eq!(bounds(&nodes, &BTreeSet::new()), None);
        assert_eq!(
            bounds(&nodes, &set(&["a", "b"])),
            Some(egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(60.0, 50.0)))
        );
    }

    #[test]
    fn move_selected_skips_linked() {
        let mut nodes = vec![
            node("a", 0.0, 0.0, 10.0, 10.0),
            node("b", 0.0, 0.0, 10.0, 10.0),
            node(LINKED, 0.0, 0.0, 10.0, 10.0),
        ];
        move_selected(&mut nodes, &set(&["a", LINKED]), vec2(5.0, 7.0));
        assert_eq!(nodes[0].pos, pos2(5.0, 7.0));
        assert_eq!(nodes[1].pos, pos2(0.0, 0.0));
        assert_eq!(nodes[2].pos, pos2(0.0, 0.0));
    }
}
