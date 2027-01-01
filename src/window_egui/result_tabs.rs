//! Strip tab hasil di atas grid: satu tab per result set dari batch terakhir,
//! result yang di-pin dari run sebelumnya, dan satu tab untuk live view.
//!
//! Dua jenis tampilan hidup berdampingan di satu tab query:
//!
//! - **Result**: entri di `QueryTab::results`, seluruh barisnya ada di memori.
//! - **Live view**: hasil server pagination atau table browse. State-nya ada
//!   di field tampilan `Tabular` (`current_table_*`, `current_base_query`, …)
//!   dan tidak pernah masuk `results`. Selama user melihat result lain, live
//!   view diparkir di `QueryTab::live_stash`.
//!
//! `QueryTab::result_shown` mengatakan yang mana yang sedang tampil. Setiap
//! jalur yang mengganti isi grid dengan hasil baru wajib lewat [`begin_run`]
//! (query dijalankan) atau [`replace_live_view`] (table browse dimuat), supaya
//! result yang di-pin bertahan dan live view yang di-pin dibekukan dulu.
//!
//! Judul tab memakai `QueryResult::table_name` (komentar baris pertama
//! statement, mis. `-- Total per bulan`, atau "Result N"). Klik kanan membuka
//! Pin/Unpin, Close, Close Others dan Copy SQL; tombol pin dan tombol tutup
//! ada langsung di tab.

use super::Tabular;
use super::style::{self, tokens};
use crate::data_table;
use crate::models::structs::QueryResult;
use crate::ui_models::{LiveViewStash, QueryTab};
use eframe::egui;
use egui_icons::icons::{ICON_CLOSE, ICON_PUSH_PIN};

/// Batas result yang di-pin per tab query (live view yang di-pin ikut
/// dihitung); tiap result menyimpan seluruh barisnya di memori.
pub(crate) const MAX_PINNED: usize = 20;

/// Batas baris snapshot live view, sama dengan jendela result.
const MAX_SNAPSHOT_ROWS: usize = super::result_windows::MAX_ROWS;

/// Tab yang dituju sebuah aksi strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Result(usize),
    Live,
}

/// Aksi dari strip; diterapkan setelah render agar tidak meminjam `tabular`
/// saat strip digambar.
enum StripAction {
    Show(Target),
    TogglePin(Target),
    Close(Target),
    CloseOthers(Target),
    CopySql(Target),
    OpenWindow(Target),
}

/// Ringkasan satu tab untuk digambar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabInfo {
    pub target: Target,
    pub title: String,
    pub pinned: bool,
    pub is_error: bool,
    pub active: bool,
    pub hover: String,
}

/// Ringkasan live view tab aktif untuk strip.
#[derive(Clone, Debug, Default)]
pub(crate) struct LiveInfo {
    pub sql: String,
    pub paged: bool,
}

/// Live view tab aktif, bila ada: diparkir, atau sedang tampil di grid.
/// Selama menunggu hasil pertama run baru, isi grid adalah sisa run lama dan
/// tidak dihitung sebagai live view.
pub(crate) fn live_info(tabular: &Tabular) -> Option<LiveInfo> {
    let tab = tabular.query_tabs.get(tabular.active_tab_index)?;
    // Grid file CSV/XLSX bukan hasil query: tidak ada run yang menggantikannya.
    if tab.file_viewer_state.is_some() {
        return None;
    }
    if let Some(stash) = &tab.live_stash {
        return Some(LiveInfo {
            sql: live_sql(&stash.base_query, &stash.last_executed_sql),
            paged: stash.use_server_pagination && !stash.base_query.is_empty(),
        });
    }
    if tab.result_shown || tabular.current_table_headers.is_empty() {
        return None;
    }
    if tab.awaiting_first_result && tabular.query_execution_in_progress {
        return None;
    }
    Some(LiveInfo {
        sql: live_sql(&tabular.current_base_query, &tabular.last_executed_sql),
        paged: tabular.use_server_pagination && !tabular.current_base_query.is_empty(),
    })
}

fn live_sql(base_query: &str, last_sql: &str) -> String {
    if base_query.trim().is_empty() {
        last_sql.to_string()
    } else {
        base_query.to_string()
    }
}

fn result_title(r: &QueryResult, index: usize) -> String {
    if r.table_name.trim().is_empty() {
        format!("Result {}", index + 1)
    } else {
        r.table_name.clone()
    }
}

/// Judul live view: komentar pertama SQL, nama objek untuk tab tabel
/// (`Table: customers` menjadi "customers"), selain itu "Result".
fn live_title(sql: &str, tab_title: &str) -> String {
    crate::connection::sql::result_title_from_query(sql)
        .or_else(|| {
            ["Table:", "View:", "Collection:"]
                .iter()
                .find_map(|p| tab_title.strip_prefix(p))
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "Result".to_string())
}

/// Daftar tab strip: semua result, lalu live view bila ada.
pub(crate) fn strip_tabs(tab: &QueryTab, live: Option<&LiveInfo>) -> Vec<TabInfo> {
    let mut tabs: Vec<TabInfo> = tab
        .results
        .iter()
        .enumerate()
        .map(|(i, r)| TabInfo {
            target: Target::Result(i),
            title: result_title(r, i),
            pinned: r.pinned,
            is_error: r.query_message_is_error,
            active: tab.result_shown && i == tab.active_result_index,
            hover: hover_text(r),
        })
        .collect();
    if let Some(live) = live {
        tabs.push(TabInfo {
            target: Target::Live,
            title: live_title(&live.sql, &tab.title),
            pinned: tab.live_pinned,
            is_error: false,
            active: !tab.result_shown,
            hover: live_hover_text(live, tab.live_pinned),
        });
    }
    tabs
}

/// Strip tampil bila ada yang bisa dipilih (dua tab atau lebih) atau ada yang
/// di-pin; satu hasil biasa tidak perlu strip.
pub(crate) fn strip_visible(tabs: &[TabInfo]) -> bool {
    tabs.len() >= 2 || tabs.iter().any(|t| t.pinned)
}

/// Gambar strip tab hasil milik tab query aktif.
pub(crate) fn render(tabular: &mut Tabular, ui: &mut egui::Ui) {
    let live = live_info(tabular);
    let Some(tab) = tabular.query_tabs.get(tabular.active_tab_index) else {
        return;
    };
    let tabs = strip_tabs(tab, live.as_ref());
    if !strip_visible(&tabs) {
        return;
    }
    // Selama query berjalan grid diganti indikator eksekusi dan indeks result
    // masih berubah; strip hanya menampilkan, tidak menerima aksi.
    let enabled = !tabular.query_execution_in_progress;

    let mut action = None;
    egui::ScrollArea::horizontal()
        .id_salt("result_tab_strip")
        .show(ui, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = tokens::SPACE_2XS;
                    for info in &tabs {
                        if let Some(a) = render_tab(ui, info) {
                            action = Some(a);
                        }
                    }
                });
            });
        });
    ui.separator();

    if let Some(action) = action
        && enabled
    {
        apply(tabular, ui.ctx(), action);
    }
}

fn hover_text(r: &QueryResult) -> String {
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
    push_sql(&mut lines, &r.executed_sql);
    lines.join("\n")
}

fn live_hover_text(live: &LiveInfo, pinned: bool) -> String {
    let mut lines = Vec::new();
    if live.paged {
        lines.push("Loaded page by page from the server".to_string());
    }
    if pinned {
        lines.push(if live.paged {
            "Pinned: the page that is showing is kept when the query runs again".to_string()
        } else {
            "Pinned: kept when the query runs again".to_string()
        });
    }
    push_sql(&mut lines, &live.sql);
    lines.join("\n")
}

fn push_sql(lines: &mut Vec<String>, sql: &str) {
    let sql: String = sql.trim().chars().take(300).collect();
    if !sql.is_empty() {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(sql);
    }
}

fn render_tab(ui: &mut egui::Ui, info: &TabInfo) -> Option<StripAction> {
    let mut action = None;
    let target = info.target;
    let accent = style::theme_accent(ui.ctx());
    let muted = style::theme_muted_text(ui.ctx());
    let fill = if info.active {
        accent
    } else {
        egui::Color32::TRANSPARENT
    };
    let text_color = if info.active {
        egui::Color32::WHITE
    } else if info.is_error {
        style::tone_color(ui.ctx(), style::Tone::Danger)
    } else {
        ui.visuals().text_color()
    };
    let icon_color = if info.active {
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
        // Tombol pin ada di tab aktif dan di setiap tab yang di-pin. Tidak
        // dimunculkan saat hover: lebar tab akan bergeser di bawah kursor.
        if info.pinned || info.active {
            let pin_color = if info.pinned {
                icon_color
            } else {
                icon_color.gamma_multiply(0.55)
            };
            let pin = ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(ICON_PUSH_PIN.codepoint)
                            .size(tokens::TEXT_SMALL)
                            .color(pin_color),
                    )
                    .frame(false),
                )
                .on_hover_text(if info.pinned {
                    "Unpin result"
                } else {
                    "Pin result: keep it when the query runs again"
                });
            if pin.clicked() {
                action = Some(StripAction::TogglePin(target));
            }
        }
        let mut title = egui::RichText::new(&info.title)
            .size(tokens::TEXT_SMALL)
            .color(text_color);
        if info.active {
            title = title.strong();
        }
        let mut title_resp = ui.add(
            egui::Label::new(title)
                .sense(egui::Sense::click())
                .truncate(),
        );
        if !info.hover.is_empty() {
            title_resp = title_resp.on_hover_text(&info.hover);
        }
        if title_resp.clicked() {
            action = Some(StripAction::Show(target));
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
            action = Some(StripAction::Close(target));
        }
        title_resp
    });
    let whole = inner.response.interact(egui::Sense::click());
    if whole.clicked() && action.is_none() {
        action = Some(StripAction::Show(target));
    }
    if whole.middle_clicked() {
        action = Some(StripAction::Close(target));
    }
    let menu_target = inner.inner.union(whole);
    menu_target.context_menu(|ui| {
        let pin_label = if info.pinned { "Unpin" } else { "Pin" };
        if ui
            .button(pin_label)
            .on_hover_text("Pinned results stay when the query runs again")
            .clicked()
        {
            action = Some(StripAction::TogglePin(target));
            ui.close();
        }
        if ui.button("Copy SQL").clicked() {
            action = Some(StripAction::CopySql(target));
            ui.close();
        }
        if ui
            .button("Open in New Window")
            .on_hover_text("A snapshot you can move to another screen")
            .clicked()
        {
            action = Some(StripAction::OpenWindow(target));
            ui.close();
        }
        ui.separator();
        if ui.button("Close").clicked() {
            action = Some(StripAction::Close(target));
            ui.close();
        }
        if ui.button("Close Others").clicked() {
            action = Some(StripAction::CloseOthers(target));
            ui.close();
        }
    });
    action
}

fn apply(tabular: &mut Tabular, ctx: &egui::Context, action: StripAction) {
    match action {
        StripAction::Show(Target::Result(i)) => show_result(tabular, i),
        StripAction::Show(Target::Live) => show_live(tabular),
        StripAction::TogglePin(target) => toggle_pin(tabular, target),
        StripAction::CopySql(target) => {
            let sql = match target {
                Target::Result(i) => tabular
                    .query_tabs
                    .get(tabular.active_tab_index)
                    .and_then(|t| t.results.get(i))
                    .map(|r| r.executed_sql.clone()),
                Target::Live => live_info(tabular).map(|l| l.sql),
            };
            if let Some(sql) = sql {
                ctx.copy_text(sql);
            }
        }
        StripAction::OpenWindow(Target::Result(i)) => {
            super::result_windows::open_result(tabular, i)
        }
        StripAction::OpenWindow(Target::Live) => {
            // Jendela result mengambil grid yang tampil; tampilkan live dulu.
            show_live(tabular);
            super::result_windows::open_active(tabular);
        }
        StripAction::Close(Target::Result(i)) => close_results(tabular, |idx| idx == i),
        StripAction::Close(Target::Live) => discard_live(tabular),
        StripAction::CloseOthers(Target::Result(i)) => {
            discard_live(tabular);
            close_results(tabular, |idx| idx != i);
            // Live view yang tampil baru saja dibuang: tampilkan yang tersisa.
            let needs_show = tabular
                .query_tabs
                .get(tabular.active_tab_index)
                .is_some_and(|t| !t.result_shown && !t.results.is_empty());
            if needs_show {
                show_result(tabular, 0);
            }
        }
        StripAction::CloseOthers(Target::Live) => {
            show_live(tabular);
            close_results(tabular, |_| true);
        }
    }
}

fn active_tab(tabular: &Tabular) -> Option<&QueryTab> {
    tabular.query_tabs.get(tabular.active_tab_index)
}

fn active_tab_mut(tabular: &mut Tabular) -> Option<&mut QueryTab> {
    tabular.query_tabs.get_mut(tabular.active_tab_index)
}

/// Jumlah yang sedang di-pin di tab: result pinned plus live view pinned.
fn pinned_count(tab: &QueryTab) -> usize {
    tab.results.iter().filter(|r| r.pinned).count() + usize::from(tab.live_pinned)
}

/// Pin/unpin yang sedang tampil di grid (tombol footer dan perintah menu).
pub(crate) fn toggle_pin_shown(tabular: &mut Tabular) {
    let target = match active_tab(tabular) {
        Some(tab) if tab.result_shown && tab.active_result_index < tab.results.len() => {
            Some(Target::Result(tab.active_result_index))
        }
        Some(_) if live_info(tabular).is_some() => Some(Target::Live),
        _ => None,
    };
    match target {
        Some(target) => toggle_pin(tabular, target),
        None => tabular
            .toasts
            .info("Run a query first: there is no result to pin"),
    }
}

/// Status pin dari yang sedang tampil di grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShownPin {
    pub pinned: bool,
    /// Live view berhalaman: pin hanya menyimpan halaman yang tampil.
    pub paged_live: bool,
}

/// `Some` bila grid tab aktif menampilkan sesuatu yang bisa di-pin.
pub(crate) fn shown_pin_state(tabular: &Tabular) -> Option<ShownPin> {
    let tab = active_tab(tabular)?;
    if let Some(r) = tab.shown_result() {
        return Some(ShownPin {
            pinned: r.pinned,
            paged_live: false,
        });
    }
    live_info(tabular).map(|live| ShownPin {
        pinned: tab.live_pinned,
        paged_live: live.paged,
    })
}

fn toggle_pin(tabular: &mut Tabular, target: Target) {
    // Penerimaan hasil batch membedakan result lama dan baru dari tanda pin;
    // mengubahnya di tengah run akan mengacaukan hasil mana yang tampil.
    if tabular.query_execution_in_progress {
        tabular
            .toasts
            .info("Wait for the query to finish, then pin the result");
        return;
    }
    let Some(tab) = active_tab(tabular) else {
        return;
    };
    let currently = match target {
        Target::Result(i) => match tab.results.get(i) {
            Some(r) => r.pinned,
            None => return,
        },
        Target::Live => tab.live_pinned,
    };
    if !currently && pinned_count(tab) >= MAX_PINNED {
        tabular.toasts.warning(format!(
            "A tab keeps at most {MAX_PINNED} pinned results. Unpin or close one first."
        ));
        return;
    }
    let Some(tab) = active_tab_mut(tabular) else {
        return;
    };
    match target {
        Target::Result(i) => {
            if let Some(r) = tab.results.get_mut(i) {
                r.pinned = !currently;
            }
        }
        Target::Live => tab.live_pinned = !currently,
    }
}

/// Snapshot live view tab aktif sebagai result pinned: dari parkiran bila
/// live view sedang tidak tampil, selain itu dari state tampilan. Untuk live
/// view berhalaman hanya halaman yang termuat yang ada di memori, jadi hanya
/// itu yang dibekukan. Mengembalikan juga jumlah baris sebelum dipotong.
fn live_snapshot(tabular: &Tabular) -> Option<(QueryResult, usize)> {
    let tab = active_tab(tabular)?;
    let view = match &tab.live_stash {
        Some(stash) => SnapshotSource {
            headers: &stash.headers,
            page_rows: &stash.rows,
            all_rows: &stash.all_rows,
            paged: stash.use_server_pagination && !stash.base_query.is_empty(),
            sql: live_sql(&stash.base_query, &stash.last_executed_sql),
            column_metadata: &stash.column_metadata,
            page_size: stash.page_size,
            query_message: &stash.query_message,
            statement_type: stash.last_statement_type,
            execution_time_ms: stash.last_execution_duration_ms,
        },
        None if !tab.result_shown && !tabular.current_table_headers.is_empty() => SnapshotSource {
            headers: &tabular.current_table_headers,
            page_rows: &tabular.current_table_data,
            all_rows: &tabular.all_table_data,
            paged: tabular.use_server_pagination && !tabular.current_base_query.is_empty(),
            sql: live_sql(&tabular.current_base_query, &tabular.last_executed_sql),
            column_metadata: &tabular.current_column_metadata,
            page_size: tabular.page_size,
            query_message: &tabular.query_message,
            statement_type: tabular.last_statement_type,
            execution_time_ms: tabular.last_execution_duration_ms,
        },
        None => return None,
    };
    let source_rows = if view.paged || view.all_rows.is_empty() {
        view.page_rows
    } else {
        view.all_rows
    };
    let original = source_rows.len();
    let rows: Vec<Vec<String>> = source_rows
        .iter()
        .take(MAX_SNAPSHOT_ROWS)
        .cloned()
        .collect();
    let result = QueryResult {
        headers: view.headers.to_vec(),
        rows: Vec::new(),
        total_rows: rows.len(),
        all_rows: rows,
        table_name: live_title(&view.sql, &tab.title),
        column_metadata: view.column_metadata.clone(),
        current_page: 0,
        page_size: view.page_size.max(1),
        query_message: view.query_message.to_string(),
        query_message_is_error: false,
        execution_time_ms: view.execution_time_ms,
        explain_plan_json: None,
        pinned_columns: std::collections::HashSet::new(),
        executed_sql: view.sql,
        statement_type: view.statement_type,
        affected_rows: None,
        pinned: true,
    };
    Some((result, original))
}

struct SnapshotSource<'a> {
    headers: &'a [String],
    page_rows: &'a [Vec<String>],
    all_rows: &'a [Vec<String>],
    paged: bool,
    sql: String,
    column_metadata: &'a Option<Vec<crate::models::structs::ColumnMetadata>>,
    page_size: usize,
    query_message: &'a str,
    statement_type: crate::models::structs::StatementType,
    execution_time_ms: u128,
}

/// Bekukan live view yang di-pin menjadi result pinned, disisipkan setelah
/// result pinned terakhir. Tidak berbuat apa-apa bila live view tidak di-pin.
///
/// Dipanggil sebelum state tampilan di-reset untuk run baru, karena snapshot
/// membaca `current_base_query` dan baris yang sedang tampil.
pub(crate) fn freeze_pinned_live(tabular: &mut Tabular) {
    if !active_tab(tabular).is_some_and(|t| t.live_pinned) {
        return;
    }
    let snapshot = live_snapshot(tabular);
    let Some(tab) = active_tab_mut(tabular) else {
        return;
    };
    tab.live_pinned = false;
    let Some((result, original)) = snapshot else {
        return;
    };
    let kept = result.all_rows.len();
    let at = tab
        .results
        .iter()
        .rposition(|r| r.pinned)
        .map_or(0, |i| i + 1);
    tab.results.insert(at, result);
    if tab.result_shown && tab.active_result_index >= at {
        tab.active_result_index += 1;
    }
    if original > kept {
        tabular.toasts.warning(format!(
            "The pinned result keeps the first {kept} of {original} rows"
        ));
    }
}

/// Awal sebuah run di tab aktif: result yang di-pin bertahan (live view yang
/// di-pin dibekukan dulu), sisanya dibuang. Setelah ini `results` hanya
/// berisi result pinned; penerimaan hasil di `query_jobs` mengandalkan hal
/// itu untuk mengenali result pertama batch baru.
///
/// Bila user sedang melihat result pinned, result itu tetap tampil sampai
/// hasil baru tiba, jadi run yang batal tidak meninggalkan grid yang tidak
/// cocok dengan strip.
pub(crate) fn begin_run(tabular: &mut Tabular) {
    freeze_pinned_live(tabular);
    let Some(tab) = active_tab_mut(tabular) else {
        return;
    };
    let keeps_shown = tab.shown_result().is_some_and(|r| r.pinned);
    let new_active = if keeps_shown {
        tab.results[..tab.active_result_index]
            .iter()
            .filter(|r| r.pinned)
            .count()
    } else {
        0
    };
    tab.results.retain(|r| r.pinned);
    tab.active_result_index = new_active;
    tab.result_shown = keeps_shown;
    tab.live_stash = None;
    tab.live_pinned = false;
    tab.awaiting_first_result = true;
    // Kunci dokumen hasil find lama tidak boleh dipakai untuk grid baru.
    tab.mongo_find = None;
}

/// Isi grid tab aktif akan digantikan live view baru (table browse dimuat):
/// bekukan live view lama bila di-pin, lalu tandai grid sebagai live view.
/// Result di `results` tidak disentuh. Panggil sebelum data lama ditimpa.
pub(crate) fn replace_live_view(tabular: &mut Tabular) {
    freeze_pinned_live(tabular);
    if let Some(tab) = active_tab_mut(tabular) {
        tab.result_shown = false;
        tab.live_stash = None;
        tab.live_pinned = false;
        tab.awaiting_first_result = false;
    }
}

/// Halaman live view akan ditulis ke grid tab aktif: pastikan grid memang
/// menampilkan live view, bukan result pinned.
pub(crate) fn ensure_live_shown(tabular: &mut Tabular) {
    let Some(tab) = active_tab_mut(tabular) else {
        return;
    };
    tab.awaiting_first_result = false;
    if !tab.result_shown {
        return;
    }
    if tab.live_stash.is_some() {
        show_live(tabular);
    } else {
        tab.result_shown = false;
    }
}

/// Kode pemanggil akan memperlakukan grid tab aktif sebagai live view-nya
/// (membuka Structure, refresh tabel): kembalikan live view yang diparkir.
/// Bila tidak ada yang diparkir, baris result yang tampil dikosongkan supaya
/// tidak dianggap sebagai isi tabel.
pub(crate) fn return_to_live_view(tabular: &mut Tabular) {
    let Some(tab) = active_tab_mut(tabular) else {
        return;
    };
    if !tab.result_shown {
        return;
    }
    if tab.live_stash.is_some() {
        show_live(tabular);
        return;
    }
    tab.result_shown = false;
    tab.result_headers.clear();
    tab.result_rows.clear();
    tab.result_all_rows.clear();
    tab.total_rows = 0;
    tab.current_page = 0;
    tabular.current_table_headers.clear();
    tabular.current_table_data.clear();
    tabular.all_table_data.clear();
    tabular.current_column_metadata = None;
    tabular.total_rows = 0;
    tabular.current_page = 0;
}

/// Buang result yang cocok dengan `remove`, lalu tampilkan result yang tepat:
/// result aktif bila masih ada, selain itu tetangga terdekatnya (atau live
/// view yang diparkir bila tidak ada result tersisa).
fn close_results(tabular: &mut Tabular, remove: impl Fn(usize) -> bool) {
    let Some(tab) = active_tab_mut(tabular) else {
        return;
    };
    let before = tab.active_result_index;
    let active_removed = tab.result_shown && remove(before);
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
        if active_removed {
            if tab.live_stash.is_some() {
                show_live(tabular);
            } else {
                // Baris result terakhir tetap tampil, tetapi bukan lagi
                // milik sebuah entri di `results`.
                tab.result_shown = false;
            }
        }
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

/// Buang live view tab aktif. Bila live view sedang tampil, grid beralih ke
/// result terakhir atau dikosongkan.
fn discard_live(tabular: &mut Tabular) {
    if live_info(tabular).is_none() {
        return;
    }
    let Some(tab) = active_tab_mut(tabular) else {
        return;
    };
    tab.live_pinned = false;
    if tab.live_stash.take().is_some() {
        return;
    }
    tab.result_headers.clear();
    tab.result_rows.clear();
    tab.result_all_rows.clear();
    tab.base_query.clear();
    tab.total_rows = 0;
    tab.current_page = 0;
    tab.is_table_browse_mode = false;
    let last = tab.results.len().checked_sub(1);
    tabular.current_table_headers.clear();
    tabular.current_table_data.clear();
    tabular.all_table_data.clear();
    tabular.current_table_name.clear();
    tabular.current_column_metadata = None;
    tabular.current_base_query.clear();
    tabular.use_server_pagination = false;
    tabular.actual_total_rows = None;
    tabular.total_rows = 0;
    tabular.current_page = 0;
    tabular.sort_column = None;
    tabular.is_table_browse_mode = false;
    if let Some(last) = last {
        show_result(tabular, last);
    }
}

/// Pindahkan live view yang sedang tampil dari state tampilan ke parkiran.
fn park_live(tabular: &mut Tabular) {
    let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) else {
        return;
    };
    let stash = LiveViewStash {
        headers: std::mem::take(&mut tabular.current_table_headers),
        rows: std::mem::take(&mut tabular.current_table_data),
        all_rows: std::mem::take(&mut tabular.all_table_data),
        table_name: std::mem::take(&mut tabular.current_table_name),
        column_metadata: tabular.current_column_metadata.take(),
        base_query: std::mem::take(&mut tabular.current_base_query),
        tab_base_query: std::mem::take(&mut tab.base_query),
        use_server_pagination: tabular.use_server_pagination,
        actual_total_rows: tabular.actual_total_rows,
        current_page: tabular.current_page,
        page_size: tabular.page_size,
        total_rows: tabular.total_rows,
        tab_total_rows: tab.total_rows,
        is_table_browse_mode: tabular.is_table_browse_mode,
        sort_column: tabular.sort_column,
        sort_ascending: tabular.sort_ascending,
        query_message: std::mem::take(&mut tabular.query_message),
        query_message_is_error: tabular.query_message_is_error,
        last_executed_sql: std::mem::take(&mut tabular.last_executed_sql),
        last_statement_type: tabular.last_statement_type,
        last_affected_rows: tabular.last_affected_rows,
        last_execution_duration_ms: tabular.last_execution_duration_ms,
    };
    tab.live_stash = Some(Box::new(stash));
}

/// Jadikan result `i` tampilan grid tab aktif. Live view yang sedang tampil
/// diparkir dulu supaya bisa dibuka lagi dari strip.
pub(crate) fn show_result(tabular: &mut Tabular, i: usize) {
    let Some(tab) = active_tab(tabular) else {
        return;
    };
    if i >= tab.results.len() {
        return;
    }
    if tab.live_stash.is_none() && live_info(tabular).is_some() {
        park_live(tabular);
    }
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
            tab.result_shown = true;
            // Result adalah snapshot di memori: bukan table browse yang bisa
            // diedit, dan urutan kolom live view tidak berlaku untuknya.
            tab.is_table_browse_mode = false;
            tab.base_query.clear();
            switched = true;
        }
    }
    if switched {
        // Result dari batch bukan hasil server pagination.
        tabular.use_server_pagination = false;
        tabular.current_base_query.clear();
        tabular.actual_total_rows = None;
        tabular.is_table_browse_mode = false;
        tabular.sort_column = None;
        data_table::update_current_page_data(tabular);
    }
}

/// Kembalikan live view yang diparkir ke grid tab aktif.
pub(crate) fn show_live(tabular: &mut Tabular) {
    let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) else {
        return;
    };
    let Some(stash) = tab.live_stash.take() else {
        return;
    };
    let stash = *stash;
    tab.result_shown = false;
    tab.base_query = stash.tab_base_query;
    tab.total_rows = stash.tab_total_rows;
    tab.current_page = stash.current_page;
    tab.is_table_browse_mode = stash.is_table_browse_mode;
    tab.result_table_name = stash.table_name.clone();
    tab.query_message = stash.query_message.clone();
    tab.query_message_is_error = stash.query_message_is_error;
    tab.last_executed_sql = stash.last_executed_sql.clone();
    tab.last_statement_type = stash.last_statement_type;
    tab.last_affected_rows = stash.last_affected_rows;

    tabular.current_table_headers = stash.headers;
    tabular.current_table_data = stash.rows;
    tabular.all_table_data = stash.all_rows;
    tabular.current_table_name = stash.table_name;
    tabular.current_column_metadata = stash.column_metadata;
    tabular.current_base_query = stash.base_query;
    tabular.use_server_pagination = stash.use_server_pagination;
    tabular.actual_total_rows = stash.actual_total_rows;
    tabular.current_page = stash.current_page;
    tabular.page_size = stash.page_size;
    tabular.total_rows = stash.total_rows;
    tabular.is_table_browse_mode = stash.is_table_browse_mode;
    tabular.sort_column = stash.sort_column;
    tabular.sort_ascending = stash.sort_ascending;
    tabular.query_message = stash.query_message;
    tabular.query_message_is_error = stash.query_message_is_error;
    tabular.show_message_panel = !tabular.query_message.is_empty();
    tabular.last_executed_sql = stash.last_executed_sql;
    tabular.last_statement_type = stash.last_statement_type;
    tabular.last_affected_rows = stash.last_affected_rows;
    tabular.last_execution_duration_ms = stash.last_execution_duration_ms;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(name: &str, rows: usize, pinned: bool) -> QueryResult {
        QueryResult {
            headers: vec!["v".to_string()],
            rows: Vec::new(),
            all_rows: (0..rows).map(|i| vec![format!("{name}{i}")]).collect(),
            table_name: name.to_string(),
            column_metadata: None,
            current_page: 0,
            page_size: 100,
            total_rows: rows,
            query_message: String::new(),
            query_message_is_error: false,
            execution_time_ms: 7,
            explain_plan_json: None,
            pinned_columns: std::collections::HashSet::new(),
            executed_sql: format!("SELECT '{name}'"),
            statement_type: Default::default(),
            affected_rows: None,
            pinned,
        }
    }

    fn app() -> Tabular {
        let mut t = Tabular::new();
        t.query_tabs.clear();
        crate::editor::create_new_tab(&mut t, "A".to_string(), String::new());
        t.query_execution_in_progress = false;
        t
    }

    /// Isi grid seolah satu halaman server pagination baru saja tiba.
    fn load_live(t: &mut Tabular, rows: usize) {
        t.current_table_headers = vec!["id".to_string()];
        t.current_table_data = (0..rows).map(|i| vec![format!("live{i}")]).collect();
        t.all_table_data = t.current_table_data.clone();
        t.total_rows = rows;
        t.current_page = 2;
        t.page_size = 50;
        t.use_server_pagination = true;
        t.current_base_query = "SELECT * FROM big".to_string();
        t.actual_total_rows = Some(900);
        t.is_table_browse_mode = true;
        t.sort_column = Some(0);
        t.query_tabs[0].base_query = "SELECT * FROM big".to_string();
        t.query_tabs[0].is_table_browse_mode = true;
        t.query_tabs[0].result_shown = false;
    }

    fn tabs(t: &Tabular) -> Vec<TabInfo> {
        strip_tabs(&t.query_tabs[0], live_info(t).as_ref())
    }

    #[test]
    fn strip_hidden_for_one_plain_result_and_shown_once_pinned() {
        let mut t = app();
        t.query_tabs[0].results.push(result("a", 1, false));
        t.query_tabs[0].result_shown = true;
        t.current_table_headers = vec!["v".to_string()];
        assert!(!strip_visible(&tabs(&t)));

        t.query_tabs[0].results[0].pinned = true;
        let tabs = tabs(&t);
        assert!(strip_visible(&tabs));
        assert_eq!(tabs.len(), 1);
        assert!(tabs[0].active && tabs[0].pinned);
    }

    #[test]
    fn strip_lists_live_view_after_results() {
        let mut t = app();
        t.query_tabs[0].results.push(result("a", 1, true));
        load_live(&mut t, 3);
        let tabs = tabs(&t);
        assert!(strip_visible(&tabs));
        assert_eq!(
            tabs.iter().map(|t| t.target).collect::<Vec<_>>(),
            vec![Target::Result(0), Target::Live]
        );
        assert!(tabs[1].active && !tabs[0].active);
    }

    #[test]
    fn live_view_alone_needs_no_strip() {
        let mut t = app();
        load_live(&mut t, 3);
        assert!(!strip_visible(&tabs(&t)));
        t.query_tabs[0].live_pinned = true;
        assert!(strip_visible(&tabs(&t)));
    }

    #[test]
    fn leftover_rows_of_a_started_run_are_not_a_live_view() {
        let mut t = app();
        load_live(&mut t, 3);
        begin_run(&mut t);
        t.query_execution_in_progress = true;
        assert!(live_info(&t).is_none());
        // Run batal: baris lama masih tampil dan kembali dianggap live view.
        t.query_execution_in_progress = false;
        assert!(live_info(&t).is_some());
    }

    #[test]
    fn begin_run_keeps_pinned_results_only() {
        let mut t = app();
        let tab = &mut t.query_tabs[0];
        tab.results = vec![
            result("a", 1, false),
            result("b", 1, true),
            result("c", 1, false),
            result("d", 1, true),
        ];
        tab.active_result_index = 2;
        tab.result_shown = true;

        begin_run(&mut t);

        let tab = &t.query_tabs[0];
        let names: Vec<_> = tab.results.iter().map(|r| r.table_name.as_str()).collect();
        assert_eq!(names, ["b", "d"]);
        assert!(!tab.result_shown);
        assert!(tab.awaiting_first_result);
    }

    #[test]
    fn begin_run_keeps_showing_the_pinned_result_in_view() {
        let mut t = app();
        let tab = &mut t.query_tabs[0];
        tab.results = vec![
            result("a", 1, true),
            result("b", 1, false),
            result("c", 1, true),
        ];
        tab.active_result_index = 2;
        tab.result_shown = true;

        begin_run(&mut t);

        let tab = &t.query_tabs[0];
        assert!(tab.result_shown);
        assert_eq!(tab.shown_result().map(|r| r.table_name.as_str()), Some("c"));
    }

    #[test]
    fn pinned_live_view_is_frozen_when_a_run_starts() {
        let mut t = app();
        t.query_tabs[0].results.push(result("old", 1, true));
        load_live(&mut t, 4);
        toggle_pin_shown(&mut t);
        assert!(t.query_tabs[0].live_pinned);

        begin_run(&mut t);

        let tab = &t.query_tabs[0];
        assert!(!tab.live_pinned);
        assert_eq!(tab.results.len(), 2);
        let frozen = &tab.results[1];
        assert!(frozen.pinned);
        assert_eq!(frozen.all_rows.len(), 4);
        assert_eq!(frozen.all_rows[0], vec!["live0".to_string()]);
        assert_eq!(frozen.executed_sql, "SELECT * FROM big");
        assert_eq!(frozen.total_rows, 4);
    }

    #[test]
    fn refreshing_a_pinned_table_keeps_a_named_snapshot() {
        let mut t = app();
        t.query_tabs[0].title = "Table: customers".to_string();
        load_live(&mut t, 3);
        toggle_pin_shown(&mut t);

        // Yang dilakukan `refresh_current_table_data` sebelum memuat ulang.
        return_to_live_view(&mut t);
        freeze_pinned_live(&mut t);

        let tabs = tabs(&t);
        assert!(strip_visible(&tabs));
        assert_eq!(tabs.len(), 2);
        assert!(tabs.iter().all(|t| t.title == "customers"));
        assert!(tabs[0].pinned && !tabs[1].pinned && tabs[1].active);
        // Selama snapshot tampil, tab tetap dikenali sebagai tab tabel.
        show_result(&mut t, 0);
        assert!(t.query_tabs[0].is_browse_tab());
    }

    #[test]
    fn a_table_file_grid_cannot_be_pinned() {
        let mut t = app();
        load_live(&mut t, 3);
        t.query_tabs[0].file_viewer_state =
            Some(crate::window_egui::file_viewer_ui::FileViewerTabState::new(
                "/tmp/a.csv".into(),
                crate::file_viewer::FileKind::Table,
                1,
            ));
        assert!(shown_pin_state(&t).is_none());
        toggle_pin_shown(&mut t);
        assert!(!t.query_tabs[0].live_pinned);
    }

    #[test]
    fn unpinned_live_view_is_dropped_when_a_run_starts() {
        let mut t = app();
        load_live(&mut t, 4);
        begin_run(&mut t);
        assert!(t.query_tabs[0].results.is_empty());
    }

    #[test]
    fn pinned_live_view_is_frozen_from_the_stash() {
        let mut t = app();
        t.query_tabs[0].results.push(result("old", 2, true));
        load_live(&mut t, 4);
        toggle_pin_shown(&mut t);
        show_result(&mut t, 0);
        assert!(t.query_tabs[0].live_stash.is_some());

        begin_run(&mut t);

        let tab = &t.query_tabs[0];
        assert!(tab.live_stash.is_none());
        assert_eq!(tab.results.len(), 2);
        assert_eq!(tab.results[1].all_rows.len(), 4);
        // Result pinned yang sedang dilihat tetap tampil.
        assert_eq!(
            tab.shown_result().map(|r| r.table_name.as_str()),
            Some("old")
        );
    }

    #[test]
    fn replace_live_view_freezes_pinned_and_keeps_results() {
        let mut t = app();
        t.query_tabs[0].results.push(result("kept", 1, false));
        load_live(&mut t, 2);
        t.query_tabs[0].live_pinned = true;

        replace_live_view(&mut t);

        let tab = &t.query_tabs[0];
        assert_eq!(tab.results.len(), 2);
        assert!(
            tab.results[0].pinned,
            "snapshot goes before unpinned results"
        );
        assert_eq!(tab.results[1].table_name, "kept");
        assert!(!tab.result_shown && !tab.live_pinned);
    }

    #[test]
    fn switching_to_a_result_and_back_restores_the_live_view() {
        let mut t = app();
        t.query_tabs[0].results.push(result("snap", 3, true));
        load_live(&mut t, 5);
        let rows = t.current_table_data.clone();

        show_result(&mut t, 0);
        assert!(t.query_tabs[0].result_shown);
        assert!(!t.use_server_pagination);
        assert!(!t.is_table_browse_mode);
        assert!(t.current_base_query.is_empty());
        assert_eq!(t.sort_column, None);
        assert_eq!(t.current_table_data.len(), 3);
        assert_eq!(tabs(&t).len(), 2, "the parked live view keeps its tab");

        show_live(&mut t);
        let tab = &t.query_tabs[0];
        assert!(!tab.result_shown && tab.live_stash.is_none());
        assert!(tab.is_table_browse_mode);
        assert_eq!(tab.base_query, "SELECT * FROM big");
        assert!(t.use_server_pagination);
        assert!(t.is_table_browse_mode);
        assert_eq!(t.current_base_query, "SELECT * FROM big");
        assert_eq!(t.current_page, 2);
        assert_eq!(t.page_size, 50);
        assert_eq!(t.actual_total_rows, Some(900));
        assert_eq!(t.sort_column, Some(0));
        assert_eq!(t.current_table_data, rows);
    }

    #[test]
    fn switching_between_results_parks_the_live_view_once() {
        let mut t = app();
        t.query_tabs[0].results = vec![result("a", 1, true), result("b", 2, true)];
        load_live(&mut t, 5);
        show_result(&mut t, 0);
        show_result(&mut t, 1);
        assert_eq!(
            t.query_tabs[0].live_stash.as_ref().map(|s| s.rows.len()),
            Some(5)
        );
        assert_eq!(t.current_table_data.len(), 2);
    }

    #[test]
    fn page_arriving_while_a_result_is_shown_returns_to_the_live_view() {
        let mut t = app();
        t.query_tabs[0].results.push(result("snap", 3, true));
        load_live(&mut t, 5);
        show_result(&mut t, 0);

        ensure_live_shown(&mut t);

        assert!(!t.query_tabs[0].result_shown);
        assert_eq!(t.current_table_data.len(), 5);
        assert_eq!(t.query_tabs[0].results[0].all_rows.len(), 3);
    }

    #[test]
    fn closing_the_last_result_shows_the_parked_live_view() {
        let mut t = app();
        t.query_tabs[0].results.push(result("snap", 3, true));
        load_live(&mut t, 5);
        show_result(&mut t, 0);

        close_results(&mut t, |i| i == 0);

        let tab = &t.query_tabs[0];
        assert!(tab.results.is_empty() && !tab.result_shown);
        assert_eq!(t.current_table_data.len(), 5);
        assert!(t.use_server_pagination);
    }

    #[test]
    fn closing_a_result_while_live_is_shown_keeps_the_live_view() {
        let mut t = app();
        t.query_tabs[0].results = vec![result("a", 1, true), result("b", 2, true)];
        load_live(&mut t, 5);

        close_results(&mut t, |i| i == 0);

        assert!(!t.query_tabs[0].result_shown);
        assert_eq!(t.query_tabs[0].results.len(), 1);
        assert_eq!(t.current_table_data.len(), 5);
    }

    #[test]
    fn closing_the_live_view_shows_the_last_result() {
        let mut t = app();
        t.query_tabs[0].results.push(result("snap", 3, true));
        load_live(&mut t, 5);
        t.query_tabs[0].live_pinned = true;

        discard_live(&mut t);

        let tab = &t.query_tabs[0];
        assert!(tab.result_shown && !tab.live_pinned && tab.live_stash.is_none());
        assert_eq!(t.current_table_data.len(), 3);
        assert!(live_info(&t).is_none());
    }

    #[test]
    fn snapshot_is_capped() {
        let mut t = app();
        load_live(&mut t, 3);
        t.use_server_pagination = false;
        t.current_base_query.clear();
        t.all_table_data = (0..MAX_SNAPSHOT_ROWS + 5)
            .map(|i| vec![i.to_string()])
            .collect();
        t.query_tabs[0].live_pinned = true;

        freeze_pinned_live(&mut t);

        assert_eq!(t.query_tabs[0].results[0].all_rows.len(), MAX_SNAPSHOT_ROWS);
    }

    #[test]
    fn pin_limit_is_enforced() {
        let mut t = app();
        t.query_tabs[0].results = (0..MAX_PINNED)
            .map(|i| result(&format!("r{i}"), 1, true))
            .collect();
        t.query_tabs[0].results.push(result("extra", 1, false));
        t.query_tabs[0].active_result_index = MAX_PINNED;
        t.query_tabs[0].result_shown = true;

        toggle_pin_shown(&mut t);
        assert!(!t.query_tabs[0].results[MAX_PINNED].pinned);

        // Unpin selalu boleh.
        t.query_tabs[0].active_result_index = 0;
        toggle_pin_shown(&mut t);
        assert!(!t.query_tabs[0].results[0].pinned);
    }

    #[test]
    fn pin_is_refused_while_a_query_runs() {
        let mut t = app();
        t.query_tabs[0].results.push(result("a", 1, false));
        t.query_tabs[0].result_shown = true;
        t.query_execution_in_progress = true;
        toggle_pin_shown(&mut t);
        assert!(!t.query_tabs[0].results[0].pinned);
    }

    #[test]
    fn shown_pin_state_follows_the_grid() {
        let mut t = app();
        let state = |t: &Tabular| shown_pin_state(t).map(|s| (s.pinned, s.paged_live));
        assert_eq!(state(&t), None);
        load_live(&mut t, 2);
        assert_eq!(state(&t), Some((false, true)));
        toggle_pin_shown(&mut t);
        assert_eq!(state(&t), Some((true, true)));
        t.query_tabs[0].results.push(result("a", 1, false));
        show_result(&mut t, 0);
        assert_eq!(state(&t), Some((false, false)));
    }
}
