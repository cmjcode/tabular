//! Tata letak diagram tanpa UI: auto arrange, penyelesaian tumpang tindih, fit ke
//! tampilan, dan aksi/format yang dikirim kanvas ke aplikasi. Kanvas egui-nya ada di
//! `crate::diagram_view`, yang me-re-export modul ini.

use crate::models::structs::{DiagramNode, DiagramState};
use std::collections::HashMap;

/// Palet warna group (tanpa duplikat), dipakai menu warna, grouping otomatis,
/// dan group hasil impor Mermaid.
pub const GROUP_COLORS: [ecolor::Color32; 20] = [
    ecolor::Color32::from_rgb(100, 149, 237), // Cornflower Blue
    ecolor::Color32::from_rgb(60, 179, 113),  // Medium Sea Green
    ecolor::Color32::from_rgb(205, 92, 92),   // Indian Red
    ecolor::Color32::from_rgb(218, 165, 32),  // Goldenrod
    ecolor::Color32::from_rgb(147, 112, 219), // Medium Purple
    ecolor::Color32::from_rgb(70, 130, 180),  // Steel Blue
    ecolor::Color32::from_rgb(255, 127, 80),  // Coral
    ecolor::Color32::from_rgb(255, 105, 180), // Hot Pink
    ecolor::Color32::from_rgb(0, 206, 209),   // Dark Turquoise
    ecolor::Color32::from_rgb(123, 104, 238), // Medium Slate Blue
    ecolor::Color32::from_rgb(50, 205, 50),   // Lime Green
    ecolor::Color32::from_rgb(255, 165, 0),   // Orange
    ecolor::Color32::from_rgb(106, 90, 205),  // Slate Blue
    ecolor::Color32::from_rgb(255, 99, 71),   // Tomato
    ecolor::Color32::from_rgb(64, 224, 208),  // Turquoise
    ecolor::Color32::from_rgb(238, 130, 238), // Violet
    ecolor::Color32::from_rgb(255, 215, 0),   // Gold
    ecolor::Color32::from_rgb(0, 250, 154),   // Medium Spring Green
    ecolor::Color32::from_rgb(138, 43, 226),  // Blue Violet
    ecolor::Color32::from_rgb(255, 140, 0),   // Dark Orange
];

/// Format gambar ekspor diagram (bukan `ImageFormat`, bentrok dengan `image`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramImageFormat {
    Png,
    Pdf,
}

/// Format berkas impor tabel dan relasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramImportFormat {
    Dbml,
    Ddl,
}

/// Aksi dari toolbar diagram yang butuh state aplikasi (toast, vault, database).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagramAction {
    /// Simpan diagram ke tabel `diagram_by_tabular` di database target (dan
    /// cache lokal, plus Obsidian vault bila aktif).
    Save,
    /// Simpan skema sebagai catatan Mermaid di vault Obsidian.
    SaveToVault,
    /// Bandingkan ulang diagram dengan versi di `diagram_by_tabular` (merge
    /// otomatis atau popup merge bila ada konflik).
    SyncWithDatabase,
    /// Buka dialog untuk me-link database lain sebagai kontainer di kanvas.
    OpenLinkDatabaseModal,
    /// Muat ulang isi kontainer link database (`None` = semua link).
    RefreshLinks(Option<String>),
    /// Arahkan link database ke koneksi lain (id node & relasi tetap).
    RelinkDatabase(String),
    /// Buka tab diagram sumber sebuah link database.
    OpenLinkedDiagram(String),
    /// Buka tab baru berisi tabel ini dan tabel yang berelasi saja.
    OpenFocusInNewTab(String),
    /// Pindai repository milik group ini dan sarankan tabel untuk ditambahkan.
    SuggestGroupTables(String),
    /// Buka tab baru berisi seluruh tabel anggota group (id group).
    OpenGroupInNewTab(String),
    /// Buka tab baru berisi flow card endpoint ini (id card) dan semua
    /// tabel yang tertaut dengannya.
    OpenFlowInNewTab(String),
    /// Buka dialog konfigurasi Group & Sub Group tabel berbasis komentar.
    ConfigureTableGroups,
    /// Ambil ulang skema live supaya group dari komentar tabel dibangun lagi.
    ReloadSchema,
    /// Buka request HTTP API sebuah endpoint yang tertaut ke tabel.
    OpenEndpointRequest {
        request_id: Option<String>,
        label: String,
    },
    /// Tampilkan folder HTTP API yang repository-nya sama dengan group ini.
    ShowLinkedHttpFolders(String),
    /// Generate alur bisnis dengan AI. `card_ids` kosong = semua card milik
    /// repository group `group_id` (atau semua card bila `group_id` juga
    /// kosong). `force` = generate ulang meski file sumbernya tidak berubah.
    GenerateFlows {
        group_id: Option<String>,
        card_ids: Vec<String>,
        force: bool,
    },
    /// Ekspor PNG/PDF: aplikasi memilih path lalu render dan tulis di latar.
    ExportImage(DiagramImageFormat),
    /// Ekspor DBML ke berkas (ditulis di latar).
    ExportDbml,
    /// Ekspor data dictionary (Markdown/HTML/PDF) di latar.
    ExportDataDictionary,
    /// Buka skrip DDL dari design tabel di tab SQL baru (tidak dijalankan).
    GenerateDdl,
    /// Impor tabel dan relasi dari berkas (dibaca dan di-parse di latar).
    ImportFile(DiagramImportFormat),
    Info(String),
    /// Pemberitahuan netral (toast info, bukan sukses), mis. "Nothing to undo".
    Notice(String),
    Error(String),
}

/// Rasio lebar : tinggi hasil auto-arrange: persegi.
pub const ARRANGE_ASPECT: f32 = 1.0;

/// Rasio dalam rentang `ARRANGE_ASPECT / tol ..= ARRANGE_ASPECT * tol`
/// dianggap sudah persegi.
pub const ARRANGE_ASPECT_TOLERANCE: f32 = 1.15;

/// Jarak antar blok (group atau tabel tanpa group) hasil "Auto Arrange".
pub const ARRANGE_GAP: f32 = 40.0;

/// Jarak kosong maksimal antar blok (group atau tabel tanpa group).
pub const BLOCK_MAX_GAP: f32 = 80.0;

pub const DEFAULT_ZOOM: f32 = 1.0;

/// Jarak kosong maksimal antar tabel di dalam satu group (world unit).
pub const GROUP_MAX_GAP: f32 = 40.0;

/// Padding kotak group di sekitar anggotanya (world unit), sama dengan saat
/// render: 20 di sisi, plus judul 30 dan offset judul maksimal 16 di atas.
pub const GROUP_SIDE_PAD: f32 = 20.0;

pub const GROUP_TOP_PAD: f32 = GROUP_SIDE_PAD + 30.0 + 16.0;

/// Zoom terkecil. Cukup jauh supaya diagram ratusan tabel muat di layar;
/// di zoom kecil tampilan beralih ke kartu ringkas / overview (lihat
/// `diagram_lod::Lod`).
pub const MIN_ZOOM: f32 = 0.1;

/// Aksi menu "Auto Arrange": susun ulang seluruh diagram (smart layout),
/// lalu rapatkan group dan hilangkan tumpang tindih.
pub fn auto_arrange(state: &mut DiagramState) {
    auto_layout_host(state);
    compact_and_resolve_overlaps(&mut state.nodes, 20.0);
    square_up(&mut state.nodes, 20.0);
}

/// Auto-arrange tabel host saja; kontainer link database lalu dijajarkan di
/// kanannya (posisi tabel di dalam kontainer milik diagram sumber).
pub fn auto_layout_host(state: &mut DiagramState) {
    if state.linked_databases.is_empty() {
        perform_auto_layout(state);
        return;
    }
    let (linked, host): (Vec<DiagramNode>, Vec<DiagramNode>) = std::mem::take(&mut state.nodes)
        .into_iter()
        .partition(|n| crate::diagram_links::is_linked_id(&n.id));
    state.nodes = host;
    perform_auto_layout(state);
    state.nodes.extend(linked);
    crate::diagram_links::restack_links(state);
}

/// Cek apakah ada dua group yang tidak beririsan (tidak berbagi tabel) saling
/// tumpang tindih dalam batas padding.
pub fn check_groups_overlap(nodes: &[DiagramNode], padding: f32) -> bool {
    let (group_cluster, _) = group_clusters(nodes);
    let half_pad = padding.max(0.0) / 2.0;
    let rects = group_world_rects(nodes, &group_cluster);
    rects.iter().enumerate().any(|(i, (_, ci, ri))| {
        rects[(i + 1)..].iter().any(|(_, cj, rj)| {
            let inter = ri.expand(half_pad).intersect(rj.expand(half_pad));
            ci != cj && inter.width() > 0.0 && inter.height() > 0.0
        })
    })
}

/// Rapatkan isi group, pisahkan yang tumpang tindih, lalu rapatkan jarak
/// antar group dan tabel tanpa group.
pub fn compact_and_resolve_overlaps(nodes: &mut [DiagramNode], padding: f32) {
    compact_groups(nodes, GROUP_MAX_GAP.max(padding));
    resolve_all_overlaps(nodes, padding, None);
    compact_blocks(nodes, BLOCK_MAX_GAP.max(padding));
    resolve_all_overlaps(nodes, padding, None);
}

/// Rapatkan antar blok: tiap cluster group digeser utuh sebagai satu kotak,
/// tabel tanpa group sebagai kotak sendiri. Tabel link database dan cluster
/// yang memuatnya tidak digeser.
pub fn compact_blocks(nodes: &mut [DiagramNode], max_gap: f32) {
    move_blocks(nodes, |rects| compact_rects(rects, max_gap));
}

/// Rapatkan tabel di dalam tiap group agar celah kosong di antaranya tidak
/// melebihi `max_gap`, sehingga group tidak makan tempat. Sudut kiri-atas
/// group tetap di tempat. Cluster yang berisi tabel link database tidak disentuh.
pub fn compact_groups(nodes: &mut [DiagramNode], max_gap: f32) {
    let (group_cluster, node_cluster) = group_clusters(nodes);
    let cluster_count = group_cluster.values().max().map_or(0, |m| m + 1);
    let pinned = pinned_clusters(nodes, &node_cluster, cluster_count);

    for c in (0..cluster_count).filter(|&c| !pinned[c]) {
        let members: Vec<usize> = (0..nodes.len())
            .filter(|&i| node_cluster[i] == Some(c))
            .collect();
        let rects: Vec<emath::Rect> = members
            .iter()
            .map(|&i| emath::Rect::from_min_size(nodes[i].pos, nodes[i].size))
            .collect();
        for (&i, off) in members.iter().zip(compact_rects(&rects, max_gap)) {
            nodes[i].pos += off;
        }
    }
}

/// Hitung pergeseran tiap kotak agar celah kosong di antaranya tidak melebihi
/// `max_gap`. Dipadatkan per sumbu (x lalu y) dengan sapuan: urutan relatif
/// tetap, kotak yang semula tidak bertumpuk tetap tidak bertumpuk, dan kotak
/// paling kiri/atas tetap di tempat.
pub(crate) fn compact_rects(rects: &[emath::Rect], max_gap: f32) -> Vec<emath::Vec2> {
    let max_gap = max_gap.max(0.0);
    let mut offsets = vec![emath::Vec2::ZERO; rects.len()];
    for axis in [0usize, 1] {
        let mut order: Vec<usize> = (0..rects.len()).collect();
        order.sort_by(|&a, &b| rects[a].min[axis].total_cmp(&rects[b].min[axis]));

        let mut frontier: Option<f32> = None;
        let mut shift = 0.0;
        for &i in &order {
            let s = rects[i].min[axis] - shift;
            if let Some(f) = frontier
                && s > f + max_gap
            {
                shift += s - (f + max_gap);
            }
            offsets[i][axis] = -shift;
            let end = rects[i].max[axis] - shift;
            frontier = Some(frontier.map_or(end, |f| f.max(end)));
        }
    }
    offsets
}

/// Titik tengah jendela seukuran `visible` (koordinat diagram) yang memuat
/// tabel terbanyak. Kandidatnya titik tengah tiap tabel; hasil imbang
/// dimenangkan kandidat pertama supaya deterministik.
pub(crate) fn densest_view_center(
    nodes: &[DiagramNode],
    visible: emath::Vec2,
) -> Option<emath::Pos2> {
    let centers: Vec<emath::Pos2> = nodes.iter().map(|n| n.pos + n.size / 2.0).collect();
    // Diagram sangat besar: kandidat dijarangkan agar tetap ringan.
    let step = (centers.len() / 1500).max(1);
    let mut best: Option<(usize, emath::Pos2)> = None;
    for candidate in centers.iter().step_by(step) {
        let window = emath::Rect::from_center_size(*candidate, visible);
        let (count, sum) = centers
            .iter()
            .filter(|c| window.contains(**c))
            .fold((0usize, emath::Vec2::ZERO), |(n, sum), c| {
                (n + 1, sum + c.to_vec2())
            });
        if best.is_none_or(|(n, _)| count > n) {
            // Pusatkan ke rata-rata tabel di jendela, bukan ke tabel kandidat.
            best = Some((count, (sum / count.max(1) as f32).to_pos2()));
        }
    }
    best.map(|(_, center)| center)
}

/// Zoom sampai seluruh diagram muat di viewport, lalu pusatkan. Tidak
/// memperbesar melebihi zoom normal.
pub fn fit_diagram(state: &mut DiagramState, view_size: emath::Vec2) {
    let Some(mut bounds) = crate::diagram_lod::content_bounds(&state.nodes) else {
        state.pan = emath::Vec2::ZERO;
        return;
    };
    // Card sorotan di samping tabelnya ikut termuat.
    if crate::diagram_flow_layout::cards_visible(state) {
        let frame = crate::diagram_flow_layout::FlowFrame::compute(state);
        for i in (0..frame.rects.len()).filter(|&i| frame.is_shown(i)) {
            bounds = bounds.union(frame.drawn_rect(state, i));
        }
    }
    let zoom = crate::diagram_lod::fit_zoom(bounds.size(), view_size, MIN_ZOOM, DEFAULT_ZOOM);
    state.zoom = zoom;
    // Diagram yang tidak muat pada zoom minimum: tengah bounding box bisa
    // jatuh di celah kosong antar blok, jadi arahkan ke area terpadat.
    let visible = view_size / zoom;
    let center = if bounds.width() > visible.x || bounds.height() > visible.y {
        densest_view_center(&state.nodes, visible).unwrap_or(bounds.center())
    } else {
        bounds.center()
    };
    state.pan = pan_to_center(center, view_size, zoom);
    state.view_anim = None;
}

/// Kelompokkan group yang beririsan (berbagi tabel) ke dalam satu cluster.
/// Group dalam cluster yang sama boleh tumpang tindih dan selalu digeser
/// bersama; hasilnya: cluster per group dan cluster per node (None = tanpa group).
pub(crate) fn group_clusters(
    nodes: &[DiagramNode],
) -> (HashMap<String, usize>, Vec<Option<usize>>) {
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }

    let mut index: HashMap<String, usize> = HashMap::new();
    let mut parent: Vec<usize> = Vec::new();
    for n in nodes {
        let mut first: Option<usize> = None;
        for gid in n.group_ids.iter().chain(n.group_id.as_ref()) {
            let next = index.len();
            let g = *index.entry(gid.clone()).or_insert_with(|| {
                parent.push(next);
                next
            });
            match first {
                None => first = Some(g),
                Some(f) => {
                    let (rf, rg) = (find(&mut parent, f), find(&mut parent, g));
                    parent[rg] = rf;
                }
            }
        }
    }

    // Nomori ulang root menjadi 0..jumlah_cluster.
    let mut dense: HashMap<usize, usize> = HashMap::new();
    let mut group_cluster: HashMap<String, usize> = HashMap::new();
    let mut ids: Vec<(&String, usize)> = index.iter().map(|(k, &v)| (k, v)).collect();
    ids.sort();
    for (gid, g) in ids {
        let root = find(&mut parent, g);
        let next = dense.len();
        let c = *dense.entry(root).or_insert(next);
        group_cluster.insert(gid.clone(), c);
    }
    let node_cluster = nodes
        .iter()
        .map(|n| {
            n.group_ids
                .iter()
                .chain(n.group_id.as_ref())
                .next()
                .and_then(|g| group_cluster.get(g).copied())
        })
        .collect();
    (group_cluster, node_cluster)
}

/// Kotak tiap group dalam koordinat diagram: (id group, cluster, rect).
pub(crate) fn group_world_rects(
    nodes: &[DiagramNode],
    group_cluster: &HashMap<String, usize>,
) -> Vec<(String, usize, emath::Rect)> {
    let mut extent: HashMap<&str, emath::Rect> = HashMap::new();
    for n in nodes {
        let r = emath::Rect::from_min_size(n.pos, n.size);
        for gid in n.group_ids.iter().chain(n.group_id.as_ref()) {
            extent
                .entry(gid.as_str())
                .and_modify(|e| *e = e.union(r))
                .or_insert(r);
        }
    }
    let mut rects: Vec<(String, usize, emath::Rect)> = extent
        .into_iter()
        .filter_map(|(gid, r)| {
            let cluster = *group_cluster.get(gid)?;
            let rect = emath::Rect::from_min_max(
                r.min - emath::vec2(GROUP_SIDE_PAD, GROUP_TOP_PAD),
                r.max + emath::vec2(GROUP_SIDE_PAD, GROUP_SIDE_PAD),
            );
            Some((gid.to_string(), cluster, rect))
        })
        .collect();
    // Urutan stabil agar hasil resolusi deterministik.
    rects.sort_by(|a, b| a.0.cmp(&b.0));
    rects
}

/// Kotak pembatas tabel host (tabel link database diabaikan).
pub(crate) fn host_bounds(nodes: &[DiagramNode]) -> Option<emath::Rect> {
    nodes
        .iter()
        .filter(|n| !crate::diagram_links::is_linked_id(&n.id))
        .map(|n| emath::Rect::from_min_size(n.pos, n.size))
        .reduce(|a, b| a.union(b))
}

/// Geser blok (cluster group utuh, atau tabel tanpa group) sebesar offset
/// yang dihitung `offsets_of` dari kotak tiap blok.
pub(crate) fn move_blocks(
    nodes: &mut [DiagramNode],
    offsets_of: impl Fn(&[emath::Rect]) -> Vec<emath::Vec2>,
) {
    let (group_cluster, node_cluster) = group_clusters(nodes);
    let cluster_count = group_cluster.values().max().map_or(0, |m| m + 1);
    let pinned = pinned_clusters(nodes, &node_cluster, cluster_count);

    // Kotak cluster = gabungan kotak group-nya (termasuk judul & padding).
    let mut cluster_rect: Vec<Option<emath::Rect>> = vec![None; cluster_count];
    for (_, c, r) in group_world_rects(nodes, &group_cluster) {
        cluster_rect[c] = Some(cluster_rect[c].map_or(r, |e| e.union(r)));
    }

    // Blok: indeks cluster (Some) atau indeks tabel tanpa group (None, i).
    let mut blocks: Vec<(Option<usize>, usize)> = Vec::new();
    let mut rects: Vec<emath::Rect> = Vec::new();
    for (c, r) in cluster_rect.iter().enumerate() {
        if let Some(r) = r
            && !pinned[c]
        {
            blocks.push((Some(c), 0));
            rects.push(*r);
        }
    }
    for (i, n) in nodes.iter().enumerate() {
        if node_cluster[i].is_none() && !crate::diagram_links::is_linked_id(&n.id) {
            blocks.push((None, i));
            rects.push(emath::Rect::from_min_size(n.pos, n.size));
        }
    }
    if blocks.len() < 2 {
        return;
    }

    let offsets = offsets_of(&rects);
    let mut cluster_off = vec![emath::Vec2::ZERO; cluster_count];
    for (&(c, i), off) in blocks.iter().zip(offsets) {
        match c {
            Some(c) => cluster_off[c] = off,
            None => nodes[i].pos += off,
        }
    }
    for (n, c) in nodes.iter_mut().zip(&node_cluster) {
        if let Some(c) = c {
            n.pos += cluster_off[*c];
        }
    }
}

/// Rapatkan semua blok ke pusat diagram dengan jarak `gap` (lihat
/// [`pack_rects`]). Dipakai "Auto Arrange" agar hasilnya tidak renggang.
pub fn pack_blocks(nodes: &mut [DiagramNode], gap: f32) {
    move_blocks(nodes, |rects| pack_rects(rects, gap));
}

/// Hitung pergeseran tiap kotak agar merapat ke pusat gabungannya: tiap
/// kotak digeser per sumbu sampai tertahan kotak lain pada jarak `gap`.
/// Kotak yang semula tidak bertumpuk tetap tidak bertumpuk.
pub(crate) fn pack_rects(rects: &[emath::Rect], gap: f32) -> Vec<emath::Vec2> {
    let mut r = rects.to_vec();
    for _ in 0..40 {
        let Some(center) = r
            .iter()
            .copied()
            .reduce(|a, b| a.union(b))
            .map(|b| b.center())
        else {
            break;
        };
        let mut order: Vec<usize> = (0..r.len()).collect();
        order.sort_by(|&a, &b| {
            r[a].center()
                .distance_sq(center)
                .total_cmp(&r[b].center().distance_sq(center))
        });
        let mut moved = false;
        for &i in &order {
            for axis in [0usize, 1] {
                let other = 1 - axis;
                let d = center[axis] - r[i].center()[axis];
                let mut travel = d.abs();
                for (j, o) in r.iter().enumerate() {
                    // Hanya kotak yang berada di jalur geser (dalam jarak `gap`).
                    if j == i
                        || o.max[other] <= r[i].min[other] - gap
                        || o.min[other] >= r[i].max[other] + gap
                    {
                        continue;
                    }
                    if d > 0.0 && o.center()[axis] > r[i].center()[axis] {
                        travel = travel.min(o.min[axis] - gap - r[i].max[axis]);
                    } else if d < 0.0 && o.center()[axis] < r[i].center()[axis] {
                        travel = travel.min(r[i].min[axis] - gap - o.max[axis]);
                    }
                }
                if travel > 0.5 {
                    let mut off = emath::Vec2::ZERO;
                    off[axis] = travel * d.signum();
                    r[i] = r[i].translate(off);
                    moved = true;
                }
            }
        }
        if !moved {
            break;
        }
    }
    r.iter().zip(rects).map(|(a, b)| a.min - b.min).collect()
}

/// Pan yang menaruh titik diagram `center` tepat di tengah viewport.
pub fn pan_to_center(center: emath::Pos2, view_size: emath::Vec2, zoom: f32) -> emath::Vec2 {
    view_size / 2.0 - center.to_vec2() * zoom
}

pub fn perform_auto_layout(state: &mut DiagramState) {
    let iterations = 1000; // Increased iterations for better convergence
    let repulsion_force = 800_000.0; // Stronger base repulsion
    let spring_length = 400.0; // Longer edges
    let attraction_constant = 0.04;
    let center_gravity = 0.01; // Weaker gravity to allow expansion
    let prefix_attraction = 0.05; // Reduced prefix attraction to prevent clumping
    let delta_time = 0.1;

    let node_count = state.nodes.len();
    if node_count == 0 {
        return;
    }

    // Helper to get prefix (e.g., "user" from "user_data")
    let get_prefix = |name: &str| -> String { name.split('_').next().unwrap_or(name).to_string() };

    // Pre-calculate prefixes
    let prefixes: Vec<String> = state.nodes.iter().map(|n| get_prefix(&n.id)).collect();

    for _ in 0..iterations {
        let mut forces = vec![emath::Vec2::ZERO; node_count];

        // 1. Repulsion (between every pair)
        for i in 0..node_count {
            for j in (i + 1)..node_count {
                // Calculate center-to-center distance
                let center_i = state.nodes[i].pos + state.nodes[i].size / 2.0;
                let center_j = state.nodes[j].pos + state.nodes[j].size / 2.0;
                let diff = center_i - center_j;
                let mut dist = diff.length();
                if dist < 1.0 {
                    dist = 1.0;
                } // Avoid zero division

                let mut force_scalar = repulsion_force / (dist * dist);

                // Boost repulsion if prefixes are different
                if prefixes[i] != prefixes[j] {
                    force_scalar *= 5.0; // Stronger group separation
                }

                // COLLISION AVOIDANCE
                // Use actual bounding boxes + margin
                let size_i = state.nodes[i].size;
                let size_j = state.nodes[j].size;

                // Effective radius for fast check
                let r_i = size_i.length() / 2.0;
                let r_j = size_j.length() / 2.0;
                let min_dist_circle = r_i + r_j + 100.0; // generous margin

                if dist < min_dist_circle {
                    // Check for actual Box Overlap for stronger push
                    let delta = diff.abs();
                    let combined_half_size = (size_i + size_j) / 2.0 + emath::vec2(50.0, 50.0); // 50px padding

                    if delta.x < combined_half_size.x && delta.y < combined_half_size.y {
                        // Overlap detected! Explosive force.
                        force_scalar += 2_000_000.0;
                    } else {
                        // Near miss, gentle push
                        force_scalar += 100_000.0 * (min_dist_circle - dist) / min_dist_circle;
                    }
                }

                let force_dir = diff / dist;
                let force = force_dir * force_scalar;

                forces[i] += force;
                forces[j] -= force;
            }
        }

        // 2. Attraction (Edges / Foreign Keys)
        for edge in &state.edges {
            if let Some(src_idx) = state.nodes.iter().position(|n| n.id == edge.source)
                && let Some(dst_idx) = state.nodes.iter().position(|n| n.id == edge.target)
            {
                let diff = state.nodes[src_idx].pos - state.nodes[dst_idx].pos;
                let dist = diff.length();

                if dist > 0.0 {
                    let force_scalar = (dist - spring_length) * attraction_constant;
                    let force_dir = diff / dist;
                    let force = force_dir * force_scalar;

                    forces[src_idx] -= force;
                    forces[dst_idx] += force;
                }
            }
        }

        // 3. Prefix Attraction (Group by name similarity)
        for i in 0..node_count {
            for j in (i + 1)..node_count {
                if prefixes[i] == prefixes[j] {
                    let diff = state.nodes[i].pos - state.nodes[j].pos;
                    let dist = diff.length();
                    if dist > 0.0 {
                        let force_scalar = (dist - (spring_length * 0.8)) * prefix_attraction; // Check if effective
                        let force_dir = diff / dist;
                        let force = force_dir * force_scalar;

                        forces[i] -= force;
                        forces[j] += force;
                    }
                }
            }
        }

        // Catatan: tidak ada tolakan antar group bounds di sini; group yang
        // tidak beririsan dipisahkan pada post-process di bawah.

        // 4. Center Gravity (Pull to 0,0) + Apply Forces
        for (node, force) in state.nodes.iter_mut().zip(forces.iter_mut()) {
            if state.dragging_node.as_deref() == Some(&node.id) {
                continue;
            } // Don't move dragged node

            // Weaker center pull
            let center_pull = emath::Vec2::ZERO - node.pos.to_vec2();
            *force += center_pull * center_gravity;

            // Limit max force to prevent explosion
            let max_force = 1000.0;
            if force.length() > max_force {
                *force = force.normalized() * max_force;
            }

            node.pos += *force * delta_time;
        }
    }

    stretch_to_square(&mut state.nodes);

    // STRICT COLLISION RESOLUTION (Post-Process)
    // Pastikan semua tabel terpisah sempurna dengan padding aman; group yang
    // tidak beririsan ikut dipisahkan bila anti-overlap aktif.
    if state.prevent_overlap {
        resolve_all_overlaps(&mut state.nodes, 20.0, None);
    } else {
        resolve_node_overlaps(&mut state.nodes, 20.0);
    }

    // Normalize coordinates to be positive and start at somewhat reasonable position
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    for node in &state.nodes {
        if node.pos.x < min_x {
            min_x = node.pos.x;
        }
        if node.pos.y < min_y {
            min_y = node.pos.y;
        }
    }

    for node in &mut state.nodes {
        node.pos.x -= min_x - 50.0;
        node.pos.y -= min_y - 50.0;
    }
}

/// Cluster yang berisi tabel link database tidak boleh digeser.
pub(crate) fn pinned_clusters(
    nodes: &[DiagramNode],
    node_cluster: &[Option<usize>],
    count: usize,
) -> Vec<bool> {
    let mut pinned = vec![false; count];
    for (n, c) in nodes.iter().zip(node_cluster) {
        if let Some(c) = c
            && crate::diagram_links::is_linked_id(&n.id)
        {
            pinned[*c] = true;
        }
    }
    pinned
}

/// Pisahkan tabel dan group yang tumpang tindih sekaligus. Menggeser tabel
/// dapat memperbesar group sehingga keduanya diulang sampai stabil. `mover`
/// (id tabel atau group yang baru digeser) diprioritaskan untuk mengalah.
pub fn resolve_all_overlaps(nodes: &mut [DiagramNode], padding: f32, mover: Option<&str>) {
    for _ in 0..5 {
        resolve_group_overlaps(nodes, padding, mover);
        match mover {
            Some(id) if nodes.iter().any(|n| n.id == id) => {
                resolve_dragged_node_overlap(nodes, id, padding)
            }
            _ => resolve_node_overlaps(nodes, padding),
        }
        if !check_groups_overlap(nodes, padding) {
            break;
        }
    }
}

/// Pisahkan tabel yang baru selesai digeser agar tidak tumpang tindih dengan tabel lain.
/// Memprioritaskan posisi tabel lain tetap stabil di tempatnya.
pub fn resolve_dragged_node_overlap(nodes: &mut [DiagramNode], dragged_id: &str, padding: f32) {
    let half_pad = padding.max(0.0) / 2.0;
    let max_single_passes = 25;

    let Some(dragged_idx) = nodes.iter().position(|n| n.id == dragged_id) else {
        return;
    };

    let mut still_colliding = false;
    for _ in 0..max_single_passes {
        let dragged_rect =
            emath::Rect::from_min_size(nodes[dragged_idx].pos, nodes[dragged_idx].size)
                .expand(half_pad);

        // Cari rintangan terdekat yang bertabrakan
        let mut min_push: Option<emath::Vec2> = None;
        let mut min_dist_sq = f32::MAX;

        for (j, other) in nodes.iter().enumerate() {
            if j == dragged_idx {
                continue;
            }
            let other_rect = emath::Rect::from_min_size(other.pos, other.size).expand(half_pad);
            let inter = dragged_rect.intersect(other_rect);
            if inter.width() > 0.0 && inter.height() > 0.0 {
                let overlap_w = inter.width();
                let overlap_h = inter.height();

                // Hitung vektor dorong untuk mengeluarkan dragged_node dari obstacle
                let (dir_x, dist_x) = if dragged_rect.center().x <= other_rect.center().x {
                    (-1.0, overlap_w + 1.0)
                } else {
                    (1.0, overlap_w + 1.0)
                };
                let (dir_y, dist_y) = if dragged_rect.center().y <= other_rect.center().y {
                    (-1.0, overlap_h + 1.0)
                } else {
                    (1.0, overlap_h + 1.0)
                };

                let push = if dist_x < dist_y {
                    emath::vec2(dir_x * dist_x, 0.0)
                } else {
                    emath::vec2(0.0, dir_y * dist_y)
                };

                let dist_sq = push.length_sq();
                if dist_sq < min_dist_sq {
                    min_dist_sq = dist_sq;
                    min_push = Some(push);
                }
            }
        }

        if let Some(push) = min_push {
            nodes[dragged_idx].pos += push;
            still_colliding = true;
        } else {
            still_colliding = false;
            break;
        }
    }

    // Jika ruang sangat sempit dan dragged_node masih terjepit di antara beberapa tabel,
    // jalankan relaksasi global untuk memberi ruang.
    if still_colliding {
        resolve_node_overlaps(nodes, padding);
    }
}

/// Pisahkan group yang tidak beririsan agar kotaknya tidak tumpang tindih.
/// Seluruh anggota satu cluster (group-group yang berbagi tabel) digeser
/// bersama. Bila `mover` (id tabel atau id group) diisi, hanya cluster milik
/// `mover` yang digeser saat bertabrakan; cluster lain tetap di tempatnya.
pub fn resolve_group_overlaps(nodes: &mut [DiagramNode], padding: f32, mover: Option<&str>) {
    let (group_cluster, node_cluster) = group_clusters(nodes);
    let cluster_count = group_cluster.values().max().map_or(0, |m| m + 1);
    if cluster_count < 2 {
        return;
    }

    // Cluster yang berisi tabel link database tidak digeser.
    let mut pinned = vec![false; cluster_count];
    for (n, c) in nodes.iter().zip(&node_cluster) {
        if let Some(c) = c
            && crate::diagram_links::is_linked_id(&n.id)
        {
            pinned[*c] = true;
        }
    }
    let mover_cluster = mover.and_then(|m| {
        group_cluster.get(m).copied().or_else(|| {
            nodes
                .iter()
                .position(|n| n.id == m)
                .and_then(|i| node_cluster[i])
        })
    });

    let half_pad = padding.max(0.0) / 2.0;
    for _ in 0..40 {
        let rects = group_world_rects(nodes, &group_cluster);
        let mut shift = vec![emath::Vec2::ZERO; cluster_count];
        let mut any_collision = false;

        for (i, (_, ci, ri)) in rects.iter().enumerate() {
            for (_, cj, rj) in &rects[(i + 1)..] {
                let (ci, cj) = (*ci, *cj);
                if ci == cj || (pinned[ci] && pinned[cj]) {
                    continue;
                }
                let (ri, rj) = (ri.expand(half_pad), rj.expand(half_pad));
                let inter = ri.intersect(rj);
                if inter.width() <= 0.0 || inter.height() <= 0.0 {
                    continue;
                }
                any_collision = true;

                // Dorong pada sumbu irisan terkecil; `push` menggeser ci
                // menjauh dari cj sejauh seluruh irisan.
                let push = if inter.width() < inter.height() {
                    let dir = if ri.center().x <= rj.center().x {
                        -1.0
                    } else {
                        1.0
                    };
                    emath::vec2(dir * (inter.width() + 1.0), 0.0)
                } else {
                    let dir = if ri.center().y <= rj.center().y {
                        -1.0
                    } else {
                        1.0
                    };
                    emath::vec2(0.0, dir * (inter.height() + 1.0))
                };

                let i_fixed = pinned[ci] || mover_cluster.is_some_and(|m| m == cj);
                let j_fixed = pinned[cj] || mover_cluster.is_some_and(|m| m == ci);
                match (i_fixed, j_fixed) {
                    (true, false) => shift[cj] -= push,
                    (false, true) => shift[ci] += push,
                    _ => {
                        shift[ci] += push / 2.0;
                        shift[cj] -= push / 2.0;
                    }
                }
            }
        }

        if !any_collision {
            break;
        }
        for (n, c) in nodes.iter_mut().zip(&node_cluster) {
            if let Some(c) = c {
                n.pos += shift[*c];
            }
        }
    }
}

/// Pisahkan semua tabel yang bertumpukan secara iteratif menggunakan AABB collision resolution.
/// Menjamin tidak ada dua tabel yang tumpang tindih dengan jarak minimal `padding`.
pub fn resolve_node_overlaps(nodes: &mut [DiagramNode], padding: f32) {
    let node_count = nodes.len();
    if node_count < 2 {
        return;
    }

    let half_pad = padding.max(0.0) / 2.0;
    let max_iterations = 40;

    for _ in 0..max_iterations {
        let mut any_collision = false;

        for i in 0..node_count {
            for j in (i + 1)..node_count {
                let rect_i =
                    emath::Rect::from_min_size(nodes[i].pos, nodes[i].size).expand(half_pad);
                let rect_j =
                    emath::Rect::from_min_size(nodes[j].pos, nodes[j].size).expand(half_pad);

                // Tabel milik link database tidak digeser (posisinya milik
                // diagram sumber); tabel host yang menabraknya didorong penuh.
                let pin_i = crate::diagram_links::is_linked_id(&nodes[i].id);
                let pin_j = crate::diagram_links::is_linked_id(&nodes[j].id);
                if pin_i && pin_j {
                    continue;
                }

                let inter = rect_i.intersect(rect_j);
                if inter.width() > 0.0 && inter.height() > 0.0 {
                    any_collision = true;
                    let overlap_w = inter.width();
                    let overlap_h = inter.height();

                    // Dorong pada sumbu irisan terkecil agar pergeseran seminimal mungkin
                    let push = if overlap_w < overlap_h {
                        let dir = if rect_i.center().x <= rect_j.center().x {
                            -1.0
                        } else {
                            1.0
                        };
                        emath::vec2(dir * (overlap_w / 2.0 + 1.0), 0.0)
                    } else {
                        let dir = if rect_i.center().y <= rect_j.center().y {
                            -1.0
                        } else {
                            1.0
                        };
                        emath::vec2(0.0, dir * (overlap_h / 2.0 + 1.0))
                    };

                    match (pin_i, pin_j) {
                        (true, _) => nodes[j].pos -= push * 2.0,
                        (_, true) => nodes[i].pos += push * 2.0,
                        _ => {
                            nodes[i].pos += push;
                            nodes[j].pos -= push;
                        }
                    }
                }
            }
        }

        if !any_collision {
            break;
        }
    }
}

/// Ulangi penskalaan + pemisahan tumpang tindih sampai hasil persegi.
/// Pemisahan cenderung mendorong kembali ke bentuk semula, jadi satu kali
/// tidak cukup.
pub(crate) fn square_up(nodes: &mut [DiagramNode], padding: f32) {
    for _ in 0..8 {
        pack_blocks(nodes, ARRANGE_GAP.max(padding));
        if !stretch_to_square(nodes) {
            break;
        }
        compact_groups(nodes, GROUP_MAX_GAP.max(padding));
        resolve_all_overlaps(nodes, padding, None);
    }
    pack_blocks(nodes, ARRANGE_GAP.max(padding));
}

/// Skalakan posisi pusat tabel host (satu sumbu membesar, sumbu lain
/// mengecil) bila kotak pembatasnya terlalu lebar atau terlalu tinggi.
/// Mengembalikan `false` bila sudah persegi. Tumpang tindih yang muncul
/// diselesaikan pemanggil.
pub(crate) fn stretch_to_square(nodes: &mut [DiagramNode]) -> bool {
    let Some(bounds) = host_bounds(nodes) else {
        return false;
    };
    if bounds.height() <= 0.0 || bounds.width() <= 0.0 {
        return false;
    }
    let ratio = bounds.width() / bounds.height() / ARRANGE_ASPECT;
    if (1.0 / ARRANGE_ASPECT_TOLERANCE..=ARRANGE_ASPECT_TOLERANCE).contains(&ratio) {
        return false;
    }
    let k = (1.0 / ratio).sqrt();
    let c = bounds.center();
    for n in nodes
        .iter_mut()
        .filter(|n| !crate::diagram_links::is_linked_id(&n.id))
    {
        let center = n.pos + n.size / 2.0;
        let moved = emath::pos2(c.x + (center.x - c.x) * k, c.y + (center.y - c.y) / k);
        n.pos = moved - n.size / 2.0;
    }
    true
}

/// Tulis file secara atomik (file sementara unik + fsync + rename), supaya
/// crash di tengah penulisan tidak meninggalkan file setengah jadi.
pub fn write_atomic(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    crate::directory::write_file_atomically(path, contents)
}

/// Cek apakah ada pasangan tabel yang saling tumpang tindih dalam batas padding.
pub fn check_nodes_overlap(nodes: &[DiagramNode], padding: f32) -> bool {
    let half_pad = padding.max(0.0) / 2.0;
    for (i, node) in nodes.iter().enumerate() {
        let rect_i = emath::Rect::from_min_size(node.pos, node.size).expand(half_pad);
        for other_node in &nodes[(i + 1)..] {
            let rect_j =
                emath::Rect::from_min_size(other_node.pos, other_node.size).expand(half_pad);
            let inter = rect_i.intersect(rect_j);
            if inter.width() > 0.0 && inter.height() > 0.0 {
                return true;
            }
        }
    }
    false
}

/// Hapus group dari diagram: catatan group ikut terhapus, tabel anggotanya
/// tetap ada. Group turunan skema (`group_*`) dicatat di `deleted_group_ids`
/// supaya tidak dibuat lagi oleh `merge_schema`.
pub fn delete_groups(state: &mut DiagramState, group_ids: &[String]) {
    for gid in group_ids {
        let anchor = crate::models::structs::NoteAnchor::Group(gid.clone());
        state.notes.retain(|n| n.anchor != anchor);
        state.groups.retain(|g| &g.id != gid);
        for node in &mut state.nodes {
            node.remove_from_group(gid);
        }
        if gid.starts_with("group_") && !state.deleted_group_ids.contains(gid) {
            state.deleted_group_ids.push(gid.clone());
        }
        if state.focus_group.as_deref() == Some(gid.as_str()) {
            state.focus_group = None;
        }
    }
    if !group_ids.is_empty() {
        state.save_requested = true;
    }
}

/// Id tabel anggota group `group_id`.
/// ID group ini beserta sub group-nya (group berjudul `"<judul> - <sub>"`).
pub fn group_with_sub_ids(state: &DiagramState, group_id: &str) -> Vec<String> {
    let Some(title) = state
        .groups
        .iter()
        .find(|g| g.id == group_id)
        .map(|g| &g.title)
    else {
        return Vec::new();
    };
    let sub_prefix = format!("{title} - ");
    state
        .groups
        .iter()
        .filter(|g| {
            g.id == group_id
                || (g.title.starts_with(&sub_prefix) && !crate::diagram_links::is_linked_id(&g.id))
        })
        .map(|g| g.id.clone())
        .collect()
}
