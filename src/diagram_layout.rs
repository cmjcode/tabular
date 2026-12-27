//! Tata letak berlapis ("Sugiyama-lite") yang mengikuti arah foreign key:
//! tabel yang dirujuk (parent) berada di lapis atas, tabel yang merujuk
//! (child) di bawahnya.
//!
//! Modul ini headless (tanpa `egui::Ui`, tanpa `window_egui`). Tabel milik
//! link database tidak pernah digeser.

use crate::diagram_links::is_linked_id;
use crate::models::structs::{DiagramNode, DiagramState};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Arah tata letak.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutDirection {
    /// Parent di atas, child di bawah.
    #[default]
    TopDown,
    /// Parent di kiri, child di kanan.
    LeftRight,
}

/// Jarak antar lapis.
const LAYER_GAP: f32 = 80.0;
/// Jarak antar tabel dalam satu lapis.
const NODE_GAP: f32 = 40.0;
/// Jarak antar komponen terhubung.
const COMPONENT_GAP: f32 = 120.0;
/// Jarak grid tabel tanpa relasi.
const GRID_GAP: f32 = 40.0;
/// Jumlah sapuan barycenter.
const SWEEPS: usize = 4;

/// Pasangan (child, parent) dari FK node (`DiagramNode::foreign_keys`) dan
/// `virtual_relations`; tanpa duplikat, tanpa self-reference.
pub fn relation_pairs(state: &DiagramState) -> Vec<(String, String)> {
    let ids: BTreeSet<&str> = state.nodes.iter().map(|n| n.id.as_str()).collect();
    let mut out: BTreeSet<(String, String)> = BTreeSet::new();
    let mut add = |child: &str, parent: &str| {
        if child != parent && ids.contains(child) && ids.contains(parent) {
            out.insert((child.to_string(), parent.to_string()));
        }
    };
    for n in &state.nodes {
        for fk in &n.foreign_keys {
            add(&n.id, &fk.referenced_table_name);
        }
    }
    for r in &state.virtual_relations {
        add(&r.child, &r.parent);
    }
    out.into_iter().collect()
}

/// Ukuran sepanjang sumbu lapis (`main`) dan sumbu dalam lapis (`cross`).
fn extent(size: emath::Vec2, dir: LayoutDirection) -> (f32, f32) {
    match dir {
        LayoutDirection::TopDown => (size.y, size.x),
        LayoutDirection::LeftRight => (size.x, size.y),
    }
}

fn to_pos(main: f32, cross: f32, dir: LayoutDirection) -> emath::Vec2 {
    match dir {
        LayoutDirection::TopDown => emath::vec2(cross, main),
        LayoutDirection::LeftRight => emath::vec2(main, cross),
    }
}

/// Susun `ids` (None = semua tabel non-link) berlapis: parent di lapis atas.
/// Posisi tabel lain tidak berubah; hasil dimulai di pojok kiri-atas kotak
/// pembatas tabel yang ditata (supaya tidak "melompat").
pub fn hierarchical_layout(
    nodes: &mut [DiagramNode],
    pairs: &[(String, String)],
    ids: Option<&BTreeSet<String>>,
    dir: LayoutDirection,
) {
    // Indeks node yang ditata, urut id supaya hasilnya deterministik.
    let mut chosen: Vec<usize> = (0..nodes.len())
        .filter(|&i| !is_linked_id(&nodes[i].id))
        .filter(|&i| ids.is_none_or(|s| s.contains(&nodes[i].id)))
        .collect();
    chosen.sort_by(|&a, &b| nodes[a].id.cmp(&nodes[b].id));
    chosen.dedup_by(|a, b| nodes[*a].id == nodes[*b].id);
    if chosen.is_empty() {
        return;
    }
    let Some(origin) = chosen
        .iter()
        .map(|&i| emath::Rect::from_min_size(nodes[i].pos, nodes[i].size))
        .reduce(|a, b| a.union(b))
        .map(|r| r.min)
    else {
        return;
    };

    // Graf lokal: k = posisi di `chosen`.
    let local: HashMap<&str, usize> = chosen
        .iter()
        .enumerate()
        .map(|(k, &i)| (nodes[i].id.as_str(), k))
        .collect();
    let n = chosen.len();
    let mut edges: BTreeSet<(usize, usize)> = BTreeSet::new(); // parent -> child
    for (child, parent) in pairs {
        if let (Some(&c), Some(&p)) = (local.get(child.as_str()), local.get(parent.as_str()))
            && c != p
        {
            edges.insert((p, c));
        }
    }

    // Komponen terhubung (union-find).
    let mut root: Vec<usize> = (0..n).collect();
    fn find(root: &mut [usize], mut x: usize) -> usize {
        while root[x] != x {
            root[x] = root[root[x]];
            x = root[x];
        }
        x
    }
    for &(p, c) in &edges {
        let (a, b) = (find(&mut root, p), find(&mut root, c));
        if a != b {
            root[a.max(b)] = a.min(b);
        }
    }
    let mut has_edge = vec![false; n];
    for &(p, c) in &edges {
        has_edge[p] = true;
        has_edge[c] = true;
    }
    let mut comps: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut isolated: Vec<usize> = Vec::new();
    for (k, &connected) in has_edge.iter().enumerate() {
        if connected {
            let r = find(&mut root, k);
            comps.entry(r).or_default().push(k);
        } else {
            isolated.push(k);
        }
    }
    let mut comps: Vec<Vec<usize>> = comps.into_values().collect();
    // Komponen terbesar dulu; seri tetap urut id anggota pertama.
    comps.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));

    let sizes: Vec<emath::Vec2> = chosen.iter().map(|&i| nodes[i].size).collect();
    let mut placed: Vec<emath::Vec2> = vec![emath::Vec2::ZERO; n];

    // Komponen berjajar di sumbu silang; `cursor` = awal komponen berikutnya.
    let mut cross_cursor = 0.0f32;
    let mut main_extent = 0.0f32;
    for comp in &comps {
        let (rel, comp_main, comp_cross) = layout_component(comp, &edges, &sizes, dir);
        for (k, off) in rel {
            placed[k] = to_pos(off.0, cross_cursor + off.1, dir);
        }
        cross_cursor += comp_cross + COMPONENT_GAP;
        main_extent = main_extent.max(comp_main);
    }

    // Tabel tanpa relasi: grid di bawah semuanya.
    if !isolated.is_empty() {
        let top = match dir {
            LayoutDirection::TopDown => main_extent,
            LayoutDirection::LeftRight => (cross_cursor - COMPONENT_GAP).max(0.0),
        };
        let top = if comps.is_empty() {
            0.0
        } else {
            top + COMPONENT_GAP
        };
        let cols = (isolated.len() as f32).sqrt().ceil().max(1.0) as usize;
        let mut y = top;
        for row in isolated.chunks(cols) {
            let mut x = 0.0;
            let mut row_h = 0.0f32;
            for &k in row {
                placed[k] = emath::vec2(x, y);
                x += sizes[k].x + GRID_GAP;
                row_h = row_h.max(sizes[k].y);
            }
            y += row_h + GRID_GAP;
        }
    }

    for (k, &i) in chosen.iter().enumerate() {
        nodes[i].pos = origin + placed[k];
    }
}

/// Tata seluruh tabel host berlapis dengan group tetap utuh. Anggota tiap
/// cluster group (group yang berbagi tabel digabung) ditata dulu menjadi satu
/// blok, lalu blok itu ikut tata letak sebagai satu "super-node" seukuran
/// kotak group-nya (`frame_pad` = padding sisi dan atas kotak group saat
/// render). Hasilnya kotak group tidak saling menumpuk. Tabel link tidak
/// pernah digeser.
pub fn hierarchical_layout_grouped(
    nodes: &mut [DiagramNode],
    pairs: &[(String, String)],
    dir: LayoutDirection,
    frame_pad: (f32, f32),
) {
    // Cluster group: union-find atas id group per tabel host.
    let mut group_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut parent: Vec<usize> = Vec::new();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut node_groups: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if is_linked_id(&n.id) {
            continue;
        }
        for gid in n.group_ids.iter().chain(n.group_id.as_ref()) {
            let next = group_index.len();
            let g = *group_index.entry(gid.clone()).or_insert_with(|| {
                parent.push(next);
                next
            });
            node_groups[i].push(g);
        }
        if let Some((&first, rest)) = node_groups[i].split_first() {
            for &g in rest {
                let (a, b) = (find(&mut parent, first), find(&mut parent, g));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
    }
    if group_index.is_empty() {
        hierarchical_layout(nodes, pairs, None, dir);
        return;
    }
    let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, gs) in node_groups.iter().enumerate() {
        if let Some(&g) = gs.first() {
            let root = find(&mut parent, g);
            clusters.entry(root).or_default().push(i);
        }
    }
    // Urutan cluster deterministik: id anggota terkecil.
    let mut clusters: Vec<Vec<usize>> = clusters.into_values().collect();
    for c in &mut clusters {
        c.sort_by(|&a, &b| nodes[a].id.cmp(&nodes[b].id));
    }
    clusters.sort_by(|a, b| nodes[a[0]].id.cmp(&nodes[b[0]].id));

    let (side, top) = frame_pad;
    let mut proxies: Vec<DiagramNode> = Vec::new();
    // id tabel -> id super-node (tabel tanpa group memakai id-nya sendiri).
    let mut proxy_of: HashMap<String, String> = HashMap::new();
    let mut member_of: Vec<Option<usize>> = vec![None; nodes.len()];
    for (k, members) in clusters.iter().enumerate() {
        let ids: BTreeSet<String> = members.iter().map(|&i| nodes[i].id.clone()).collect();
        hierarchical_layout(nodes, pairs, Some(&ids), dir);
        let Some(bbox) = members
            .iter()
            .map(|&i| emath::Rect::from_min_size(nodes[i].pos, nodes[i].size))
            .reduce(|a, b| a.union(b))
        else {
            continue;
        };
        let proxy_id = format!("\u{1}group{k:06}");
        for &i in members {
            proxy_of.insert(nodes[i].id.clone(), proxy_id.clone());
            member_of[i] = Some(proxies.len());
        }
        proxies.push(DiagramNode {
            id: proxy_id,
            pos: bbox.min - emath::vec2(side, top),
            size: bbox.size() + emath::vec2(2.0 * side, top + side),
            ..Default::default()
        });
    }
    let mut solo_of: Vec<Option<usize>> = vec![None; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if is_linked_id(&n.id) || member_of[i].is_some() {
            continue;
        }
        proxy_of.insert(n.id.clone(), n.id.clone());
        solo_of[i] = Some(proxies.len());
        proxies.push(DiagramNode {
            id: n.id.clone(),
            pos: n.pos,
            size: n.size,
            ..Default::default()
        });
    }
    let proxy_pairs: Vec<(String, String)> = pairs
        .iter()
        .filter_map(|(c, p)| Some((proxy_of.get(c)?.clone(), proxy_of.get(p)?.clone())))
        .filter(|(c, p)| c != p)
        .collect();
    let before: Vec<emath::Pos2> = proxies.iter().map(|p| p.pos).collect();
    hierarchical_layout(&mut proxies, &proxy_pairs, None, dir);
    for (i, n) in nodes.iter_mut().enumerate() {
        if let Some(k) = member_of[i] {
            n.pos += proxies[k].pos - before[k];
        } else if let Some(k) = solo_of[i] {
            n.pos = proxies[k].pos;
        }
    }
}

/// Tata satu komponen. Mengembalikan posisi relatif `(main, cross)` per node
/// lokal, panjang total di sumbu lapis, dan lebar total di sumbu silang.
fn layout_component(
    comp: &[usize],
    all_edges: &BTreeSet<(usize, usize)>,
    sizes: &[emath::Vec2],
    dir: LayoutDirection,
) -> (Vec<(usize, (f32, f32))>, f32, f32) {
    let in_comp: BTreeSet<usize> = comp.iter().copied().collect();
    let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &(p, c) in all_edges {
        if in_comp.contains(&p) {
            out.entry(p).or_default().push(c);
        }
    }

    // 1. Patahkan siklus: DFS iteratif urut id; back edge dibalik.
    let mut state: HashMap<usize, u8> = HashMap::new(); // 1 = di stack, 2 = selesai
    let mut dag: BTreeSet<(usize, usize)> = BTreeSet::new();
    for &start in comp {
        if state.contains_key(&start) {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        state.insert(start, 1);
        while let Some(&mut (u, ref mut next)) = stack.last_mut() {
            let children = out.get(&u).map(Vec::as_slice).unwrap_or(&[]);
            if *next < children.len() {
                let v = children[*next];
                *next += 1;
                match state.get(&v).copied() {
                    None => {
                        dag.insert((u, v));
                        state.insert(v, 1);
                        stack.push((v, 0));
                    }
                    Some(1) => {
                        // Back edge: dibalik supaya graf jadi DAG.
                        if !dag.contains(&(u, v)) {
                            dag.insert((v, u));
                        }
                    }
                    _ => {
                        dag.insert((u, v));
                    }
                }
            } else {
                state.insert(u, 2);
                stack.pop();
            }
        }
    }
    // Pasangan dua arah yang tersisa (u,v)+(v,u) cukup satu.
    let dag: BTreeSet<(usize, usize)> = dag
        .iter()
        .copied()
        .filter(|&(u, v)| !(dag.contains(&(v, u)) && u > v))
        .collect();

    // 2. Lapis = jalur terpanjang dari akar (Kahn).
    let mut indeg: BTreeMap<usize, usize> = comp.iter().map(|&k| (k, 0)).collect();
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut parents: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &(p, c) in &dag {
        *indeg.entry(c).or_default() += 1;
        children.entry(p).or_default().push(c);
        parents.entry(c).or_default().push(p);
    }
    let mut layer: BTreeMap<usize, usize> = comp.iter().map(|&k| (k, 0)).collect();
    let mut queue: std::collections::VecDeque<usize> = indeg
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(k, _)| *k)
        .collect();
    while let Some(u) = queue.pop_front() {
        let lu = layer[&u];
        if let Some(cs) = children.get(&u) {
            for &c in cs {
                let lc = layer.get_mut(&c).expect("node in component");
                *lc = (*lc).max(lu + 1);
                let d = indeg.get_mut(&c).expect("node in component");
                *d -= 1;
                if *d == 0 {
                    queue.push_back(c);
                }
            }
        }
    }
    let depth = layer.values().copied().max().unwrap_or(0) + 1;
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); depth];
    for &k in comp {
        layers[layer[&k]].push(k); // `comp` sudah urut id
    }

    // 3. Urutan dalam lapis: sapuan barycenter, sort stabil.
    let neighbours = |k: usize, up: bool| -> &[usize] {
        let m = if up { &parents } else { &children };
        m.get(&k).map(Vec::as_slice).unwrap_or(&[])
    };
    for sweep in 0..SWEEPS {
        let down = sweep % 2 == 0;
        let order: Vec<usize> = if down {
            (1..depth).collect()
        } else {
            (0..depth.saturating_sub(1)).rev().collect()
        };
        for l in order {
            let reference = if down { l - 1 } else { l + 1 };
            let index: HashMap<usize, usize> = layers[reference]
                .iter()
                .enumerate()
                .map(|(i, &k)| (k, i))
                .collect();
            let current: Vec<usize> = layers[l].clone();
            let mut keyed: Vec<(f32, usize)> = current
                .iter()
                .enumerate()
                .map(|(pos, &k)| {
                    let idx: Vec<usize> = neighbours(k, down)
                        .iter()
                        .filter_map(|nb| index.get(nb).copied())
                        .collect();
                    let key = if idx.is_empty() {
                        pos as f32
                    } else {
                        idx.iter().sum::<usize>() as f32 / idx.len() as f32
                    };
                    (key, k)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            layers[l] = keyed.into_iter().map(|(_, k)| k).collect();
        }
    }

    // 4. Koordinat: tiap lapis dipusatkan pada lapis terlebar.
    let widths: Vec<f32> = layers
        .iter()
        .map(|ls| {
            ls.iter().map(|&k| extent(sizes[k], dir).1).sum::<f32>()
                + NODE_GAP * ls.len().saturating_sub(1) as f32
        })
        .collect();
    let widest = widths.iter().copied().fold(0.0f32, f32::max);
    let mut result = Vec::with_capacity(comp.len());
    let mut main = 0.0f32;
    for (l, ls) in layers.iter().enumerate() {
        let thickness = ls
            .iter()
            .map(|&k| extent(sizes[k], dir).0)
            .fold(0.0f32, f32::max);
        let mut cross = (widest - widths[l]) / 2.0;
        for &k in ls {
            result.push((k, (main, cross)));
            cross += extent(sizes[k], dir).1 + NODE_GAP;
        }
        main += thickness + LAYER_GAP;
    }
    (result, (main - LAYER_GAP).max(0.0), widest)
}

/// Tambahkan tabel `ids` ke group `gid`. Bila `arrange`, tabel baru yang
/// belum punya group lain disusun dalam grid tepat di bawah isi group (atau
/// di posisi group kosong). Mengembalikan jumlah tabel yang benar-benar baru.
pub fn add_tables_to_group(
    state: &mut DiagramState,
    gid: &str,
    ids: &[String],
    arrange: bool,
) -> usize {
    let Some(group) = state.groups.iter().find(|g| g.id == gid) else {
        return 0;
    };
    let manual_pos = group.manual_pos;
    let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();

    // Batas isi group saat ini.
    let mut extent: Option<emath::Rect> = None;
    for n in state.nodes.iter().filter(|n| n.is_in_group(gid)) {
        let r = emath::Rect::from_min_size(n.pos, n.size);
        extent = Some(extent.map_or(r, |e| e.union(r)));
    }
    let anchor = match (extent, manual_pos) {
        (Some(e), _) => emath::pos2(e.min.x, e.max.y + 60.0),
        (None, Some(p)) => p + emath::vec2(20.0, 50.0),
        (None, None) => emath::pos2(0.0, 0.0),
    };

    let new_idx: Vec<usize> = state
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| wanted.contains(n.id.as_str()) && !n.is_in_group(gid))
        .map(|(i, _)| i)
        .collect();
    if new_idx.is_empty() {
        return 0;
    }
    // Hanya tabel yang belum punya group dipindahkan: memindahkan anggota group
    // lain akan merusak kotak group tersebut.
    let movable: Vec<usize> = new_idx
        .iter()
        .copied()
        .filter(|&i| {
            let n = &state.nodes[i];
            n.group_ids.is_empty() && n.group_id.is_none()
        })
        .collect();

    if arrange && !movable.is_empty() {
        let cols = (movable.len() as f32).sqrt().ceil().max(1.0) as usize;
        let cell = movable
            .iter()
            .fold(emath::Vec2::ZERO, |acc, &i| acc.max(state.nodes[i].size))
            + emath::vec2(40.0, 40.0);
        for (k, &i) in movable.iter().enumerate() {
            state.nodes[i].pos =
                anchor + emath::vec2((k % cols) as f32 * cell.x, (k / cols) as f32 * cell.y);
        }
    }
    for &i in &new_idx {
        state.nodes[i].add_to_group(gid.to_string());
    }
    if arrange && state.prevent_overlap {
        crate::diagram_arrange::resolve_all_overlaps(&mut state.nodes, 20.0, Some(gid));
    }
    state.save_requested = true;
    log::info!("[DIAGRAM] added {} table(s) to group {gid}", new_idx.len());
    new_idx.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::ForeignKey;
    use emath::{pos2, vec2};

    fn node(id: &str, x: f32, y: f32) -> DiagramNode {
        DiagramNode {
            id: id.to_string(),
            title: id.to_string(),
            pos: pos2(x, y),
            size: vec2(150.0, 100.0),
            ..Default::default()
        }
    }

    fn fk(child: &str, parent: &str) -> ForeignKey {
        ForeignKey {
            constraint_name: format!("fk_{child}_{parent}"),
            table_name: child.to_string(),
            column_name: format!("{parent}_id"),
            referenced_table_name: parent.to_string(),
            referenced_column_name: "id".to_string(),
        }
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(c, p)| (c.to_string(), p.to_string()))
            .collect()
    }

    fn get<'a>(nodes: &'a [DiagramNode], id: &str) -> &'a DiagramNode {
        nodes.iter().find(|n| n.id == id).expect("node")
    }

    #[test]
    fn relation_pairs_merge_fk_and_virtual_without_duplicates() {
        let mut state = DiagramState::default();
        let mut orders = node("orders", 0.0, 0.0);
        orders.foreign_keys = vec![fk("orders", "users"), fk("orders", "orders")];
        state.nodes = vec![orders, node("users", 0.0, 0.0), node("items", 0.0, 0.0)];
        state
            .virtual_relations
            .push(crate::models::structs::VirtualRelation {
                child: "orders".into(),
                child_column: "user_id".into(),
                parent: "users".into(),
                parent_column: "id".into(),
                origin: crate::models::structs::RelationOrigin::Manual,
            });
        state
            .virtual_relations
            .push(crate::models::structs::VirtualRelation {
                child: "items".into(),
                child_column: "order_id".into(),
                parent: "orders".into(),
                parent_column: "id".into(),
                origin: crate::models::structs::RelationOrigin::Manual,
            });
        assert_eq!(
            relation_pairs(&state),
            pairs(&[("items", "orders"), ("orders", "users")])
        );
    }

    #[test]
    fn parent_is_above_child() {
        let mut nodes = vec![node("orders", 0.0, 0.0), node("users", 500.0, 900.0)];
        hierarchical_layout(
            &mut nodes,
            &pairs(&[("orders", "users")]),
            None,
            LayoutDirection::TopDown,
        );
        let (o, u) = (get(&nodes, "orders"), get(&nodes, "users"));
        assert!(
            u.pos.y + u.size.y < o.pos.y,
            "users {:?} orders {:?}",
            u.pos,
            o.pos
        );
    }

    #[test]
    fn chain_has_one_node_per_layer() {
        let mut nodes = vec![
            node("a", 0.0, 0.0),
            node("b", 0.0, 0.0),
            node("c", 0.0, 0.0),
        ];
        // c -> b -> a (a paling atas)
        hierarchical_layout(
            &mut nodes,
            &pairs(&[("b", "a"), ("c", "b")]),
            None,
            LayoutDirection::TopDown,
        );
        let ys: Vec<f32> = ["a", "b", "c"]
            .iter()
            .map(|id| get(&nodes, id).pos.y)
            .collect();
        assert!(ys[0] < ys[1] && ys[1] < ys[2], "{ys:?}");
    }

    #[test]
    fn cycle_and_self_reference_terminate() {
        let mut nodes = vec![node("a", 0.0, 0.0), node("b", 0.0, 0.0)];
        hierarchical_layout(
            &mut nodes,
            &pairs(&[("a", "b"), ("b", "a"), ("a", "a")]),
            None,
            LayoutDirection::TopDown,
        );
        assert!(
            nodes
                .iter()
                .all(|n| n.pos.x.is_finite() && n.pos.y.is_finite())
        );
        assert!(!crate::diagram_arrange::check_nodes_overlap(&nodes, 0.0));
    }

    #[test]
    fn isolated_tables_go_below() {
        let mut nodes = vec![
            node("a", 0.0, 0.0),
            node("b", 0.0, 0.0),
            node("lonely", 0.0, 0.0),
        ];
        hierarchical_layout(
            &mut nodes,
            &pairs(&[("b", "a")]),
            None,
            LayoutDirection::TopDown,
        );
        let b = get(&nodes, "b");
        assert!(get(&nodes, "lonely").pos.y > b.pos.y + b.size.y);
    }

    #[test]
    fn result_has_no_overlaps() {
        let mut nodes: Vec<DiagramNode> = (0..12)
            .map(|i| node(&format!("t{i:02}"), 0.0, 0.0))
            .collect();
        nodes[3].size = vec2(260.0, 300.0);
        let rels = pairs(&[
            ("t01", "t00"),
            ("t02", "t00"),
            ("t03", "t01"),
            ("t04", "t01"),
            ("t05", "t02"),
            ("t06", "t05"),
            ("t07", "t08"),
            ("t09", "t08"),
        ]);
        hierarchical_layout(&mut nodes, &rels, None, LayoutDirection::TopDown);
        assert!(!crate::diagram_arrange::check_nodes_overlap(&nodes, 0.0));
        hierarchical_layout(&mut nodes, &rels, None, LayoutDirection::LeftRight);
        assert!(!crate::diagram_arrange::check_nodes_overlap(&nodes, 0.0));
    }

    #[test]
    fn layout_is_deterministic() {
        let make = || -> Vec<DiagramNode> {
            (0..8)
                .map(|i| node(&format!("t{i}"), i as f32 * 7.0, 3.0))
                .collect()
        };
        let rels = pairs(&[
            ("t1", "t0"),
            ("t2", "t0"),
            ("t3", "t1"),
            ("t3", "t2"),
            ("t5", "t4"),
        ]);
        let mut a = make();
        let mut b = make();
        b.reverse();
        hierarchical_layout(&mut a, &rels, None, LayoutDirection::TopDown);
        hierarchical_layout(&mut b, &rels, None, LayoutDirection::TopDown);
        for n in &a {
            assert_eq!(n.pos, get(&b, &n.id).pos, "{}", n.id);
        }
    }

    #[test]
    fn only_selected_ids_move() {
        let mut nodes = vec![
            node("a", 0.0, 0.0),
            node("b", 300.0, 0.0),
            node("other", 1000.0, 1000.0),
        ];
        let sel: BTreeSet<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
        hierarchical_layout(
            &mut nodes,
            &pairs(&[("b", "a"), ("other", "a")]),
            Some(&sel),
            LayoutDirection::TopDown,
        );
        assert_eq!(get(&nodes, "other").pos, pos2(1000.0, 1000.0));
        // Hasil dimulai di pojok kiri-atas kotak pembatas yang ditata.
        let min_x = nodes[..2].iter().map(|n| n.pos.x).fold(f32::MAX, f32::min);
        let min_y = nodes[..2].iter().map(|n| n.pos.y).fold(f32::MAX, f32::min);
        assert_eq!((min_x, min_y), (0.0, 0.0));
        assert!(get(&nodes, "a").pos.y < get(&nodes, "b").pos.y);
    }

    #[test]
    fn linked_tables_never_move() {
        let linked = crate::diagram_links::namespaced("lnk_abcd1234", "users");
        let mut nodes = vec![node("orders", 0.0, 0.0), node(&linked, 777.0, 888.0)];
        hierarchical_layout(
            &mut nodes,
            &pairs(&[("orders", &linked)]),
            None,
            LayoutDirection::TopDown,
        );
        assert_eq!(get(&nodes, &linked).pos, pos2(777.0, 888.0));
    }

    #[test]
    fn left_right_puts_parent_left() {
        let mut nodes = vec![node("orders", 0.0, 0.0), node("users", 0.0, 0.0)];
        hierarchical_layout(
            &mut nodes,
            &pairs(&[("orders", "users")]),
            None,
            LayoutDirection::LeftRight,
        );
        let (o, u) = (get(&nodes, "orders"), get(&nodes, "users"));
        assert!(u.pos.x + u.size.x < o.pos.x);
    }

    /// Benchmark manual: `cargo test --release --lib layout_2000_tables_is_fast -- --ignored`.
    #[test]
    #[ignore]
    fn layout_2000_tables_is_fast() {
        let mut nodes: Vec<DiagramNode> = (0..2000)
            .map(|i| node(&format!("t{i:04}"), 0.0, 0.0))
            .collect();
        let mut rels = Vec::new();
        for i in 1..2000usize {
            rels.push((format!("t{i:04}"), format!("t{:04}", (i * 7) % i.max(1))));
            if rels.len() < 3000 && i % 2 == 0 {
                rels.push((format!("t{i:04}"), format!("t{:04}", i / 2)));
            }
        }
        while rels.len() < 3000 {
            let i = rels.len() % 1999 + 1;
            rels.push((format!("t{:04}", i), format!("t{:04}", (i + 13) % 2000)));
        }
        let started = std::time::Instant::now();
        hierarchical_layout(&mut nodes, &rels, None, LayoutDirection::TopDown);
        let took = started.elapsed();
        eprintln!(
            "layout of 2000 tables / {} relations took {took:?}",
            rels.len()
        );
        assert!(took.as_secs_f32() < 1.0, "took {took:?}");
    }
}
