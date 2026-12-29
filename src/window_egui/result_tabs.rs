//! Strip tab hasil di atas grid: satu tab per result set dari batch terakhir,
//! ditambah result yang di-pin dari run sebelumnya.
//!
//! Judul tab memakai `QueryResult::table_name` (komentar baris pertama
//! statement, mis. `-- Total per bulan`, atau "Result N"). Klik kanan membuka
//! Pin/Unpin, Close, Close Others dan Copy SQL; ikon pin dan tombol tutup ada
//! langsung di tab.

use super::Tabular;
use super::style::{self, tokens};
use crate::data_table;
use eframe::egui;
use egui_icons::icons::{ICON_CLOSE, ICON_PUSH_PIN};

/// Aksi dari strip; diterapkan setelah render agar tidak meminjam `tabular`
/// saat strip digambar.
enum StripAction {
    Show(usize),
    TogglePin(usize),
    Close(usize),
    CloseOthers(usize),
    CopySql(usize),
    OpenWindow(usize),
}

/// Ringkasan satu tab untuk digambar.
struct TabInfo {
    title: String,
    pinned: bool,
    is_error: bool,
    hover: String,
}

/// Gambar strip bila tab aktif punya lebih dari satu result.
pub(crate) fn render(tabular: &mut Tabular, ui: &mut egui::Ui) {
    let Some(tab) = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .filter(|t| t.results.len() > 1)
    else {
        return;
    };
    let active = tab.active_result_index;
    let infos: Vec<TabInfo> = tab
        .results
        .iter()
        .enumerate()
        .map(|(i, r)| TabInfo {
            title: if r.table_name.trim().is_empty() {
                format!("Result {}", i + 1)
            } else {
                r.table_name.clone()
            },
            pinned: r.pinned,
            is_error: r.query_message_is_error,
            hover: hover_text(r),
        })
        .collect();

    let mut action = None;
    egui::ScrollArea::horizontal()
        .id_salt("result_tab_strip")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = tokens::SPACE_2XS;
                for (i, info) in infos.iter().enumerate() {
                    if let Some(a) = render_tab(ui, i, info, i == active) {
                        action = Some(a);
                    }
                }
            });
        });
    ui.separator();

    if let Some(action) = action {
        apply(tabular, ui.ctx(), action);
    }
}

fn hover_text(r: &crate::models::structs::QueryResult) -> String {
    let mut lines = Vec::new();
    if r.query_message_is_error {
        lines.push("Failed".to_string());
    } else if r.headers.is_empty() {
        if let Some(n) = r.affected_rows {
            lines.push(format!("{n} rows affected"));
        }
    } else {
        lines.push(format!("{} rows", r.total_rows));
    }
    if r.execution_time_ms > 0 {
        lines.push(format!("{} ms", r.execution_time_ms));
    }
    if r.pinned {
        lines.push("Pinned: kept when the query runs again".to_string());
    }
    let sql: String = r.executed_sql.trim().chars().take(300).collect();
    if !sql.is_empty() {
        lines.push(String::new());
        lines.push(sql);
    }
    lines.join("\n")
}

fn render_tab(
    ui: &mut egui::Ui,
    index: usize,
    info: &TabInfo,
    is_active: bool,
) -> Option<StripAction> {
    let mut action = None;
    let accent = style::theme_accent(ui.ctx());
    let muted = style::theme_muted_text(ui.ctx());
    let fill = if is_active {
        accent
    } else {
        egui::Color32::TRANSPARENT
    };
    let text_color = if is_active {
        egui::Color32::WHITE
    } else if info.is_error {
        style::tone_color(ui.ctx(), style::Tone::Danger)
    } else {
        ui.visuals().text_color()
    };
    let icon_color = if is_active {
        egui::Color32::WHITE
    } else {
        muted
    };

    let frame = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(
            1.0,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .corner_radius(egui::CornerRadius::same(tokens::RADIUS_SM))
        .inner_margin(egui::Margin::symmetric(tokens::SPACE_SM as i8, 1));
    let inner = frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_XS;
        if info.pinned {
            ui.label(
                egui::RichText::new(ICON_PUSH_PIN.codepoint)
                    .size(tokens::TEXT_SMALL)
                    .color(icon_color),
            );
        }
        let mut title = egui::RichText::new(&info.title)
            .size(tokens::TEXT_SMALL)
            .color(text_color);
        if is_active {
            title = title.strong();
        }
        let title_resp = ui
            .add(
                egui::Label::new(title)
                    .sense(egui::Sense::click())
                    .truncate(),
            )
            .on_hover_text(&info.hover);
        if title_resp.clicked() {
            action = Some(StripAction::Show(index));
        }
        let close = ui
            .add(
                egui::Button::new(
                    egui::RichText::new(ICON_CLOSE.codepoint)
                        .size(tokens::TEXT_SMALL)
                        .color(icon_color),
                )
                .frame(false),
            )
            .on_hover_text("Close result");
        if close.clicked() {
            action = Some(StripAction::Close(index));
        }
        title_resp
    });
    let whole = inner.response.interact(egui::Sense::click());
    if whole.clicked() && action.is_none() {
        action = Some(StripAction::Show(index));
    }
    if whole.middle_clicked() {
        action = Some(StripAction::Close(index));
    }
    let menu_target = inner.inner.union(whole);
    menu_target.context_menu(|ui| {
        let pin_label = if info.pinned { "Unpin" } else { "Pin" };
        if ui
            .button(pin_label)
            .on_hover_text("Pinned results stay when the query runs again")
            .clicked()
        {
            action = Some(StripAction::TogglePin(index));
            ui.close();
        }
        if ui.button("Copy SQL").clicked() {
            action = Some(StripAction::CopySql(index));
            ui.close();
        }
        if ui
            .button("Open in New Window")
            .on_hover_text("A snapshot you can move to another screen")
            .clicked()
        {
            action = Some(StripAction::OpenWindow(index));
            ui.close();
        }
        ui.separator();
        if ui.button("Close").clicked() {
            action = Some(StripAction::Close(index));
            ui.close();
        }
        if ui.button("Close Others").clicked() {
            action = Some(StripAction::CloseOthers(index));
            ui.close();
        }
    });
    action
}

fn apply(tabular: &mut Tabular, ctx: &egui::Context, action: StripAction) {
    match action {
        StripAction::Show(i) => show_result(tabular, i),
        StripAction::TogglePin(i) => {
            if let Some(r) = tabular
                .query_tabs
                .get_mut(tabular.active_tab_index)
                .and_then(|t| t.results.get_mut(i))
            {
                r.pinned = !r.pinned;
            }
        }
        StripAction::CopySql(i) => {
            if let Some(sql) = tabular
                .query_tabs
                .get(tabular.active_tab_index)
                .and_then(|t| t.results.get(i))
                .map(|r| r.executed_sql.clone())
            {
                ctx.copy_text(sql);
            }
        }
        StripAction::OpenWindow(i) => super::result_windows::open_result(tabular, i),
        StripAction::Close(i) => close_results(tabular, |idx| idx == i),
        StripAction::CloseOthers(i) => close_results(tabular, |idx| idx != i),
    }
}

/// Buang result yang cocok dengan `remove`, lalu tampilkan result yang tepat:
/// result aktif bila masih ada, selain itu tetangga terdekatnya.
fn close_results(tabular: &mut Tabular, remove: impl Fn(usize) -> bool) {
    let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) else {
        return;
    };
    let before = tab.active_result_index;
    let active_removed = remove(before);
    let mut kept_before_active = 0;
    let mut idx = 0;
    tab.results.retain(|_| {
        let keep = !remove(idx);
        if keep && idx < before {
            kept_before_active += 1;
        }
        idx += 1;
        keep
    });
    if tab.results.is_empty() {
        tab.active_result_index = 0;
        return;
    }
    let next = kept_before_active.min(tab.results.len() - 1);
    tab.active_result_index = next;
    // Result yang tampil ikut dibuang: tampilkan penggantinya. Bila result
    // aktif bertahan, cukup indeksnya yang bergeser.
    if active_removed {
        show_result(tabular, next);
    }
}

/// Jadikan result `i` tampilan grid tab aktif.
pub(crate) fn show_result(tabular: &mut Tabular, i: usize) {
    let mut switched = false;
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.active_result_index = i;
        if let Some(res) = tab.results.get(i) {
            // Sinkronkan ke tampilan; potongan halaman dibuat dari all_rows di
            // bawah (sebelumnya seluruh baris ditampilkan sekaligus dan
            // paginasi terabaikan).
            tabular.current_table_headers = res.headers.clone();
            tabular.all_table_data = res.all_rows.clone();
            tabular.current_table_name = res.table_name.clone();
            tabular.total_rows = res.total_rows;
            tabular.current_page = res.current_page;
            tabular.page_size = res.page_size.max(1);
            tabular.current_column_metadata = res.column_metadata.clone();
            tabular.query_message = res.query_message.clone();
            tabular.query_message_is_error = res.query_message_is_error;
            tabular.last_executed_sql = res.executed_sql.clone();
            tabular.last_statement_type = res.statement_type;
            tabular.last_affected_rows = res.affected_rows;
            tabular.last_execution_duration_ms = res.execution_time_ms;
            tabular.show_message_panel = true;
            tab.result_table_name = res.table_name.clone();
            tab.query_message = res.query_message.clone();
            tab.query_message_is_error = res.query_message_is_error;
            tab.last_executed_sql = res.executed_sql.clone();
            tab.last_statement_type = res.statement_type;
            tab.last_affected_rows = res.affected_rows;
            tab.total_rows = res.total_rows;
            tab.current_page = res.current_page;
            switched = true;
        }
    }
    if switched {
        // Result dari batch bukan hasil server pagination.
        tabular.use_server_pagination = false;
        tabular.current_base_query.clear();
        tabular.actual_total_rows = None;
        data_table::update_current_page_data(tabular);
    }
}
