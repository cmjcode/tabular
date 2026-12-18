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
    // Set id sekali per panggilan: O(tabel + seleksi), bukan O(tabel x seleksi).
    let present: std::collections::HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    sel.retain(|id| !is_linked_id(id) && present.contains(id.as_str()));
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

/// Cara menyejajarkan tabel terpilih.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    CenterH,
    Right,
    Top,
    Middle,
    Bottom,
}

/// Sumbu distribusi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// Indeks node terpilih yang boleh bergerak (bukan link).
fn movers(nodes: &[DiagramNode], sel: &BTreeSet<String>) -> Vec<usize> {
    (0..nodes.len())
        .filter(|&i| sel.contains(&nodes[i].id) && !is_linked_id(&nodes[i].id))
        .collect()
}

/// Sejajarkan ke tepi/pusat kotak pembatas seleksi; lalu pisahkan yang bertumpuk
/// di sumbu lain dengan jarak `gap`, urutan dipertahankan. Butuh >= 2 tabel bergerak.
pub fn align(nodes: &mut [DiagramNode], sel: &BTreeSet<String>, how: Align, gap: f32) -> bool {
    let idx = movers(nodes, sel);
    if idx.len() < 2 {
        return false;
    }
    let Some(b) = bounds(nodes, sel) else {
        return false;
    };
    for &i in &idx {
        let n = &mut nodes[i];
        match how {
            Align::Left => n.pos.x = b.min.x,
            Align::CenterH => n.pos.x = b.center().x - n.size.x / 2.0,
            Align::Right => n.pos.x = b.max.x - n.size.x,
            Align::Top => n.pos.y = b.min.y,
            Align::Middle => n.pos.y = b.center().y - n.size.y / 2.0,
            Align::Bottom => n.pos.y = b.max.y - n.size.y,
        }
    }
    // Sejajar horizontal (kiri/tengah/kanan) menumpuk di sumbu y; sebaliknya di x.
    let vertical = matches!(how, Align::Left | Align::CenterH | Align::Right);
    separate(nodes, &idx, vertical, gap);
    true
}

/// Dorong tabel yang bertumpuk menjauh di satu sumbu (`vertical` = sumbu y),
/// urut posisi semula, dengan jarak `gap`.
fn separate(nodes: &mut [DiagramNode], idx: &[usize], vertical: bool, gap: f32) {
    let start = |n: &DiagramNode| if vertical { n.pos.y } else { n.pos.x };
    let mut order = idx.to_vec();
    order.sort_by(|&a, &b| {
        start(&nodes[a])
            .total_cmp(&start(&nodes[b]))
            .then_with(|| nodes[a].id.cmp(&nodes[b].id))
    });
    for k in 1..order.len() {
        let i = order[k];
        let ri = node_rect(&nodes[i]);
        let mut min_start = f32::NEG_INFINITY;
        for &j in &order[..k] {
            let rj = node_rect(&nodes[j]);
            // Hanya tabel yang beririsan di sumbu silang yang saling menghalangi.
            let cross_overlap = if vertical {
                ri.min.x < rj.max.x && rj.min.x < ri.max.x
            } else {
                ri.min.y < rj.max.y && rj.min.y < ri.max.y
            };
            if cross_overlap {
                min_start = min_start.max(if vertical { rj.max.y } else { rj.max.x } + gap);
            }
        }
        let n = &mut nodes[i];
        if vertical {
            n.pos.y = n.pos.y.max(min_start);
        } else {
            n.pos.x = n.pos.x.max(min_start);
        }
    }
}

/// Jarak antar-tepi sama; tabel pertama dan terakhir (urut posisi) tetap. Butuh >= 3.
pub fn distribute(nodes: &mut [DiagramNode], sel: &BTreeSet<String>, axis: Axis) -> bool {
    let mut idx = movers(nodes, sel);
    if idx.len() < 3 {
        return false;
    }
    let horizontal = axis == Axis::Horizontal;
    let start = |n: &DiagramNode| if horizontal { n.pos.x } else { n.pos.y };
    let len = |n: &DiagramNode| if horizontal { n.size.x } else { n.size.y };
    idx.sort_by(|&a, &b| {
        start(&nodes[a])
            .total_cmp(&start(&nodes[b]))
            .then_with(|| nodes[a].id.cmp(&nodes[b].id))
    });
    let first = &nodes[idx[0]];
    let last = &nodes[idx[idx.len() - 1]];
    let span = start(last) + len(last) - start(first);
    let total: f32 = idx.iter().map(|&i| len(&nodes[i])).sum();
    let gap = (span - total) / (idx.len() - 1) as f32;
    let mut cursor = start(first) + len(first) + gap;
    for &i in &idx[1..idx.len() - 1] {
        let l = len(&nodes[i]);
        if horizontal {
            nodes[i].pos.x = cursor;
        } else {
            nodes[i].pos.y = cursor;
        }
        cursor += l + gap;
    }
    true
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
    fn prune_on_large_diagram_keeps_present_ids() {
        let nodes: Vec<DiagramNode> = (0..2000)
            .map(|i| node(&format!("t{i}"), 0.0, 0.0, 10.0, 10.0))
            .collect();
        let mut s: BTreeSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
        s.insert("gone".into());
        prune(&mut s, &nodes);
        assert_eq!(s.len(), 2000);
        assert!(!s.contains("gone"));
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

    #[test]
    fn align_left_sets_same_x() {
        let mut nodes = vec![
            node("a", 10.0, 0.0, 100.0, 50.0),
            node("b", 50.0, 200.0, 100.0, 50.0),
            node("c", 90.0, 400.0, 100.0, 50.0),
        ];
        assert!(align(&mut nodes, &set(&["a", "b", "c"]), Align::Left, 20.0));
        assert!(nodes.iter().all(|n| n.pos.x == 10.0));
        // Tidak bertumpuk: y tetap.
        let ys: Vec<f32> = nodes.iter().map(|n| n.pos.y).collect();
        assert_eq!(ys, [0.0, 200.0, 400.0]);
    }

    #[test]
    fn align_left_separates_overlaps() {
        let mut nodes = vec![
            node("a", 10.0, 0.0, 100.0, 100.0),
            node("b", 90.0, 30.0, 100.0, 100.0),
        ];
        assert!(align(&mut nodes, &set(&["a", "b"]), Align::Left, 20.0));
        assert_eq!(nodes[0].pos, pos2(10.0, 0.0));
        assert_eq!(nodes[1].pos.x, 10.0);
        assert!(nodes[1].pos.y >= nodes[0].pos.y + nodes[0].size.y + 20.0);
    }

    #[test]
    fn align_center_uses_bounds_centre() {
        let mut nodes = vec![
            node("a", 0.0, 0.0, 100.0, 50.0),
            node("b", 200.0, 300.0, 50.0, 50.0),
        ];
        // Kotak pembatas x 0..250 → pusat 125.
        assert!(align(&mut nodes, &set(&["a", "b"]), Align::CenterH, 20.0));
        assert_eq!(nodes[0].pos.x + nodes[0].size.x / 2.0, 125.0);
        assert_eq!(nodes[1].pos.x + nodes[1].size.x / 2.0, 125.0);
    }

    #[test]
    fn align_bottom_matches_bottom_edges() {
        let mut nodes = vec![
            node("a", 0.0, 0.0, 100.0, 50.0),
            node("b", 300.0, 40.0, 100.0, 120.0),
        ];
        assert!(align(&mut nodes, &set(&["a", "b"]), Align::Bottom, 20.0));
        assert_eq!(nodes[0].pos.y + nodes[0].size.y, 160.0);
        assert_eq!(nodes[1].pos.y + nodes[1].size.y, 160.0);
        assert_eq!(nodes[0].pos.x, 0.0);
        assert_eq!(nodes[1].pos.x, 300.0);
    }

    #[test]
    fn align_top_separates_overlaps_horizontally() {
        let mut nodes = vec![
            node("a", 0.0, 0.0, 100.0, 50.0),
            node("b", 50.0, 200.0, 100.0, 50.0),
        ];
        assert!(align(&mut nodes, &set(&["a", "b"]), Align::Top, 20.0));
        assert_eq!(nodes[1].pos.y, 0.0);
        assert!(nodes[1].pos.x >= 120.0);
    }

    #[test]
    fn distribute_horizontal_equal_gaps() {
        let mut nodes = vec![
            node("a", 0.0, 0.0, 100.0, 50.0),
            node("b", 130.0, 0.0, 50.0, 50.0),
            node("c", 200.0, 0.0, 80.0, 50.0),
            node("d", 600.0, 0.0, 100.0, 50.0),
        ];
        assert!(distribute(
            &mut nodes,
            &set(&["a", "b", "c", "d"]),
            Axis::Horizontal
        ));
        assert_eq!(nodes[0].pos.x, 0.0);
        assert_eq!(nodes[3].pos.x, 600.0);
        let gaps: Vec<f32> = (0..3)
            .map(|i| nodes[i + 1].pos.x - (nodes[i].pos.x + nodes[i].size.x))
            .collect();
        for g in &gaps {
            assert!((g - gaps[0]).abs() <= 0.5, "{gaps:?}");
        }
    }

    #[test]
    fn distribute_vertical_equal_gaps() {
        let mut nodes = vec![
            node("a", 0.0, 0.0, 100.0, 40.0),
            node("b", 0.0, 50.0, 100.0, 40.0),
            node("c", 0.0, 400.0, 100.0, 40.0),
        ];
        assert!(distribute(
            &mut nodes,
            &set(&["a", "b", "c"]),
            Axis::Vertical
        ));
        assert_eq!(nodes[1].pos.y, 200.0);
    }

    #[test]
    fn align_with_one_table_is_noop() {
        let mut nodes = vec![
            node("a", 10.0, 0.0, 100.0, 50.0),
            node("b", 90.0, 0.0, 1.0, 1.0),
        ];
        assert!(!align(&mut nodes, &set(&["a"]), Align::Right, 20.0));
        assert_eq!(nodes[0].pos, pos2(10.0, 0.0));
    }

    #[test]
    fn distribute_needs_three() {
        let mut nodes = vec![
            node("a", 0.0, 0.0, 10.0, 10.0),
            node("b", 100.0, 0.0, 10.0, 10.0),
        ];
        assert!(!distribute(&mut nodes, &set(&["a", "b"]), Axis::Horizontal));
        assert_eq!(nodes[1].pos, pos2(100.0, 0.0));
    }

    #[test]
    fn align_skips_linked_tables() {
        let mut nodes = vec![
            node("a", 10.0, 0.0, 100.0, 50.0),
            node("b", 50.0, 200.0, 100.0, 50.0),
            node(LINKED, 500.0, 400.0, 100.0, 50.0),
        ];
        assert!(align(
            &mut nodes,
            &set(&["a", "b", LINKED]),
            Align::Left,
            20.0
        ));
        assert_eq!(nodes[2].pos, pos2(500.0, 400.0));
        // Hanya satu tabel host terpilih: tidak cukup untuk align.
        let mut two = vec![
            node("a", 10.0, 0.0, 10.0, 10.0),
            node(LINKED, 50.0, 0.0, 10.0, 10.0),
        ];
        assert!(!align(&mut two, &set(&["a", LINKED]), Align::Left, 20.0));
    }
}
