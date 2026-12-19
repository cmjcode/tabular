//! Widget pohon JSON yang bisa dilipat, dipakai bersama oleh cell inspector
//! dan panel respons REST client.
//!
//! Supaya body besar tidak membekukan UI:
//! - node hanya terbuka bila path-nya ada di `expanded` (anak node yang baru
//!   dibuka mulai tertutup);
//! - paling banyak [`ROW_BUDGET`] baris per frame, sisanya "… more not shown"
//!   (berlaku juga untuk Expand All);
//! - kedalaman di atas [`MAX_TREE_DEPTH`] tampil "…", anak per node dibatasi
//!   [`MAX_CHILDREN`], nilai daun dipotong di [`MAX_LEAF_CHARS`] (Copy Value
//!   tetap menyalin nilai utuh);
//! - query pencarian di-lowercase sekali per frame, dan himpunan node yang
//!   memuat hasil (untuk menandai induknya) dihitung sekali per query.

use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui;

use serde_json::Value as JsonValue;

/// Status lipatan dan pencarian satu pohon.
#[derive(Clone, Debug, Default)]
pub struct JsonTreeState {
    /// Path node object/array yang terbuka (`$` = root).
    pub expanded: HashSet<String>,
    pub search: String,
    /// Banyak baris yang dirender pada frame terakhir.
    pub rows_rendered: usize,
    /// (query lowercase, path object/array yang memuat hasil pencarian).
    match_cache: Option<(String, Arc<HashSet<String>>)>,
}

impl JsonTreeState {
    /// Status awal: hanya root yang terbuka.
    pub fn root_open() -> Self {
        Self {
            expanded: ["$".to_string()].into(),
            ..Default::default()
        }
    }
}

/// Kedalaman maksimal yang dirender; lebih dalam tampil "…".
pub const MAX_TREE_DEPTH: usize = 64;
/// Body di atas ukuran ini tidak ditawarkan tampilan pohon.
pub const MAX_TREE_BYTES: usize = 10 * 1024 * 1024;
/// Anak per object/array yang dirender; sisanya diringkas.
pub const MAX_CHILDREN: usize = 1000;
/// Baris maksimal per frame.
pub const ROW_BUDGET: usize = 5_000;
/// Panjang tampilan nilai daun (karakter).
pub const MAX_LEAF_CHARS: usize = 300;

/// Tampilan body respons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResponseView {
    #[default]
    Text,
    Tree,
    Preview,
}

/// Semua path object/array (untuk "Collapse All"), sampai [`MAX_TREE_DEPTH`].
pub fn expandable_paths(value: &JsonValue) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack: Vec<(&JsonValue, String, usize)> = vec![(value, "$".to_string(), 0)];
    while let Some((v, path, d)) = stack.pop() {
        if d > MAX_TREE_DEPTH {
            continue;
        }
        match v {
            JsonValue::Object(map) => {
                for (k, c) in map {
                    if c.is_object() || c.is_array() {
                        stack.push((c, format!("{path}.{k}"), d + 1));
                    }
                }
                out.insert(path);
            }
            JsonValue::Array(items) => {
                for (i, c) in items.iter().enumerate() {
                    if c.is_object() || c.is_array() {
                        stack.push((c, format!("{path}[{i}]"), d + 1));
                    }
                }
                out.insert(path);
            }
            _ => {}
        }
    }
    out
}

/// Path object/array yang cocok dengan `q` (kunci) atau memuat daun/kunci
/// yang cocok di bawahnya. Dihitung sekali per perubahan query.
fn matching_containers(value: &JsonValue, q: &str) -> HashSet<String> {
    // Iteratif pasca-urut: (nilai, path, kunci, kedalaman, sudah dikunjungi).
    fn leaf_matches(v: &JsonValue, q: &str) -> bool {
        match v {
            JsonValue::String(s) => s.to_lowercase().contains(q),
            JsonValue::Object(_) | JsonValue::Array(_) => false,
            other => other.to_string().to_lowercase().contains(q),
        }
    }
    let mut out = HashSet::new();
    if q.is_empty() {
        return out;
    }
    // hit[path] = subtree memuat hasil.
    let mut stack: Vec<(&JsonValue, String, usize, bool)> = vec![(value, "$".into(), 0, false)];
    let mut hit_children: Vec<bool> = Vec::new();
    let mut frames: Vec<(String, usize)> = Vec::new(); // (path, index awal di hit_children)
    while let Some((v, path, depth, visited)) = stack.pop() {
        if visited {
            let (p, start) = frames.pop().expect("frame");
            let any = hit_children[start..].iter().any(|h| *h);
            hit_children.truncate(start);
            if any {
                out.insert(p);
            }
            hit_children.push(any);
            continue;
        }
        match v {
            JsonValue::Object(map) if depth < MAX_TREE_DEPTH => {
                frames.push((path.clone(), hit_children.len()));
                stack.push((v, path.clone(), depth, true));
                for (k, c) in map {
                    let key_hit = k.to_lowercase().contains(q);
                    if key_hit || leaf_matches(c, q) {
                        hit_children.push(true);
                    }
                    if c.is_object() || c.is_array() {
                        stack.push((c, format!("{path}.{k}"), depth + 1, false));
                    }
                }
            }
            JsonValue::Array(items) if depth < MAX_TREE_DEPTH => {
                frames.push((path.clone(), hit_children.len()));
                stack.push((v, path.clone(), depth, true));
                for (i, c) in items.iter().enumerate() {
                    if leaf_matches(c, q) {
                        hit_children.push(true);
                    }
                    if c.is_object() || c.is_array() {
                        stack.push((c, format!("{path}[{i}]"), depth + 1, false));
                    }
                }
            }
            _ => hit_children.push(false),
        }
    }
    out
}

/// Teks tampilan nilai daun, dipotong di [`MAX_LEAF_CHARS`].
pub fn leaf_display(value: &JsonValue) -> String {
    let full = match value {
        JsonValue::String(s) => format!("\"{s}\""),
        other => other.to_string(),
    };
    match full.char_indices().nth(MAX_LEAF_CHARS) {
        Some((cut, _)) => format!("{}…", &full[..cut]),
        None => full,
    }
}

/// Konteks render satu frame.
struct Render<'a> {
    expanded: &'a mut HashSet<String>,
    q: &'a str,
    containers: &'a HashSet<String>,
    copy: &'a mut Option<String>,
    rows: usize,
    cut: bool,
}

impl Render<'_> {
    /// `false` bila anggaran baris habis (sekali menampilkan catatan).
    fn take_row(&mut self, ui: &mut egui::Ui) -> bool {
        if self.rows >= ROW_BUDGET {
            if !self.cut {
                self.cut = true;
                ui.label(
                    egui::RichText::new(
                        "… more not shown; collapse some nodes or use the Text view",
                    )
                    .size(11.0)
                    .italics()
                    .color(ui.visuals().weak_text_color()),
                );
            }
            return false;
        }
        self.rows += 1;
        true
    }
}

/// Render pohon di dalam ScrollArea. Mengembalikan teks yang diminta untuk
/// di-copy (nilai atau path), bila ada.
pub fn render_json_tree(
    ui: &mut egui::Ui,
    id_salt: &str,
    value: &JsonValue,
    st: &mut JsonTreeState,
) -> Option<String> {
    let q = st.search.trim().to_lowercase();
    let containers = match &st.match_cache {
        Some((cached, set)) if *cached == q => set.clone(),
        _ => {
            let set = Arc::new(matching_containers(value, &q));
            st.match_cache = Some((q.clone(), set.clone()));
            set
        }
    };
    let mut copy = None;
    let mut r = Render {
        expanded: &mut st.expanded,
        q: &q,
        containers: &containers,
        copy: &mut copy,
        rows: 0,
        cut: false,
    };
    egui::ScrollArea::both()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            render_node(ui, "$", None, value, 0, &mut r);
        });
    st.rows_rendered = r.rows;
    copy
}

fn key_color(ui: &egui::Ui, matches_search: bool) -> egui::Color32 {
    if matches_search {
        egui::Color32::from_rgb(255, 215, 0)
    } else if ui.visuals().dark_mode {
        egui::Color32::from_rgb(130, 185, 255)
    } else {
        egui::Color32::from_rgb(0, 80, 190)
    }
}

/// Menu klik kanan baris: salin path atau nilai (utuh, tidak terpotong).
fn row_context_menu(
    resp: &egui::Response,
    path: &str,
    value: &JsonValue,
    action_copy_text: &mut Option<String>,
) {
    resp.context_menu(|ui| {
        if ui.button("Copy Path").clicked() {
            *action_copy_text = Some(path.to_string());
            ui.close();
        }
        if ui.button("Copy Value").clicked() {
            *action_copy_text = Some(full_value_text(value));
            ui.close();
        }
    });
}

fn full_value_text(value: &JsonValue) -> String {
    match value {
        JsonValue::String(s) => s.clone(),
        JsonValue::Object(_) | JsonValue::Array(_) => {
            serde_json::to_string_pretty(value).unwrap_or_default()
        }
        _ => value.to_string(),
    }
}

/// Render satu node secara rekursif (hanya node yang terbuka).
fn render_node(
    ui: &mut egui::Ui,
    path: &str,
    key_name: Option<&str>,
    value: &JsonValue,
    depth: usize,
    r: &mut Render,
) {
    if !r.take_row(ui) {
        return;
    }
    let dark = ui.visuals().dark_mode;
    let indent = (depth as f32) * 16.0;
    let key_matches = !r.q.is_empty() && key_name.is_some_and(|k| k.to_lowercase().contains(r.q));

    if depth > MAX_TREE_DEPTH {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            ui.label(
                egui::RichText::new("…")
                    .monospace()
                    .color(ui.visuals().weak_text_color()),
            )
            .on_hover_text("Nested too deeply to show; use the Text view");
        });
        return;
    }

    match value {
        JsonValue::Object(_) | JsonValue::Array(_) => {
            let is_open = r.expanded.contains(path);
            let (kind_icon, count_label, copy_hint) = match value {
                JsonValue::Object(map) => (
                    egui_icons::icons::ICON_DATA_OBJECT.codepoint,
                    format!("{{ {} keys }}", map.len()),
                    "Copy sub-tree JSON",
                ),
                JsonValue::Array(arr) => (
                    egui_icons::icons::ICON_DATA_ARRAY.codepoint,
                    format!("[ {} items ]", arr.len()),
                    "Copy array JSON",
                ),
                _ => unreachable!(),
            };
            let icon = format!(
                "{} {}",
                if is_open {
                    egui_icons::icons::ICON_EXPAND_MORE.codepoint
                } else {
                    egui_icons::icons::ICON_CHEVRON_RIGHT.codepoint
                },
                kind_icon
            );
            // Induk dari hasil pencarian ikut ditandai (seperti inspector lama).
            let highlight = key_matches || r.containers.contains(path);
            let row = ui.horizontal(|ui| {
                ui.add_space(indent);
                let toggle_resp = ui.selectable_label(false, egui::RichText::new(icon).size(12.0));
                if toggle_resp.clicked() {
                    if is_open {
                        r.expanded.remove(path);
                    } else {
                        r.expanded.insert(path.to_string());
                    }
                }
                if let Some(k) = key_name {
                    ui.label(
                        egui::RichText::new(format!("\"{}\": ", k))
                            .color(key_color(ui, highlight))
                            .strong()
                            .monospace(),
                    );
                }
                ui.label(
                    egui::RichText::new(count_label)
                        .size(11.0)
                        .color(if highlight && key_name.is_none() {
                            key_color(ui, true)
                        } else {
                            ui.visuals().weak_text_color()
                        })
                        .monospace(),
                );
                if ui
                    .small_button(egui_icons::icons::ICON_CONTENT_COPY.codepoint)
                    .on_hover_text(copy_hint)
                    .clicked()
                {
                    *r.copy = Some(full_value_text(value));
                }
            });
            row_context_menu(&row.response, path, value, r.copy);

            if !is_open {
                return;
            }
            let mut shown = 0usize;
            let total = match value {
                JsonValue::Object(map) => {
                    for (child_key, child_val) in map.iter().take(MAX_CHILDREN) {
                        if r.cut {
                            break;
                        }
                        let child_path = format!("{}.{}", path, child_key);
                        render_node(
                            ui,
                            &child_path,
                            Some(child_key.as_str()),
                            child_val,
                            depth + 1,
                            r,
                        );
                        shown += 1;
                    }
                    map.len()
                }
                JsonValue::Array(arr) => {
                    for (idx, item) in arr.iter().enumerate().take(MAX_CHILDREN) {
                        if r.cut {
                            break;
                        }
                        let child_path = format!("{}[{}]", path, idx);
                        let idx_label = format!("[{}]", idx);
                        render_node(ui, &child_path, Some(&idx_label), item, depth + 1, r);
                        shown += 1;
                    }
                    arr.len()
                }
                _ => 0,
            };
            if total > shown && !r.cut && r.take_row(ui) {
                ui.horizontal(|ui| {
                    ui.add_space(indent + 34.0);
                    ui.label(
                        egui::RichText::new(format!("… {} more not shown", total - shown))
                            .size(11.0)
                            .italics()
                            .color(ui.visuals().weak_text_color()),
                    );
                });
            }
        }
        _ => {
            let value_matches = !r.q.is_empty()
                && match value {
                    JsonValue::String(s) => s.to_lowercase().contains(r.q),
                    other => other.to_string().to_lowercase().contains(r.q),
                };
            let row = ui.horizontal(|ui| {
                ui.add_space(indent + 18.0);
                if let Some(k) = key_name {
                    let hit = key_matches || value_matches;
                    let mut c = key_color(ui, hit);
                    if !hit && dark {
                        c = egui::Color32::from_rgb(140, 190, 255);
                    }
                    ui.label(
                        egui::RichText::new(format!("\"{}\": ", k))
                            .color(c)
                            .strong()
                            .monospace(),
                    );
                }
                let text = leaf_display(value);
                let color = match value {
                    JsonValue::String(_) if dark => egui::Color32::from_rgb(150, 225, 150),
                    JsonValue::String(_) => egui::Color32::from_rgb(30, 130, 40),
                    JsonValue::Number(_) if dark => egui::Color32::from_rgb(240, 170, 110),
                    JsonValue::Number(_) => egui::Color32::from_rgb(180, 80, 10),
                    JsonValue::Bool(true) => egui::Color32::from_rgb(100, 200, 255),
                    JsonValue::Bool(false) => egui::Color32::from_rgb(255, 120, 120),
                    _ => egui::Color32::from_rgb(160, 160, 160),
                };
                let mut rich = egui::RichText::new(text).color(color).monospace();
                match value {
                    JsonValue::Bool(_) => rich = rich.strong(),
                    JsonValue::Null => rich = rich.italics(),
                    _ => {}
                }
                if ui.label(rich).clicked() {
                    *r.copy = Some(full_value_text(value));
                }
            });
            row_context_menu(&row.response, path, value, r.copy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Kedalaman pohon yang akan dirender (dibatasi [`MAX_TREE_DEPTH`]).
    fn visible_depth(value: &JsonValue) -> usize {
        let mut max = 0;
        let mut stack: Vec<(&JsonValue, usize)> = vec![(value, 0)];
        while let Some((v, d)) = stack.pop() {
            max = max.max(d);
            if d >= MAX_TREE_DEPTH {
                continue;
            }
            match v {
                JsonValue::Object(map) => stack.extend(map.values().map(|c| (c, d + 1))),
                JsonValue::Array(items) => stack.extend(items.iter().map(|c| (c, d + 1))),
                _ => {}
            }
        }
        max
    }

    fn render(value: &JsonValue, st: &mut JsonTreeState) -> Option<String> {
        let ctx = egui::Context::default();
        let mut copied = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            copied = render_json_tree(ui, "t", value, st);
        });
        out.textures_delta.clear();
        copied
    }

    #[test]
    fn expandable_paths_lists_objects_and_arrays() {
        let v = json!({"a": {"b": [1, {"c": 2}]}, "d": 3, "e": []});
        let got = expandable_paths(&v);
        let want: HashSet<String> = ["$", "$.a", "$.a.b", "$.a.b[1]", "$.e"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(got, want);
        assert!(expandable_paths(&json!(5)).is_empty());
        assert_eq!(
            JsonTreeState::root_open().expanded,
            ["$".to_string()].into()
        );
    }

    fn nested(levels: usize) -> JsonValue {
        let mut v = json!(1);
        for _ in 0..levels {
            v = JsonValue::Array(vec![v]);
        }
        v
    }

    #[test]
    fn tree_limits_depth() {
        let v = nested(100);
        assert!(visible_depth(&v) <= MAX_TREE_DEPTH);
        assert_eq!(visible_depth(&nested(3)), 3);
        assert!(expandable_paths(&v).len() <= MAX_TREE_DEPTH + 1);
        let mut st = JsonTreeState {
            expanded: expandable_paths(&v),
            ..Default::default()
        };
        assert!(render(&v, &mut st).is_none());
        assert!(st.rows_rendered <= MAX_TREE_DEPTH + 3);
    }

    #[test]
    fn expand_all_stays_within_row_budget() {
        // Lebar dan dalam: 200 object x 100 daun = 20.000+ baris bila semua dibuka.
        let wide = JsonValue::Array(
            (0..200)
                .map(|i| json!({ "id": i, "tags": (0..100).collect::<Vec<_>>() }))
                .collect(),
        );
        let mut st = JsonTreeState {
            expanded: expandable_paths(&wide),
            ..Default::default()
        };
        render(&wide, &mut st);
        assert!(st.rows_rendered <= ROW_BUDGET, "{}", st.rows_rendered);
        assert!(st.rows_rendered >= ROW_BUDGET - 1, "{}", st.rows_rendered);

        // Default: hanya root terbuka → anak tertutup, sedikit baris.
        let mut st = JsonTreeState::root_open();
        render(&wide, &mut st);
        assert_eq!(st.rows_rendered, 1 + 200);
    }

    #[test]
    fn long_leaf_is_truncated() {
        let long = "x".repeat(5_000);
        let shown = leaf_display(&json!(long));
        assert!(shown.chars().count() <= MAX_LEAF_CHARS + 1);
        assert!(shown.ends_with('…'));
        assert_eq!(full_value_text(&json!(long)), long);
        assert_eq!(leaf_display(&json!(5)), "5");
    }

    #[test]
    fn search_marks_ancestors_of_matches() {
        let v = json!({"a": {"b": {"c": "needle"}}, "d": {"e": 1}, "f": [{"Needle": 0}]});
        let set = matching_containers(&v, "needle");
        let want: HashSet<String> = ["$", "$.a", "$.a.b", "$.f", "$.f[0]"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(set, want);
        assert!(matching_containers(&v, "").is_empty());
        // Cache: query yang sama tidak dihitung ulang.
        let mut st = JsonTreeState::root_open();
        st.search = "Needle".into();
        render(&v, &mut st);
        let first = st.match_cache.as_ref().unwrap().1.clone();
        render(&v, &mut st);
        assert!(Arc::ptr_eq(&first, &st.match_cache.as_ref().unwrap().1));
    }
}
