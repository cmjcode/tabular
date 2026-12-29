//! Hasil query di jendela sendiri (multi-window): snapshot read-only dari
//! hasil aktif, tampil sebagai viewport native egui sehingga bisa dipindah ke
//! monitor lain untuk dibandingkan. Snapshot tidak ikut berubah saat query
//! dijalankan ulang atau tab ditutup, dan tidak disimpan ke sesi. Backend
//! tanpa multi-viewport (iOS/Android) menampilkannya sebagai jendela tertanam.

use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::sync::Arc;

use super::{Tabular, style};

/// Batas baris per snapshot supaya salinan tidak menggandakan memori hasil besar.
pub(crate) const MAX_ROWS: usize = 100_000;

pub(crate) struct ResultWindow {
    id: u64,
    title: String,
    sql: String,
    headers: Arc<Vec<String>>,
    rows: Arc<Vec<Vec<String>>>,
    /// Baris asli sebelum dipotong `MAX_ROWS`.
    total_rows: usize,
    filter: String,
    /// Indeks baris yang lolos filter; dihitung ulang hanya saat filter berubah.
    filtered: Vec<usize>,
    filter_applied: String,
    open: bool,
}

impl ResultWindow {
    pub(crate) fn new(
        id: u64,
        title: String,
        sql: String,
        headers: Vec<String>,
        rows: &[Vec<String>],
    ) -> Self {
        let total_rows = rows.len();
        let kept: Vec<Vec<String>> = rows.iter().take(MAX_ROWS).cloned().collect();
        let filtered = (0..kept.len()).collect();
        Self {
            id,
            title,
            sql,
            headers: Arc::new(headers),
            rows: Arc::new(kept),
            total_rows,
            filter: String::new(),
            filtered,
            filter_applied: String::new(),
            open: true,
        }
    }

    fn refilter(&mut self) {
        if self.filter == self.filter_applied {
            return;
        }
        self.filtered = filter_rows(&self.rows, &self.filter);
        self.filter_applied = self.filter.clone();
    }

    /// Baris yang tampil sebagai TSV (header + baris terfilter).
    fn as_tsv(&self) -> String {
        let mut out = self.headers.join("\t");
        for &i in &self.filtered {
            out.push('\n');
            out.push_str(&self.rows[i].join("\t"));
        }
        out
    }
}

/// Indeks baris yang mengandung `needle` di sel mana pun (tanpa beda huruf).
pub(crate) fn filter_rows(rows: &[Vec<String>], needle: &str) -> Vec<usize> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return (0..rows.len()).collect();
    }
    rows.iter()
        .enumerate()
        .filter(|(_, row)| row.iter().any(|c| c.to_lowercase().contains(&needle)))
        .map(|(i, _)| i)
        .collect()
}

/// Buka hasil aktif tab aktif (atau grid yang sedang tampil) di jendela baru.
pub(crate) fn open_active(t: &mut Tabular) {
    let tab = t.query_tabs.get(t.active_tab_index);
    let from_result = tab.and_then(|tab| {
        tab.results.get(tab.active_result_index).map(|r| {
            let rows = if r.all_rows.is_empty() {
                &r.rows
            } else {
                &r.all_rows
            };
            let name = if r.table_name.trim().is_empty() {
                tab.title.clone()
            } else {
                r.table_name.clone()
            };
            (
                name,
                r.executed_sql.clone(),
                r.headers.clone(),
                rows.clone(),
            )
        })
    });
    let (name, sql, headers, rows) = match from_result {
        Some(found) if !found.2.is_empty() => found,
        _ => {
            if t.current_table_headers.is_empty() {
                t.toasts
                    .info("Run a query first: there is no result to open");
                return;
            }
            let name = if t.current_table_name.trim().is_empty() {
                "Result".to_string()
            } else {
                t.current_table_name.clone()
            };
            (
                name,
                String::new(),
                t.current_table_headers.clone(),
                t.all_table_data.clone(),
            )
        }
    };
    open(t, name, sql, headers, &rows);
}

/// Buka result ke-`index` dari tab aktif (menu klik kanan strip result).
pub(crate) fn open_result(t: &mut Tabular, index: usize) {
    let Some((name, sql, headers, rows)) = t.query_tabs.get(t.active_tab_index).and_then(|tab| {
        tab.results.get(index).map(|r| {
            let rows = if r.all_rows.is_empty() {
                r.rows.clone()
            } else {
                r.all_rows.clone()
            };
            let name = if r.table_name.trim().is_empty() {
                tab.title.clone()
            } else {
                r.table_name.clone()
            };
            (name, r.executed_sql.clone(), r.headers.clone(), rows)
        })
    }) else {
        return;
    };
    open(t, name, sql, headers, &rows);
}

fn open(t: &mut Tabular, name: String, sql: String, headers: Vec<String>, rows: &[Vec<String>]) {
    t.next_result_window_id += 1;
    let id = t.next_result_window_id;
    let title = format!("{name} — Tabular");
    if rows.len() > MAX_ROWS {
        t.toasts.info(format!(
            "The new window shows the first {MAX_ROWS} of {} rows",
            rows.len()
        ));
    }
    t.result_windows
        .push(ResultWindow::new(id, title, sql, headers, rows));
}

/// Gambar semua jendela hasil; dipanggil sekali per frame dari `App::ui`.
pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    if t.result_windows.is_empty() {
        return;
    }
    for win in &mut t.result_windows {
        let viewport_id = egui::ViewportId::from_hash_of(("result_window", win.id));
        let builder = egui::ViewportBuilder::default()
            .with_title(win.title.clone())
            .with_inner_size([960.0, 600.0])
            .with_min_inner_size([360.0, 200.0]);
        ctx.show_viewport_immediate(viewport_id, builder, |ui, class| {
            if class == egui::ViewportClass::Immediate
                && ui.input(|i| i.viewport().close_requested())
            {
                win.open = false;
            }
            egui::CentralPanel::default().show(ui, |ui| body(ui, win));
        });
    }
    t.result_windows.retain(|w| w.open);
}

fn body(ui: &mut egui::Ui, win: &mut ResultWindow) {
    ui.horizontal(|ui| {
        let shown = win.rows.len();
        let count = if win.total_rows > shown {
            format!("{shown} of {} rows", win.total_rows)
        } else {
            format!("{shown} rows")
        };
        ui.label(egui::RichText::new(count).strong());
        if win.filter_applied.trim().is_empty() {
            ui.label(
                egui::RichText::new("Snapshot: does not change when the query runs again").weak(),
            );
        } else {
            ui.label(egui::RichText::new(format!("{} match", win.filtered.len())).weak());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Close").clicked() {
                win.open = false;
            }
            if ui
                .button("Copy as TSV")
                .on_hover_text("Copy the header and the visible rows, tab-separated")
                .clicked()
            {
                ui.ctx().copy_text(win.as_tsv());
            }
            ui.add(
                egui::TextEdit::singleline(&mut win.filter)
                    .hint_text("Filter rows")
                    .desired_width(220.0),
            );
        });
    });
    win.refilter();
    if !win.sql.trim().is_empty() {
        egui::CollapsingHeader::new("SQL")
            .id_salt(("result_window_sql", win.id))
            .show(ui, |ui| {
                let mut sql = win.sql.clone();
                ui.add(
                    egui::TextEdit::multiline(&mut sql)
                        .code_editor()
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .interactive(false),
                );
            });
    }
    ui.add_space(style::tokens::SPACE_SM);
    let headers = Arc::clone(&win.headers);
    let rows = Arc::clone(&win.rows);
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 6.0;
    egui::ScrollArea::horizontal()
        .id_salt(("result_window_scroll", win.id))
        .show(ui, |ui| {
            let mut table = TableBuilder::new(ui)
                .id_salt(("result_window_table", win.id))
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(56.0));
            for _ in headers.iter() {
                table = table.column(Column::initial(160.0).at_least(40.0).clip(true));
            }
            table
                .header(row_height + 2.0, |mut header| {
                    header.col(|ui| {
                        ui.label(egui::RichText::new("#").weak());
                    });
                    for h in headers.iter() {
                        header.col(|ui| {
                            ui.label(egui::RichText::new(h).strong());
                        });
                    }
                })
                .body(|body| {
                    body.rows(row_height, win.filtered.len(), |mut row| {
                        let idx = win.filtered[row.index()];
                        let cells = &rows[idx];
                        row.col(|ui| {
                            ui.label(egui::RichText::new((idx + 1).to_string()).weak());
                        });
                        for c in 0..headers.len() {
                            let value = cells.get(c).map(String::as_str).unwrap_or("");
                            row.col(|ui| {
                                let first_line = value.lines().next().unwrap_or("");
                                let resp = ui.add(
                                    egui::Label::new(egui::RichText::new(first_line).monospace())
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                );
                                resp.context_menu(|ui| {
                                    if ui.button("Copy Value").clicked() {
                                        ui.ctx().copy_text(value.to_string());
                                        ui.close();
                                    }
                                    if ui.button("Copy Row").clicked() {
                                        ui.ctx().copy_text(cells.join("\t"));
                                        ui.close();
                                    }
                                });
                            });
                        }
                    });
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Vec<String>> {
        vec![
            vec!["1".into(), "Alice".into()],
            vec!["2".into(), "bob".into()],
            vec!["3".into(), "Carol".into()],
        ]
    }

    #[test]
    fn filter_is_case_insensitive_over_every_cell() {
        assert_eq!(filter_rows(&rows(), "BO"), vec![1]);
        assert_eq!(filter_rows(&rows(), "3"), vec![2]);
        assert_eq!(filter_rows(&rows(), "  "), vec![0, 1, 2]);
        assert!(filter_rows(&rows(), "zed").is_empty());
    }

    #[test]
    fn snapshot_is_capped_and_copies_the_visible_rows() {
        let many: Vec<Vec<String>> = (0..MAX_ROWS + 5).map(|i| vec![i.to_string()]).collect();
        let w = ResultWindow::new(1, "t".into(), String::new(), vec!["n".into()], &many);
        assert_eq!(w.rows.len(), MAX_ROWS);
        assert_eq!(w.total_rows, MAX_ROWS + 5);

        let mut w = ResultWindow::new(
            2,
            "t".into(),
            String::new(),
            vec!["id".into(), "name".into()],
            &rows(),
        );
        w.filter = "carol".into();
        w.refilter();
        assert_eq!(w.as_tsv(), "id\tname\n3\tCarol");
    }

    /// Konteks headless tidak punya multi-viewport: egui memakai jendela
    /// tertanam. Render harus jalan tanpa panik dan filter harus diterapkan.
    #[test]
    fn renders_embedded_without_panicking() {
        let mut t = Tabular::new();
        open(
            &mut t,
            "users".into(),
            "select * from users".into(),
            vec!["id".into(), "name".into()],
            &rows(),
        );
        t.result_windows[0].filter = "ali".into();
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| render(&mut t, ui.ctx()));
            out.textures_delta.clear();
        }
        assert_eq!(t.result_windows.len(), 1);
        assert_eq!(t.result_windows[0].filtered, vec![0]);
        t.result_windows[0].open = false;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| render(&mut t, ui.ctx()));
        out.textures_delta.clear();
        assert!(t.result_windows.is_empty(), "closed windows are dropped");
    }
}
