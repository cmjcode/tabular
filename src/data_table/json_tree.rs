//! Widget pohon JSON yang bisa dilipat, dipakai bersama oleh cell inspector
//! dan panel respons REST client.
//!
//! Supaya body besar tidak membekukan UI: hanya node yang terbuka yang
//! dirender, kedalaman di atas [`MAX_TREE_DEPTH`] tampil sebagai "…" tanpa
//! rekursi, anak per node dibatasi [`MAX_CHILDREN`], dan pencarian pada
//! object/array hanya mencocokkan nama kunci (bukan seluruh isi subtree).

use std::collections::HashSet;

use eframe::egui;

use serde_json::Value as JsonValue;

/// Status lipatan dan pencarian satu pohon.
#[derive(Clone, Debug, Default)]
pub struct JsonTreeState {
    pub collapsed: HashSet<String>,
    pub search: String,
}

/// Kedalaman maksimal yang dirender; lebih dalam tampil "…".
pub const MAX_TREE_DEPTH: usize = 64;
/// Body di atas ukuran ini tidak ditawarkan tampilan pohon.
pub const MAX_TREE_BYTES: usize = 10 * 1024 * 1024;
/// Anak per object/array yang dirender; sisanya diringkas.
pub const MAX_CHILDREN: usize = 1000;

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

/// Path anak langsung root yang berupa object/array. Dipakai sebagai status
/// lipatan awal respons: hanya level pertama yang terbuka, sehingga body
/// besar tidak merender seluruh isinya pada frame pertama.
pub fn nested_paths(value: &JsonValue) -> HashSet<String> {
    let nested = |c: &JsonValue| c.is_object() || c.is_array();
    match value {
        JsonValue::Object(map) => map
            .iter()
            .filter(|(_, c)| nested(c))
            .map(|(k, _)| format!("$.{k}"))
            .collect(),
        JsonValue::Array(items) => items
            .iter()
            .enumerate()
            .filter(|(_, c)| nested(c))
            .map(|(i, _)| format!("$[{i}]"))
            .collect(),
        _ => HashSet::new(),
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
    let mut copy = None;
    egui::ScrollArea::both()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            render_json_node(
                ui,
                "$",
                None,
                value,
                0,
                &mut st.collapsed,
                &st.search,
                &mut copy,
            );
        });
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

/// Menu klik kanan baris: salin path atau nilai.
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
            *action_copy_text = Some(match value {
                JsonValue::String(s) => s.clone(),
                JsonValue::Object(_) | JsonValue::Array(_) => {
                    serde_json::to_string_pretty(value).unwrap_or_default()
                }
                _ => value.to_string(),
            });
            ui.close();
        }
    });
}

/// Render satu node secara rekursif (hanya node yang terbuka).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_json_node(
    ui: &mut egui::Ui,
    path: &str,
    key_name: Option<&str>,
    value: &JsonValue,
    depth: usize,
    collapsed_paths: &mut HashSet<String>,
    search_query: &str,
    action_copy_text: &mut Option<String>,
) {
    let dark = ui.visuals().dark_mode;
    let indent = (depth as f32) * 16.0;
    let q = search_query.to_lowercase();
    let key_matches = !q.is_empty() && key_name.is_some_and(|k| k.to_lowercase().contains(&q));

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
            let is_collapsed = collapsed_paths.contains(path);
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
                if is_collapsed {
                    egui_icons::icons::ICON_CHEVRON_RIGHT.codepoint
                } else {
                    egui_icons::icons::ICON_EXPAND_MORE.codepoint
                },
                kind_icon
            );

            let row = ui.horizontal(|ui| {
                ui.add_space(indent);
                let toggle_resp = ui.selectable_label(false, egui::RichText::new(icon).size(12.0));
                if toggle_resp.clicked() {
                    if is_collapsed {
                        collapsed_paths.remove(path);
                    } else {
                        collapsed_paths.insert(path.to_string());
                    }
                }
                if let Some(k) = key_name {
                    ui.label(
                        egui::RichText::new(format!("\"{}\": ", k))
                            .color(key_color(ui, key_matches))
                            .strong()
                            .monospace(),
                    );
                }
                ui.label(
                    egui::RichText::new(count_label)
                        .size(11.0)
                        .color(ui.visuals().weak_text_color())
                        .monospace(),
                );
                if ui
                    .small_button(egui_icons::icons::ICON_CONTENT_COPY.codepoint)
                    .on_hover_text(copy_hint)
                    .clicked()
                {
                    if let Ok(s) = serde_json::to_string_pretty(value) {
                        *action_copy_text = Some(s);
                    }
                }
            });
            row_context_menu(&row.response, path, value, action_copy_text);

            if is_collapsed {
                return;
            }
            let mut shown = 0usize;
            let total = match value {
                JsonValue::Object(map) => {
                    for (child_key, child_val) in map.iter().take(MAX_CHILDREN) {
                        let child_path = format!("{}.{}", path, child_key);
                        render_json_node(
                            ui,
                            &child_path,
                            Some(child_key.as_str()),
                            child_val,
                            depth + 1,
                            collapsed_paths,
                            search_query,
                            action_copy_text,
                        );
                        shown += 1;
                    }
                    map.len()
                }
                JsonValue::Array(arr) => {
                    for (idx, item) in arr.iter().enumerate().take(MAX_CHILDREN) {
                        let child_path = format!("{}[{}]", path, idx);
                        let idx_label = format!("[{}]", idx);
                        render_json_node(
                            ui,
                            &child_path,
                            Some(&idx_label),
                            item,
                            depth + 1,
                            collapsed_paths,
                            search_query,
                            action_copy_text,
                        );
                        shown += 1;
                    }
                    arr.len()
                }
                _ => 0,
            };
            if total > shown {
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
            let value_matches = !q.is_empty()
                && match value {
                    JsonValue::String(s) => s.to_lowercase().contains(&q),
                    other => other.to_string().to_lowercase().contains(&q),
                };
            let row = ui.horizontal(|ui| {
                ui.add_space(indent + 18.0);
                if let Some(k) = key_name {
                    let mut c = key_color(ui, key_matches || value_matches);
                    if !(key_matches || value_matches) && dark {
                        c = egui::Color32::from_rgb(140, 190, 255);
                    }
                    ui.label(
                        egui::RichText::new(format!("\"{}\": ", k))
                            .color(c)
                            .strong()
                            .monospace(),
                    );
                }
                let val_text = match value {
                    JsonValue::String(s) => egui::RichText::new(format!("\"{}\"", s))
                        .color(if dark {
                            egui::Color32::from_rgb(150, 225, 150)
                        } else {
                            egui::Color32::from_rgb(30, 130, 40)
                        })
                        .monospace(),
                    JsonValue::Number(n) => egui::RichText::new(n.to_string())
                        .color(if dark {
                            egui::Color32::from_rgb(240, 170, 110)
                        } else {
                            egui::Color32::from_rgb(180, 80, 10)
                        })
                        .monospace(),
                    JsonValue::Bool(b) => egui::RichText::new(b.to_string())
                        .color(if *b {
                            egui::Color32::from_rgb(100, 200, 255)
                        } else {
                            egui::Color32::from_rgb(255, 120, 120)
                        })
                        .monospace()
                        .strong(),
                    _ => egui::RichText::new("null")
                        .color(egui::Color32::from_rgb(160, 160, 160))
                        .italics()
                        .monospace(),
                };
                if ui.label(val_text).clicked() {
                    *action_copy_text = Some(match value {
                        JsonValue::String(s) => s.clone(),
                        _ => value.to_string(),
                    });
                }
            });
            row_context_menu(&row.response, path, value, action_copy_text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Kedalaman pohon yang akan dirender (dibatasi [`MAX_TREE_DEPTH`]).
    /// Iteratif supaya nilai yang sangat dalam tidak menghabiskan stack.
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
        let top: HashSet<String> = ["$.a", "$.e"].into_iter().map(String::from).collect();
        assert_eq!(nested_paths(&v), top);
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

        let ctx = egui::Context::default();
        let mut st = JsonTreeState::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let copied = render_json_tree(ui, "t", &v, &mut st);
            assert!(copied.is_none());
        });
        out.textures_delta.clear();

        // Array lebar: anak dibatasi tanpa panic.
        let wide = JsonValue::Array((0..5000).map(|i| json!(i)).collect());
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            render_json_tree(ui, "w", &wide, &mut st);
        });
        out.textures_delta.clear();
    }
}
