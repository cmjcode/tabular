//! Deteksi file `.sql` yang berubah di luar Tabular (git pull, editor lain).
//!
//! Setiap 5 detik selama jendela fokus, dan setiap kali fokus kembali, waktu
//! modifikasi file milik tab query diperiksa di latar. File yang mtime-nya
//! berubah dibaca dan dibandingkan dengan isi tab (baris metadata
//! `-- tabular:` diabaikan, karena Save menambahkannya):
//! - isi sama: hanya baseline yang diperbarui (termasuk simpanan Tabular sendiri);
//! - tab tanpa perubahan lokal: dimuat ulang otomatis dengan toast;
//! - tab dengan perubahan lokal: banner Reload / Keep Mine di atas editor.
//!
//! Tidak ada I/O di jalur render; hasil diterapkan per id tab lewat `spawn_then`.

use super::Tabular;
use super::style::{self, tokens};
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

/// File lebih besar dari ini tidak dibaca ulang otomatis.
const MAX_RELOAD_BYTES: u64 = 10 * 1024 * 1024;
const CHECK_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct SqlFileWatch {
    /// mtime terakhir yang diketahui sinkron per id tab.
    baselines: HashMap<usize, SystemTime>,
    /// Tab dengan perubahan lokal yang filenya juga berubah di disk:
    /// isi disk menunggu keputusan user.
    conflicts: HashMap<usize, Conflict>,
    last_check: Option<Instant>,
    was_focused: bool,
}

#[derive(Clone)]
struct Conflict {
    mtime: SystemTime,
    disk_content: String,
}

/// Hasil pemeriksaan satu file di latar.
struct Probe {
    tab_id: usize,
    path: String,
    mtime: SystemTime,
    /// Isi file bila mtime berbeda dari baseline (dan ukurannya wajar).
    content: Option<String>,
}

/// Isi file tanpa baris metadata Tabular, untuk membandingkan isi tab dengan disk.
pub(crate) fn normalized(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with("-- tabular:"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Panggil sekali per frame dari loop utama.
pub(crate) fn tick(t: &mut Tabular) {
    let focused = t.window_focused;
    let regained = focused && !t.sql_file_watch.was_focused;
    t.sql_file_watch.was_focused = focused;
    if !focused {
        return;
    }
    let due = t
        .sql_file_watch
        .last_check
        .is_none_or(|at| at.elapsed() >= CHECK_INTERVAL);
    if !(regained || due) {
        return;
    }
    t.sql_file_watch.last_check = Some(Instant::now());

    // Tab yang sudah tertutup tidak perlu baseline lagi.
    let open: HashSet<usize> = t.query_tabs.iter().map(|tab| tab.id).collect();
    t.sql_file_watch.baselines.retain(|id, _| open.contains(id));
    t.sql_file_watch.conflicts.retain(|id, _| open.contains(id));

    let targets: Vec<(usize, String, Option<SystemTime>)> = t
        .query_tabs
        .iter()
        .filter(|tab| is_sql_editor_tab(tab))
        .filter(|tab| !t.sql_file_watch.conflicts.contains_key(&tab.id))
        .filter_map(|tab| {
            let path = tab.file_path.clone()?;
            Some((
                tab.id,
                path,
                t.sql_file_watch.baselines.get(&tab.id).copied(),
            ))
        })
        .collect();
    if targets.is_empty() {
        return;
    }
    t.spawn_then_once(
        "sql_file_watch".to_string(),
        async move { probe_all(targets).await },
        apply_probes,
    );
}

/// Dipanggil setelah Tabular sendiri menulis file tab: mtime baru menjadi
/// baseline dan konflik lama gugur, supaya simpanan sendiri tidak dilaporkan
/// sebagai perubahan dari luar saat user langsung lanjut mengetik.
pub(crate) fn note_saved(t: &mut Tabular, tab_id: usize, path: &str) {
    t.sql_file_watch.conflicts.remove(&tab_id);
    match std::fs::metadata(path).and_then(|m| m.modified()) {
        Ok(mtime) => t.sql_file_watch.baselines.insert(tab_id, mtime),
        Err(_) => t.sql_file_watch.baselines.remove(&tab_id),
    };
}

fn is_sql_editor_tab(tab: &crate::ui_models::QueryTab) -> bool {
    tab.file_viewer_state.is_none()
        && tab.http_client_state.is_none()
        && tab.diagram_state.is_none()
        && tab
            .file_path
            .as_deref()
            .is_some_and(|p| p.to_ascii_lowercase().ends_with(".sql"))
}

async fn probe_all(targets: Vec<(usize, String, Option<SystemTime>)>) -> Vec<Probe> {
    let mut out = Vec::new();
    for (tab_id, path, baseline) in targets {
        // File yang hilang atau tak terbaca dilewati: Save berikutnya yang
        // melaporkan error, bukan pemeriksa ini.
        let Ok(meta) = tokio::fs::metadata(&path).await else {
            continue;
        };
        let Ok(mtime) = meta.modified() else {
            continue;
        };
        let content = if baseline != Some(mtime) && meta.len() <= MAX_RELOAD_BYTES {
            match tokio::fs::read(&path).await {
                Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
                Err(_) => None,
            }
        } else {
            None
        };
        out.push(Probe {
            tab_id,
            path,
            mtime,
            content,
        });
    }
    out
}

fn apply_probes(t: &mut Tabular, probes: Vec<Probe>) {
    for probe in probes {
        apply_probe(t, probe);
    }
}

fn apply_probe(t: &mut Tabular, probe: Probe) {
    let Some(index) = t.query_tabs.iter().position(|tab| tab.id == probe.tab_id) else {
        return;
    };
    // Tab sudah pindah file sejak pemeriksaan dimulai (Save As).
    if t.query_tabs[index].file_path.as_deref() != Some(probe.path.as_str()) {
        return;
    }
    let baseline = t.sql_file_watch.baselines.get(&probe.tab_id).copied();
    if baseline == Some(probe.mtime) {
        return;
    }
    let Some(disk) = probe.content else {
        // Terlalu besar atau tak terbaca: jangan dimuat ulang, cukup baseline.
        t.sql_file_watch.baselines.insert(probe.tab_id, probe.mtime);
        return;
    };
    let is_active = index == t.active_tab_index;
    let current = if is_active {
        t.editor.text.clone()
    } else {
        t.query_tabs[index].content.clone()
    };
    if normalized(&current) == normalized(&disk) || baseline.is_none() {
        // Sinkron, atau pertama kali tab ini terlihat: jadikan baseline saja.
        // (Saat pertama terlihat tidak ada pembanding yang bisa dipercaya.)
        t.sql_file_watch.baselines.insert(probe.tab_id, probe.mtime);
        return;
    }
    let locally_modified = t.query_tabs[index].is_modified;
    if locally_modified {
        t.sql_file_watch.conflicts.insert(
            probe.tab_id,
            Conflict {
                mtime: probe.mtime,
                disk_content: disk,
            },
        );
        return;
    }
    let title = t.query_tabs[index].title.clone();
    reload_tab(t, index, disk);
    t.sql_file_watch.baselines.insert(probe.tab_id, probe.mtime);
    t.toasts
        .info(format!("Reloaded “{title}”: the file changed on disk"));
}

fn reload_tab(t: &mut Tabular, index: usize, disk: String) {
    let is_active = index == t.active_tab_index;
    if let Some(tab) = t.query_tabs.get_mut(index) {
        tab.content = disk.clone();
        tab.is_modified = false;
        tab.is_saved = true;
    }
    if is_active {
        t.editor.set_text(disk);
        t.highlight_cache.clear();
        t.last_highlight_hash = None;
        t.sql_semantic_snapshot = None;
    }
}

/// Banner di atas editor bila file tab aktif berubah di disk sementara tab
/// punya perubahan yang belum disimpan.
pub(crate) fn render_banner(t: &mut Tabular, ui: &mut egui::Ui) {
    let Some(tab) = t.query_tabs.get(t.active_tab_index) else {
        return;
    };
    let tab_id = tab.id;
    if !t.sql_file_watch.conflicts.contains_key(&tab_id) {
        return;
    }
    let mut reload = false;
    let mut keep = false;
    let warning = style::tone_color(ui.ctx(), style::Tone::Warning);
    egui::Frame::new()
        .fill(warning.gamma_multiply(0.15))
        .stroke(egui::Stroke::new(1.0, warning))
        .corner_radius(egui::CornerRadius::same(tokens::RADIUS_SM))
        .inner_margin(egui::Margin::symmetric(
            tokens::SPACE_MD as i8,
            tokens::SPACE_XS as i8,
        ))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(egui_icons::icons::ICON_WARNING.codepoint).color(warning),
                );
                ui.label(
                    egui::RichText::new(
                        "This file changed on disk, and this tab has unsaved changes.",
                    )
                    .size(tokens::TEXT_SMALL),
                );
                if ui
                    .button("Reload")
                    .on_hover_text("Discard your changes and load the file from disk")
                    .clicked()
                {
                    reload = true;
                }
                if ui
                    .button("Keep Mine")
                    .on_hover_text("Keep your version; saving will overwrite the file")
                    .clicked()
                {
                    keep = true;
                }
            });
        });
    ui.add_space(tokens::SPACE_2XS);
    if !(reload || keep) {
        return;
    }
    let Some(conflict) = t.sql_file_watch.conflicts.remove(&tab_id) else {
        return;
    };
    t.sql_file_watch.baselines.insert(tab_id, conflict.mtime);
    if reload {
        let index = t.active_tab_index;
        reload_tab(t, index, conflict.disk_content);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_ignores_metadata_header_and_outer_whitespace() {
        let disk = "-- tabular: connection_id=3\n-- tabular: database=app\n\nSELECT 1;\n";
        assert_eq!(normalized(disk), "SELECT 1;");
        assert_eq!(normalized("SELECT 1;"), normalized(disk));
        assert_ne!(normalized("SELECT 2;"), normalized(disk));
    }

    #[test]
    fn normalized_keeps_ordinary_comments() {
        assert_eq!(
            normalized("-- Total per bulan\nSELECT 1;"),
            "-- Total per bulan\nSELECT 1;"
        );
    }
}
