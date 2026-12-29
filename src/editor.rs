use eframe::egui;
use eframe::egui::text_edit::TextEditState;
use egui::text::{CCursor, CCursorRange};
// Using adapter for cursor state (removes direct TextEditState dependency from rest of file)
// syntax highlighting module temporarily disabled
use log::{debug, info};
use sqlformat::{QueryParams, format as sqlfmt};

use crate::spreadsheet::SpreadsheetOperations;
use crate::{
    connection, data_table, directory, editor, editor_autocomplete, models, query_tools,
    sidebar_history, sidebar_query, window_egui,
};
use std::borrow::Cow;
use std::time::Instant;

/// Pindahkan filter global (WHERE + visual filter) ke tab aktif dan kosongkan
/// state global. Dipakai sebelum tab lain menjadi aktif.
/// Id widget `TextEdit` editor SQL. Unik per tab supaya riwayat undo egui
/// dan posisi kursor tidak bocor antar tab: dengan satu id bersama, Cmd+Z
/// setelah pindah tab bisa memulihkan teks tab sebelumnya.
pub(crate) fn editor_widget_id(tabular: &window_egui::Tabular) -> egui::Id {
    let tab_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| t.id)
        .unwrap_or(usize::MAX);
    egui::Id::new(("sql_editor", tab_id))
}

/// True bila event input bisa mengubah teks `TextEdit` (ketik, tempel,
/// potong, IME, atau tombol yang ditekan seperti Backspace/Enter/Cmd+Z).
/// Frame tanpa event seperti ini tidak bisa mengedit teks.
fn input_may_edit_text(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Cut
            | egui::Event::Ime(_)
            | egui::Event::Key { pressed: true, .. }
    )
}

pub(crate) fn stash_active_tab_filter(tabular: &mut window_egui::Tabular) {
    let sql_filter = std::mem::take(&mut tabular.sql_filter_text);
    let visual_filter = std::mem::take(&mut tabular.visual_filter);
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.sql_filter_text = sql_filter;
        tab.visual_filter = visual_filter;
    }
}

/// Muat filter milik tab aktif ke state global.
fn restore_active_tab_filter(tabular: &mut window_egui::Tabular) {
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tabular.sql_filter_text = std::mem::take(&mut tab.sql_filter_text);
        tabular.visual_filter = std::mem::take(&mut tab.visual_filter);
    } else {
        tabular.sql_filter_text.clear();
        tabular.visual_filter = Default::default();
    }
}

// Tab management methods
pub(crate) fn create_new_tab(
    tabular: &mut window_egui::Tabular,
    title: String,
    content: String,
) -> usize {
    let tab_id = tabular.next_tab_id;
    tabular.next_tab_id += 1;

    let new_tab = crate::ui_models::QueryTab {
        mongo_find: None,
        id: tab_id,
        title,
        content: content.clone(),
        file_path: None,
        is_saved: false,
        is_modified: false,
        connection_id: None,       // No connection assigned by default
        database_name: None,       // No database assigned by default
        schema_name: None,         // No schema assigned by default
        has_executed_query: false, // New tab hasn't executed any query yet
        result_headers: Vec::new(),
        result_rows: Vec::new(),
        result_all_rows: Vec::new(),
        result_table_name: String::new(),
        result_column_metadata: None,
        results: Vec::new(),
        active_result_index: 0,
        is_table_browse_mode: false,
        current_page: 0,
        page_size: 500, // default page size aligns with global default
        total_rows: 0,
        base_query: String::new(), // Empty base query initially
        dba_special_mode: None,
        object_ddl: None,
        explain_plan_json: None,
        query_message: String::new(),
        query_message_is_error: false,
        diagram_state: None,
        should_run_on_open: false,
        http_client_state: None,
        redis_browser_state: None,
        dba_monitor_state: None,
        user_manager_state: None,
        git_state: None,
        compare_state: None,
        schema_compare_state: None,
        integration_test_state: None,
        file_viewer_state: None,
        security_audit_state: None,
        project_home_state: None,
        migrations_state: None,
        dev_toolbox_state: None,
        mock_server_state: None,
        log_viewer_state: None,
        env_matrix_state: None,
        redis_pubsub_state: None,
        folds: Default::default(),
        bookmarks: Default::default(),
        welcome_state: None,
        tx_mode: false,
        tx_active: false,
        session: None,
        pinned_columns: std::collections::HashSet::new(),
        is_pinned: false,
        last_executed_sql: String::new(),
        last_statement_type: models::structs::StatementType::Select,
        last_affected_rows: None,
        sql_filter_text: String::new(),
        visual_filter: models::structs::VisualFilterState::default(),
    };

    // Filter tab sebelumnya dititipkan ke tab itu sendiri; tab baru mulai tanpa filter.
    stash_active_tab_filter(tabular);
    // Job yang baru dimulai dicatat ke tab asalnya sebelum tab aktif berganti.
    tabular.sync_job_tabs();
    tabular.previous_tab_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| t.id);
    // Hasil tab sebelumnya disimpan ke tab itu sendiri, bukan dibuang, supaya
    // muncul lagi saat user kembali (atau saat tab baru ini ditutup).
    store_view_into_active_tab(tabular);
    tabular.query_tabs.push(new_tab);
    let new_index = tabular.query_tabs.len() - 1;
    tabular.active_tab_index = new_index;
    // Setelah swap di atas, salinan global berisi sisa tab lama; tab baru
    // mulai tanpa lipatan dan bookmark.
    tabular.editor_folds = Default::default();
    tabular.editor_bookmarks.clear();

    // Update editor with new tab content
    tabular.editor.set_text(content.clone());
    tabular.highlight_cache.clear();
    tabular.last_highlight_hash = None;
    tabular.sql_semantic_snapshot = None;
    // Tab baru mulai bersih (tanpa tabel sisa di bawah editor).
    clear_result_view(tabular);

    tab_id
}

// Convenience: create a new query tab and pre-assign a connection
pub(crate) fn create_new_tab_with_connection(
    tabular: &mut window_egui::Tabular,
    title: String,
    content: String,
    connection_id: Option<i64>,
) -> usize {
    let tab_id = create_new_tab(tabular, title, content);
    if let Some(active_tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        active_tab.connection_id = connection_id;
        // Keep global current_connection_id in sync with the newly created tab
        tabular.current_connection_id = connection_id;
        // New tabs have no database selected by default here; leave as-is
    }
    tab_id
}

// Convenience: create a new query tab and pre-assign connection + database context
pub(crate) fn create_new_tab_with_connection_and_database(
    tabular: &mut window_egui::Tabular,
    title: String,
    content: String,
    connection_id: Option<i64>,
    database_name: Option<String>,
) -> usize {
    let tab_id = create_new_tab(tabular, title, content);
    if let Some(active_tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        active_tab.connection_id = connection_id;
        active_tab.database_name = database_name.clone();
        // Sync global state with the tab's assigned connection
        tabular.current_connection_id = connection_id;
    }
    tab_id
}

/// Convenience: create a new HTTP Client tab pre-assigned with optional connection
pub(crate) fn create_new_http_tab(
    tabular: &mut window_egui::Tabular,
    title: String,
    connection_id: Option<i64>,
) -> usize {
    let tab_id = create_new_tab(tabular, title, String::new());
    if let Some(active_tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        active_tab.connection_id = connection_id;
        active_tab.http_client_state = Some(models::structs::HttpClientState::default());
        tabular.current_connection_id = connection_id;
    }
    tab_id
}

/// Open or switch to a Live DBA Process & Lock Monitor tab for a connection
/// Judul tab DBA Monitor: ikon dari egui_icons + nama koneksi.
pub(crate) fn dba_monitor_tab_title(conn_name: &str) -> String {
    format!(
        "{} Monitor: {}",
        egui_icons::icons::ICON_MONITOR_HEART.codepoint,
        conn_name
    )
}

/// Judul tab User Manager: ikon dari egui_icons + nama koneksi.
pub(crate) fn user_manager_tab_title(conn_name: &str) -> String {
    format!(
        "{} Users: {}",
        egui_icons::icons::ICON_ACCOUNT_GROUP.codepoint,
        conn_name
    )
}

/// Nama file awal untuk "Save as" dari judul tab: tanpa glyph ikon (Private
/// Use Area), tanpa "Untitled Query", dan berakhiran `.sql`.
pub(crate) fn save_filename_from_title(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| !matches!(*c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD))
        .collect();
    let mut name = cleaned.replace("Untitled Query", "").trim().to_string();
    if name.is_empty() {
        name = "new_query".to_string();
    }
    if !name.ends_with(".sql") {
        name.push_str(".sql");
    }
    name
}

pub(crate) fn open_dba_monitor_tab(
    tabular: &mut window_egui::Tabular,
    conn_id: i64,
    initial_tab: models::enums::DbaMonitorTab,
) -> usize {
    let conn = tabular.connections.iter().find(|c| c.id == Some(conn_id));
    let conn_name = conn
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "DB".to_string());
    let title = dba_monitor_tab_title(&conn_name);

    // If an existing monitor tab for this connection is already open, just switch to it
    for (idx, tab) in tabular.query_tabs.iter().enumerate() {
        if tab.dba_monitor_state.is_some() && tab.connection_id == Some(conn_id) {
            switch_to_tab(tabular, idx);
            if let Some(tab_mut) = tabular.query_tabs.get_mut(idx) {
                if let Some(state) = &mut tab_mut.dba_monitor_state {
                    state.selected_tab = initial_tab;
                }
            }
            return idx;
        }
    }

    let monitor_state = models::structs::DbaMonitorState {
        selected_tab: initial_tab,
        ..Default::default()
    };

    let tab_id = create_new_tab_with_connection(tabular, title, String::new(), Some(conn_id));

    crate::gui_glue::connection::ensure_background_pool_creation(tabular, conn_id);

    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.dba_monitor_state = Some(monitor_state);
        tab.is_table_browse_mode = false;
    }
    tab_id
}

/// Open or switch to a User & Privileges Manager tab for a connection
pub(crate) fn open_user_manager_tab(
    tabular: &mut window_egui::Tabular,
    conn_id: i64,
    initial_tab: crate::user_manager::UserManagerTab,
) -> usize {
    let conn = tabular.connections.iter().find(|c| c.id == Some(conn_id));
    let conn_name = conn
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "DB".to_string());
    let title = user_manager_tab_title(&conn_name);

    // If an existing user manager tab for this connection is already open, just switch to it
    for (idx, tab) in tabular.query_tabs.iter().enumerate() {
        if tab.user_manager_state.is_some() && tab.connection_id == Some(conn_id) {
            switch_to_tab(tabular, idx);
            if let Some(tab_mut) = tabular.query_tabs.get_mut(idx) {
                if let Some(state) = &mut tab_mut.user_manager_state {
                    state.selected_tab = initial_tab;
                }
            }
            return idx;
        }
    }

    let user_mgr_state = crate::user_manager::UserManagerState {
        selected_tab: initial_tab,
        ..Default::default()
    };

    let tab_id = create_new_tab_with_connection(tabular, title, String::new(), Some(conn_id));

    crate::gui_glue::connection::ensure_background_pool_creation(tabular, conn_id);

    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.user_manager_state = Some(user_mgr_state);
        tab.is_table_browse_mode = false;
    }
    tab_id
}

/// Batas jumlah tab tertutup yang diingat.
const CLOSED_TAB_HISTORY: usize = 20;

/// Cuplikan tab query yang ditutup, cukup untuk membukanya kembali.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedTab {
    pub title: String,
    pub content: String,
    pub file_path: Option<String>,
    pub connection_id: Option<i64>,
    pub database_name: Option<String>,
    pub schema_name: Option<String>,
}

/// Catat tab di `index` ke riwayat tab tertutup. Hanya tab query biasa yang
/// berisi teks atau file; tab khusus (diagram, HTTP, DBA, Git, dll.) dilewati.
pub(crate) fn remember_closed_tab(tabular: &mut window_egui::Tabular, index: usize) {
    let Some(tab) = tabular.query_tabs.get(index) else {
        return;
    };
    let special = tab.diagram_state.is_some()
        || tab.http_client_state.is_some()
        || tab.redis_browser_state.is_some()
        || tab.dba_monitor_state.is_some()
        || tab.user_manager_state.is_some()
        || tab.git_state.is_some()
        || tab.compare_state.is_some()
        || tab.schema_compare_state.is_some()
        || tab.integration_test_state.is_some()
        || tab.file_viewer_state.is_some()
        || tab.security_audit_state.is_some()
        || tab.project_home_state.is_some()
        || tab.migrations_state.is_some()
        || tab.dev_toolbox_state.is_some()
        || tab.mock_server_state.is_some()
        || tab.log_viewer_state.is_some()
        || tab.env_matrix_state.is_some()
        || tab.redis_pubsub_state.is_some()
        || tab.welcome_state.is_some()
        || tab.dba_special_mode.is_some();
    // Isi tab aktif hidup di buffer editor, bukan di `tab.content`.
    let content = if index == tabular.active_tab_index {
        tabular.editor.text.clone()
    } else {
        tab.content.clone()
    };
    if special || (content.trim().is_empty() && tab.file_path.is_none()) {
        return;
    }
    let entry = ClosedTab {
        title: tab.title.clone(),
        content,
        file_path: tab.file_path.clone(),
        connection_id: tab.connection_id,
        database_name: tab.database_name.clone(),
        schema_name: tab.schema_name.clone(),
    };
    push_closed_tab(&mut tabular.closed_tabs, entry);
}

fn push_closed_tab(history: &mut Vec<ClosedTab>, entry: ClosedTab) {
    history.retain(|t| t != &entry);
    history.push(entry);
    if history.len() > CLOSED_TAB_HISTORY {
        let excess = history.len() - CLOSED_TAB_HISTORY;
        history.drain(..excess);
    }
}

/// Buka kembali tab yang terakhir ditutup. Isi yang dipulihkan adalah isi saat
/// ditutup; file di disk tidak dibaca ulang.
pub(crate) fn reopen_closed_tab(tabular: &mut window_egui::Tabular) {
    let Some(entry) = tabular.closed_tabs.pop() else {
        tabular.toasts.info("No recently closed tab");
        return;
    };
    // Tab file yang masih terbuka cukup diaktifkan.
    if let Some(path) = &entry.file_path
        && let Some(idx) = tabular
            .query_tabs
            .iter()
            .position(|t| t.file_path.as_deref() == Some(path.as_str()))
    {
        switch_to_tab(tabular, idx);
        return;
    }
    create_new_tab_with_connection_and_database(
        tabular,
        entry.title,
        entry.content,
        entry.connection_id,
        entry.database_name,
    );
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.schema_name = entry.schema_name;
        tab.is_saved = entry.file_path.is_some();
        tab.file_path = entry.file_path;
    }
}

/// Pindah ke tab di sebelah kanan (`forward`) atau kiri, berputar di ujung.
pub(crate) fn cycle_tab(tabular: &mut window_egui::Tabular, forward: bool) {
    let n = tabular.query_tabs.len();
    if n < 2 {
        return;
    }
    let cur = tabular.active_tab_index.min(n - 1);
    // Tab di panel kanan dilewati; ia sudah tampil.
    let skip = window_egui::split_view::secondary_index(tabular);
    let step = |i: usize| {
        if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }
    };
    let mut next = step(cur);
    if Some(next) == skip {
        next = step(next);
    }
    if next == cur {
        return;
    }
    switch_to_tab(tabular, next);
}

/// Pindah ke tab yang aktif sebelum tab sekarang (Ctrl+Tab).
pub(crate) fn switch_to_previous_tab(tabular: &mut window_egui::Tabular) {
    let target = tabular
        .previous_tab_id
        .and_then(|id| tabular.query_tabs.iter().position(|t| t.id == id));
    match target {
        Some(idx) if idx != tabular.active_tab_index => switch_to_tab(tabular, idx),
        _ => cycle_tab(tabular, true),
    }
}

pub(crate) fn close_tab(tabular: &mut window_egui::Tabular, tab_index: usize) {
    // Transaksi manual yang masih terbuka akan di-rollback saat tab ditutup;
    // minta konfirmasi dulu kecuali sudah dikonfirmasi lewat dialog.
    if let Some(tab) = tabular.query_tabs.get(tab_index)
        && tab.tx_active
        && tabular.confirmed_close_tx_tab != Some(tab.id)
    {
        tabular.pending_close_tx_tab = Some(tab.id);
        return;
    }
    tabular.confirmed_close_tx_tab = None;
    // Tab konflik dengan pilihan yang belum disimpan: minta konfirmasi dulu.
    if let Some(tab_id) = tabular.query_tabs.get(tab_index).map(|t| t.id)
        && window_egui::git_jobs::conflict_close_blocked(tabular, tab_id)
    {
        return;
    }
    tabular.dragged_tab_index = None;
    // Tab Mock Server: listener-nya ikut berhenti (tidak ada listener tersisa).
    if let Some(state) = tabular
        .query_tabs
        .get(tab_index)
        .and_then(|t| t.mock_server_state.clone())
    {
        window_egui::mock_server_ui::on_tab_closed(tabular, Some(&state));
    }
    remember_closed_tab(tabular, tab_index);
    // Catat tab asal job yang baru dimulai sebelum daftar tab berubah.
    tabular.sync_job_tabs();
    if tabular.query_tabs.len() <= 1 {
        // Tab terakhir hanya dikosongkan; query yang masih berjalan dibatalkan
        // supaya hasilnya tidak muncul lagi di tab yang sudah dibersihkan.
        if let Some(tab_id) = tabular.query_tabs.first().map(|t| t.id) {
            tabular.cancel_jobs_of_tab(tab_id);
        }
        // Don't close the last tab, just clear it
        if let Some(tab) = tabular.query_tabs.get_mut(0) {
            tab.content.clear();
            tab.title = "Untitled Query".to_string();
            tab.file_path = None;
            tab.is_saved = false;
            tab.is_modified = false;
            tab.is_pinned = false;
            tab.connection_id = None; // Clear connection as well
            tab.database_name = None; // Clear database as well
            // Clear per-tab result state as well
            tab.result_headers.clear();
            tab.result_rows.clear();
            tab.result_all_rows.clear();
            tab.result_table_name.clear();
            tab.is_table_browse_mode = false;
            tab.current_page = 0;
            // Keep default page_size as-is (don't force overwrite)
            tab.total_rows = 0;
            tab.base_query.clear();
            tab.has_executed_query = false;
            tab.dba_special_mode = None;
            tab.object_ddl = None;
            tab.file_viewer_state = None;
            tab.security_audit_state = None;
            tab.project_home_state = None;
            tab.migrations_state = None;
            tab.dev_toolbox_state = None;
            tab.mock_server_state = None;
            tab.log_viewer_state = None;
            tab.env_matrix_state = None;
            tab.redis_pubsub_state = None;
            tab.welcome_state = None;
        }
        tabular.editor.set_text(String::new());
        tabular.highlight_cache.clear();
        tabular.last_highlight_hash = None;
        tabular.sql_semantic_snapshot = None;
        // Also clear global result state so the UI table area is reset
        tabular.current_table_headers.clear();
        tabular.current_table_data.clear();
        tabular.all_table_data.clear();
        tabular.current_table_name.clear();
        tabular.total_rows = 0;
        tabular.is_table_browse_mode = false;
        tabular.current_page = 0;
        // Keep the configured default page_size; don't override
        tabular.current_base_query.clear();
        tabular.current_connection_id = None;
        tabular.current_object_ddl = None;
        tabular.sql_filter_text.clear();
        tabular.visual_filter = Default::default();
        return;
    }

    if tab_index < tabular.query_tabs.len() {
        let closing_active = tab_index == tabular.active_tab_index;
        // End the tab's manual-commit session (implicit rollback), if any.
        if let Some(session) = tabular.query_tabs[tab_index].session.take() {
            session.close();
        }
        // Tab Git: hentikan review/insights dan buang state runtime-nya.
        if tabular.query_tabs[tab_index].git_state.is_some() {
            let tab_id = tabular.query_tabs[tab_index].id;
            window_egui::git_jobs::on_tab_closed(tabular, tab_id);
        }
        // Sign-in OAuth tab ini tidak boleh terus memegang port callback.
        window_egui::http_oauth_jobs::on_tab_closed(
            tabular.query_tabs[tab_index].http_client_state.as_ref(),
        );
        tabular.query_tabs.remove(tab_index);

        // Adjust active tab index
        if tabular.active_tab_index >= tabular.query_tabs.len() {
            tabular.active_tab_index = tabular.query_tabs.len() - 1;
        } else if tabular.active_tab_index > tab_index {
            tabular.active_tab_index -= 1;
        }

        let mut need_connect = None;
        if closing_active {
            // Filter tab yang ditutup tidak boleh nyangkut ke tab yang kini aktif.
            restore_active_tab_filter(tabular);
            // Tampilan global masih memegang hasil tab yang ditutup: buang, lalu
            // muat hasil milik tab yang kini aktif (kosong bila belum pernah run).
            clear_result_view(tabular);
            need_connect = load_tab_state_into_view(tabular, tabular.active_tab_index);
        }
        // Menutup tab non-aktif tidak mengubah tampilan: state global tetap
        // milik tab aktif.
        // Query milik tab yang ditutup tidak boleh terus berjalan dan
        // hasilnya jatuh ke tab lain.
        tabular.cancel_jobs_of_closed_tabs();
        if let Some(conn_id) = need_connect {
            crate::gui_glue::connection::ensure_background_pool_creation(tabular, conn_id);
        }
    }
}

/// Mengosongkan state hasil di tampilan global (grid, paginasi, pesan) tanpa
/// menyentuh data tab mana pun.
pub(crate) fn clear_result_view(tabular: &mut window_egui::Tabular) {
    tabular.current_table_headers.clear();
    tabular.current_table_data.clear();
    tabular.all_table_data.clear();
    tabular.current_table_name.clear();
    tabular.total_rows = 0;
    tabular.is_table_browse_mode = false;
    tabular.current_page = 0;
    tabular.current_base_query.clear();
    tabular.current_object_ddl = None;
    tabular.pinned_columns.clear();
    tabular.query_message.clear();
    tabular.query_message_is_error = false;
    tabular.show_message_panel = false;
    tabular.last_executed_sql.clear();
    tabular.last_affected_rows = None;
}

/// Move a tab from `from` index to `to` index directly.
/// Automatically updates active_tab_index and syncs pinned status if crossing the pinned boundary.
pub(crate) fn move_tab(tabular: &mut window_egui::Tabular, from: usize, to: usize) {
    tabular.dragged_tab_index = None;
    let tab_count = tabular.query_tabs.len();
    if from == to || from >= tab_count || to >= tab_count {
        log::debug!(
            "[TabEditor] move_tab: ignored no-op or out-of-bounds (from={}, to={}, tab_count={})",
            from,
            to,
            tab_count
        );
        return;
    }

    let pinned_count_before = tabular.query_tabs.iter().filter(|t| t.is_pinned).count();
    let was_pinned = tabular.query_tabs[from].is_pinned;
    let tab_title = tabular.query_tabs[from].title.clone();

    let mut tab = tabular.query_tabs.remove(from);

    // If moved into pinned region (< pinned_count_before), pin it.
    // If moved out of pinned region (>= pinned_count_before), unpin it.
    if !was_pinned && to < pinned_count_before {
        tab.is_pinned = true;
        log::debug!(
            "[TabEditor] move_tab: tab '{}' moved into pinned zone -> auto-pinned",
            tab_title
        );
    } else if was_pinned && to >= pinned_count_before {
        tab.is_pinned = false;
        log::debug!(
            "[TabEditor] move_tab: tab '{}' moved out of pinned zone -> auto-unpinned",
            tab_title
        );
    }

    tabular.query_tabs.insert(to, tab);

    // Adjust active_tab_index
    let prev_active = tabular.active_tab_index;
    if tabular.active_tab_index == from {
        tabular.active_tab_index = to;
    } else if from < to {
        if tabular.active_tab_index > from && tabular.active_tab_index <= to {
            tabular.active_tab_index -= 1;
        }
    } else {
        if tabular.active_tab_index >= to && tabular.active_tab_index < from {
            tabular.active_tab_index += 1;
        }
    }
    eprintln!(
        "[TabEditor] move_tab: tab '{}' moved from {} to {}. active_tab: {} -> {}",
        tab_title, from, to, prev_active, tabular.active_tab_index
    );
    info!(
        "[TabEditor] move_tab: tab '{}' moved from {} to {}. active_tab: {} -> {}",
        tab_title, from, to, prev_active, tabular.active_tab_index
    );
}

/// Reorder a tab dragged from `from` index and dropped at insertion slot `insert_at` (0..=tab_count).
/// Automatically updates active_tab_index and syncs pinned status if crossing the pinned boundary.
pub(crate) fn reorder_tab(tabular: &mut window_egui::Tabular, from: usize, insert_at: usize) {
    let tab_count = tabular.query_tabs.len();
    if from >= tab_count {
        log::debug!(
            "[TabEditor] reorder_tab: ignored out-of-bounds (from={}, tab_count={})",
            from,
            tab_count
        );
        tabular.dragged_tab_index = None;
        return;
    }
    let to = if insert_at > from {
        (insert_at - 1).min(tab_count - 1)
    } else {
        insert_at.min(tab_count - 1)
    };
    log::debug!(
        "[TabEditor] reorder_tab: from {} to slot {} (computed target index {})",
        from,
        insert_at,
        to
    );
    move_tab(tabular, from, to);
}

/// Pin a tab by index and move it to the end of the pinned section.
pub(crate) fn pin_tab(tabular: &mut window_egui::Tabular, tab_index: usize) {
    tabular.dragged_tab_index = None;
    if tab_index >= tabular.query_tabs.len() {
        log::debug!(
            "[TabEditor] pin_tab: ignored out-of-bounds tab_index {}",
            tab_index
        );
        return;
    }
    tabular.query_tabs[tab_index].is_pinned = true;
    let tab_title = tabular.query_tabs[tab_index].title.clone();
    let first_unpinned = tabular
        .query_tabs
        .iter()
        .position(|t| !t.is_pinned)
        .unwrap_or(tabular.query_tabs.len());
    if tab_index > first_unpinned {
        let tab = tabular.query_tabs.remove(tab_index);
        tabular.query_tabs.insert(first_unpinned, tab);

        let prev_active = tabular.active_tab_index;
        if tabular.active_tab_index == tab_index {
            tabular.active_tab_index = first_unpinned;
        } else if tabular.active_tab_index >= first_unpinned && tabular.active_tab_index < tab_index
        {
            tabular.active_tab_index += 1;
        }
        eprintln!(
            "[TabEditor] pin_tab: pinned tab '{}' moved from {} to {}. active_tab: {} -> {}",
            tab_title, tab_index, first_unpinned, prev_active, tabular.active_tab_index
        );
        info!(
            "[TabEditor] pin_tab: pinned tab '{}' moved from {} to {}. active_tab: {} -> {}",
            tab_title, tab_index, first_unpinned, prev_active, tabular.active_tab_index
        );
    } else {
        eprintln!(
            "[TabEditor] pin_tab: tab '{}' at index {} marked as pinned (already in position)",
            tab_title, tab_index
        );
        info!(
            "[TabEditor] pin_tab: tab '{}' at index {} marked as pinned (already in position)",
            tab_title, tab_index
        );
    }
}

/// Unpin a tab by index and move it after all remaining pinned tabs if needed.
pub(crate) fn unpin_tab(tabular: &mut window_egui::Tabular, tab_index: usize) {
    tabular.dragged_tab_index = None;
    if tab_index >= tabular.query_tabs.len() {
        log::debug!(
            "[TabEditor] unpin_tab: ignored out-of-bounds tab_index {}",
            tab_index
        );
        return;
    }
    tabular.query_tabs[tab_index].is_pinned = false;
    let tab_title = tabular.query_tabs[tab_index].title.clone();
    let last_pinned_idx = tabular.query_tabs.iter().rposition(|t| t.is_pinned);
    if let Some(last_p) = last_pinned_idx {
        if tab_index < last_p {
            let tab = tabular.query_tabs.remove(tab_index);
            tabular.query_tabs.insert(last_p, tab);

            let prev_active = tabular.active_tab_index;
            if tabular.active_tab_index == tab_index {
                tabular.active_tab_index = last_p;
            } else if tabular.active_tab_index > tab_index && tabular.active_tab_index <= last_p {
                tabular.active_tab_index -= 1;
            }
            eprintln!(
                "[TabEditor] unpin_tab: unpinned tab '{}' moved from {} to {}. active_tab: {} -> {}",
                tab_title, tab_index, last_p, prev_active, tabular.active_tab_index
            );
            info!(
                "[TabEditor] unpin_tab: unpinned tab '{}' moved from {} to {}. active_tab: {} -> {}",
                tab_title, tab_index, last_p, prev_active, tabular.active_tab_index
            );
        } else {
            eprintln!(
                "[TabEditor] unpin_tab: tab '{}' at index {} marked as unpinned (already after pinned tabs)",
                tab_title, tab_index
            );
            info!(
                "[TabEditor] unpin_tab: tab '{}' at index {} marked as unpinned (already after pinned tabs)",
                tab_title, tab_index
            );
        }
    } else {
        eprintln!(
            "[TabEditor] unpin_tab: tab '{}' at index {} marked as unpinned (no pinned tabs remaining)",
            tab_title, tab_index
        );
        info!(
            "[TabEditor] unpin_tab: tab '{}' at index {} marked as unpinned (no pinned tabs remaining)",
            tab_title, tab_index
        );
    }
}

/// Toggle pinned status for a tab.
pub(crate) fn toggle_pin_tab(tabular: &mut window_egui::Tabular, tab_index: usize) {
    tabular.dragged_tab_index = None;
    if tab_index >= tabular.query_tabs.len() {
        log::debug!(
            "[TabEditor] toggle_pin_tab: ignored out-of-bounds tab_index {}",
            tab_index
        );
        return;
    }
    let is_pinned = tabular.query_tabs[tab_index].is_pinned;
    log::debug!(
        "[TabEditor] toggle_pin_tab: tab #{} ('{}', is_pinned={}) -> toggling",
        tab_index,
        tabular.query_tabs[tab_index].title,
        is_pinned
    );
    if is_pinned {
        unpin_tab(tabular, tab_index);
    } else {
        pin_tab(tabular, tab_index);
    }
}

/// Close all tabs except `keep_index` and any pinned tabs.
pub(crate) fn close_other_tabs(tabular: &mut window_egui::Tabular, keep_index: usize) {
    tabular.dragged_tab_index = None;
    tabular.sync_job_tabs();
    if keep_index >= tabular.query_tabs.len() {
        return;
    }
    if tabular.active_tab_index != keep_index {
        switch_to_tab(tabular, keep_index);
    }
    let mut i = 0;
    while i < tabular.query_tabs.len() {
        if i != tabular.active_tab_index && !tabular.query_tabs[i].is_pinned {
            remember_closed_tab(tabular, i);
            if let Some(session) = tabular.query_tabs[i].session.take() {
                session.close();
            }
            let mock = tabular.query_tabs[i].mock_server_state.take();
            window_egui::mock_server_ui::on_tab_closed(tabular, mock.as_ref());
            window_egui::http_oauth_jobs::on_tab_closed(
                tabular.query_tabs[i].http_client_state.as_ref(),
            );
            tabular.query_tabs.remove(i);
            if tabular.active_tab_index > i {
                tabular.active_tab_index -= 1;
            }
        } else {
            i += 1;
        }
    }
    if tabular.active_tab_index >= tabular.query_tabs.len() {
        tabular.active_tab_index = tabular.query_tabs.len().saturating_sub(1);
    }
    tabular.cancel_jobs_of_closed_tabs();
}

/// Close all unpinned tabs to the right of `tab_index`.
pub(crate) fn close_tabs_to_the_right(tabular: &mut window_egui::Tabular, tab_index: usize) {
    tabular.dragged_tab_index = None;
    tabular.sync_job_tabs();
    if tab_index >= tabular.query_tabs.len() {
        return;
    }
    if tabular.active_tab_index > tab_index
        && !tabular.query_tabs[tabular.active_tab_index].is_pinned
    {
        switch_to_tab(tabular, tab_index);
    }
    let mut i = tab_index + 1;
    while i < tabular.query_tabs.len() {
        if !tabular.query_tabs[i].is_pinned {
            remember_closed_tab(tabular, i);
            if let Some(session) = tabular.query_tabs[i].session.take() {
                session.close();
            }
            let mock = tabular.query_tabs[i].mock_server_state.take();
            window_egui::mock_server_ui::on_tab_closed(tabular, mock.as_ref());
            window_egui::http_oauth_jobs::on_tab_closed(
                tabular.query_tabs[i].http_client_state.as_ref(),
            );
            tabular.query_tabs.remove(i);
            if tabular.active_tab_index > i {
                tabular.active_tab_index -= 1;
            }
        } else {
            i += 1;
        }
    }
    if tabular.active_tab_index >= tabular.query_tabs.len() {
        tabular.active_tab_index = tabular.query_tabs.len().saturating_sub(1);
    }
    tabular.cancel_jobs_of_closed_tabs();
}

/// Find an already-open tab representing the same title/connection/database,
/// so callers can activate it instead of opening a duplicate tab.
pub(crate) fn find_tab_for_target(
    tabular: &window_egui::Tabular,
    title: &str,
    connection_id: i64,
    database_name: Option<&str>,
) -> Option<usize> {
    tabular.query_tabs.iter().position(|tab| {
        tab.title == title
            && tab.connection_id == Some(connection_id)
            && match (database_name, tab.database_name.as_deref()) {
                (Some(expected), Some(existing)) => expected == existing,
                (Some(_), None) => false,
                _ => true,
            }
    })
}

/// Find an existing unsaved query tab for a given connection_id.
/// Returns Some(index) if an unsaved tab already exists for this connection.
pub(crate) fn find_unsaved_query_tab_for_connection(
    tabular: &window_egui::Tabular,
    connection_id: i64,
    is_api_http: bool,
    is_redis: bool,
) -> Option<usize> {
    tabular.query_tabs.iter().position(|tab| {
        if tab.connection_id != Some(connection_id) {
            return false;
        }
        if is_api_http {
            return tab.http_client_state.is_some();
        }
        if is_redis {
            return tab.redis_browser_state.is_some();
        }
        // For standard query tab: must not be a saved file tab, not table browse, not diagram, not DBA special mode
        !tab.is_saved
            && tab.file_path.is_none()
            && !tab.is_table_browse_mode
            && tab.diagram_state.is_none()
            && tab.dba_special_mode.is_none()
            && tab.http_client_state.is_none()
            && tab.redis_browser_state.is_none()
            && tab.dba_monitor_state.is_none()
            && tab.file_viewer_state.is_none()
            && tab.security_audit_state.is_none()
            && tab.project_home_state.is_none()
            && tab.migrations_state.is_none()
            && tab.dev_toolbox_state.is_none()
            && tab.mock_server_state.is_none()
            && tab.log_viewer_state.is_none()
            && tab.env_matrix_state.is_none()
            && tab.redis_pubsub_state.is_none()
            && tab.welcome_state.is_none()
    })
}

/// Check if the only open tab is an untouched/initial "Untitled Query" tab with no connection.
pub(crate) fn find_initial_blank_tab(tabular: &window_egui::Tabular) -> Option<usize> {
    if tabular.query_tabs.len() == 1 {
        let tab = &tabular.query_tabs[0];
        if tab.connection_id.is_none()
            && !tab.is_saved
            && tab.file_path.is_none()
            && !tab.is_modified
            && tab.content.trim().is_empty()
            && tabular.editor.text.trim().is_empty()
            && !tab.is_table_browse_mode
            && tab.diagram_state.is_none()
            && tab.http_client_state.is_none()
            && tab.redis_browser_state.is_none()
            && tab.dba_monitor_state.is_none()
            && crate::session_restore::is_plain_query_tab(tab)
            && tab.results.is_empty()
            && tab.result_rows.is_empty()
        {
            return Some(0);
        }
    }
    None
}

pub(crate) fn switch_to_tab(tabular: &mut window_egui::Tabular, tab_index: usize) {
    window_egui::split_view::before_switch(tabular, tab_index);
    let mut need_connect: Option<i64> = None;
    if tab_index < tabular.query_tabs.len() {
        if tab_index != tabular.active_tab_index {
            tabular.previous_tab_id = tabular
                .query_tabs
                .get(tabular.active_tab_index)
                .map(|t| t.id);
        }
        // Job yang baru dimulai dicatat ke tab asalnya sebelum tab aktif berganti.
        tabular.sync_job_tabs();
        stash_active_tab_filter(tabular);
        store_view_into_active_tab(tabular);

        // Switch to new tab
        tabular.active_tab_index = tab_index;
        restore_active_tab_filter(tabular);
        need_connect = load_tab_state_into_view(tabular, tab_index);
    }
    // Deferred connection attempt after borrows released: trigger background creation without blocking UI
    if let Some(conn_id) = need_connect {
        log::debug!(
            "Triggering background connection pool creation for {}",
            conn_id
        );
        crate::gui_glue::connection::ensure_background_pool_creation(tabular, conn_id);
        // Optionally, we can set a friendly status indicator here if needed.
    }
}

/// Menyimpan teks editor dan state hasil di tampilan global ke tab aktif
/// (swap, tanpa clone). Setelah ini tampilan global berisi sisa data yang
/// tidak boleh ditampilkan lagi; pemanggil wajib memuat atau mengosongkannya.
pub(crate) fn store_view_into_active_tab(tabular: &mut window_egui::Tabular) {
    // Save current tab content
    if let Some(current_tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        if current_tab.content != tabular.editor.text {
            current_tab.content = tabular.editor.text.clone();
            current_tab.is_modified = true;
        }
        // Persist current global result state into the tab before switching (swap to avoid clones)
        std::mem::swap(
            &mut current_tab.result_headers,
            &mut tabular.current_table_headers,
        );
        std::mem::swap(
            &mut current_tab.result_rows,
            &mut tabular.current_table_data,
        );
        std::mem::swap(
            &mut current_tab.result_all_rows,
            &mut tabular.all_table_data,
        );
        std::mem::swap(
            &mut current_tab.result_table_name,
            &mut tabular.current_table_name,
        );
        current_tab.is_table_browse_mode = tabular.is_table_browse_mode;
        current_tab.current_page = tabular.current_page;
        current_tab.page_size = tabular.page_size;
        current_tab.total_rows = tabular.total_rows;
        std::mem::swap(&mut current_tab.base_query, &mut tabular.current_base_query);
        debug!(
            "💾 Saving tab {} state (swap): base_query='{}'",
            tabular.active_tab_index, current_tab.base_query
        );
        std::mem::swap(&mut current_tab.object_ddl, &mut tabular.current_object_ddl);
        std::mem::swap(&mut current_tab.pinned_columns, &mut tabular.pinned_columns);
        std::mem::swap(&mut current_tab.folds, &mut tabular.editor_folds);
        std::mem::swap(&mut current_tab.bookmarks, &mut tabular.editor_bookmarks);
        // Save query message and execution state
        current_tab.query_message = tabular.query_message.clone();
        current_tab.query_message_is_error = tabular.query_message_is_error;
        current_tab.last_executed_sql = tabular.last_executed_sql.clone();
        current_tab.last_statement_type = tabular.last_statement_type;
        current_tab.last_affected_rows = tabular.last_affected_rows;
        // dba_special_mode already resides on current_tab; no action required here
    }
}

/// Memuat state hasil milik tab `tab_index` (grid, paginasi, pesan, koneksi)
/// ke tampilan global. State global sebelumnya ditukar ke tab tersebut, jadi
/// pemanggil harus sudah menyimpan state tab lama (atau sengaja membuangnya,
/// misalnya saat tab aktif ditutup). Mengembalikan id koneksi yang pool-nya
/// belum siap supaya pemanggil bisa memicu pembuatan pool di latar belakang.
fn load_tab_state_into_view(tabular: &mut window_egui::Tabular, tab_index: usize) -> Option<i64> {
    let mut need_connect: Option<i64> = None;
    if let Some(new_tab) = tabular.query_tabs.get_mut(tab_index) {
        tabular.editor.set_text(new_tab.content.clone());
        tabular.highlight_cache.clear();
        tabular.last_highlight_hash = None;
        tabular.sql_semantic_snapshot = None;
        // Restore per-tab result state into global display (swap to avoid clones)
        std::mem::swap(
            &mut tabular.current_table_headers,
            &mut new_tab.result_headers,
        );
        std::mem::swap(&mut tabular.current_table_data, &mut new_tab.result_rows);
        std::mem::swap(&mut tabular.all_table_data, &mut new_tab.result_all_rows);
        std::mem::swap(
            &mut tabular.current_table_name,
            &mut new_tab.result_table_name,
        );
        tabular.is_table_browse_mode = new_tab.is_table_browse_mode;
        tabular.current_page = new_tab.current_page;
        tabular.page_size = new_tab.page_size;
        tabular.total_rows = new_tab.total_rows;
        std::mem::swap(&mut tabular.current_base_query, &mut new_tab.base_query);
        debug!(
            "📂 Restoring tab {} state (swap): base_query='{}', connection_id={:?}",
            tab_index, tabular.current_base_query, new_tab.connection_id
        );
        std::mem::swap(&mut tabular.current_object_ddl, &mut new_tab.object_ddl);
        std::mem::swap(&mut tabular.pinned_columns, &mut new_tab.pinned_columns);
        std::mem::swap(&mut tabular.editor_folds, &mut new_tab.folds);
        std::mem::swap(&mut tabular.editor_bookmarks, &mut new_tab.bookmarks);
        // IMPORTANT: kembalikan connection id aktif sesuai tab baru
        tabular.current_connection_id = new_tab.connection_id;
        // Restore query message and execution state
        tabular.query_message = new_tab.query_message.clone();
        tabular.query_message_is_error = new_tab.query_message_is_error;
        tabular.show_message_panel = !tabular.query_message.is_empty();
        tabular.last_executed_sql = new_tab.last_executed_sql.clone();
        tabular.last_statement_type = new_tab.last_statement_type;
        tabular.last_affected_rows = new_tab.last_affected_rows;
        // dba_special_mode automatically follows with new_tab

        // Auto-connect restoration: jika tab memiliki connection_id dan pool belum siap, trigger creation
        if let Some(conn_id) = new_tab.connection_id {
            let has_pool = tabular.connection_pools.contains_key(&conn_id)
                || crate::connection::pool::lock_or_recover(&tabular.shared_connection_pools)
                    .contains_key(&conn_id);
            if !has_pool {
                need_connect = Some(conn_id);
            }
        }

        // Jika user sedang berada di tampilan Structure dan tab tujuan adalah tab Table, reload struktur tabel tsb.
        if tabular.table_bottom_view == models::structs::TableBottomView::Structure
            && (new_tab.title.starts_with("Table:") || new_tab.title.starts_with("View:"))
        {
            // load_structure_info_for_current_table adalah metode pada Tabular (dibuat pub(crate))
            data_table::load_structure_info_for_current_table(tabular);
        }
    }
    need_connect
}

/// Simpan tab File Viewer atau HTTP pada index `idx` (dipakai juga untuk tab
/// di panel kanan split view). Tab SQL disimpan lewat `save_current_tab`.
pub(crate) fn save_tab_at(tabular: &mut window_egui::Tabular, idx: usize) -> Result<(), String> {
    // Tab File Viewer menyimpan file aslinya apa adanya (tanpa header `-- tabular:`).
    if tabular
        .query_tabs
        .get(idx)
        .is_some_and(|t| t.file_viewer_state.is_some())
    {
        return window_egui::file_viewer_ui::save_at(tabular, idx);
    }
    // HTTP API tabs: save or update state directly, or trigger save dialog if brand new request
    if let Some(tab) = tabular.query_tabs.get_mut(idx)
        && tab.http_client_state.is_some()
    {
        let conn_id = tab.connection_id;
        let mut new_tab_title = None;
        let mut saved_ws_id = None;
        let mut saved_folder_id = None;
        let mut workspaces_changed = false;
        if let Some(http_state) = tab.http_client_state.as_mut() {
            workspaces_changed = crate::http_client::save_or_update_http_tab(
                conn_id,
                http_state,
                &mut tabular.toasts,
            );
            if workspaces_changed {
                saved_ws_id = http_state.saved_workspace_id.clone();
                saved_folder_id = http_state.saved_folder_id.clone();
                if !http_state.save_dialog_name.trim().is_empty() {
                    new_tab_title = Some(http_state.save_dialog_name.trim().to_string());
                }
            }
        }
        if workspaces_changed {
            tabular.yaak_workspaces = crate::http_collection::load_workspaces();
            tabular.selected_menu = "APIs".to_string();
            if let Some(ws_id) = saved_ws_id {
                tabular.collection_just_saved_workspace = Some(ws_id);
            }
            if let Some(f_id) = saved_folder_id {
                tabular.collection_expanded_folders.insert(f_id);
            }
            if let Some(title) = new_tab_title {
                tab.title = title;
            }
            if tabular.sync_account.is_some() {
                tabular.sync_trigger_http = true;
            }
        }
        return Ok(());
    }
    Err("This tab cannot be saved".to_string())
}

pub(crate) fn save_current_tab(tabular: &mut window_egui::Tabular) -> Result<(), String> {
    let idx = tabular.active_tab_index;
    if tabular
        .query_tabs
        .get(idx)
        .is_some_and(|t| t.file_viewer_state.is_some() || t.http_client_state.is_some())
    {
        return save_tab_at(tabular, idx);
    }
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        // Ensure content holds editor text plus metadata header (id + optional db)
        let mut final_content = tabular.editor.text.clone();
        // Prepare or update metadata header at top of file
        let (conn_meta, db_meta) = (tab.connection_id, tab.database_name.clone());
        let mut header_lines: Vec<String> = Vec::new();
        if conn_meta.is_some() || db_meta.is_some() {
            if let Some(id) = conn_meta {
                header_lines.push(format!("-- tabular: connection_id={}", id));
                // Also persist connection_name for resilience if IDs change later
                if let Some(conn_name) = tabular
                    .connections
                    .iter()
                    .find(|c| c.id == Some(id))
                    .map(|c| c.name.clone())
                {
                    header_lines.push(format!("-- tabular: connection_name={}", conn_name));
                }
            }
            if let Some(db) = db_meta.filter(|d| !d.trim().is_empty()) {
                header_lines.push(format!("-- tabular: database={}", db));
            }
        }
        if !header_lines.is_empty() {
            // Remove existing tabular header lines to avoid duplicates
            let filtered_existing: String = final_content
                .lines()
                .filter(|l| !l.trim_start().starts_with("-- tabular:"))
                .collect::<Vec<_>>()
                .join("\n");
            final_content = format!(
                "{}\n\n{}",
                header_lines.join("\n"),
                filtered_existing.trim_start_matches('\n')
            );
        }
        // Keep a clone for potential content-based file path resolution below
        tab.content = final_content.clone();

        // Best-effort: if file_path is missing but this tab likely comes from a query file,
        // try to resolve the path from the queries tree by matching the tab title (filename).
        if tab.file_path.is_none() {
            let title_name = tab.title.clone();
            if title_name.ends_with(".sql") {
                // Flatten queries_tree and find unique match by name
                fn collect_matches(
                    nodes: &Vec<crate::models::structs::TreeNode>,
                    name: &str,
                    out: &mut Vec<String>,
                ) {
                    for n in nodes {
                        if let Some(path) = &n.file_path
                            && n.node_type == crate::models::enums::NodeType::Query
                            && n.name == name
                        {
                            out.push(path.clone());
                        }
                        if !n.children.is_empty() {
                            collect_matches(&n.children, name, out);
                        }
                    }
                }
                let mut candidates = Vec::new();
                collect_matches(&tabular.queries_tree, &title_name, &mut candidates);
                if candidates.len() == 1 {
                    tab.file_path = Some(candidates.remove(0));
                } else if candidates.len() > 1 {
                    // Ambiguous by name; try content-based disambiguation (ignore tabular headers)
                    let strip_headers = |s: &str| -> String {
                        s.lines()
                            .filter(|l| !l.trim_start().starts_with("-- tabular:"))
                            .collect::<Vec<_>>()
                            .join("\n")
                            .trim_start_matches('\n')
                            .to_string()
                    };
                    let current_body = strip_headers(&final_content);
                    let mut match_path: Option<String> = None;
                    for p in candidates.iter() {
                        if let Ok(c) = std::fs::read_to_string(p)
                            && strip_headers(&c) == current_body
                        {
                            match_path = Some(p.clone());
                            break;
                        }
                    }
                    if let Some(p) = match_path {
                        tab.file_path = Some(p);
                    }
                }
            }
        }

        if let Some(path) = &tab.file_path {
            // File already exists, save directly
            let file_path = path.clone();
            std::fs::write(&file_path, &tab.content)
                .map_err(|e| format!("Failed to save file: {}", e))?;

            tab.is_saved = true;
            tab.is_modified = false;

            Ok(())
        } else {
            // Show save dialog for new file
            tabular.save_filename = save_filename_from_title(&tab.title);

            // Initialize save directory with config query directory
            if tabular.save_directory.is_empty() {
                tabular.save_directory = crate::directory::get_query_dir()
                    .to_string_lossy()
                    .to_string();
            }

            tabular.show_save_dialog = true;
            Ok(())
        }
    } else {
        Err("No active tab".to_string())
    }
}

pub(crate) fn save_current_tab_with_name(
    tabular: &mut window_egui::Tabular,
    filename: String,
) -> Result<(), String> {
    // Keep editor content as-is when saving (no auto-format on save)
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        // Mirror header injection as in save_current_tab
        let mut final_content = tabular.editor.text.clone();
        let (conn_meta, db_meta) = (tab.connection_id, tab.database_name.clone());
        let mut header_lines: Vec<String> = Vec::new();
        if conn_meta.is_some() || db_meta.is_some() {
            if let Some(id) = conn_meta {
                header_lines.push(format!("-- tabular: connection_id={}", id));
                // Also persist connection_name for resilience
                if let Some(conn_name) = tabular
                    .connections
                    .iter()
                    .find(|c| c.id == Some(id))
                    .map(|c| c.name.clone())
                {
                    header_lines.push(format!("-- tabular: connection_name={}", conn_name));
                }
            }
            if let Some(db) = db_meta.filter(|d| !d.trim().is_empty()) {
                header_lines.push(format!("-- tabular: database={}", db));
            }
        }
        if !header_lines.is_empty() {
            let filtered_existing: String = final_content
                .lines()
                .filter(|l| !l.trim_start().starts_with("-- tabular:"))
                .collect::<Vec<_>>()
                .join("\n");
            final_content = format!(
                "{}\n\n{}",
                header_lines.join("\n"),
                filtered_existing.trim_start_matches('\n')
            );
        }
        tab.content = final_content;
        // Use selected save directory or fallback to query directory
        let target_dir = if !tabular.save_directory.is_empty() {
            std::path::PathBuf::from(&tabular.save_directory)
        } else {
            directory::get_query_dir()
        };

        // Ensure the target directory exists
        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("Failed to create target directory: {}", e))?;

        let mut clean_filename = filename.trim().to_string();
        if !clean_filename.ends_with(".sql") {
            clean_filename.push_str(".sql");
        }

        let file_path = target_dir.join(&clean_filename);

        std::fs::write(&file_path, &tab.content)
            .map_err(|e| format!("Failed to save file: {}", e))?;

        tab.file_path = Some(file_path.to_string_lossy().to_string());
        tab.title = clean_filename;
        tab.is_saved = true;
        tab.is_modified = false;

        // Refresh queries tree to show the new file
        sidebar_query::load_queries_from_directory(tabular);

        Ok(())
    } else {
        Err("No active tab".to_string())
    }
}

// Helper function to handle CMD+D / CTRL+D - Add next occurrence to multi-selection
//
// This implements VSCode-style multi-cursor behavior:
// 1. First CMD+D: Select word under cursor (if no selection) or use current selection
// 2. Subsequent CMD+D: Find and add next occurrence of the selected text
// 3. All cursors stay active and typing applies to all positions
// 4. Press Escape or navigate with arrow keys to clear multi-selection
fn handle_add_next_occurrence(tabular: &mut window_egui::Tabular, ui: &egui::Ui) {
    let id = editor_widget_id(tabular);

    // Get current selection or word under cursor
    let (sel_start, sel_end) = if tabular.selection_start != tabular.selection_end {
        // Use existing selection
        (tabular.selection_start, tabular.selection_end)
    } else {
        // No selection: select word under cursor
        let pos = tabular.cursor_position.min(tabular.editor.text.len());
        let (word_start, word_end) = find_word_boundaries(&tabular.editor.text, pos);
        if word_start < word_end {
            // Update selection to the word
            tabular.selection_start = word_start;
            tabular.selection_end = word_end;
            (word_start, word_end)
        } else {
            // No word found, do nothing
            log::debug!("🎯 CMD+D: No word found under cursor");
            return;
        }
    };

    let selected_text = if sel_start < sel_end && sel_end <= tabular.editor.text.len() {
        tabular.editor.text[sel_start..sel_end].to_string()
    } else {
        return;
    };

    if selected_text.is_empty() {
        log::debug!("🎯 CMD+D: Empty selection, nothing to find");
        return;
    }

    log::debug!(
        "🎯 CMD+D: Selected text='{}' at {}..{}",
        selected_text.escape_debug(),
        sel_start,
        sel_end
    );

    // Initialize multi-selection with current selection if it's the first occurrence
    if tabular.multi_selection.is_empty() {
        tabular
            .multi_selection
            .set_primary_range(sel_start, sel_end);
        log::debug!(
            "🎯 Initialized multi-selection with primary range: {}..{}",
            sel_start,
            sel_end
        );

        // Store the selected text for visual feedback
        tabular.selected_text = selected_text.clone();
        ui.ctx().request_repaint();

        // Don't search for next occurrence on first CMD+D, just initialize
        return;
    }

    // Debug: print all existing regions
    log::debug!("🎯 Existing regions before add:");
    for (i, r) in tabular.multi_selection.regions().iter().enumerate() {
        let text_at_region = &tabular.editor.text[r.min()..r.max()];
        log::debug!(
            "   [{}] {}..{} = '{}'",
            i,
            r.min(),
            r.max(),
            text_at_region.escape_debug()
        );
    }

    // Add next occurrence
    let found = tabular
        .multi_selection
        .add_next_occurrence(&tabular.editor.text, &selected_text);

    if found {
        log::debug!(
            "✅ Added next occurrence. Total selections: {}",
            tabular.multi_selection.len()
        );

        // Debug: print all regions after add
        log::debug!("🎯 All regions after add:");
        for (i, r) in tabular.multi_selection.regions().iter().enumerate() {
            let text_at_region = &tabular.editor.text[r.min()..r.max()];
            log::debug!(
                "   [{}] {}..{} = '{}'",
                i,
                r.min(),
                r.max(),
                text_at_region.escape_debug()
            );
        }

        // Update visual feedback
        tabular.selected_text = selected_text.clone();

        // Get the last added selection to update cursor position
        if let Some(last_region) = tabular.multi_selection.regions().last() {
            let last_end = last_region.max();
            tabular.cursor_position = last_end;
            tabular.selection_start = last_region.min();
            tabular.selection_end = last_end;

            // Sync with egui state
            let to_char_index = |s: &str, byte_idx: usize| -> usize {
                let b = byte_idx.min(s.len());
                s[..b].chars().count()
            };

            let start_ci = to_char_index(&tabular.editor.text, last_region.min());
            let end_ci = to_char_index(&tabular.editor.text, last_end);
            crate::editor_state_adapter::EditorStateAdapter::set_selection(
                ui.ctx(),
                id,
                start_ci,
                end_ci,
                end_ci,
            );
        }

        ui.ctx().request_repaint();
    } else {
        log::debug!(
            "ℹ️ No more occurrences found for '{}'",
            selected_text.escape_debug()
        );
    }
}

fn clear_multi_selection_state(tabular: &mut window_egui::Tabular, ui: &egui::Ui, reason: &str) {
    tabular.multi_selection.clear();
    tabular.clear_extra_cursors();
    tabular.selected_text.clear();
    let caret = tabular.cursor_position.min(tabular.editor.text.len());
    tabular.cursor_position = caret;
    tabular.selection_start = caret;
    tabular.selection_end = caret;
    tabular.selection_force_clear = true;
    tabular.pending_cursor_set = Some(caret);
    tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);

    let id = editor_widget_id(tabular);
    let s = &tabular.editor.text;
    let caret_chars = s[..caret].chars().count();
    crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, caret_chars);
    ui.memory_mut(|m| m.request_focus(id));
    ui.ctx().request_repaint();
    log::debug!("🎯 Multi-selection cleared {reason}");
}

// Helper: Find word boundaries at the given position (for selecting word under cursor)
fn find_word_boundaries(text: &str, pos: usize) -> (usize, usize) {
    use unicode_segmentation::UnicodeSegmentation;

    let pos = pos.min(text.len());

    // Find word boundaries using Unicode word segmentation
    let mut word_start = pos;
    let mut word_end = pos;

    // Find all word boundaries
    for (idx, word) in text.unicode_word_indices() {
        let start = idx;
        let end = start + word.len();

        // Check if position is within this word
        if pos >= start && pos <= end {
            word_start = start;
            word_end = end;
            break;
        }
    }

    (word_start, word_end)
}

#[inline]
fn clamp_char_boundary_left(text: &str, idx: usize) -> usize {
    let len = text.len();
    let mut pos = idx.min(len);
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

#[inline]
fn clamp_char_boundary_right(text: &str, idx: usize) -> usize {
    let len = text.len();
    let mut pos = idx.min(len);
    while pos < len && !text.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

#[inline]
fn slice_on_char_boundaries(
    text: &str,
    start: usize,
    end: usize,
) -> Option<(usize, usize, String)> {
    let s = clamp_char_boundary_left(text, start);
    let e = clamp_char_boundary_right(text, end);
    if s <= e && e <= text.len() {
        Some((s, e, text[s..e].to_string()))
    } else {
        None
    }
}

pub(crate) fn render_advanced_editor(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    // Diagnostik live: debounce + job background, tanpa I/O di frame ini.
    window_egui::diagnostics_jobs::tick(tabular, ui.ctx());
    let mut request_scroll_to_cursor = false;
    let mut inserted_newline_this_frame = false;
    let editor_id = editor_widget_id(tabular);

    // Shortcut: Format SQL (Cmd/Ctrl + Shift + F)
    let trigger_format_sql =
        crate::keymap::consume(ui.ctx(), &tabular.keymap, crate::keymap::Action::FormatSql);
    if trigger_format_sql {
        reformat_current_sql(tabular, ui);
        request_scroll_to_cursor = true;
        // Early repaint for snappy UX
        ui.ctx().request_repaint();
    }

    // Shortcut: Toggle Comment (Cmd/Ctrl + /)
    let trigger_toggle_comment = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::ToggleComment,
    );
    if trigger_toggle_comment {
        toggle_line_comment(tabular);
        request_scroll_to_cursor = true;
        // Early repaint for snappy UX
        ui.ctx().request_repaint();
    }

    // Lipatan dan bookmark.
    for (action, cmd) in [
        (crate::keymap::Action::ToggleFold, FoldCommand::ToggleFold),
        (crate::keymap::Action::FoldAll, FoldCommand::FoldAll),
        (crate::keymap::Action::UnfoldAll, FoldCommand::UnfoldAll),
        (
            crate::keymap::Action::ToggleBookmark,
            FoldCommand::ToggleBookmark,
        ),
        (
            crate::keymap::Action::NextBookmark,
            FoldCommand::NextBookmark,
        ),
        (
            crate::keymap::Action::PrevBookmark,
            FoldCommand::PrevBookmark,
        ),
    ] {
        if crate::keymap::consume(ui.ctx(), &tabular.keymap, action) {
            run_fold_command(tabular, cmd);
            request_scroll_to_cursor = true;
            ui.ctx().request_repaint();
        }
    }

    // Navigasi statement, run-and-advance, dan Go to Line.
    if crate::keymap::consume(ui.ctx(), &tabular.keymap, crate::keymap::Action::GoToLine) {
        tabular.advanced_editor.show_goto_line = true;
        tabular.advanced_editor.focus_goto_line = true;
        tabular.advanced_editor.goto_line_text.clear();
    }
    let nav_next = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::NextStatement,
    );
    let nav_prev = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::PrevStatement,
    );
    let run_advance = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::RunAndAdvance,
    );
    if nav_next || nav_prev || run_advance {
        let dialect = active_dialect(tabular).unwrap_or_default();
        let spans = statement_spans(&tabular.editor.text, dialect);
        let cursor = tabular.cursor_position.min(tabular.editor.text.len());
        if run_advance {
            let stmt = extract_query_from_cursor(tabular);
            if !stmt.trim().is_empty() {
                tabular.selected_text.clear();
                execute_query_internal(tabular, stmt);
            }
            if let Some(pos) = next_statement_start(&spans, cursor) {
                move_cursor_to(tabular, pos);
            }
        } else if nav_next {
            if let Some(pos) = next_statement_start(&spans, cursor) {
                move_cursor_to(tabular, pos);
            }
        } else if let Some(pos) = prev_statement_start(&spans, cursor) {
            move_cursor_to(tabular, pos);
        }
    }

    // Shortcut: Toggle AI Panel (Cmd/Ctrl + Shift + A)
    let trigger_toggle_ai = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::ToggleAiPanel,
    );
    if trigger_toggle_ai {
        tabular.show_ai_panel = !tabular.show_ai_panel;
        if tabular.show_ai_panel && tabular.ai_input.is_empty() {
            // Pre-fill the AI prompt with selected text or the whole editor content (capped)
            let sel = if tabular.selection_start < tabular.selection_end
                && tabular.selection_end <= tabular.editor.text.len()
            {
                tabular.editor.text[tabular.selection_start..tabular.selection_end].to_string()
            } else {
                String::new()
            };
            tabular.ai_input = if sel.is_empty() {
                String::new()
            } else {
                format!("About this SQL:\n```sql\n{sel}\n```\n")
            };
        }
        ui.ctx().request_repaint();
    }

    // Shortcut: Explain Query (Cmd/Ctrl + Shift + E)
    let trigger_explain_query = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::ExplainQuery,
    );
    if trigger_explain_query {
        let id = editor_widget_id(tabular);
        let mut direct_selected = String::new();
        if let Some(range) =
            crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
        {
            let to_byte_index = |s: &str, char_idx: usize| -> usize {
                s.char_indices()
                    .map(|(b, _)| b)
                    .chain(std::iter::once(s.len()))
                    .nth(char_idx)
                    .unwrap_or(s.len())
            };
            let start_b = to_byte_index(&tabular.editor.text, range.start);
            let end_b = to_byte_index(&tabular.editor.text, range.end);
            if start_b < end_b && end_b <= tabular.editor.text.len() {
                direct_selected = tabular.editor.text[start_b..end_b].to_string();
            }
        }
        let captured = if !direct_selected.trim().is_empty() {
            direct_selected
        } else if !tabular.selected_text.trim().is_empty() {
            tabular.selected_text.clone()
        } else {
            extract_query_from_cursor(tabular)
        };
        explain_current_query(tabular, captured);
        ui.ctx().request_repaint();
    }

    // Shortcut: Go to DDL / Declaration (F12 or Cmd/Ctrl + B)
    let mut trigger_goto_def = false;
    ui.input(|i| {
        let cmd_or_ctrl = i.modifiers.mac_cmd || i.modifiers.command || i.modifiers.ctrl;
        if i.key_pressed(egui::Key::F12) || (cmd_or_ctrl && i.key_pressed(egui::Key::B)) {
            trigger_goto_def = true;
        }
    });
    if trigger_goto_def {
        ui.ctx().input_mut(|ri| {
            ri.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::F12 | egui::Key::B,
                        pressed: true,
                        ..
                    }
                )
            });
        });
        jump_to_definition_at_cursor(tabular);
        ui.ctx().request_repaint();
    }

    // Shortcut: Find (Cmd/Ctrl + F)
    let trigger_find = crate::keymap::consume(
        ui.ctx(),
        &tabular.keymap,
        crate::keymap::Action::FindReplace,
    );
    // Saat grid hasil yang terakhir diklik, ⌘F membuka Find in results.
    if trigger_find && tabular.table_recently_clicked && !tabular.current_table_headers.is_empty() {
        tabular.grid_ext.find.open = true;
        tabular.grid_ext.find.focus_request = true;
        ui.ctx().request_repaint();
    } else if trigger_find {
        tabular.advanced_editor.show_find_replace = true;
        tabular.advanced_editor.focus_find_input = true;
        if tabular.selection_start < tabular.selection_end
            && tabular.selection_end <= tabular.editor.text.len()
        {
            let sel =
                tabular.editor.text[tabular.selection_start..tabular.selection_end].to_string();
            if !sel.contains('\n') && !sel.is_empty() {
                tabular.advanced_editor.find_text = sel;
            }
            if tabular.advanced_editor.in_selection {
                tabular.advanced_editor.selection_range =
                    Some((tabular.selection_start, tabular.selection_end));
            }
        }
        ui.ctx().request_repaint();
    }

    // Shortcut: Replace (Cmd/Ctrl + H)
    let mut trigger_replace = false;
    ui.input(|i| {
        let cmd_or_ctrl = i.modifiers.mac_cmd || i.modifiers.command || i.modifiers.ctrl;
        if cmd_or_ctrl && i.key_pressed(egui::Key::H) {
            trigger_replace = true;
        }
    });
    if trigger_replace {
        ui.ctx().input_mut(|ri| {
            ri.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::H,
                        pressed: true,
                        ..
                    }
                )
            });
        });
        tabular.advanced_editor.show_find_replace = true;
        tabular.advanced_editor.show_replace_row = true;
        tabular.advanced_editor.focus_find_input = true;
        if tabular.selection_start < tabular.selection_end
            && tabular.selection_end <= tabular.editor.text.len()
        {
            let sel =
                tabular.editor.text[tabular.selection_start..tabular.selection_end].to_string();
            if !sel.contains('\n') && !sel.is_empty() {
                tabular.advanced_editor.find_text = sel;
            }
            if tabular.advanced_editor.in_selection {
                tabular.advanced_editor.selection_range =
                    Some((tabular.selection_start, tabular.selection_end));
            }
        }
        ui.ctx().request_repaint();
    }

    // Shortcut: Find Next (F3 or Cmd/Ctrl + G) & Find Previous (Shift+F3 or Cmd/Ctrl + Shift + G)
    let mut trigger_find_next_key = false;
    let mut trigger_find_prev_key = false;
    ui.input(|i| {
        let cmd_or_ctrl = i.modifiers.mac_cmd || i.modifiers.command || i.modifiers.ctrl;
        if i.key_pressed(egui::Key::F3) || (cmd_or_ctrl && i.key_pressed(egui::Key::G)) {
            if i.modifiers.shift {
                trigger_find_prev_key = true;
            } else {
                trigger_find_next_key = true;
            }
        }
    });
    if trigger_find_next_key {
        find_next_match(tabular, ui);
    }
    if trigger_find_prev_key {
        find_previous_match(tabular, ui);
    }

    // Ghost text AI inline: Tab / Cmd|Ctrl+→ / Esc ditangani sebelum logika Tab
    // editor lain, hanya saat saran sedang tampil dan popup autocomplete tertutup.
    if crate::editor_ghost::handle_keys_pre_render(tabular, ui, editor_id) {
        request_scroll_to_cursor = true;
    }

    // ----- Pre-widget key handling & indentation (no active borrow of editor_text) -----
    let rows = if tabular.advanced_editor.desired_rows > 0 {
        tabular.advanced_editor.desired_rows
    } else {
        25
    };
    let mut tab_pressed_pre = ui.input(|i| i.key_pressed(egui::Key::Tab));
    let shift_pressed_pre = ui.input(|i| i.modifiers.shift);
    let (sel_start, sel_end) = (tabular.selection_start, tabular.selection_end);
    if tab_pressed_pre && sel_start < sel_end && sel_end <= tabular.editor.text.len() {
        let slice = &tabular.editor.text[sel_start..sel_end];
        if slice.contains('\n') {
            // multi-line
            // Find first line start
            let mut line_start = sel_start;
            while line_start > 0 && tabular.editor.text.as_bytes()[line_start - 1] != b'\n' {
                line_start -= 1;
            }
            let sel_end_clamped = sel_end.min(tabular.editor.text.len());
            let block = tabular.editor.text[line_start..sel_end_clamped].to_string();
            if !shift_pressed_pre {
                let mut indented = String::with_capacity(block.len() + 8);
                for line in block.split_inclusive('\n') {
                    if line == "\n" {
                        indented.push('\n');
                        continue;
                    }
                    let (content, nl) = if let Some(p) = line.rfind('\n') {
                        (&line[..p], &line[p..])
                    } else {
                        (line, "")
                    };
                    indented.push('\t');
                    indented.push_str(content);
                    indented.push_str(nl);
                }
                // Apply via rope edit API for consistency
                tabular
                    .editor
                    .apply_single_replace(line_start..sel_end_clamped, &indented);
                tabular.selection_start = line_start;
                tabular.selection_end = line_start + indented.len();
                tabular.cursor_position = tabular.selection_end;
                request_scroll_to_cursor = true;
            } else {
                let mut outdented = String::with_capacity(block.len());
                let mut changed = false;
                for line in block.split_inclusive('\n') {
                    if line == "\n" {
                        outdented.push('\n');
                        continue;
                    }
                    let (content, nl) = if let Some(p) = line.rfind('\n') {
                        (&line[..p], &line[p..])
                    } else {
                        (line, "")
                    };
                    let trimmed = if let Some(rest) = content.strip_prefix('\t') {
                        changed = true;
                        rest
                    } else if let Some(rest) = content.strip_prefix("    ") {
                        changed = true;
                        rest
                    } else {
                        content
                    };
                    outdented.push_str(trimmed);
                    outdented.push_str(nl);
                }
                if changed {
                    tabular
                        .editor
                        .apply_single_replace(line_start..sel_end_clamped, &outdented);
                    tabular.selection_start = line_start;
                    tabular.selection_end = line_start + outdented.len();
                    tabular.cursor_position = tabular.selection_end;
                    request_scroll_to_cursor = true;
                }
            }
            // consume Tab key event so TextEdit tidak menambah tab baru
            ui.ctx().input_mut(|ri| {
                ri.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key {
                            key: egui::Key::Tab,
                            ..
                        }
                    )
                })
            });
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                tab.content = tabular.editor.text.clone();
                tab.is_modified = true;
            }
        }
    }
    // Track autocomplete visibility to restore focus when popup closes this frame
    let autocomplete_was_visible_at_start = tabular.show_autocomplete;

    // ----- Handle autocomplete key interception and pre-acceptance BEFORE building TextEdit -----
    let mut enter_pressed_pre = ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut raw_tab = false;
    // VSCode-like navigation/action flags
    let mut multi_nav_left = false;

    let mut multi_nav_right = false;
    let mut multi_nav_up = false;
    let mut multi_nav_down = false;
    let mut multi_nav_home = false;
    let mut multi_nav_end = false;
    let mut multi_nav_home_extend = false;
    let mut multi_nav_end_extend = false;
    let mut multi_word_left = false;
    let mut multi_word_right = false;
    let mut multi_word_left_extend = false;
    let mut multi_word_right_extend = false;
    let mut multi_extend_left = false;
    let mut multi_extend_right = false;
    let mut multi_extend_up = false;
    let mut multi_extend_down = false;
    let mut single_nav_home = false;
    let mut single_nav_end = false;
    let mut single_nav_home_extend = false;
    let mut single_nav_end_extend = false;
    let mut move_line_up = false;
    let mut move_line_down = false;
    let mut dup_line_up = false;
    let mut dup_line_down = false;
    let mut multi_edit_pre_applied = false;
    let mut intercepted_multi_texts: Vec<String> = Vec::new();
    let mut intercepted_multi_pastes: Vec<String> = Vec::new();
    let mut intercept_multi_backspace = false;
    let mut intercept_multi_delete = false;
    let mut copy_requested = false;
    let mut cut_requested = false;
    // Intercept arrow keys when autocomplete popup shown so caret tidak ikut bergerak
    let mut arrow_down_pressed = false;
    let mut arrow_up_pressed = false;
    ui.input(|i| {
        let cmd_or_ctrl = i.modifiers.command || i.modifiers.ctrl || i.modifiers.mac_cmd;
        if cmd_or_ctrl && i.key_pressed(egui::Key::C) {
            copy_requested = true;
        }
        if cmd_or_ctrl && i.key_pressed(egui::Key::X) {
            cut_requested = true;
        }
        for ev in &i.events {
            match ev {
                egui::Event::Key {
                    key: egui::Key::Tab,
                    pressed: true,
                    ..
                } => {
                    raw_tab = true;
                }
                egui::Event::Copy => {
                    copy_requested = true;
                }
                egui::Event::Cut => {
                    copy_requested = true;
                    cut_requested = true;
                }
                egui::Event::Key {
                    key: egui::Key::C,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command || modifiers.ctrl || modifiers.mac_cmd => {
                    copy_requested = true;
                }
                egui::Event::Key {
                    key: egui::Key::X,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command || modifiers.ctrl || modifiers.mac_cmd => {
                    cut_requested = true;
                }
                _ => {}
            }
        }
    });

    if copy_requested || cut_requested {
        ui.ctx().input_mut(|ri| {
            ri.events.retain(|ev| match ev {
                egui::Event::Copy | egui::Event::Cut => false,
                egui::Event::Key {
                    key: egui::Key::C,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command || modifiers.ctrl || modifiers.mac_cmd => false,
                egui::Event::Key {
                    key: egui::Key::X,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command || modifiers.ctrl || modifiers.mac_cmd => false,
                _ => true,
            });
        });
    }
    // Defer actual accept application until after TextEdit is rendered to avoid borrow conflicts
    let mut defer_accept_autocomplete = false;
    // Popup basi (teks/kursor berubah sejak saran dihitung) tidak boleh
    // mencegat panah/Enter/Tab.
    if tabular.show_autocomplete && !editor_autocomplete::is_popup_current(tabular) {
        tabular.show_autocomplete = false;
        tabular.autocomplete_suggestions.clear();
    }
    if tabular.show_autocomplete {
        ui.ctx().input_mut(|ri| {
            // Drain & filter events: buang ArrowUp/ArrowDown pressed supaya TextEdit tidak memproses
            let mut kept = Vec::with_capacity(ri.events.len());
            let mut _enter_consumed = false; // renamed to silence unused warning
            for ev in ri.events.drain(..) {
                match ev {
                    egui::Event::Key {
                        key: egui::Key::ArrowDown,
                        pressed: true,
                        ..
                    } => {
                        arrow_down_pressed = true;
                        // user navigated popup
                        tabular.autocomplete_navigated = true;
                    }
                    egui::Event::Key {
                        key: egui::Key::ArrowUp,
                        pressed: true,
                        ..
                    } => {
                        arrow_up_pressed = true;
                        // user navigated popup
                        tabular.autocomplete_navigated = true;
                    }
                    // Smart Enter handling: only consume if we should accept autocomplete
                    e @ egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        ..
                    } => {
                        // Enter menerima saran hanya bila user bernavigasi atau
                        // kata yang diketik adalah awal saran terpilih.
                        if editor_autocomplete::should_accept_on_enter(tabular) {
                            enter_pressed_pre = true; // we'll accept suggestion
                            _enter_consumed = true;
                        } else {
                            // don't consume: let TextEdit insert newline
                            kept.push(e);
                        }
                    }
                    // Jangan hilangkan release events agar repeat logic internal tidak stuck; hanya pressed yang kita konsumsi
                    other @ egui::Event::Key {
                        key: egui::Key::ArrowDown,
                        pressed: false,
                        ..
                    } => {
                        kept.push(other);
                    }
                    other @ egui::Event::Key {
                        key: egui::Key::ArrowUp,
                        pressed: false,
                        ..
                    } => {
                        kept.push(other);
                    }
                    other => kept.push(other),
                }
            }
            ri.events = kept;
        });
    }
    // VSCode-like word navigation & line operations (pre-TextEdit)
    // Helper: compute previous and next word boundaries using Unicode segmentation (UAX#29)

    // Helper: convert byte index -> char index for egui CCursor
    let to_char_index = |s: &str, byte_idx: usize| -> usize {
        let b = byte_idx.min(s.len());
        s[..b].chars().count()
    };
    // Helper: convert char index -> byte index for our rope/editor
    let to_byte_index = |s: &str, char_idx: usize| -> usize {
        match s.char_indices().nth(char_idx) {
            Some((b, _)) => b,
            None => s.len(),
        }
    };
    // Auto-close quotes and Overtype behavior
    // Detect ' or " input.
    // If Custom View dialog is open, skip to avoid interference.
    if !tabular.show_add_view_dialog && tabular.multi_selection.len() <= 1 {
        // Kutip dan kurung pembuka ditutup otomatis; penutup yang sudah ada
        // di depan kursor di-overtype; dengan seleksi aktif, seleksinya
        // dibungkus ('teks', (teks), [teks], {teks}).
        let typed = ui.input(|i| {
            i.events.iter().find_map(|ev| match ev {
                egui::Event::Text(text)
                    if matches!(
                        text.as_str(),
                        "'" | "\"" | "(" | "[" | "{" | ")" | "]" | "}"
                    ) =>
                {
                    Some(text.clone())
                }
                _ => None,
            })
        });

        if let Some(quote_char) = typed {
            let closer = match quote_char.as_str() {
                "(" => Some(")"),
                "[" => Some("]"),
                "{" => Some("}"),
                "'" => Some("'"),
                "\"" => Some("\""),
                _ => None,
            };
            let text_len = tabular.editor.text.len();
            let safe_cursor = clamp_char_boundary_left(
                &tabular.editor.text,
                tabular.cursor_position.min(text_len),
            );
            let next_char = tabular.editor.text[safe_cursor..].chars().next();
            // Auto-close hanya bila di akhir, sebelum spasi, atau sebelum penutup.
            let should_autoclose = match next_char {
                None => true,
                Some(c) => c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';'),
            };
            let is_overtype = next_char.is_some_and(|c| c.to_string() == quote_char);
            let (sel_a, sel_b) = (
                tabular.selection_start.min(tabular.selection_end),
                tabular.selection_start.max(tabular.selection_end),
            );
            let has_selection = sel_a < sel_b
                && sel_b <= text_len
                && tabular.editor.text.is_char_boundary(sel_a)
                && tabular.editor.text.is_char_boundary(sel_b);

            let mut handled = false;

            if let Some(close) = closer
                && has_selection
            {
                let inner = tabular.editor.text[sel_a..sel_b].to_string();
                let wrapped = format!("{}{}{}", quote_char, inner, close);
                tabular.editor.apply_single_replace(sel_a..sel_b, &wrapped);
                tabular.cursor_position = sel_a + wrapped.len();
                tabular.selection_start = tabular.cursor_position;
                tabular.selection_end = tabular.cursor_position;
                handled = true;
                request_scroll_to_cursor = true;
            } else if is_overtype {
                // Just move cursor forward
                tabular.cursor_position = safe_cursor + quote_char.len();
                tabular.selection_start = tabular.cursor_position;
                tabular.selection_end = tabular.cursor_position;
                handled = true;
                request_scroll_to_cursor = true;
                log::debug!("Overtyped '{}'", quote_char);
            } else if let Some(close) = closer
                && should_autoclose
            {
                let pair = format!("{}{}", quote_char, close);
                tabular
                    .editor
                    .apply_single_replace(safe_cursor..safe_cursor, &pair);
                // Move cursor between them
                tabular.cursor_position = safe_cursor + quote_char.len();
                tabular.selection_start = tabular.cursor_position;
                tabular.selection_end = tabular.cursor_position;
                handled = true;
                log::debug!("Auto-closed '{}'", quote_char);
            }

            if handled {
                // Sync egui state
                let id = editor_id;

                // FORCE UPDATE of egui TextEdit state immediately
                // We must update the internal state so TextEdit knows the cursor moved
                if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), id) {
                    let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(ci),
                        )));
                    state.store(ui.ctx(), id);
                } else {
                    // Fallback if state doesn't exist yet (first frame?)
                    let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                    crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
                }

                // Consume the text event so TextEdit doesn't insert another quote
                ui.ctx().input_mut(|ri| {
                    let mut consumed = false;
                    ri.events.retain(|e| {
                        if !consumed {
                            match e {
                                egui::Event::Text(t) if t == &quote_char => {
                                    consumed = true;
                                    return false;
                                }
                                _ => {}
                            }
                        }
                        true
                    });
                });

                // Mark modified
                if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                    tab.content = tabular.editor.text.clone();
                    tab.is_modified = true;
                } else {
                    tabular.editor.mark_text_modified();
                }

                ui.ctx().request_repaint();
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
    }

    // Pre-handle Delete/Backspace when a selection exists: remove the whole selection (not just one char)
    // This ensures expected behavior “press Delete removes all selected text”.
    // SKIP this handling if Custom View dialog is open OR if a cell is being edited to avoid consuming backspace events
    if !tabular.show_add_view_dialog && tabular.spreadsheet_state.editing_cell.is_none() {
        let id = editor_id;
        let mut do_delete_selection = false;
        let mut del_key_consumed = false;
        let mut has_selection = false;

        // Check for key presses first
        let (pressed_bs, pressed_del) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Backspace),
                i.key_pressed(egui::Key::Delete),
            )
        });

        if pressed_bs || pressed_del {
            // Method 1: Check egui state selection (char indices)
            if let Some(rng) =
                crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
                && rng.start != rng.end
            {
                has_selection = true;
                log::debug!(
                    "Selection detected via egui state: {} to {}",
                    rng.start,
                    rng.end
                );
            }

            // Method 2: Fallback to stored selection state (byte indices)
            if !has_selection && tabular.selection_start != tabular.selection_end {
                has_selection = true;
                log::debug!(
                    "Selection detected via stored state: {} to {}",
                    tabular.selection_start,
                    tabular.selection_end
                );
            }

            // Method 3: Check if there's selected text
            if !has_selection && !tabular.selected_text.is_empty() {
                has_selection = true;
                log::debug!(
                    "Selection detected via selected_text: '{}'",
                    tabular.selected_text
                );
            }

            // Only intercept and handle deletion if there's actually a selection
            // If no selection, let egui TextEdit handle normal Delete/Backspace behavior
            if has_selection {
                do_delete_selection = true;
                del_key_consumed = true;
                log::debug!(
                    "Will delete selection on {} key",
                    if pressed_del { "Delete" } else { "Backspace" }
                );

                // Remove the key event so TextEdit doesn't do additional mutation
                ui.ctx().input_mut(|ri| {
                    ri.events.retain(|e| {
                        !matches!(
                            e,
                            egui::Event::Key {
                                key: egui::Key::Backspace,
                                pressed: true,
                                ..
                            }
                        ) && !matches!(
                            e,
                            egui::Event::Key {
                                key: egui::Key::Delete,
                                pressed: true,
                                ..
                            }
                        )
                    });
                });
            } else {
                // No selection - let egui TextEdit handle normal Delete/Backspace
                log::debug!(
                    "No selection detected, letting TextEdit handle {} key normally",
                    if pressed_del { "Delete" } else { "Backspace" }
                );
                // Proactively request a repaint to avoid any visual lag/stale frame (outside locks)
                ui.ctx().request_repaint();
            }
        }

        if do_delete_selection {
            let mut handled_multi_delete = false;
            if tabular.multi_selection.len() > 1 {
                if tabular.multi_selection.has_expanded_ranges() {
                    log::debug!(
                        "[multi] Deleting {} expanded selections via {} key",
                        tabular.multi_selection.len(),
                        if del_key_consumed {
                            "Delete"
                        } else {
                            "Backspace"
                        }
                    );
                    tabular
                        .multi_selection
                        .apply_replace_selected(&mut tabular.editor.text, "");
                } else if pressed_del {
                    log::debug!(
                        "[multi] Forward delete across {} carets",
                        tabular.multi_selection.len()
                    );
                    tabular
                        .multi_selection
                        .apply_delete_forward(&mut tabular.editor.text);
                } else {
                    log::debug!(
                        "[multi] Backspace across {} carets",
                        tabular.multi_selection.len()
                    );
                    tabular
                        .multi_selection
                        .apply_backspace(&mut tabular.editor.text);
                }

                if let Some((start, caret)) = tabular.multi_selection.primary_range() {
                    tabular.selection_start = start;
                    tabular.selection_end = caret;
                    tabular.cursor_position = caret;
                    tabular.pending_cursor_set = Some(caret);
                } else {
                    let caret = tabular.cursor_position.min(tabular.editor.text.len());
                    tabular.selection_start = caret;
                    tabular.selection_end = caret;
                    tabular.cursor_position = caret;
                    tabular.pending_cursor_set = Some(caret);
                }
                tabular.selected_text.clear();
                tabular.selection_force_clear = true;
                let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
                ui.memory_mut(|m| m.request_focus(id));
                tabular.editor_focus_boost_frames = 10;
                request_scroll_to_cursor = true;
                if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                    let new_owned = tabular.editor.text.clone();
                    tabular.editor.set_text(new_owned.clone());
                    tab.content = new_owned;
                    tab.is_modified = true;
                } else {
                    tabular.editor.mark_text_modified();
                }
                editor_autocomplete::update_autocomplete(tabular);
                ui.ctx().request_repaint();
                handled_multi_delete = true;
                multi_edit_pre_applied = true;
            } else {
                let mut start_b = 0;
                let mut end_b = 0;

                // Try to get selection range from egui state first
                if let Some(rng) =
                    crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
                    && rng.start != rng.end
                {
                    start_b = to_byte_index(&tabular.editor.text, rng.start);
                    end_b = to_byte_index(&tabular.editor.text, rng.end);
                }

                // Fallback to stored selection
                if start_b == end_b {
                    start_b = tabular.selection_start;
                    end_b = tabular.selection_end;
                }

                if start_b < end_b && end_b <= tabular.editor.text.len() {
                    let selected_text = &tabular.editor.text[start_b..end_b];
                    log::debug!(
                        "Deleting selection from {} to {}: '{}'",
                        start_b,
                        end_b,
                        selected_text
                    );

                    tabular.editor.apply_single_replace(start_b..end_b, "");
                    tabular.cursor_position = start_b;
                    tabular.selection_start = start_b;
                    tabular.selection_end = start_b;
                    tabular.pending_cursor_set = Some(start_b);
                    tabular.selected_text.clear();
                    // Mark for hard selection clear enforcement next frame
                    tabular.selection_force_clear = true;

                    // Sync egui caret to collapsed at start
                    let ci = to_char_index(&tabular.editor.text, start_b);
                    crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);

                    // CRITICAL: Ensure editor maintains focus and cursor stays active for immediate typing
                    ui.memory_mut(|m| m.request_focus(id));
                    request_scroll_to_cursor = true;

                    // Set focus boost to keep editor focused for several frames
                    tabular.editor_focus_boost_frames = 10;

                    // Mark tab as modified
                    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                        tab.content = tabular.editor.text.clone();
                        tab.is_modified = true;
                    }

                    log::debug!(
                        "Selection deleted successfully, cursor now at {} with focus maintained",
                        start_b
                    );
                    // Log remaining text preview
                    {
                        let s = &tabular.editor.text;
                        let mut end = s.len();
                        for (count, (i, _)) in s.char_indices().enumerate() {
                            if count >= 200 {
                                end = i;
                                break;
                            }
                        }
                        let rem = if end < s.len() {
                            format!("{}… (len={})", s[..end].escape_debug(), s.len())
                        } else {
                            s.escape_debug().to_string()
                        };
                        log::debug!("Remaining text after selection delete: {}", rem);
                    }
                }
            }

            // If we consumed the key, request a repaint so UI reflects the change immediately
            if del_key_consumed && !handled_multi_delete {
                ui.ctx().request_repaint();
                // Double focus request to ensure it sticks
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
    }
    // Special guard: Backspace on completely empty text -> consume and do nothing (avoid odd widget churn)
    // SKIP this handling if Custom View dialog is open
    if !tabular.show_add_view_dialog {
        let id = editor_id;
        let bs_pressed = ui.input(|i| i.key_pressed(egui::Key::Backspace));
        if bs_pressed && tabular.editor.text.is_empty() {
            // Ensure there's no selection
            let selection_exists = if let Some(rng) =
                crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
            {
                rng.start != rng.end
            } else {
                tabular.selection_start != tabular.selection_end
            };
            if !selection_exists {
                // Consume the Backspace key event and request a repaint outside the lock
                let mut consumed_bs_empty = false;
                ui.ctx().input_mut(|ri| {
                    let mut kept = Vec::with_capacity(ri.events.len());
                    for ev in ri.events.drain(..) {
                        if !consumed_bs_empty
                            && let egui::Event::Key {
                                key: egui::Key::Backspace,
                                pressed: true,
                                ..
                            } = ev
                        {
                            consumed_bs_empty = true;
                            continue;
                        }
                        kept.push(ev);
                    }
                    ri.events = kept;
                });
                if consumed_bs_empty {
                    log::debug!("Consumed Backspace on empty text (no-op)");
                    ui.ctx().request_repaint();
                }
            }
        }
    }
    // Capture multi-cursor typing/deletion events before TextEdit consumes them
    // SKIP this when Custom View dialog is open
    if !tabular.show_add_view_dialog && tabular.multi_selection.len() > 1 {
        ui.ctx().input_mut(|ri| {
            let mut kept_multi = Vec::with_capacity(ri.events.len());
            for ev in ri.events.drain(..) {
                match ev {
                    egui::Event::Text(text) => {
                        log::debug!("[multi] queue text event '{}'", text.escape_debug());
                        intercepted_multi_texts.push(text);
                    }
                    egui::Event::Paste(text) => {
                        log::debug!("[multi] queue paste event len={}", text.len());
                        intercepted_multi_pastes.push(text);
                    }
                    egui::Event::Key {
                        key: egui::Key::Backspace,
                        pressed: true,
                        modifiers,
                        ..
                    } if !tabular.multi_selection.has_expanded_ranges()
                        && !modifiers.command
                        && !modifiers.ctrl
                        && !modifiers.alt =>
                    {
                        log::debug!("[multi] queue Backspace event");
                        intercept_multi_backspace = true;
                    }
                    egui::Event::Key {
                        key: egui::Key::Delete,
                        pressed: true,
                        modifiers,
                        ..
                    } if !tabular.multi_selection.has_expanded_ranges()
                        && !modifiers.command
                        && !modifiers.ctrl
                        && !modifiers.alt =>
                    {
                        log::debug!("[multi] queue Delete event");
                        intercept_multi_delete = true;
                    }
                    other => kept_multi.push(other),
                }
            }
            ri.events = kept_multi;
        });
    } else {
        intercepted_multi_texts.clear();
        intercepted_multi_pastes.clear();
        intercept_multi_backspace = false;
        intercept_multi_delete = false;
    }

    if copy_requested || cut_requested {
        let text_snapshot = tabular.editor.text.clone();
        let text_len = text_snapshot.len();
        let multi_mode = tabular.multi_selection.len() > 1;
        let mut collected_segments: Vec<String> = Vec::new();
        let mut collected_ranges: Vec<(usize, usize)> = Vec::new();
        let mut multi_cut_has_content = false;

        if multi_mode {
            for region in tabular.multi_selection.regions() {
                let raw_start = region.min().min(text_len);
                let raw_end = region.max().min(text_len);
                if let Some((start, end, segment)) =
                    slice_on_char_boundaries(&text_snapshot, raw_start, raw_end)
                {
                    if cut_requested && start < end {
                        multi_cut_has_content = true;
                    }
                    collected_ranges.push((start, end));
                    collected_segments.push(segment);
                } else {
                    collected_ranges.push((raw_start, raw_start));
                    collected_segments.push(String::new());
                }
            }
        } else {
            let raw_start = tabular.selection_start.min(text_len);
            let raw_end = tabular.selection_end.min(text_len);
            if raw_start < raw_end {
                if let Some((start, end, segment)) =
                    slice_on_char_boundaries(&text_snapshot, raw_start, raw_end)
                {
                    collected_ranges.push((start, end));
                    collected_segments.push(segment);
                }
            } else if !tabular.selected_text.is_empty() {
                collected_segments.push(tabular.selected_text.clone());
            }
        }

        if !collected_segments.is_empty() {
            let clipboard_payload = if collected_segments.len() == 1 {
                collected_segments[0].clone()
            } else {
                collected_segments.join("\n")
            };
            ui.ctx().copy_text(clipboard_payload);
        }

        if multi_mode {
            if collected_segments.is_empty() {
                tabular.clipboard_multi_segments = None;
            } else {
                tabular.clipboard_multi_segments = Some(collected_segments.clone());
            }
            if !cut_requested && collected_segments.len() == tabular.multi_selection.len() {
                tabular.clipboard_multi_regions = Some(tabular.multi_selection.regions().to_vec());
                tabular.clipboard_multi_version = Some(tabular.multi_selection.version());
            } else {
                tabular.clipboard_multi_regions = None;
                tabular.clipboard_multi_version = None;
            }
        } else {
            tabular.clipboard_multi_segments = None;
            tabular.clipboard_multi_regions = None;
            tabular.clipboard_multi_version = None;
        }

        let mut cut_performed = false;
        if cut_requested {
            if multi_mode && multi_cut_has_content {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, "");
                cut_performed = true;
                multi_edit_pre_applied = true;
            } else if !multi_mode && collected_ranges.len() == 1 {
                let (start, end) = collected_ranges[0];
                if end > start {
                    tabular.editor.apply_single_replace(start..end, "");
                    tabular.cursor_position = start;
                    tabular.selection_start = start;
                    tabular.selection_end = start;
                    tabular.selected_text.clear();
                    cut_performed = true;
                }
            }

            if cut_performed {
                tabular.editor.mark_text_modified();
                if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                    let new_owned = tabular.editor.text.clone();
                    tabular.editor.set_text(new_owned.clone());
                    tab.content = new_owned;
                    tab.is_modified = true;
                }

                let id = editor_id;
                if multi_mode {
                    if let Some((start, caret)) = tabular.multi_selection.primary_range() {
                        tabular.selection_start = start;
                        tabular.selection_end = caret;
                        tabular.cursor_position = caret;
                    } else {
                        let caret = tabular.cursor_position.min(tabular.editor.text.len());
                        tabular.selection_start = caret;
                        tabular.selection_end = caret;
                        tabular.cursor_position = caret;
                    }
                } else {
                    let caret = tabular.cursor_position.min(tabular.editor.text.len());
                    tabular.selection_start = caret;
                    tabular.selection_end = caret;
                }
                tabular.selected_text.clear();
                let caret_ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, caret_ci);
                tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);
                ui.memory_mut(|m| m.request_focus(id));
                ui.ctx().request_repaint();
            }
        }
    }
    // Apply queued multi-cursor edits immediately so TextEdit reflects the final state this frame
    if tabular.multi_selection.len() > 1
        && (!intercepted_multi_texts.is_empty()
            || !intercepted_multi_pastes.is_empty()
            || intercept_multi_backspace
            || intercept_multi_delete)
    {
        let mut multi_applied_in_frame = false;
        for text in intercepted_multi_texts.drain(..) {
            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, &text);
            } else {
                tabular
                    .multi_selection
                    .apply_insert_text(&mut tabular.editor.text, &text);
            }
            log::debug!(
                "[multi] applied text '{}' across {} carets",
                text.escape_debug(),
                tabular.multi_selection.len()
            );
            multi_applied_in_frame = true;
        }
        for text in intercepted_multi_pastes.drain(..) {
            let mut handled_segmented_paste = false;
            if tabular.multi_selection.len() > 1
                && let Some(segments) = tabular.clipboard_multi_segments.as_ref()
                && segments.len() == tabular.multi_selection.len()
            {
                let expected: Cow<'_, str> = if segments.len() == 1 {
                    Cow::Borrowed(segments[0].as_str())
                } else {
                    Cow::Owned(segments.join("\n"))
                };
                if expected.as_ref() == text {
                    let had_expanded = tabular.multi_selection.has_expanded_ranges();
                    if had_expanded {
                        tabular
                            .multi_selection
                            .apply_replace_segments(&mut tabular.editor.text, segments);
                    } else {
                        tabular
                            .multi_selection
                            .apply_insert_segments(&mut tabular.editor.text, segments);
                    }
                    log::debug!(
                        "[multi] applied segmented paste segments={} has_expanded={}",
                        segments.len(),
                        had_expanded
                    );
                    multi_applied_in_frame = true;
                    handled_segmented_paste = true;
                }
            }

            if handled_segmented_paste {
                continue;
            }

            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, &text);
            } else {
                tabular
                    .multi_selection
                    .apply_insert_text(&mut tabular.editor.text, &text);
            }
            log::debug!(
                "[multi] applied paste len={} across {} carets (uniform)",
                text.len(),
                tabular.multi_selection.len()
            );
            multi_applied_in_frame = true;
        }
        if intercept_multi_backspace {
            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, "");
            } else {
                tabular
                    .multi_selection
                    .apply_backspace(&mut tabular.editor.text);
            }
            multi_applied_in_frame = true;
        }
        if intercept_multi_delete {
            if tabular.multi_selection.has_expanded_ranges() {
                tabular
                    .multi_selection
                    .apply_replace_selected(&mut tabular.editor.text, "");
            } else {
                tabular
                    .multi_selection
                    .apply_delete_forward(&mut tabular.editor.text);
            }
            multi_applied_in_frame = true;
        }

        if multi_applied_in_frame {
            multi_edit_pre_applied = true;
            if let Some((start, caret)) = tabular.multi_selection.primary_range() {
                tabular.selection_start = start;
                tabular.selection_end = caret;
                tabular.cursor_position = caret;
            } else {
                let caret = tabular.cursor_position.min(tabular.editor.text.len());
                tabular.selection_start = caret;
                tabular.selection_end = caret;
                tabular.cursor_position = caret;
            }
            tabular.selected_text.clear();
            let id = editor_id;
            let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
            crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
            tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                let new_owned = tabular.editor.text.clone();
                tabular.editor.set_text(new_owned.clone());
                tab.content = new_owned;
                tab.is_modified = true;
            } else {
                tabular.editor.mark_text_modified();
            }
            editor_autocomplete::update_autocomplete(tabular);
            ui.ctx().request_repaint();
        }
    }
    // Forward Delete (no selection): delete the next grapheme to the right of the caret
    // On macOS laptops, this is typically triggered via Fn+Delete and should map to egui::Key::Delete
    {
        let id = editor_id;
        let del_pressed_no_sel = ui.input(|i| i.key_pressed(egui::Key::Delete));
        if del_pressed_no_sel {
            // Determine if there's an active selection via egui state first, otherwise via stored state
            let mut has_selection = false;
            if let Some(rng) =
                crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
            {
                has_selection = rng.start != rng.end;
            } else if tabular.selection_start != tabular.selection_end {
                has_selection = true;
            }
            if !has_selection {
                // No selection: perform forward-delete of the next grapheme cluster
                let pos_b = tabular.cursor_position.min(tabular.editor.text.len());
                if pos_b < tabular.editor.text.len() {
                    use unicode_segmentation::UnicodeSegmentation;
                    let tail = &tabular.editor.text[pos_b..];
                    if let Some((_, first_gr)) = tail.grapheme_indices(true).next() {
                        let end_b = pos_b + first_gr.len();
                        let deleted_dbg = &tabular.editor.text[pos_b..end_b];
                        log::debug!(
                            "Forward Delete (no selection): removing '{}' at [{}..{}]",
                            deleted_dbg.escape_debug(),
                            pos_b,
                            end_b
                        );
                        tabular.editor.apply_single_replace(pos_b..end_b, "");
                        // Caret stays at pos_b
                        tabular.cursor_position = pos_b;
                        tabular.selection_start = pos_b;
                        tabular.selection_end = pos_b;
                        tabular.selected_text.clear();

                        // Sync egui caret to collapsed at pos_b (convert byte -> char)
                        let ci = {
                            let s = &tabular.editor.text;
                            let b = pos_b.min(s.len());
                            s[..b].chars().count()
                        };
                        crate::editor_state_adapter::EditorStateAdapter::set_single(
                            ui.ctx(),
                            id,
                            ci,
                        );

                        // Keep focus and mark modified
                        ui.memory_mut(|m| m.request_focus(id));
                        tabular.editor_focus_boost_frames = 6;
                        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                            tab.content = tabular.editor.text.clone();
                            tab.is_modified = true;
                        } else {
                            tabular.editor.mark_text_modified();
                        }

                        // Consume the Delete key event so TextEdit doesn't also process it
                        let mut consumed_delete_event = false;
                        ui.ctx().input_mut(|ri| {
                            let before = ri.events.len();
                            let mut kept = Vec::with_capacity(before);
                            for ev in ri.events.drain(..) {
                                if !consumed_delete_event
                                    && let egui::Event::Key {
                                        key: egui::Key::Delete,
                                        pressed: true,
                                        ..
                                    } = ev
                                {
                                    consumed_delete_event = true;
                                    continue;
                                }
                                kept.push(ev);
                            }
                            ri.events = kept;
                        });
                        if consumed_delete_event {
                            ui.ctx().request_repaint();
                        }
                        // Log remaining text preview
                        {
                            let s = &tabular.editor.text;
                            let mut end = s.len();
                            for (count, (i, _)) in s.char_indices().enumerate() {
                                if count >= 200 {
                                    end = i;
                                    break;
                                }
                            }
                            let rem = if end < s.len() {
                                format!("{}… (len={})", s[..end].escape_debug(), s.len())
                            } else {
                                s.escape_debug().to_string()
                            };
                            log::debug!("Remaining text after forward delete: {}", rem);
                        }
                    }
                } else if pos_b == tabular.editor.text.len() && pos_b > 0 {
                    // At end-of-text: treat Delete as Backspace (delete previous grapheme to the left)
                    use unicode_segmentation::UnicodeSegmentation;
                    let head = &tabular.editor.text[..pos_b];
                    // Find previous grapheme boundary by scanning the last grapheme in head
                    if let Some((start_off, prev_gr)) = head.grapheme_indices(true).next_back() {
                        let start_b = start_off;
                        let end_b = pos_b;
                        log::debug!(
                            "Delete at end -> backspace: removing '{}' at [{}..{}]",
                            prev_gr.escape_debug(),
                            start_b,
                            end_b
                        );
                        tabular.editor.apply_single_replace(start_b..end_b, "");
                        // Move caret left to start_b
                        tabular.cursor_position = start_b;
                        tabular.selection_start = start_b;
                        tabular.selection_end = start_b;
                        tabular.selected_text.clear();

                        // Sync egui caret to start_b
                        let ci = {
                            let s = &tabular.editor.text;
                            let b = start_b.min(s.len());
                            s[..b].chars().count()
                        };
                        crate::editor_state_adapter::EditorStateAdapter::set_single(
                            ui.ctx(),
                            id,
                            ci,
                        );
                        ui.memory_mut(|m| m.request_focus(id));
                        tabular.editor_focus_boost_frames = 6;
                        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                            tab.content = tabular.editor.text.clone();
                            tab.is_modified = true;
                        } else {
                            tabular.editor.mark_text_modified();
                        }
                        // Consume the Delete event
                        let mut consumed_delete_event = false;
                        ui.ctx().input_mut(|ri| {
                            let mut kept = Vec::with_capacity(ri.events.len());
                            for ev in ri.events.drain(..) {
                                if !consumed_delete_event
                                    && let egui::Event::Key {
                                        key: egui::Key::Delete,
                                        pressed: true,
                                        ..
                                    } = ev
                                {
                                    consumed_delete_event = true;
                                    continue;
                                }
                                kept.push(ev);
                            }
                            ri.events = kept;
                        });
                        if consumed_delete_event {
                            ui.ctx().request_repaint();
                        }
                        // Log remaining text preview
                        {
                            let s = &tabular.editor.text;
                            let mut end = s.len();
                            for (count, (i, _)) in s.char_indices().enumerate() {
                                if count >= 200 {
                                    end = i;
                                    break;
                                }
                            }
                            let rem = if end < s.len() {
                                format!("{}… (len={})", s[..end].escape_debug(), s.len())
                            } else {
                                s.escape_debug().to_string()
                            };
                            log::debug!("Remaining text after delete-at-end/backspace: {}", rem);
                        }
                    }
                }
            }
        }
    }
    // Note: Removed the confusing "Backspace at start -> forward delete" behavior
    // Now Backspace at start of text does nothing (standard behavior)
    // If users want to delete forward, they should use the Delete key (Fn+Delete on Mac)

    // [DISABLED] Special-case: Backspace at start-of-text with no selection -> perform forward delete of next grapheme
    // This entire block has been commented out because it was confusing - backspace at start should do nothing
    /*
    {
        let id = editor_id;
        let bs_pressed = ui.input(|i| i.key_pressed(egui::Key::Backspace));
        if bs_pressed {
            // Determine selection
            let mut has_selection = false;
            let mut caret_b = tabular.cursor_position.min(tabular.editor.text.len());
            if let Some(rng) = crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id) {
                has_selection = rng.start != rng.end;
                // Prefer caret from egui state if available
                let to_b = |s: &str, ci: usize| -> usize {
                    match s.char_indices().nth(ci) { Some((b,_)) => b, None => s.len() }
                };
                caret_b = to_b(&tabular.editor.text, rng.primary).min(tabular.editor.text.len());
            } else if tabular.selection_start != tabular.selection_end {
                has_selection = true;
            }
            // The confusing forward delete behavior was here
        }
    }
    */

    // Helper: find line start and end byte indices for a given cursor
    let line_bounds = |s: &str, pos: usize| -> (usize, usize, usize) {
        let bytes = s.as_bytes();
        let mut start = pos.min(bytes.len());
        while start > 0 && bytes[start - 1] != b'\n' {
            start -= 1;
        }
        let mut end = pos.min(bytes.len());
        while end < bytes.len() && bytes[end] != b'\n' {
            end += 1;
        }
        // compute line number (slow but fine for pre-op)
        let mut ln = 0usize;
        let mut idx = 0usize;
        while idx < start {
            if bytes[idx] == b'\n' {
                ln += 1;
            }
            idx += 1;
        }
        (start, end, ln)
    };
    // Consume relevant events and set flags
    ui.ctx().input_mut(|ri| {
        let mut kept = Vec::with_capacity(ri.events.len());
        for ev in ri.events.drain(..) {
            match ev {
                // Option+Left/Right (macOS) atau Ctrl+Left/Right = per kata, untuk semua
                // caret. TextEdit hanya mengenal satu caret.
                egui::Event::Key {
                    key: egui::Key::ArrowLeft,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && (modifiers.alt || modifiers.ctrl)
                    && !modifiers.mac_cmd =>
                {
                    if modifiers.shift {
                        multi_word_left_extend = true;
                    } else {
                        multi_word_left = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::ArrowRight,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && (modifiers.alt || modifiers.ctrl)
                    && !modifiers.mac_cmd =>
                {
                    if modifiers.shift {
                        multi_word_right_extend = true;
                    } else {
                        multi_word_right = true;
                    }
                }
                // macOS: Cmd+Left/Right = awal/akhir baris. Dengan multi-caret harus
                // diterapkan ke semua caret; bila diteruskan ke TextEdit, hanya caret
                // pertama yang bergerak/terseleksi.
                egui::Event::Key {
                    key: egui::Key::ArrowLeft,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && modifiers.mac_cmd
                    && !modifiers.alt
                    && !modifiers.ctrl =>
                {
                    if modifiers.shift {
                        multi_nav_home_extend = true;
                    } else {
                        multi_nav_home = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::ArrowRight,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && modifiers.mac_cmd
                    && !modifiers.alt
                    && !modifiers.ctrl =>
                {
                    if modifiers.shift {
                        multi_nav_end_extend = true;
                    } else {
                        multi_nav_end = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::ArrowLeft,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        multi_extend_left = true;
                    } else {
                        multi_nav_left = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::ArrowRight,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        multi_extend_right = true;
                    } else {
                        multi_nav_right = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::ArrowUp,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.alt && !modifiers.shift => {
                    move_line_up = true;
                }
                egui::Event::Key {
                    key: egui::Key::ArrowDown,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.alt && !modifiers.shift => {
                    move_line_down = true;
                }
                egui::Event::Key {
                    key: egui::Key::ArrowUp,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        multi_extend_up = true;
                    } else {
                        multi_nav_up = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::ArrowDown,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        multi_extend_down = true;
                    } else {
                        multi_nav_down = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::Home,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        multi_nav_home_extend = true;
                    } else {
                        multi_nav_home = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::Home,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() <= 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        single_nav_home_extend = true;
                    } else {
                        single_nav_home = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::End,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() > 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        multi_nav_end_extend = true;
                    } else {
                        multi_nav_end = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::End,
                    pressed: true,
                    modifiers,
                    ..
                } if tabular.multi_selection.len() <= 1
                    && !modifiers.alt
                    && !modifiers.ctrl
                    && !modifiers.command =>
                {
                    if modifiers.shift {
                        single_nav_end_extend = true;
                    } else {
                        single_nav_end = true;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::ArrowUp,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.alt && modifiers.shift => {
                    dup_line_up = true;
                }
                egui::Event::Key {
                    key: egui::Key::ArrowDown,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.alt && modifiers.shift => {
                    dup_line_down = true;
                }
                other => kept.push(other),
            }
        }
        ri.events = kept;
    });
    // Apply word navigation immediately by updating egui TextEditState before widget is built

    if single_nav_home || single_nav_end || single_nav_home_extend || single_nav_end_extend {
        let id = editor_id;
        let text = &tabular.editor.text;
        let len = text.len();
        let range_opt = crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id);
        let (start_char, end_char, primary_char) = if let Some(r) = range_opt {
            (r.start, r.end, r.primary)
        } else {
            let caret_b = tabular.cursor_position.min(len);
            let caret_ci = to_char_index(text, caret_b);
            (caret_ci, caret_ci, caret_ci)
        };
        let caret_b = to_byte_index(text, primary_char);
        let anchor_char = if start_char == end_char || primary_char == end_char {
            start_char
        } else {
            end_char
        };
        let anchor_b = to_byte_index(text, anchor_char).min(len);
        let (line_start, line_end, _) = line_bounds(text, caret_b);
        let target_b = if single_nav_home || single_nav_home_extend {
            line_start
        } else {
            line_end
        };
        let (new_anchor_b, new_head_b) = if single_nav_home_extend || single_nav_end_extend {
            (anchor_b, target_b.min(len))
        } else {
            let clamped = target_b.min(len);
            (clamped, clamped)
        };
        let new_anchor_b = new_anchor_b.min(len);
        let new_head_b = new_head_b.min(len);
        tabular.cursor_position = new_head_b;
        tabular.selection_start = new_anchor_b.min(new_head_b);
        tabular.selection_end = new_anchor_b.max(new_head_b);
        if tabular.selection_start < tabular.selection_end && tabular.selection_end <= text.len() {
            tabular.selected_text =
                text[tabular.selection_start..tabular.selection_end].to_string();
        } else {
            tabular.selected_text.clear();
        }
        tabular.multi_selection.clear();
        tabular.selection_force_clear = false;
        tabular.pending_cursor_set = None;

        let anchor_ci = to_char_index(text, new_anchor_b);
        let head_ci = to_char_index(text, new_head_b);
        if single_nav_home_extend || single_nav_end_extend {
            crate::editor_state_adapter::EditorStateAdapter::set_selection(
                ui.ctx(),
                id,
                anchor_ci.min(head_ci),
                anchor_ci.max(head_ci),
                head_ci,
            );
        } else {
            crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, head_ci);
        }
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
        tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);
        request_scroll_to_cursor = true;
    }
    if multi_nav_left
        || multi_nav_right
        || multi_nav_up
        || multi_nav_down
        || multi_nav_home
        || multi_nav_end
        || multi_nav_home_extend
        || multi_nav_end_extend
        || multi_word_left
        || multi_word_right
        || multi_word_left_extend
        || multi_word_right_extend
        || multi_extend_left
        || multi_extend_right
        || multi_extend_up
        || multi_extend_down
    {
        let id = editor_id;
        if multi_nav_left {
            tabular.multi_selection.move_left(&tabular.editor.text);
        } else if multi_nav_right {
            tabular.multi_selection.move_right(&tabular.editor.text);
        } else if multi_nav_up {
            tabular.multi_selection.move_up(&tabular.editor.text);
        } else if multi_nav_down {
            tabular.multi_selection.move_down(&tabular.editor.text);
        } else if multi_word_left {
            tabular.multi_selection.move_word_left(&tabular.editor.text);
        } else if multi_word_right {
            tabular
                .multi_selection
                .move_word_right(&tabular.editor.text);
        } else if multi_word_left_extend {
            tabular
                .multi_selection
                .extend_word_left(&tabular.editor.text);
        } else if multi_word_right_extend {
            tabular
                .multi_selection
                .extend_word_right(&tabular.editor.text);
        } else if multi_extend_left {
            tabular.multi_selection.extend_left(&tabular.editor.text);
        } else if multi_extend_right {
            tabular.multi_selection.extend_right(&tabular.editor.text);
        } else if multi_extend_up {
            tabular.multi_selection.extend_up(&tabular.editor.text);
        } else if multi_extend_down {
            tabular.multi_selection.extend_down(&tabular.editor.text);
        } else if multi_nav_home_extend {
            tabular
                .multi_selection
                .extend_line_start(&tabular.editor.text);
        } else if multi_nav_end_extend {
            tabular
                .multi_selection
                .extend_line_end(&tabular.editor.text);
        } else if multi_nav_home {
            tabular
                .multi_selection
                .move_line_start(&tabular.editor.text);
        } else if multi_nav_end {
            tabular.multi_selection.move_line_end(&tabular.editor.text);
        }
        let len = tabular.editor.text.len();
        if let Some(region) = tabular.multi_selection.regions().first() {
            let head_b = region.head.min(len);
            let anchor_b = region.anchor.min(len);
            let to_char_index = |s: &str, byte_idx: usize| -> usize {
                let clamp = byte_idx.min(s.len());
                s[..clamp].chars().count()
            };
            crate::editor_state_adapter::EditorStateAdapter::set_single(
                ui.ctx(),
                id,
                to_char_index(&tabular.editor.text, head_b),
            );
            tabular.selection_start = anchor_b.min(head_b);
            tabular.selection_end = anchor_b.max(head_b);
            tabular.cursor_position = head_b;
            if tabular.selection_start < tabular.selection_end
                && tabular.selection_end <= tabular.editor.text.len()
            {
                tabular.selected_text =
                    tabular.editor.text[tabular.selection_start..tabular.selection_end].to_string();
            } else {
                tabular.selected_text.clear();
            }
            // Semua region melebur jadi satu seleksi: serahkan kembali ke TextEdit.
            if tabular.multi_selection.len() == 1 && anchor_b != head_b {
                crate::editor_state_adapter::EditorStateAdapter::set_selection(
                    ui.ctx(),
                    id,
                    to_char_index(&tabular.editor.text, anchor_b.min(head_b)),
                    to_char_index(&tabular.editor.text, anchor_b.max(head_b)),
                    to_char_index(&tabular.editor.text, head_b),
                );
                tabular.multi_selection.clear();
            }
        }
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
        request_scroll_to_cursor = true;
    }
    // Apply move/duplicate line operations pre-TextEdit (so content shows updated this frame)
    if move_line_up || move_line_down || dup_line_up || dup_line_down {
        let id = editor_id;
        let text = &mut tabular.editor.text;
        let len = text.len();
        let rng = crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id);
        let (sel_start, sel_end) = if let Some(r) = rng {
            (r.start, r.end)
        } else {
            (
                tabular.selection_start.min(len),
                tabular.selection_end.min(len),
            )
        };
        // Expand to whole lines
        let (line_start, _, _) = line_bounds(text, sel_start);
        let (_, mut line_end, _) = line_bounds(text, sel_end.max(sel_start));
        if line_end < len {
            line_end += 1; /* include trailing \n of last line if present */
        }
        // Extract block
        let block = text.get(line_start..line_end).unwrap_or("").to_string();
        // Locate neighbor line bounds
        if move_line_up || dup_line_up {
            if line_start == 0 {
                // Top-most; duplicate above still allowed
                if dup_line_up {
                    tabular
                        .editor
                        .apply_single_replace(line_start..line_start, &block);
                    let new_start = line_start;
                    let new_end = line_end + block.len();
                    let s_ci = to_char_index(&tabular.editor.text, new_start);
                    let e_ci = to_char_index(&tabular.editor.text, new_end);
                    crate::editor_state_adapter::EditorStateAdapter::set_selection(
                        ui.ctx(),
                        id,
                        s_ci,
                        e_ci,
                        e_ci,
                    );
                    tabular.selection_start = new_start;
                    tabular.selection_end = new_end;
                    tabular.cursor_position = new_end;
                }
            } else {
                // Find previous line start
                let prev_start = {
                    let bytes = text.as_bytes();
                    let mut s = line_start - 1; // currently at '\n' or char before current line
                    while s > 0 && bytes[s - 1] != b'\n' {
                        s -= 1;
                    }
                    s
                };
                if move_line_up {
                    // Remove block and insert before previous line
                    // First remove
                    let removed = block.clone();
                    tabular
                        .editor
                        .apply_single_replace(line_start..line_end, "");
                    // Adjust indices after removal
                    let insert_at = prev_start;
                    tabular
                        .editor
                        .apply_single_replace(insert_at..insert_at, &removed);
                    let new_start = insert_at;
                    let new_end = insert_at + removed.len();
                    let s_ci = to_char_index(&tabular.editor.text, new_start);
                    let e_ci = to_char_index(&tabular.editor.text, new_end);
                    crate::editor_state_adapter::EditorStateAdapter::set_selection(
                        ui.ctx(),
                        id,
                        s_ci,
                        e_ci,
                        e_ci,
                    );
                    tabular.selection_start = new_start;
                    tabular.selection_end = new_end;
                    tabular.cursor_position = new_end;
                } else if dup_line_up {
                    let insert_at = prev_start;
                    tabular
                        .editor
                        .apply_single_replace(insert_at..insert_at, &block);
                    let new_start = insert_at;
                    let new_end = insert_at + block.len();
                    let s_ci = to_char_index(&tabular.editor.text, new_start);
                    let e_ci = to_char_index(&tabular.editor.text, new_end);
                    crate::editor_state_adapter::EditorStateAdapter::set_selection(
                        ui.ctx(),
                        id,
                        s_ci,
                        e_ci,
                        e_ci,
                    );
                    tabular.selection_start = new_start;
                    tabular.selection_end = new_end;
                    tabular.cursor_position = new_end;
                }
            }
        } else if move_line_down || dup_line_down {
            // Find next line end start position
            let insert_after = line_end.min(text.len());
            if move_line_down {
                // Remove block, then insert after next line
                let removed = block.clone();
                tabular
                    .editor
                    .apply_single_replace(line_start..line_end, "");
                // After removal, the insertion point shifts left by removed.len()
                let mut after_next = insert_after - removed.len();
                // Move past the next line (find its end)
                let bytes2 = tabular.editor.text.as_bytes();
                let mut s = after_next;
                while s < bytes2.len() && bytes2[s] != b'\n' {
                    s += 1;
                }
                if s < bytes2.len() {
                    s += 1;
                }
                after_next = s;
                tabular
                    .editor
                    .apply_single_replace(after_next..after_next, &removed);
                let new_start = after_next;
                let new_end = after_next + block.len();
                let s_ci = to_char_index(&tabular.editor.text, new_start);
                let e_ci = to_char_index(&tabular.editor.text, new_end);
                crate::editor_state_adapter::EditorStateAdapter::set_selection(
                    ui.ctx(),
                    id,
                    s_ci,
                    e_ci,
                    e_ci,
                );
                tabular.selection_start = new_start;
                tabular.selection_end = new_end;
                tabular.cursor_position = new_end;
            } else if dup_line_down {
                tabular
                    .editor
                    .apply_single_replace(insert_after..insert_after, &block);
                let new_start = insert_after;
                let new_end = insert_after + block.len();
                let s_ci = to_char_index(&tabular.editor.text, new_start);
                let e_ci = to_char_index(&tabular.editor.text, new_end);
                crate::editor_state_adapter::EditorStateAdapter::set_selection(
                    ui.ctx(),
                    id,
                    s_ci,
                    e_ci,
                    e_ci,
                );
                tabular.selection_start = new_start;
                tabular.selection_end = new_end;
                tabular.cursor_position = new_end;
            }
        }
        ui.memory_mut(|m| m.request_focus(id));
        request_scroll_to_cursor = true;
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            tab.content = tabular.editor.text.clone();
            tab.is_modified = true;
        }
    }
    if raw_tab {
        tab_pressed_pre = true;
        log::debug!("Raw Tab event captured before editor render");
    }
    let accept_via_tab_pre = tab_pressed_pre && editor_autocomplete::should_accept_on_tab(tabular);
    // Only accept via Enter if popup shown AND acceptance criteria met
    // Only intercept Enter for autocomplete when popup is visible AND there are suggestions
    let accept_via_enter_pre = enter_pressed_pre
        && tabular.show_autocomplete
        && !tabular.autocomplete_suggestions.is_empty();
    if accept_via_tab_pre || accept_via_enter_pre {
        // Remove Tab/Enter pressed events so TextEdit tidak menyisipkan tab/newline
        ui.ctx().input_mut(|ri| {
            let before = ri.events.len();
            ri.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::Tab,
                        pressed: true,
                        ..
                    }
                ) && !matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        ..
                    }
                )
            });
            let removed = before - ri.events.len();
            if removed > 0 {
                log::debug!(
                    "Removed {} key event(s) (Tab/Enter) before autocomplete accept",
                    removed
                );
            }
        });
        // Mark acceptance to be applied after TextEdit render
        defer_accept_autocomplete = true;
    }

    // ----- Build widget after mutations -----
    // Re-enable syntax highlighting with cache
    let lang = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.file_path.as_ref())
        .map(|p| crate::syntax_ts::detect_language_from_name(p))
        .unwrap_or(crate::syntax_ts::LanguageKind::Sql);
    let dark = matches!(
        tabular.advanced_editor.theme,
        models::structs::EditorColorTheme::GithubDark | models::structs::EditorColorTheme::Gruvbox
    );

    // Simple layouter with cached highlighting; honor Word Wrap by adjusting max_width
    let word_wrap = tabular.advanced_editor.word_wrap;
    let metrics =
        crate::window_egui::device_profile::DeviceUiMetrics::compute(ui.ctx(), tabular.ui_mode);
    let effective_font_size = if metrics.is_touch && tabular.advanced_editor.font_size <= 14.0 {
        metrics.font_monospace_size.max(16.0)
    } else {
        tabular.advanced_editor.font_size
    };
    let editor_font = egui::FontId::monospace(effective_font_size);
    // Lipatan: region dihitung ulang hanya bila teks berubah (revisi buffer +
    // sidik jari O(1)), bukan hash seluruh teks tiap frame.
    let fold_hash_comment = tabular
        .current_connection_id
        .and_then(|id| tabular.connections.iter().find(|c| c.id == Some(id)))
        .is_some_and(|c| matches!(c.connection_type, models::enums::DatabaseType::MySQL));
    tabular.editor_folds.refresh(
        &tabular.editor.text,
        tabular.editor.revision,
        fold_hash_comment,
    );
    // Kosong tanpa kerja bila tidak ada lipatan.
    let hidden_bytes = tabular.editor_folds.hidden_bytes(&tabular.editor.text);
    // Sidik jari teks awal frame; hanya dihitung bila ada yang dilipat.
    let fold_text_stamp = (!hidden_bytes.is_empty()).then(|| {
        (
            tabular.editor.text.len(),
            crate::editor_folding::text_fingerprint(&tabular.editor.text),
        )
    });
    // Capture a mutable handle to the highlight cache for this frame to avoid recomputing
    let cache = &mut tabular.highlight_cache;
    let mut layouter = move |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
        let mut job = cache.get_or_highlight(text.as_str(), lang, dark);
        crate::syntax_ts::apply_font(&mut job, &editor_font);
        // Rentang tersembunyi dihitung dari teks awal frame; bila teks
        // berubah di frame ini, lipatan diterapkan lagi di frame berikutnya.
        // `collapse_job` juga membuang rentang yang tidak di batas karakter.
        if let Some((len, fingerprint)) = fold_text_stamp
            && text.as_str().len() == len
            && crate::editor_folding::text_fingerprint(text.as_str()) == fingerprint
        {
            window_egui::editor_folds_ui::collapse_job(&mut job, &hidden_bytes);
        }
        job.wrap.max_width = if word_wrap { wrap_width } else { f32::INFINITY };
        ui.fonts_mut(|f| f.layout_job(job))
    };

    // Pre-compute line count — O(1) via cached line_starts, not O(n) text scan
    let pre_line_count = if tabular.advanced_editor.show_line_numbers {
        tabular.editor.line_count().max(1)
    } else {
        0
    };
    // Pre-calc total_lines (used later for dynamic height) — O(1)
    let total_lines_for_layout = tabular.editor.line_count().max(1);
    // Record text length before TextEdit renders (O(1)) — used in response.changed() to detect insertions
    let pre_text_len = tabular.editor.text.len();

    // Calculate gutter width and editor rect
    let gutter_width = if tabular.advanced_editor.show_line_numbers {
        let digits = (pre_line_count as f32).log10().floor() as usize + 1;
        // Base gutter on configured editor font size for consistent alignment
        (digits as f32) * (effective_font_size * 0.6)
            + 20.0
            + window_egui::editor_folds_ui::FOLD_COLUMN
            + window_egui::editor_folds_ui::BOOKMARK_COLUMN
    } else {
        0.0
    };

    let avail_rect = ui.available_rect_before_wrap();
    let line_height = ui.text_style_height(&egui::TextStyle::Monospace).max(1.0);
    // Anticipate an extra line when Enter is pressed this frame so the new line is visible immediately
    let total_lines = total_lines_for_layout + if enter_pressed_pre { 1 } else { 0 };
    // Tinggi minimal mengikuti rows (tinggi viewport awal), tinggi maksimal mengikuti jumlah baris.
    // Tambahkan padding extra 3 * line_height agar baris terakhir tidak "nempel" pada panel bawah / handle.
    let min_height = line_height * rows as f32;
    let needed_height = line_height * total_lines as f32 + line_height * 3.0;
    let desired_height = needed_height.max(min_height);
    // Editor rect (tanpa gutter) – biarkan lebar penuh.
    let mut editor_rect = egui::Rect::from_min_size(
        avail_rect.min,
        egui::vec2(avail_rect.width(), desired_height),
    );

    if gutter_width > 0.0 {
        let gutter_rect = egui::Rect::from_min_max(
            editor_rect.min,
            egui::pos2(editor_rect.min.x + gutter_width, editor_rect.max.y),
        );
        editor_rect.min.x += gutter_width;
        ui.data_mut(|d| d.insert_temp::<egui::Rect>(egui::Id::new("gutter_rect"), gutter_rect));
    }

    // Salinan teks sebelum edit, hanya bila ada bookmark/lipatan yang perlu
    // digeser DAN frame ini membawa input yang bisa mengubah teks. Frame diam
    // (hover, repaint, scroll) tidak menyalin seluruh teks.
    let marks_pre_text = ((!tabular.editor_bookmarks.is_empty()
        || !tabular.editor_folds.folded.is_empty())
        && ui.input(|i| i.events.iter().any(input_may_edit_text)))
    .then(|| tabular.editor.text.clone());

    // Build TextEdit widget directly and capture full output (galley, clip rect, etc.)
    // NOTE: Removed .code_editor() as it may interfere with cursor rendering
    let text_edit = egui::TextEdit::multiline(&mut tabular.editor.text)
        .font(egui::FontId::monospace(effective_font_size))
        .desired_rows(rows)
        .desired_width(f32::INFINITY)
        .cursor_at_end(false) // Allow cursor to be positioned anywhere
        .frame(egui::Frame::NONE)
        .id(editor_id)
        .layouter(&mut layouter);

    let egui::InnerResponse {
        inner: text_output, ..
    } = ui.scope_builder(egui::UiBuilder::new().max_rect(editor_rect), |ui| {
        text_edit.show(ui)
    });
    let egui::text_edit::TextEditOutput {
        response,
        galley,
        galley_pos,
        text_clip_rect,
        cursor_range,
        ..
    } = text_output;

    // Fix: Check response immediately after widget interaction
    if response.gained_focus() && tabular.spreadsheet_state.editing_cell.is_some() {
        log::debug!("⎋ Editor gained focus (click) while cell editing -> Cancelling cell edit");
        tabular.spreadsheet_finish_cell_edit(false);
    }

    let cursor_range_after = cursor_range;

    // Edit di TextEdit menggeser bookmark dan baris awal lipatan.
    if let Some(old) = marks_pre_text
        && response.changed()
        && old != tabular.editor.text
    {
        crate::editor_bookmarks::shift_for_text_change(
            &mut tabular.editor_bookmarks,
            &old,
            &tabular.editor.text,
        );
        crate::editor_bookmarks::shift_for_text_change(
            &mut tabular.editor_folds.folded,
            &old,
            &tabular.editor.text,
        );
    }
    // Teks yang diganti di luar editor (format, buka file, AI) bisa lebih
    // pendek: buang bookmark di luar teks.
    let line_total = tabular.editor.line_count().max(1);
    tabular.editor_bookmarks.retain(|l| *l < line_total);

    // `sql_semantic_snapshot` dulu disalin dari parser tree-sitter di setiap
    // frame, tetapi tidak ada yang membacanya; parse per ketikan itu sudah
    // dihapus dari jalur highlight (lihat `syntax_ts::highlight_text`).
    let did_double_click = response.double_clicked();

    // CRITICAL: Ensure focus and cursor visibility on interaction
    if response.clicked() || response.gained_focus() {
        response.request_focus();
        tabular.editor_focus_boost_frames = 10;
        ui.ctx().request_repaint();
    }

    // Cmd+Click / Ctrl+Click Go to DDL / Declaration
    if response.clicked()
        && ui.input(|i| i.modifiers.command || i.modifiers.ctrl || i.modifiers.mac_cmd)
    {
        jump_to_definition_at_cursor(tabular);
    }

    // Right-click Context Menu on SQL Editor
    response.context_menu(|ui| {
        // Quick fix untuk diagnostik di kursor.
        let pos = tabular.cursor_position;
        let fixes: Vec<(crate::query_tools::LintMessage, String)> = tabular
            .diagnostics
            .items
            .iter()
            .filter(|m| m.span.as_ref().is_some_and(|r| r.start <= pos && pos <= r.end))
            .flat_map(|m| m.suggestions.iter().take(3).map(move |s| (m.clone(), s.clone())))
            .collect();
        if !fixes.is_empty() {
            for (item, suggestion) in fixes {
                let label = match item.code {
                    Some(c) => format!("Quick fix: {}", c.fix_label(&suggestion)),
                    None if suggestion.is_empty() => "Quick fix: remove".to_string(),
                    None => format!("Quick fix: use {suggestion}"),
                };
                if ui
                    .button(format!("{} {label}", egui_icons::icons::ICON_LIGHTBULB.codepoint))
                    .clicked()
                {
                    window_egui::diagnostics_jobs::apply_quick_fix(tabular, &item, &suggestion);
                    ui.close();
                }
            }
            ui.separator();
        }
        if ui
            .button(format!("{} Go to DDL / Structure ({})", egui_icons::icons::ICON_SEARCH.codepoint, tabular.keymap.label(crate::keymap::Action::GoToDefinition)))
            .clicked()
        {
            jump_to_definition_at_cursor(tabular);
            ui.close();
        }
        ui.separator();
        if ui.button(format!("{} Execute Statement ({})", egui_icons::icons::ICON_BOLT.codepoint, tabular.keymap.label(crate::keymap::Action::RunQuery))).clicked() {
            execute_selected_command(tabular);
            ui.close();
        }
        if ui.button(format!("{} Format SQL ({})", egui_icons::icons::ICON_FORMAT_ALIGN_LEFT.codepoint, tabular.keymap.label(crate::keymap::Action::FormatSql))).clicked() {
            reformat_current_sql(tabular, ui);
            ui.close();
        }
        // Diagram alur query + saran optimasi AI di panel kanan.
        let is_sql = tabular
            .query_tabs
            .get(tabular.active_tab_index)
            .is_none_or(crate::gui_glue::ai::is_sql_tab);
        if is_sql {
            ui.separator();
            let label = format!(
                "{}  Show Query Diagram",
                String::from(egui_icons::icons::ICON_ACCOUNT_TREE)
            );
            if ui
                .button(label)
                .on_hover_text(
                    "Explain the selected statement (or the one at the cursor) as an animated diagram, with AI suggestions to make it faster",
                )
                .clicked()
            {
                crate::window_egui::query_insight::open_query_insight(tabular);
                ui.close();
            }
            let label = format!(
                "{}  Review with AI",
                String::from(egui_icons::icons::ICON_RATE_REVIEW)
            );
            if ui
                .button(label)
                .on_hover_text(
                    "Send the selected SQL (or the statement at the cursor) to the AI Assistant for a correctness, performance, safety and style review",
                )
                .clicked()
            {
                let selected = tabular.selected_text.clone();
                ai_review_sql(tabular, selected);
                ui.close();
            }
        }
    });

    // Rely on egui's built-in double-click word selection.
    // We purposely do NOT collapse selection on double-click frame (handled via did_double_click checks above),
    // to avoid wiping the freshly formed selection.

    // VSCode-like: highlight logic
    if response.has_focus() {
        let text = &tabular.editor.text;
        let text_len = text.len();
        let cur = tabular.cursor_position.min(text_len);

        // Check if cursor is on an empty line
        let line_start = text[..cur].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let line_end = text[cur..].find('\n').map(|i| cur + i).unwrap_or(text_len);
        let is_empty_line = text[line_start..line_end].trim().is_empty();

        if is_empty_line {
            // Single line highlight for empty areas
            let char_idx = text[..cur].chars().count();
            let cursor = CCursor::new(char_idx);
            let layout = galley.layout_from_cursor(cursor);

            if layout.row < galley.rows.len() {
                let placed_row = &galley.rows[layout.row];
                let row_min_y = galley_pos.y + placed_row.min_y();
                let row_max_y = galley_pos.y + placed_row.max_y();

                let rect = egui::Rect::from_min_max(
                    egui::pos2(response.rect.left(), row_min_y),
                    egui::pos2(response.rect.right(), row_max_y),
                );
                let col = egui::Color32::from_rgba_unmultiplied(100, 100, 140, 30);
                ui.painter().rect_filled(rect, 0.0, col);
            }
        } else if text_len <= 50_000 {
            // Block highlight for statements
            // Quick parse to find statement boundaries with robust comment handling
            // Only run if text is reasonably sized to avoid lags on huge files every frame
            // Rentang statement hanya berubah bila teks atau kursor berubah;
            // tanpa cache, pemindaian dari awal teks berjalan setiap frame.
            //
            // Catatan: `revision` baru di-bump di bawah (mark_text_modified) SETELAH
            // blok ini, jadi pada frame saat egui sendiri mengubah teks (mis. Forward
            // Delete) kunci (revision, cur) masih sama dengan frame sebelumnya padahal
            // teks sudah lebih pendek. Rentang basi itu dulu dipakai untuk slicing dan
            // membuat aplikasi panic. Karena itu: cache dilewati bila teks berubah
            // pada frame ini, panjang teks ikut jadi kunci, dan rentang divalidasi
            // terhadap batas char sebelum dipakai.
            let block_cache_id = egui::Id::new("stmt_block_range");
            let block_cache_key = (tabular.editor.revision, text_len, cur);
            let cached_range = if response.changed() {
                None
            } else {
                ui.data(|d| d.get_temp::<((u64, usize, usize), (usize, usize))>(block_cache_id))
                    .filter(|(key, _)| *key == block_cache_key)
                    .map(|(_, range)| range)
                    .filter(|(s, e)| {
                        s <= e
                            && *e <= text_len
                            && text.is_char_boundary(*s)
                            && text.is_char_boundary(*e)
                    })
            };
            let (start_byte, end_byte) = if let Some(range) = cached_range {
                range
            } else {
                let mut stmt_start = 0;
                let mut found_range = (0, text_len);

                let mut chars = text.char_indices().peekable();
                let mut in_quote = None; // None, Some('\''), Some('"'), Some('`')
                let mut in_line_comment = false;
                let mut in_block_comment = false;
                let mut found = false;

                while let Some((i, c)) = chars.next() {
                    // 1. Handle String Literals
                    if let Some(q) = in_quote {
                        if c == '\\' {
                            // Skip next char (escape)
                            let _ = chars.next();
                        } else if c == q {
                            in_quote = None;
                        }
                        continue;
                    }

                    // 2. Handle Block Comments
                    if in_block_comment && c == '*' {
                        if let Some(&(_, '/')) = chars.peek() {
                            chars.next(); // consume '/'
                            in_block_comment = false;
                        }
                        continue;
                    }

                    // 3. Handle Line Comments
                    if in_line_comment {
                        if c == '\n' || c == '\r' {
                            in_line_comment = false;
                        }
                        continue;
                    }

                    // 4. Normal Mode
                    match c {
                        '\'' | '"' | '`' => in_quote = Some(c),
                        '-' => {
                            if let Some(&(_, '-')) = chars.peek() {
                                chars.next(); // consume second '-'
                                in_line_comment = true;
                            }
                        }
                        '#' => in_line_comment = true,
                        '/' => {
                            if let Some(&(_, '*')) = chars.peek() {
                                chars.next(); // consume '*'
                                in_block_comment = true;
                            }
                        }
                        ';' => {
                            // Statement ends here
                            let stmt_end = i + 1;
                            if cur >= stmt_start && cur <= stmt_end {
                                found_range = (stmt_start, stmt_end);
                                found = true;
                                break;
                            }
                            stmt_start = stmt_end;
                        }
                        _ => {}
                    }
                }
                // Handle last statement if cursor is past the last semicolon
                if !found && cur >= stmt_start {
                    found_range = (stmt_start, text_len);
                }
                ui.data_mut(|d| d.insert_temp(block_cache_id, (block_cache_key, found_range)));
                found_range
            };

            let (raw_start, raw_end) = (start_byte, end_byte);
            // Trim leading whitespace so highlight starts at text
            let start_byte = text[raw_start..raw_end]
                .char_indices()
                .find(|(_, c)| !c.is_whitespace())
                .map(|(i, _)| raw_start + i)
                .unwrap_or(raw_start);
            let end_byte = raw_end;

            // Convert byte range to char indices for the galley
            let start_char_idx = text[..start_byte].chars().count();
            let end_char_idx = text[..end_byte].chars().count();

            let start_cursor = CCursor::new(start_char_idx);
            let end_cursor = CCursor::new(end_char_idx);

            let start_layout = galley.layout_from_cursor(start_cursor);
            let end_layout = galley.layout_from_cursor(end_cursor);

            // Paint the block from start row to end row
            // We use min/max to be safe, though start should be <= end
            let first_row_idx = start_layout.row.min(galley.rows.len().saturating_sub(1));
            let last_row_idx = end_layout.row.min(galley.rows.len().saturating_sub(1));

            if first_row_idx < galley.rows.len() && last_row_idx < galley.rows.len() {
                let first_row = &galley.rows[first_row_idx];
                let last_row = &galley.rows[last_row_idx];

                let block_top = galley_pos.y + first_row.min_y();
                let block_bottom = galley_pos.y + last_row.max_y();

                let rect = egui::Rect::from_min_max(
                    egui::pos2(response.rect.left(), block_top),
                    egui::pos2(response.rect.right(), block_bottom),
                );

                let col = egui::Color32::from_rgba_unmultiplied(100, 100, 140, 30);
                ui.painter().rect_filled(rect, 0.0, col);
            }
        }
    }
    // Apply deferred autocomplete acceptance after TextEdit borrow is released
    if defer_accept_autocomplete {
        crate::editor_autocomplete::accept_current_suggestion(tabular);
        let clamped = tabular.cursor_position.min(tabular.editor.text.len());
        tabular.pending_cursor_set = Some(clamped);
        // Keep focus on editor so Tab/Enter doesn't move focus
        ui.memory_mut(|m| m.request_focus(response.id));
        // Immediately sync caret to the new end position in this frame as well
        let id = response.id;
        let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        let ci = to_char_index(&tabular.editor.text, clamped);
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
        state.store(ui.ctx(), id);
        tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(12);
        ui.ctx().request_repaint();
        request_scroll_to_cursor = true;
    }
    // Multi-cursor: key handling (Cmd+D / Ctrl+D for next occurrence) and Esc to clear
    let input_snapshot = ui.input(|i| i.clone());

    // Guard: treat a single collapsed region at the current caret as no multi-selection.
    // This avoids switching to the custom multi-cursor paint path unnecessarily,
    // which in some cases could make the caret appear to "freeze".
    if tabular.multi_selection.len() == 1
        && let Some((a, b)) = tabular.multi_selection.primary_range()
        && a == b
    {
        let caret_b = tabular.cursor_position.min(tabular.editor.text.len());
        if b == caret_b {
            tabular.multi_selection.clear();
        }
    }

    // Clear multi-selection on Escape
    if input_snapshot.key_pressed(egui::Key::Escape) && !tabular.multi_selection.is_empty() {
        clear_multi_selection_state(tabular, ui, "via Escape");
    }

    // Clear multi-selection when user navigates with arrow keys (without Shift)
    // This gives natural single-cursor behavior when moving around
    let home_pressed = input_snapshot.key_pressed(egui::Key::Home);
    let end_pressed = input_snapshot.key_pressed(egui::Key::End);
    let navigation_clears = (home_pressed && !(multi_nav_home || multi_nav_home_extend))
        || (end_pressed && !(multi_nav_end || multi_nav_end_extend))
        || input_snapshot.key_pressed(egui::Key::PageUp)
        || input_snapshot.key_pressed(egui::Key::PageDown);
    if !tabular.multi_selection.is_empty()
        && !input_snapshot.modifiers.shift
        && !input_snapshot.modifiers.alt // Don't clear on Alt+Arrow (word navigation)
        && navigation_clears
    {
        clear_multi_selection_state(tabular, ui, "due to navigation");
    }

    let cmd_or_ctrl = input_snapshot.modifiers.command || input_snapshot.modifiers.ctrl;
    if cmd_or_ctrl
        && input_snapshot.key_pressed(egui::Key::Z)
        && !tabular.multi_selection.is_empty()
    {
        clear_multi_selection_state(tabular, ui, "due to Undo (Cmd/Ctrl+Z)");
    }
    if cmd_or_ctrl && input_snapshot.key_pressed(egui::Key::D) {
        // CMD+D / CTRL+D: Add next occurrence to multi-selection
        handle_add_next_occurrence(tabular, ui);
    }

    // Alt/Option + Click menambah caret; hit-test memakai galley agar akurat untuk font apa pun
    if input_snapshot.modifiers.alt
        && let Some(pos) = input_snapshot.pointer.interact_pos()
        && input_snapshot.pointer.primary_clicked()
        && response.rect.contains(pos)
    {
        let ccursor = galley.cursor_from_pos(pos - galley_pos);
        let byte_off = tabular
            .editor
            .text
            .char_indices()
            .nth(ccursor.index.into())
            .map(|(i, _)| i)
            .unwrap_or(tabular.editor.text.len());
        tabular.add_cursor(byte_off);
        ui.ctx().request_repaint();
    }

    // Active line highlight (faint subtle background on cursor row)
    if tabular.advanced_editor.highlight_active_line {
        if let Some(cr) = cursor_range_after {
            let layout = galley.layout_from_cursor(cr.primary);
            let row_idx = layout.row;
            if row_idx < galley.rows.len() {
                let row = &galley.rows[row_idx];
                let row_rect = row.rect().translate(galley_pos.to_vec2());
                let hl_rect = egui::Rect::from_min_max(
                    egui::pos2(response.rect.min.x, row_rect.min.y),
                    egui::pos2(response.rect.max.x, row_rect.max.y),
                );
                let hl_color = if ui.visuals().dark_mode {
                    egui::Color32::from_white_alpha(12)
                } else {
                    egui::Color32::from_black_alpha(10)
                };
                ui.painter().rect_filled(hl_rect, 0.0, hl_color);
            }
        }
    }

    // Handle multi-cursor typing - apply changes to all cursors
    // Multi-selection typing compensations handled later in response.changed() branch now.
    if tabular.advanced_editor.show_line_numbers
        && let Some(gutter_rect) =
            ui.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("gutter_rect")))
    {
        let total_lines = tabular.editor.line_count().max(1);
        let editor_height = response.rect.height();
        let painter = ui.painter();

        // Use galley to get actual line positions for perfect alignment
        let final_rect = egui::Rect::from_min_size(
            gutter_rect.min,
            egui::vec2(gutter_rect.width(), editor_height),
        );
        painter.rect_filled(final_rect, 0.0, ui.visuals().faint_bg_color);

        // Render line numbers aligned with actual galley rows
        let mut line_num = 1;
        for row in &galley.rows {
            // Use galley_pos to get the actual vertical position of each row
            let y = galley_pos.y + row.rect().min.y;

            // Baris galley urut dari atas: setelah lewat area terlihat, berhenti.
            if y > final_rect.bottom() + 20.0 {
                break;
            }
            // Only render if within visible gutter area; baris di dalam
            // lipatan (tinggi 0) tidak diberi nomor.
            if y >= final_rect.top() && row.rect().height() >= 1.0 {
                painter.text(
                    egui::pos2(
                        final_rect.right() - 8.0 - window_egui::editor_folds_ui::FOLD_COLUMN,
                        y + 1.5,
                    ),
                    egui::Align2::RIGHT_TOP,
                    line_num.to_string(),
                    egui::TextStyle::Monospace.resolve(ui.style()),
                    ui.visuals().weak_text_color(),
                );
            }

            // Increment line number after rendering each row that ends with newline
            // This ensures wrapped lines show the same line number
            if row.ends_with_newline {
                line_num += 1;
                // Stop if we've rendered all lines
                if line_num > total_lines {
                    break;
                }
            }
        }
    }

    // Penanda diagnostik live (garis bergelombang, gutter, tooltip, Problems).
    {
        let gutter = if tabular.advanced_editor.show_line_numbers {
            ui.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("gutter_rect")))
                .map(|g| {
                    egui::Rect::from_min_size(g.min, egui::vec2(g.width(), response.rect.height()))
                })
        } else {
            None
        };
        window_egui::diagnostics_ui::paint(
            tabular,
            ui,
            &galley,
            galley_pos,
            text_clip_rect,
            gutter,
        );
        window_egui::diagnostics_ui::hover(tabular, ui, &galley, galley_pos, &response);
        // Chevron lipat, bookmark gutter, dan badge lipatan.
        match window_egui::editor_folds_ui::paint(
            tabular,
            ui,
            &galley,
            galley_pos,
            text_clip_rect,
            gutter,
        ) {
            Some(window_egui::editor_folds_ui::FoldClick::Toggle(line)) => {
                tabular.editor_folds.toggle(line);
                ui.ctx().request_repaint();
            }
            Some(window_egui::editor_folds_ui::FoldClick::ToggleBookmark(line)) => {
                crate::editor_bookmarks::toggle(&mut tabular.editor_bookmarks, line);
                ui.ctx().request_repaint();
            }
            None => {}
        }
        // Kursor masuk ke baris terlipat (panah, klik, cari) -> buka lipatannya.
        if let Some(range) = cursor_range {
            window_egui::editor_folds_ui::unfold_at_cursor(
                tabular,
                range.primary.index.0,
                ui.ctx(),
            );
        }
        let visible = ui.clip_rect().intersect(response.rect);
        window_egui::diagnostics_ui::render_problems(tabular, ui, &galley, galley_pos, visible);
    }

    // Paint find & replace match highlights on buffer
    if tabular.advanced_editor.show_find_replace && !tabular.advanced_editor.find_text.is_empty() {
        // Regex dan pencarian seluruh teks hanya diulang bila teks, pola,
        // atau opsinya berubah; sebelumnya berjalan setiap frame selama
        // panel find terbuka.
        // `revision` belum di-bump pada frame saat egui mengubah teks (lihat catatan
        // di cache rentang statement), jadi panjang teks ikut jadi kunci dan cache
        // dilewati bila teks berubah pada frame ini.
        let find_cache_id = egui::Id::new("find_matches_cache");
        let find_key = (
            tabular.editor.revision,
            tabular.editor.text.len(),
            tabular.advanced_editor.find_text.clone(),
            tabular.advanced_editor.case_sensitive,
            tabular.advanced_editor.whole_word,
            tabular.advanced_editor.use_regex,
            tabular.advanced_editor.in_selection,
            tabular.advanced_editor.selection_range,
        );
        type FindKey = (
            u64,
            usize,
            String,
            bool,
            bool,
            bool,
            bool,
            Option<(usize, usize)>,
        );
        type FindCache = (FindKey, Result<Vec<EditorSearchMatch>, String>);
        let matches_res = match ui
            .data(|d| d.get_temp::<FindCache>(find_cache_id))
            .filter(|(key, _)| !response.changed() && *key == find_key)
        {
            Some((_, cached)) => cached,
            None => {
                let computed = get_search_matches(
                    &tabular.editor.text,
                    &tabular.advanced_editor.find_text,
                    tabular.advanced_editor.case_sensitive,
                    tabular.advanced_editor.whole_word,
                    tabular.advanced_editor.use_regex,
                    tabular.advanced_editor.in_selection,
                    tabular.advanced_editor.selection_range,
                );
                ui.data_mut(|d| d.insert_temp(find_cache_id, (find_key, computed.clone())));
                computed
            }
        };

        match matches_res {
            Ok(matches) => {
                tabular.advanced_editor.regex_error = None;
                tabular.advanced_editor.match_count = matches.len();

                let match_painter = ui.painter().with_clip_rect(text_clip_rect);
                let to_char_index = |s: &str, byte_idx: usize| -> usize {
                    let clamped = byte_idx.min(s.len());
                    s[..clamped].chars().count()
                };

                // Draw scope background if in_selection is enabled
                if tabular.advanced_editor.in_selection {
                    if let Some((sel_s, sel_e)) = tabular.advanced_editor.selection_range {
                        let sel_s = sel_s.min(tabular.editor.text.len());
                        let sel_e = sel_e.min(tabular.editor.text.len());
                        if sel_s < sel_e {
                            let s_ci = to_char_index(&tabular.editor.text, sel_s);
                            let e_ci = to_char_index(&tabular.editor.text, sel_e);
                            let r = CCursorRange::two(CCursor::new(s_ci), CCursor::new(e_ci));
                            let [min_c, max_c] = r.sorted_cursors();
                            let min_l = galley.layout_from_cursor(min_c);
                            let max_l = galley.layout_from_cursor(max_c);
                            for row_idx in min_l.row..=max_l.row {
                                if row_idx < galley.rows.len() {
                                    let placed_row = &galley.rows[row_idx];
                                    let row = &placed_row.row;
                                    let left_local = if row_idx == min_l.row {
                                        row.x_offset(min_l.column)
                                    } else {
                                        0.0
                                    };
                                    let right_local = if row_idx == max_l.row {
                                        row.x_offset(max_l.column)
                                    } else {
                                        row.size.x
                                    };
                                    let row_top = galley_pos.y + placed_row.min_y();
                                    let row_bottom = galley_pos.y + placed_row.max_y();
                                    let left = galley_pos.x + placed_row.pos.x + left_local;
                                    let right = galley_pos.x + placed_row.pos.x + right_local;
                                    let scope_rect = egui::Rect::from_min_max(
                                        egui::pos2(left, row_top),
                                        egui::pos2(right, row_bottom),
                                    );
                                    if scope_rect.is_positive() {
                                        match_painter.rect_filled(
                                            scope_rect,
                                            1.0,
                                            egui::Color32::from_rgba_unmultiplied(59, 130, 246, 30),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }

                // Draw each match highlight
                for (idx, m) in matches.iter().enumerate() {
                    let is_active = idx == tabular.advanced_editor.current_match_index;
                    let fill_color = if is_active {
                        egui::Color32::from_rgba_unmultiplied(245, 158, 11, 170) // Amber bright
                    } else {
                        egui::Color32::from_rgba_unmultiplied(234, 179, 8, 75) // Translucent yellow
                    };
                    let stroke = if is_active {
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(251, 191, 36))
                    } else {
                        egui::Stroke::NONE
                    };

                    let start_ci = to_char_index(&tabular.editor.text, m.start);
                    let end_ci = to_char_index(&tabular.editor.text, m.end);
                    let range = CCursorRange::two(CCursor::new(start_ci), CCursor::new(end_ci));
                    let [min_c, max_c] = range.sorted_cursors();
                    let min_l = galley.layout_from_cursor(min_c);
                    let max_l = galley.layout_from_cursor(max_c);

                    for row_idx in min_l.row..=max_l.row {
                        if row_idx < galley.rows.len() {
                            let placed_row = &galley.rows[row_idx];
                            let row = &placed_row.row;
                            let left_local = if row_idx == min_l.row {
                                row.x_offset(min_l.column)
                            } else {
                                0.0
                            };
                            let right_local = if row_idx == max_l.row {
                                row.x_offset(max_l.column)
                            } else {
                                let newline_size = if placed_row.ends_with_newline {
                                    row.height() / 2.0
                                } else {
                                    0.0
                                };
                                row.size.x + newline_size
                            };

                            let row_top = galley_pos.y + placed_row.min_y();
                            let row_bottom = galley_pos.y + placed_row.max_y();
                            let left = galley_pos.x + placed_row.pos.x + left_local;
                            let right = galley_pos.x + placed_row.pos.x + right_local;

                            let h_rect = egui::Rect::from_min_max(
                                egui::pos2(left, row_top),
                                egui::pos2(right, row_bottom),
                            );
                            if h_rect.is_positive() {
                                match_painter.rect(
                                    h_rect,
                                    2.0,
                                    fill_color,
                                    stroke,
                                    egui::StrokeKind::Outside,
                                );
                            }
                        }
                    }
                }
            }
            Err(e) => {
                tabular.advanced_editor.regex_error = Some(e);
                tabular.advanced_editor.match_count = 0;
            }
        }
    }

    // Paint extra cursors and selection highlights (after gutter so they appear above text)
    if !tabular.multi_selection.is_empty() {
        let galley = galley.clone();
        let selection_painter = ui.painter().with_clip_rect(text_clip_rect);

        if log::log_enabled!(log::Level::Trace) {
            log::trace!(
                "🎨 Rendering multi-cursor highlights using galley_pos=({}, {})",
                galley_pos.x,
                galley_pos.y
            );
        }

        let to_char_index = |s: &str, byte_idx: usize| -> usize {
            let clamped = byte_idx.min(s.len());
            s[..clamped].chars().count()
        };

        // First pass: Draw selection highlights for all regions
        for (idx, r) in tabular.multi_selection.regions().iter().enumerate() {
            let start_pos = r.min();
            let end_pos = r.max();

            if start_pos < end_pos {
                let start_ci = to_char_index(&tabular.editor.text, start_pos);
                let end_ci = to_char_index(&tabular.editor.text, end_pos);
                let start_cursor = CCursor::new(start_ci);
                let end_cursor = CCursor::new(end_ci);
                let range = CCursorRange::two(start_cursor, end_cursor);
                let [min_cursor, max_cursor] = range.sorted_cursors();
                let min_layout = galley.layout_from_cursor(min_cursor);
                let max_layout = galley.layout_from_cursor(max_cursor);

                let is_primary = idx == 0;
                let highlight_color = if is_primary {
                    egui::Color32::from_rgba_unmultiplied(70, 130, 180, 100)
                } else {
                    egui::Color32::from_rgba_unmultiplied(100, 150, 200, 80)
                };

                if log::log_enabled!(log::Level::Trace) {
                    log::trace!(
                        "   Region [{}]: bytes {}..{} -> rows {}..{} (cols {} -> {})",
                        idx,
                        start_pos,
                        end_pos,
                        min_layout.row,
                        max_layout.row,
                        min_layout.column,
                        max_layout.column
                    );
                }

                for (row_idx, placed_row) in galley
                    .rows
                    .iter()
                    .enumerate()
                    .take(max_layout.row + 1)
                    .skip(min_layout.row)
                {
                    let row = &placed_row.row;

                    let left_local = if row_idx == min_layout.row {
                        row.x_offset(min_layout.column)
                    } else {
                        0.0
                    };
                    let right_local = if row_idx == max_layout.row {
                        row.x_offset(max_layout.column)
                    } else {
                        let newline_size = if placed_row.ends_with_newline {
                            row.height() / 2.0
                        } else {
                            0.0
                        };
                        row.size.x + newline_size
                    };

                    let row_top = galley_pos.y + placed_row.min_y();
                    let row_bottom = galley_pos.y + placed_row.max_y();
                    let left = galley_pos.x + placed_row.pos.x + left_local;
                    let right = galley_pos.x + placed_row.pos.x + right_local;

                    let highlight_rect = egui::Rect::from_min_max(
                        egui::pos2(left, row_top),
                        egui::pos2(right, row_bottom),
                    );

                    if highlight_rect.is_positive() {
                        selection_painter.rect_filled(highlight_rect, 2.0, highlight_color);
                    }
                }
            }
        }

        // Second pass: Draw cursors on top of highlights
        for r in tabular.multi_selection.regions() {
            let caret_char_idx = to_char_index(&tabular.editor.text, r.max());
            let caret_cursor = CCursor::new(caret_char_idx);
            let caret_line_rect = galley
                .pos_from_cursor(caret_cursor)
                .translate(galley_pos.to_vec2());

            if caret_line_rect.height() > 0.0 {
                let caret_rect = egui::Rect::from_min_max(
                    egui::pos2(caret_line_rect.left(), caret_line_rect.top()),
                    egui::pos2(caret_line_rect.left() + 2.0, caret_line_rect.bottom()),
                );
                let color = egui::Color32::from_rgba_unmultiplied(100, 150, 255, 220);
                selection_painter.rect_filled(caret_rect, 1.0, color);
            } else {
                // Fallback: draw a caret using line height when galley returns zero height
                let line_height = ui.text_style_height(&egui::TextStyle::Monospace);
                let caret_rect = egui::Rect::from_min_max(
                    egui::pos2(caret_line_rect.left(), caret_line_rect.top()),
                    egui::pos2(
                        caret_line_rect.left() + 2.0,
                        caret_line_rect.top() + line_height,
                    ),
                );
                let color = egui::Color32::from_rgba_unmultiplied(100, 150, 255, 220);
                selection_painter.rect_filled(caret_rect, 1.0, color);
            }
        }
    }

    // ALWAYS paint cursor when no multi-selection - fallback for egui's built-in cursor
    if tabular.multi_selection.is_empty() {
        let has_focus = response.has_focus() || ui.ctx().memory(|m| m.has_focus(response.id));

        // Only paint when editor has focus or during focus boost window
        if has_focus || tabular.editor_focus_boost_frames > 0 {
            let caret_b = tabular.cursor_position.min(tabular.editor.text.len());
            let caret_char_idx = {
                let s = &tabular.editor.text;
                let clamp = caret_b.min(s.len());
                s[..clamp].chars().count()
            };
            let caret_cursor = CCursor::new(caret_char_idx);
            let caret_layout = galley.layout_from_cursor(caret_cursor);

            // Use simple fallback if galley layout fails - paint at top-left as last resort
            if caret_layout.row < galley.rows.len() && !galley.rows.is_empty() {
                let placed_row = &galley.rows[caret_layout.row];
                let row = &placed_row.row;
                let x_offset = row.x_offset(caret_layout.column);
                let caret_x = galley_pos.x + placed_row.pos.x + x_offset;
                let caret_top = galley_pos.y + placed_row.min_y();
                let mut caret_bottom = galley_pos.y + placed_row.max_y();

                // FIX: If galley gives zero height, use text style height as fallback
                if (caret_bottom - caret_top).abs() < 1.0 {
                    let line_height = ui.text_style_height(&egui::TextStyle::Monospace);
                    caret_bottom = caret_top + line_height;
                }

                let caret_width = 2.0;
                let caret_shape = egui::Rect::from_min_max(
                    egui::pos2(caret_x, caret_top),
                    egui::pos2(caret_x + caret_width, caret_bottom),
                );

                // Paint cursor regardless of height (we already fixed it above)
                let painter = ui.painter();
                let color = if ui.visuals().dark_mode {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::BLACK
                };
                painter.rect_filled(caret_shape, 0.0, color);
                if request_scroll_to_cursor {
                    ui.scroll_to_rect(caret_shape, None);
                }
            } else {
                let line_height = ui.text_style_height(&egui::TextStyle::Monospace);
                let caret_rect = egui::Rect::from_min_max(
                    egui::pos2(response.rect.left() + 6.0, response.rect.top() + 6.0),
                    egui::pos2(
                        response.rect.left() + 8.0,
                        response.rect.top() + 6.0 + line_height,
                    ),
                );
                let color = if ui.visuals().dark_mode {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::BLACK
                };
                ui.painter().rect_filled(caret_rect, 0.0, color);
                log::debug!("✏️ Painted FALLBACK cursor at editor top");
            }
        }
    }

    // After show(), apply any pending cursor via direct set_ccursor_range
    // IMPORTANT: Never collapse selection on the same frame as a double-click, to preserve word-select.
    if !did_double_click && let Some(pos) = tabular.pending_cursor_set {
        // Guard: if there's an active selection range in egui state or Shift is held, skip applying
        // a collapsed caret to avoid wiping a freshly created Shift+Click selection.
        let id = response.id;
        let skip_due_to_active_range = if let Some(st) = TextEditState::load(ui.ctx(), id) {
            if let Some(rng) = st.cursor.char_range() {
                // Treat as active range when primary and secondary differ
                rng.primary.index != rng.secondary.index
            } else {
                false
            }
        } else {
            false
        };
        let shift_now = ui.input(|i| i.modifiers.shift);
        if skip_due_to_active_range || shift_now {
            tabular.pending_cursor_set = None;
        }
        let id = response.id;
        let clamped = pos.min(tabular.editor.text.len());
        // Use a collapsed selection to set the caret directly
        let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        let ci = to_char_index(&tabular.editor.text, clamped);
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
        state.store(ui.ctx(), id);
        // Verify and re-assert if needed in the same frame
        if let Some(s2) = TextEditState::load(ui.ctx(), id)
            && let Some(rng) = s2.cursor.char_range()
            && rng.primary.index.0 != ci
        {
            let mut s3 = s2;
            s3.cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
            s3.store(ui.ctx(), id);
        }
        tabular.cursor_position = clamped;
        tabular.pending_cursor_set = None;
        // Enforce for a few frames to fight any late overrides
        tabular.autocomplete_expected_cursor = Some(clamped);
        tabular.autocomplete_protection_frames = tabular.autocomplete_protection_frames.max(8);
        // Keep focus and repaint so the caret moves visually this frame
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
        // Avoid double-setting the cursor in the same frame; the single store above is sufficient
    }
    // Enforce expected caret for a short window after autocomplete accept
    // BUT: never override an active selection range (e.g., from double-click word selection).
    if tabular.autocomplete_protection_frames > 0 {
        let id = response.id;
        let has_active_selection = if let Some(state) = TextEditState::load(ui.ctx(), id) {
            if let Some(rng) = state.cursor.char_range() {
                rng.primary.index != rng.secondary.index
            } else {
                false
            }
        } else {
            false
        };

        if !has_active_selection && let Some(expected) = tabular.autocomplete_expected_cursor {
            // Read current state
            if let Some(state) = TextEditState::load(ui.ctx(), id) {
                if let Some(rng) = state.cursor.char_range() {
                    let current = rng.primary.index.0;
                    let exp_ci = to_char_index(&tabular.editor.text, expected);
                    if current != exp_ci {
                        let mut st = state;
                        st.cursor
                            .set_char_range(Some(CCursorRange::one(CCursor::new(exp_ci))));
                        st.store(ui.ctx(), id);
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                }
            } else {
                let mut st = TextEditState::default();
                let exp_ci = to_char_index(&tabular.editor.text, expected);
                st.cursor
                    .set_char_range(Some(CCursorRange::one(CCursor::new(exp_ci))));
                st.store(ui.ctx(), id);
                ui.memory_mut(|m| m.request_focus(id));
            }
        }

        tabular.autocomplete_protection_frames =
            tabular.autocomplete_protection_frames.saturating_sub(1);
        if tabular.autocomplete_protection_frames == 0 {
            tabular.autocomplete_expected_cursor = None;
        }
    }
    // Decrement focus boost window
    if tabular.editor_focus_boost_frames > 0 {
        tabular.editor_focus_boost_frames -= 1;
    }

    // Cleanup stray tab character inside the just-completed identifier (from Tab key) if any
    if accept_via_tab_pre {
        // Cursor currently at end of identifier after injection; scan backwards
        let mut idx = tabular.cursor_position.min(tabular.editor.text.len());
        let bytes = tabular.editor.text.as_bytes();
        while idx > 0 {
            let ch = bytes[idx - 1] as char;
            if ch.is_alphanumeric() || ch == '_' || ch == '\t' {
                idx -= 1;
            } else {
                break;
            }
        }
        // Now [idx .. cursor_position] spans the token (possibly including a tab)
        if idx < tabular.cursor_position {
            let token_range_end = tabular.cursor_position;
            let token_owned = tabular.editor.text[idx..token_range_end].to_string();
            if token_owned.contains('\t') {
                let cleaned: String = token_owned.chars().filter(|c| *c != '\t').collect();
                if cleaned != token_owned {
                    tabular
                        .editor
                        .text
                        .replace_range(idx..token_range_end, &cleaned);
                    let shift = token_owned.len() - cleaned.len();
                    tabular.cursor_position -= shift;
                    // Adjust egui state cursor (convert byte -> char index)
                    let id = editor_id;
                    let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
                    crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
                    log::debug!(
                        "Removed tab character from accepted token; new token='{}'",
                        cleaned
                    );
                }
            }
        }
    }

    // Try to capture selected text from the response
    // Note: This is a simplified approach. The actual implementation may vary depending on the CodeEditor version
    // Recover cursor + selection from TextEditState (single range only for now)
    // CRITICAL: Only update cursor/selection if NOT in a text-change frame, because
    // response.changed() already set the correct cursor position from diff calculation.
    // Reading egui state here would overwrite with stale values.
    if !response.changed()
        && let Some(rng) =
            crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), response.id)
    {
        // Convert char indices from egui to byte indices for our buffer
        let primary_b = to_byte_index(&tabular.editor.text, rng.primary);
        let start_b = to_byte_index(&tabular.editor.text, rng.start);
        let end_b = to_byte_index(&tabular.editor.text, rng.end);
        tabular.cursor_position = primary_b;
        tabular.selection_start = start_b;
        tabular.selection_end = end_b;
        if start_b != end_b {
            if let Some(selected) = tabular.editor.text.get(start_b..end_b) {
                tabular.selected_text = selected.to_string();
            } else {
                tabular.selected_text.clear();
            }
        } else {
            tabular.selected_text.clear();
        }
    }

    // Enforce selection collapse visually if requested by a previous destructive action
    if tabular.selection_force_clear {
        let id = response.id;
        let caret_b = tabular.cursor_position.min(tabular.editor.text.len());
        // Convert byte index to char index for egui state
        let to_char_index = |s: &str, byte_idx: usize| -> usize {
            let b = byte_idx.min(s.len());
            s[..b].chars().count()
        };
        let ci = to_char_index(&tabular.editor.text, caret_b);
        crate::editor_state_adapter::EditorStateAdapter::set_single(ui.ctx(), id, ci);
        tabular.selection_start = caret_b;
        tabular.selection_end = caret_b;
        tabular.selected_text.clear();
        tabular.selection_force_clear = false;
        // keep focus and repaint to reflect collapse immediately
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
    }

    // Reset table focus flag when editor is interacted with
    if response.clicked() || response.gained_focus() {
        ui.memory_mut(|m| m.request_focus(response.id));
        tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(10);

        // CRITICAL: Force read cursor position from egui state immediately on click
        if let Some(rng) =
            crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), response.id)
        {
            let primary_b = to_byte_index(&tabular.editor.text, rng.primary);
            tabular.cursor_position = primary_b;
            tabular.selection_start = to_byte_index(&tabular.editor.text, rng.start);
            tabular.selection_end = to_byte_index(&tabular.editor.text, rng.end);
            log::debug!(
                "🖱️ Click detected! Updated cursor_position to {} (char index {})",
                primary_b,
                rng.primary
            );
        }

        // Request repaint to ensure caret appears immediately
        ui.ctx().request_repaint();

        // IMPORTANT: Do not collapse selection on Shift+Click or when a non-collapsed selection exists.
        // Previously, we always set a pending collapsed caret here, which overwrote egui's range
        // selection on the final Shift+Click, making the block selection disappear.
        let _shift_down = ui.input(|i| i.modifiers.shift);
        let _has_range = tabular.selection_start != tabular.selection_end;
        // DO NOT schedule pending collapsed caret on simple click; this caused next-frame overrides
        // that move the caret back to old position (e.g., 0) right after typing the first character.
        // Keep pending_cursor_set clear here. We'll only use it for explicit flows (e.g., autocomplete).
        tabular.pending_cursor_set = None;
    }
    if response.clicked() || response.has_focus() {
        tabular.table_recently_clicked = false;
    }

    // (Multi-line indent already handled pre-render if applied)

    // If you get a type error here, try:
    // let mut buffer = egui_code_editor::SimpleTextBuffer::from(&tabular.editor_text);
    // let response = editor.show(ui, &mut buffer);
    // tabular.editor_text = buffer.text().to_string();

    // Update tab content when editor changes (but skip autocomplete update if we're accepting via Tab)
    if response.changed() {
        let post_text_len = tabular.editor.text.len();
        // Use key event for newline detection \u2014 avoids O(n) text diff entirely
        let just_inserted_newline = enter_pressed_pre;
        let is_insertion = post_text_len > pre_text_len;
        let is_text_changed = post_text_len != pre_text_len;

        // Derive cursor position directly from the widget's report (O(1), no string scan)
        // Also preserve pri_char_idx so cursor sync below doesn't need another O(n) to_char_index call
        let (post_cursor_b_for_diff, post_cursor_ci, post_sel_start_b, post_sel_end_b) = {
            if let Some(range) = cursor_range_after {
                let primary_ci = range.primary.index.0; // already in char space
                let primary_b = to_byte_index(&tabular.editor.text, primary_ci);
                let [min_cursor, max_cursor] = range.sorted_cursors();
                let start_b = to_byte_index(&tabular.editor.text, min_cursor.index.0);
                let end_b = to_byte_index(&tabular.editor.text, max_cursor.index.0);
                (primary_b, primary_ci, start_b, end_b)
            } else {
                // Fallback: keep current cursor position (no diff scan needed)
                let p = tabular.cursor_position.min(tabular.editor.text.len());
                let p_ci = to_char_index(&tabular.editor.text, p);
                (p, p_ci, p, p)
            }
        };
        tabular.cursor_position = post_cursor_b_for_diff.min(tabular.editor.text.len());
        tabular.selection_start = post_sel_start_b.min(tabular.editor.text.len());
        tabular.selection_end = post_sel_end_b.min(tabular.editor.text.len());
        // Sync egui TextEditState cursor — use already-computed char index (O(1)) not to_char_index O(n)
        if !just_inserted_newline && tabular.selection_start == tabular.selection_end {
            let id = response.id;
            let ci = post_cursor_ci; // reuse char index from cursor_range_after, no O(n) scan
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
            state.store(ui.ctx(), id);
            // CRITICAL: Request focus and repaint immediately to commit cursor state
            // Without this, egui won't commit the cursor change until next frame,
            // causing the next character to insert at the old cursor position!
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
        }

        // Just inserted a newline? Force scroll to the new cursor position.
        if just_inserted_newline {
            inserted_newline_this_frame = true;
            request_scroll_to_cursor = true;
        }
        log::debug!(
            "edit: newline={} insertion={} cursor->{} sel {}..{}",
            just_inserted_newline,
            is_insertion,
            post_cursor_b_for_diff,
            post_sel_start_b,
            post_sel_end_b
        );
        // Apply multi-cursor editing only when there are truly multiple cursors
        // (avoid interfering with normal single-caret Delete/Backspace behavior)
        if !multi_edit_pre_applied {
            let multi_len = tabular.multi_selection.len();
            log::debug!(
                "[multi] response.changed multi_len={} is_insertion={}",
                multi_len,
                is_insertion
            );
            let multi_count = tabular.multi_selection.len();
            if multi_count > 1 {
                let caret_positions_before = tabular.multi_selection.caret_positions();
                let ranges_before = tabular.multi_selection.ranges();
                log::debug!(
                    "[multi] response.changed with {} carets positions={:?} ranges={:?}",
                    multi_count,
                    caret_positions_before,
                    ranges_before
                );
                // Multi-cursor mode is active: apply typing to all cursors
                // Use TextEditState to detect what got inserted (only handles uniform insert across collapsed carets)
                if let Some(rng) = crate::editor_state_adapter::EditorStateAdapter::get_range(
                    ui.ctx(),
                    response.id,
                ) {
                    // Convert char -> byte for comparisons and slicing
                    let new_primary_b = to_byte_index(&tabular.editor.text, rng.primary);
                    let old_primary = tabular.cursor_position;
                    log::debug!(
                        "[multi] primary cursor moved {} -> {} (delta={})",
                        old_primary,
                        new_primary_b,
                        new_primary_b as isize - old_primary as isize
                    );

                    // Detect if this was a typing action (insertion)
                    if new_primary_b > old_primary {
                        if let Some(inserted_slice) =
                            tabular.editor.text.get(old_primary..new_primary_b)
                        {
                            let inserted = inserted_slice.to_string();
                            log::debug!(
                                "[multi] typing insert='{}' caret_count={} positions_before={:?}",
                                inserted.escape_debug(),
                                multi_count,
                                caret_positions_before
                            );

                            // Mirror the widget's primary insertion to other carets only
                            tabular.multi_selection.apply_insert_text_others(
                                &mut tabular.editor.text,
                                &inserted,
                                old_primary,
                            );
                            let caret_positions_after = tabular.multi_selection.caret_positions();
                            log::debug!(
                                "[multi] insert applied text_len={} positions_after={:?}",
                                tabular.editor.text.len(),
                                caret_positions_after
                            );
                            tabular.cursor_position = new_primary_b;
                        } else {
                            log::debug!(
                                "[multi] insert range {}..{} not available in buffer",
                                old_primary,
                                new_primary_b
                            );
                        }
                    }
                    // Detect if this was a backspace action
                    else if new_primary_b < old_primary
                        && old_primary.saturating_sub(new_primary_b) == 1
                    {
                        log::debug!(
                            "[multi] backspace caret_count={} positions_before={:?}",
                            multi_count,
                            caret_positions_before
                        );
                        tabular
                            .multi_selection
                            .apply_backspace(&mut tabular.editor.text);
                        let caret_positions_after = tabular.multi_selection.caret_positions();
                        log::debug!(
                            "[multi] backspace applied text_len={} positions_after={:?}",
                            tabular.editor.text.len(),
                            caret_positions_after
                        );
                        tabular.cursor_position = new_primary_b;
                    } else {
                        log::debug!(
                            "[multi] no multi-caret edit detected old={} new={}",
                            old_primary,
                            new_primary_b
                        );
                    }
                } else {
                    log::debug!("[multi] missing TextEdit range; skipping multi-caret sync");
                }
            } else if tabular.multi_selection.len() == 1 {
                // User is typing with only one cursor active (after CMD+D once)
                // Keep the multi-selection active for potential next CMD+D
                // but update the primary cursor position
                if let Some(rng) = crate::editor_state_adapter::EditorStateAdapter::get_range(
                    ui.ctx(),
                    response.id,
                ) {
                    let new_primary_b = to_byte_index(&tabular.editor.text, rng.primary);
                    tabular.cursor_position = new_primary_b;

                    // Update the selection range in multi_selection
                    let start_b = to_byte_index(&tabular.editor.text, rng.start);
                    let end_b = to_byte_index(&tabular.editor.text, rng.end);
                    tabular.multi_selection.set_primary_range(start_b, end_b);
                }
            } else {
                // No multi-cursor active: normal single-caret behavior
                // Skip multi-cursor compensation when only a single caret is active
                // to avoid misinterpreting normal Delete/Backspace edits.
            }
        } else {
            log::debug!("[multi] response.changed skipped (pre-applied this frame)");
        }

        // Rebuild autocomplete suggestions on text changes unless accepting via Tab/Enter
        // Skip on newline (avoids lag after Enter) and on deletion (avoids stale suggestions)
        if !accept_via_tab_pre && !accept_via_enter_pre {
            if is_insertion && !just_inserted_newline {
                editor_autocomplete::update_autocomplete(tabular);
                request_scroll_to_cursor = true;
            } else if is_text_changed {
                // Hide popup on deletion or newline
                tabular.show_autocomplete = false;
            }
        }

        // Sync buffer state and tab content once (after multi-cursor may have mutated editor.text)
        tabular.editor.mark_text_modified();
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            tab.content = tabular.editor.text.clone();
            tab.is_modified = true;
        }

        // Scan for new --AI ... -- blocks to process (only when no inline AI request already in flight)
        // TRIGGER: only when user just pressed Enter (completing the closing --)
        let default_target = tabular.effective_default_target();
        if just_inserted_newline
            && tabular.ai_inline_receiver.is_none()
            && crate::gui_glue::ai::backend_ready_for(tabular, default_target).is_ok()
            && let Some((block_hash, prompt)) = detect_ai_block_closed_by_enter(tabular)
        {
            let backend = crate::gui_glue::ai::chat_backend_for(tabular, default_target);
            let schema_context =
                crate::gui_glue::ai::build_schema_context_for_prompt(tabular, &prompt, 30);
            let system = crate::ai_assistant::sql_system_prompt_with_schema(&schema_context);

            // Insert a loading placeholder at the current cursor position (new empty line after --)
            let placeholder = format!("{}\n", crate::syntax_ts::AI_THINKING_LINE);
            let cursor_pos = tabular.cursor_position.min(tabular.editor.text.len());
            tabular.editor.text.insert_str(cursor_pos, &placeholder);
            let placeholder_start = cursor_pos;
            let placeholder_end = cursor_pos + placeholder.len();
            // Advance cursor past the placeholder
            tabular.cursor_position = placeholder_end;
            tabular.selection_start = placeholder_end;
            tabular.selection_end = placeholder_end;
            tabular.editor.mark_text_modified();
            tabular.highlight_cache.clear();
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                tab.content = tabular.editor.text.clone();
                tab.is_modified = true;
            }

            let rx = crate::ai_assistant::request_text(&backend, system, prompt);
            tabular.ai_inline_receiver = Some((block_hash, placeholder_start, placeholder_end, rx));
            request_scroll_to_cursor = true;
            ui.ctx().request_repaint();
        }

        // Force a repaint after text changes to ensure visual sync (avoids any lingering glyphs)
        ui.ctx().request_repaint();
        // Keep caret visible for a few frames after typing/Enter
        tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(8);
    }

    // (Old forced replacement path removed; injection handles caret advance)

    // Keyboard handling for autocomplete
    let input = ui.input(|i| i.clone());
    if tabular.show_autocomplete
        && (input.modifiers.command || input.modifiers.ctrl || input.modifiers.mac_cmd)
    {
        tabular.show_autocomplete = false;
    }
    if input.key_pressed(egui::Key::Space) && (input.modifiers.ctrl || input.modifiers.command) {
        editor_autocomplete::trigger_manual(tabular);
    }

    // Fallback: detect raw tab character insertion (editor consumed Tab key)
    if tabular.show_autocomplete && !tab_pressed_pre {
        // only if we didn't already detect it
        let cur = tabular.cursor_position.min(tabular.editor.text.len());
        // Use byte check (O(1)) instead of chars().nth() O(n) scan
        if cur > 0 && tabular.editor.text.as_bytes().get(cur - 1) == Some(&b'\t') {
            // Remove the inserted tab via rope edit
            let start = cur - 1;
            tabular.editor.apply_single_replace(start..cur, "");
            tabular.cursor_position = tabular.cursor_position.saturating_sub(1);
            log::debug!("Detected tab character insertion -> triggering autocomplete accept");
            if !editor_autocomplete::accept_current_suggestion(tabular) {
                // Popup basi: kembalikan indentasi yang tadi dihapus
                tabular.editor.apply_single_replace(start..start, "\t");
                tabular.cursor_position = start + 1;
            }
            // Immediately set caret to new position and refocus
            let id = response.id;
            let clamped = tabular.cursor_position.min(tabular.editor.text.len());
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let ci = to_char_index(&tabular.editor.text, clamped);
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            request_scroll_to_cursor = true;
        } else if cur >= 4 && tabular.editor.text.get(cur - 4..cur) == Some("    ") {
            // Remove inserted 4 spaces via rope edit
            let start = cur - 4;
            tabular.editor.apply_single_replace(start..cur, "");
            tabular.cursor_position = tabular.cursor_position.saturating_sub(4);
            log::debug!("Detected 4-space indentation -> triggering autocomplete accept");
            if !editor_autocomplete::accept_current_suggestion(tabular) {
                // Popup basi: kembalikan indentasi yang tadi dihapus
                tabular.editor.apply_single_replace(start..start, "    ");
                tabular.cursor_position = start + 4;
            }
            // Immediately set caret to new position and refocus
            let id = response.id;
            let clamped = tabular.cursor_position.min(tabular.editor.text.len());
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let ci = to_char_index(&tabular.editor.text, clamped);
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            request_scroll_to_cursor = true;
        }
    }
    if tabular.show_autocomplete {
        // Navigasi popup autocomplete: gunakan arrow yang sudah kita intercept sebelum render editor
        if arrow_down_pressed {
            editor_autocomplete::navigate(tabular, 1);
        }
        if arrow_up_pressed {
            editor_autocomplete::navigate(tabular, -1);
        }
        let mut accepted = false;
        if input.key_pressed(egui::Key::Enter)
            && !accept_via_enter_pre
            && editor_autocomplete::should_accept_on_enter(tabular)
        {
            accepted = editor_autocomplete::accept_current_suggestion(tabular);
        }
        // Skip Tab acceptance here if already processed earlier
        if tab_pressed_pre && !accept_via_tab_pre {
            accepted |= editor_autocomplete::accept_current_suggestion(tabular);
        }
        if accepted {
            log::debug!(
                "Autocomplete accepted via {}",
                if tab_pressed_pre {
                    "Tab"
                } else {
                    "Enter(post)"
                }
            );
            // Clean up potential inserted tab characters or spaces from editor before replacement
            // Detect diff compared to pre_text
            if tabular.editor.text.contains('\t') {
                // Remove a lone tab right before cursor via rope edit if exists
                let cur = tabular.cursor_position.min(tabular.editor.text.len());
                if cur > 0 && tabular.editor.text.as_bytes().get(cur - 1) == Some(&b'\t') {
                    let start = cur - 1;
                    tabular.editor.apply_single_replace(start..cur, "");
                    tabular.cursor_position = tabular.cursor_position.saturating_sub(1);
                }
            }
            // Remove four leading spaces sequence before cursor (indent) if present
            let cur = tabular.cursor_position.min(tabular.editor.text.len());
            if cur >= 4 && &tabular.editor.text[cur - 4..cur] == "    " {
                let start = cur - 4;
                tabular.editor.apply_single_replace(start..cur, "");
                tabular.cursor_position = tabular.cursor_position.saturating_sub(4);
            }
            // Update internal egui state for cursor after Enter accept path
            let id = response.id;
            // Apply collapsed caret directly via set_ccursor_range equivalent
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let ci = to_char_index(&tabular.editor.text, tabular.cursor_position);
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
            state.store(ui.ctx(), id);
            // Ensure caret stays active after acceptance
            let clamped = tabular.cursor_position.min(tabular.editor.text.len());
            tabular.pending_cursor_set = Some(clamped);
            tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(12);
            // Re-focus editor so Tab doesn't move focus away
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
            request_scroll_to_cursor = true;
        }
        if input.key_pressed(egui::Key::Escape) {
            tabular.show_autocomplete = false;
        }
    }

    // Update suggestions saat kursor bergerak kiri/kanan (tanpa perubahan teks)
    // DISABLED: Arrow key updates cause freeze - just hide popup instead
    let moved_lr =
        input.key_pressed(egui::Key::ArrowLeft) || input.key_pressed(egui::Key::ArrowRight);
    if moved_lr && !accept_via_tab_pre && !accept_via_enter_pre {
        // Hide autocomplete when navigating with arrows to avoid stale position
        tabular.show_autocomplete = false;
        tabular.suppress_editor_arrow_once = false;
    }

    // Index Check: status index statement di kursor (panel terpisah dari autocomplete)
    {
        let cursor_char_idx = {
            let s = &tabular.editor.text;
            let clamp = tabular.cursor_position.min(s.len());
            s[..clamp].chars().count()
        };
        let caret_line_rect = galley
            .pos_from_cursor(CCursor::new(cursor_char_idx))
            .translate(galley_pos.to_vec2());
        let line_h = ui.text_style_height(&egui::TextStyle::Monospace);
        let anchor = egui::pos2(
            response.rect.left() + 48.0,
            caret_line_rect.top() + line_h + 6.0,
        );
        // Offset dari frame sebelumnya; abaikan bila teks sudah berubah bentuk
        let stmt_line_end = crate::index_check::statement_start(tabular)
            .filter(|&b| tabular.editor.text.is_char_boundary(b))
            .map(|b| {
                let ci = tabular.editor.text[..b].chars().count();
                galley
                    .pos_from_cursor(CCursor::new(ci))
                    .translate(galley_pos.to_vec2())
                    .left_top()
            });
        let visible = response.rect.intersect(ui.clip_rect());
        crate::index_check::show(tabular, ui, anchor, stmt_line_end, line_h, visible);
    }

    // Render autocomplete popup positioned under cursor
    if tabular.show_autocomplete && !tabular.autocomplete_suggestions.is_empty() {
        let cursor_char_idx = {
            let s = &tabular.editor.text;
            let clamp = tabular.cursor_position.min(s.len());
            s[..clamp].chars().count()
        };
        let caret_cursor = CCursor::new(cursor_char_idx);
        let caret_line_rect = galley
            .pos_from_cursor(caret_cursor)
            .translate(galley_pos.to_vec2());
        let line_h = ui.text_style_height(&egui::TextStyle::Monospace);
        let pos = egui::pos2(caret_line_rect.left(), caret_line_rect.top() + line_h + 3.0);
        editor_autocomplete::render_autocomplete(tabular, ui, pos);
    }

    if autocomplete_was_visible_at_start && !tabular.show_autocomplete {
        ui.memory_mut(|m| m.request_focus(response.id));
        tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(8);
        ui.ctx().request_repaint();
    }

    // Ghost text AI inline: lacak ketikan, debounce, poll respons, gambar saran.
    crate::editor_ghost::update_after_render(
        tabular,
        ui,
        &galley,
        galley_pos,
        text_clip_rect,
        egui::FontId::monospace(effective_font_size),
        response.has_focus(),
    );

    // ── Inline AI block response polling ──────────────────────────────────────
    // Check if an in-flight inline AI request has a response ready and replace the placeholder.
    let inline_result = {
        if let Some((block_hash, placeholder_start, placeholder_end, ref rx)) =
            tabular.ai_inline_receiver
        {
            match rx.try_recv() {
                Ok(result) => Some((block_hash, placeholder_start, placeholder_end, result)),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint();
                    None
                }
                Err(_) => Some((
                    block_hash,
                    placeholder_start,
                    placeholder_end,
                    Err("Inline AI channel closed".to_string()),
                )),
            }
        } else {
            None
        }
    };
    if let Some((block_hash, placeholder_start, placeholder_end, result)) = inline_result {
        tabular.ai_inline_receiver = None;
        tabular.ai_inline_processed.insert(block_hash);
        let response_text = match result {
            Ok(text) => format_ai_response_as_sql(&text),
            Err(e) => format!("-- AI Error: {}\n", e),
        };
        let start = placeholder_start.min(tabular.editor.text.len());
        let end = placeholder_end.min(tabular.editor.text.len());
        tabular
            .editor
            .text
            .replace_range(start..end, &response_text);
        let new_cursor = start + response_text.len();
        tabular.cursor_position = new_cursor;
        tabular.selection_start = new_cursor;
        tabular.selection_end = new_cursor;
        tabular.editor.mark_text_modified();
        tabular.highlight_cache.clear();
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            tab.content = tabular.editor.text.clone();
            tab.is_modified = true;
        }
        request_scroll_to_cursor = true;
        ui.ctx().request_repaint();
    }

    // FINAL SCROLL LOGIC: Check if we need to scroll to cursor at the end of the frame
    // This is the most reliable place as all logic (key presses, changes, etc.) has finished.
    // We also compensate for stale galley layout if a newline was just inserted.
    if request_scroll_to_cursor {
        let caret_b = tabular.cursor_position.min(tabular.editor.text.len());
        let caret_char_idx = {
            let s = &tabular.editor.text;
            let clamp = caret_b.min(s.len());
            s[..clamp].chars().count()
        };
        let caret_cursor = CCursor::new(caret_char_idx);
        let caret_line_rect = galley
            .pos_from_cursor(caret_cursor)
            .translate(galley_pos.to_vec2());

        let line_height = ui.text_style_height(&egui::TextStyle::Monospace);
        let mut caret_rect = egui::Rect::from_min_max(
            egui::pos2(caret_line_rect.left(), caret_line_rect.top()),
            egui::pos2(
                caret_line_rect.left() + 2.0,
                caret_line_rect.top() + line_height,
            ),
        );

        // Compensation: If we just inserted a newline, the galley we have is STALE (doesn't have the new line).
        // The caret position has already advanced to the next line in the text buffer,
        // but the galley visual layout thinks it's still on the old line or somewhere else.
        // We heuristically shift the target rect DOWN by one line height to ensure the scroll view accommodates the new line.
        if inserted_newline_this_frame {
            caret_rect = caret_rect.translate(egui::vec2(0.0, line_height));
            log::debug!(
                "↵ Enter pressed: Shifting scroll target down by {}px to compensate for layout lag",
                line_height
            );
        }

        // Using Align::Center usually gives better context than Bottom/Top which might auto-shrink weirdly
        ui.scroll_to_rect(caret_rect, None);
        log::debug!(
            "📜 Requesting scroll to {:?} (newline={})",
            caret_rect,
            inserted_newline_this_frame
        );
    }

    // Render floating Find & Replace panel overlay
    if tabular.advanced_editor.show_find_replace {
        render_find_replace_floating_panel(tabular, ui, response.rect);
    }
    if tabular.advanced_editor.show_goto_line {
        render_goto_line_popup(tabular, ui);
    }
    if tabular.show_bookmark_list {
        render_bookmark_list_popup(tabular, ui);
    }
}

// ─── Inline --AI...-- block helpers ──────────────────────────────────────────

/// Detect if Enter was just pressed after typing the closing `--` line inside a `--AI ... --` block.
/// Cursor is now at the beginning of the freshly created empty line.
/// Returns `(block_hash, prompt_text)` when a valid, unprocessed block is found.
fn detect_ai_block_closed_by_enter(tabular: &window_egui::Tabular) -> Option<(u64, String)> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let text = &tabular.editor.text;
    let cursor = tabular.cursor_position.min(text.len());

    // cursor is at the start of a new empty line after Enter.
    // The line we just left is at [prev_line_start .. cursor-1).
    if cursor == 0 {
        return None;
    }
    let prev_nl = cursor - 1; // byte index of the '\n' we just inserted
    // Find the line before that '\n'
    let prev_line_end = prev_nl;
    let prev_line_start = text[..prev_line_end]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    let prev_line = &text[prev_line_start..prev_line_end];

    // The closing marker must be exactly "--"
    if prev_line.trim() != "--" {
        return None;
    }

    // Walk backwards through lines to collect prompt and find opening --AI
    if prev_line_start == 0 {
        return None;
    }
    let mut search_end = prev_line_start - 1; // byte just before the '\n' of prev_line
    let mut prompt_lines: Vec<&str> = Vec::new();
    let block_close_start = prev_line_start; // byte start of the "--" line

    loop {
        let line_end = search_end;
        let line_start = text[..line_end].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let line = &text[line_start..line_end];
        let trimmed = line.trim();

        if trimmed == "--AI" || trimmed.starts_with("--AI ") || trimmed.starts_with("--AI\t") {
            // Found the opening marker
            if prompt_lines.is_empty() {
                return None; // nothing between the markers
            }
            prompt_lines.reverse();
            let prompt = prompt_lines.join("\n");

            // Hash the block so we can track it and avoid re-sending
            let block_text = &text[line_start..block_close_start];
            let mut hasher = DefaultHasher::new();
            block_text.hash(&mut hasher);
            let block_hash = hasher.finish();

            if tabular.ai_inline_processed.contains(&block_hash) {
                return None;
            }

            return Some((block_hash, prompt));
        }

        // Stop on nested / extra markers to avoid runaway scanning
        if trimmed == "--" || trimmed.starts_with("--AI") {
            break;
        }

        prompt_lines.push(line);

        if line_start == 0 {
            break;
        }
        search_end = line_start - 1;
    }

    None
}

/// Format an AI response for inline insertion into a SQL editor.
/// - Lines inside ```sql / ``` fences are inserted as plain SQL.
/// - Lines outside fences (explanatory text) are prefixed with `-- ` to make them SQL comments.
/// - A trailing newline is always appended.
fn format_ai_response_as_sql(text: &str) -> String {
    let mut out = String::new();
    let mut in_code_block = false;

    for line in text.lines() {
        let trimmed = line.trim();

        // Opening fence
        if !in_code_block && (trimmed.starts_with("```sql") || trimmed == "```") {
            in_code_block = true;
            continue; // skip the fence line itself
        }
        // Closing fence
        if in_code_block && trimmed == "```" {
            in_code_block = false;
            continue;
        }

        if in_code_block {
            // Raw SQL — keep indentation as-is
            out.push_str(line);
            out.push('\n');
        } else if trimmed.is_empty() {
            // Blank line outside code — emit one empty line (collapse multiple blanks)
            if !out.ends_with("\n\n") && !out.is_empty() {
                out.push('\n');
            }
        } else {
            // Explanatory text — convert to SQL comment; strip markdown backticks
            let clean = trimmed.replace('`', "");
            out.push_str("-- ");
            out.push_str(&clean);
            out.push('\n');
        }
    }

    // Ensure exactly one trailing newline
    let body = out.trim_end_matches('\n');
    format!("{}\n", body)
}

// ─── AI Assistant Panel ───────────────────────────────────────────────────────
//
// Panel chat di sisi kanan. Backend (HTTP API atau CLI agent) dipilih di
// Settings; panel hanya mem-poll `AgentEvent` dan menerapkan blok live edit
// (`sql tabular:tab=…`) ke tab editor saat streaming.

/// Aksi yang dikumpulkan saat menggambar transkrip dan dijalankan setelahnya,
/// karena transkrip dipinjam selama render.
enum AiPanelAction {
    Copy(String),
    InsertAtCursor(String),
    ApplyEdit(usize, usize),
    RevertEdit(usize, usize),
    /// Isi input composer (contoh prompt di empty state).
    SetInput(String),
    /// Simpan jawaban (index pesan) sebagai catatan memory di vault Obsidian.
    SaveToVault(usize),
    /// Approve / Deny pemanggilan tool MCP luar: (call_id, approve).
    ToolDecision(String, bool),
}

/// Judul + isi catatan memory dari satu jawaban assistant: pertanyaan user
/// yang mendahuluinya jadi judul dan ikut disimpan sebagai konteks.
fn ai_memory_note_from_chat(
    chat: &[crate::models::structs::AiChatMessage],
    mi: usize,
) -> Option<(String, String)> {
    use crate::models::structs::AiChatRole;

    let answer = chat.get(mi)?.text.trim();
    if answer.is_empty() {
        return None;
    }
    let question = chat[..mi]
        .iter()
        .rev()
        .find(|m| matches!(m.role, AiChatRole::User))
        .map(|m| m.text.trim())
        .unwrap_or_default();
    let title: String = question
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect();
    let content = if question.is_empty() {
        answer.to_string()
    } else {
        format!(
            "> [!question] Asked in Tabular\n> {}\n\n{answer}",
            question.replace('\n', "\n> ")
        )
    };
    Some((title, content))
}

fn ai_tab_index_by_id(tabular: &window_egui::Tabular, id: usize) -> Option<usize> {
    tabular.query_tabs.iter().position(|t| t.id == id)
}

fn ai_current_tab_text(tabular: &window_egui::Tabular, idx: usize) -> String {
    if idx == tabular.active_tab_index {
        tabular.editor.text.clone()
    } else {
        tabular
            .query_tabs
            .get(idx)
            .map(|t| t.content.clone())
            .unwrap_or_default()
    }
}

/// Tulis isi baru ke tab; bila tab itu aktif, buffer editor ikut diperbarui.
/// `record_undo` = true memakai `set_text` (satu entri undo); false menulis
/// langsung tanpa entri undo (dipakai saat streaming supaya undo stack tidak
/// penuh oleh potongan-potongan kecil).
pub(crate) fn ai_write_tab_content(
    tabular: &mut window_egui::Tabular,
    tab_index: usize,
    new_text: String,
    record_undo: bool,
) {
    if tab_index == tabular.active_tab_index {
        if record_undo {
            tabular.editor.set_text(new_text.clone());
        } else {
            tabular.editor.text = new_text.clone();
            tabular.editor.mark_text_modified();
        }
        let end = tabular.editor.text.len();
        tabular.cursor_position = end;
        tabular.selection_start = end;
        tabular.selection_end = end;
        tabular.highlight_cache.clear();
        tabular.last_highlight_hash = None;
        tabular.sql_semantic_snapshot = None;
    }
    if let Some(tab) = tabular.query_tabs.get_mut(tab_index) {
        tab.content = new_text;
        tab.is_modified = true;
    }
}

fn ai_handle_live_edit_event(
    tabular: &mut window_egui::Tabular,
    ev: crate::agent::live_edit::LiveEditEvent,
) {
    use crate::agent::live_edit::{LiveEditEvent, LiveEditMode, LiveEditRecord, compose};
    use crate::models::structs::ActiveLiveEdit;

    match ev {
        LiveEditEvent::Begin { tab_id, mode } => {
            let idx = ai_tab_index_by_id(tabular, tab_id)
                .filter(|&i| crate::gui_glue::ai::is_sql_tab(&tabular.query_tabs[i]));
            let active = match idx {
                Some(i) => {
                    let is_active = i == tabular.active_tab_index;
                    let original = ai_current_tab_text(tabular, i);
                    let selection = if is_active {
                        (tabular.selection_start, tabular.selection_end)
                    } else {
                        (0, 0)
                    };
                    let mut mode = mode;
                    let mut note = None;
                    if mode == LiveEditMode::Selection && (!is_active || selection.0 >= selection.1)
                    {
                        mode = LiveEditMode::Replace;
                        note = Some(
                            "No selection in that tab; the whole tab was replaced instead."
                                .to_string(),
                        );
                    }
                    let auto = tabular.ai_cli_auto_apply_edits;
                    if !auto {
                        note = Some(
                            "Live edit is off; press Apply to write it into the tab.".to_string(),
                        );
                    }
                    ActiveLiveEdit {
                        tab_id,
                        tab_title: tabular.query_tabs[i].title.clone(),
                        mode,
                        original: original.clone(),
                        selection,
                        last_applied: original,
                        aborted: !auto,
                        note,
                    }
                }
                None => ActiveLiveEdit {
                    tab_id,
                    tab_title: format!("tab {tab_id}"),
                    mode,
                    original: String::new(),
                    selection: (0, 0),
                    last_applied: String::new(),
                    aborted: true,
                    note: Some("Tab not found or not a SQL tab.".to_string()),
                },
            };
            tabular.ai_live_edit_active = Some(active);
        }
        LiveEditEvent::Progress { tab_id, body } => {
            let Some(mut active) = tabular.ai_live_edit_active.take() else {
                return;
            };
            if active.tab_id == tab_id && !active.aborted {
                match ai_tab_index_by_id(tabular, tab_id) {
                    Some(idx) => {
                        if ai_current_tab_text(tabular, idx) != active.last_applied {
                            active.aborted = true;
                            active.note = Some(
                                "Stopped writing: the tab was edited while the agent was streaming.".to_string(),
                            );
                            tabular.toasts.warning(format!(
                                "AI edit to \"{}\" paused: tab changed during streaming",
                                active.tab_title
                            ));
                        } else {
                            let new_text =
                                compose(active.mode, &active.original, active.selection, &body);
                            ai_write_tab_content(tabular, idx, new_text.clone(), false);
                            active.last_applied = new_text;
                        }
                    }
                    None => {
                        active.aborted = true;
                        active.note =
                            Some("Tab was closed while the agent was writing.".to_string());
                    }
                }
            }
            tabular.ai_live_edit_active = Some(active);
        }
        LiveEditEvent::End { tab_id, body, .. } => {
            let Some(active) = tabular.ai_live_edit_active.take() else {
                return;
            };
            let final_text = compose(active.mode, &active.original, active.selection, &body);
            let mut applied = false;
            if !active.aborted
                && let Some(idx) = ai_tab_index_by_id(tabular, tab_id)
                && ai_current_tab_text(tabular, idx) == active.last_applied
            {
                // Kembalikan dulu ke isi awal secara diam-diam supaya seluruh
                // edit tercatat sebagai satu entri undo.
                if idx == tabular.active_tab_index {
                    tabular.editor.text = active.original.clone();
                    tabular.editor.mark_text_modified();
                }
                ai_write_tab_content(tabular, idx, final_text.clone(), true);
                applied = true;
            }
            let record = LiveEditRecord {
                tab_id,
                tab_title: active.tab_title,
                mode: active.mode,
                original: active.original,
                applied_text: final_text,
                applied,
                reverted: false,
                note: active.note,
            };
            if let Some(msg) = tabular.ai_chat.last_mut() {
                msg.edits.push(record);
            }
        }
    }
}

fn ai_feed_live_edit(tabular: &mut window_egui::Tabular, delta: &str) {
    let Some(mut parser) = tabular.ai_live_edit_parser.take() else {
        return;
    };
    let events = parser.feed(delta);
    tabular.ai_live_edit_parser = Some(parser);
    for ev in events {
        ai_handle_live_edit_event(tabular, ev);
    }
}

/// Terapkan satu event backend. Mengembalikan `true` bila giliran selesai.
fn ai_handle_agent_event(
    tabular: &mut window_egui::Tabular,
    ev: crate::agent::harness::AgentEvent,
) -> bool {
    use crate::agent::harness::AgentEvent;
    match ev {
        AgentEvent::Session(id) => {
            if let Some(crate::config::ChatTarget::Cli(kind)) = tabular.ai_turn_target {
                tabular.ai_session = Some(crate::models::structs::AgentSession { kind, id });
            }
            false
        }
        AgentEvent::TextDelta(delta) => {
            if let Some(msg) = tabular.ai_chat.last_mut() {
                msg.text.push_str(&delta);
            }
            ai_feed_live_edit(tabular, &delta);
            false
        }
        AgentEvent::ToolUse(name) => {
            if let Some(msg) = tabular.ai_chat.last_mut()
                && msg.tool_activity.last() != Some(&name)
            {
                msg.tool_activity.push(name);
            }
            false
        }
        AgentEvent::Progress(step) => {
            if let Some(msg) = tabular.ai_chat.last_mut() {
                let existing_idx = msg.progress_steps.iter().position(|s| {
                    if let (Some(a), Some(b)) = (s.step_index, step.step_index) {
                        a == b
                            && (s.tool_name == step.tool_name || s.description == step.description)
                    } else {
                        s.description == step.description
                    }
                });

                if let Some(idx) = existing_idx {
                    msg.progress_steps[idx].status = step.status;
                    msg.progress_steps[idx].description = step.description;
                    if step.detail.is_some() {
                        msg.progress_steps[idx].detail = step.detail;
                    }
                } else {
                    if step.status == crate::agent::harness::ProgressStatus::Active {
                        for prev in &mut msg.progress_steps {
                            if prev.status == crate::agent::harness::ProgressStatus::Active {
                                prev.status = crate::agent::harness::ProgressStatus::Done;
                            }
                        }
                    }
                    msg.progress_steps.push(step);
                }
            }
            false
        }
        AgentEvent::Done { text, usage } => {
            let mut late_text: Option<String> = None;
            if let Some(msg) = tabular.ai_chat.last_mut() {
                if msg.text.trim().is_empty() && !text.trim().is_empty() {
                    msg.text = text.clone();
                    late_text = Some(text);
                }
                msg.usage = usage;
                msg.streaming = false;
                for step in &mut msg.progress_steps {
                    if step.status == crate::agent::harness::ProgressStatus::Active {
                        step.status = crate::agent::harness::ProgressStatus::Done;
                    }
                }
            }
            if let Some(t) = late_text {
                ai_feed_live_edit(tabular, &t);
            }
            true
        }
        AgentEvent::Error(e) => {
            if let Some(msg) = tabular.ai_chat.last_mut() {
                msg.error = Some(e.clone());
                msg.streaming = false;
                if let Some(step) = msg
                    .progress_steps
                    .iter_mut()
                    .rev()
                    .find(|s| s.status == crate::agent::harness::ProgressStatus::Active)
                {
                    step.status = crate::agent::harness::ProgressStatus::Error;
                    if step.detail.is_none() {
                        step.detail = Some(e);
                    }
                }
            }
            true
        }
    }
}

fn ai_finish_turn(tabular: &mut window_egui::Tabular) {
    crate::window_egui::ai_mcp_ui::poll_tool_updates(tabular);
    crate::window_egui::ai_mcp_ui::end_tool_turn(tabular);
    tabular.ai_turn_target = None;
    if let Some(mut parser) = tabular.ai_live_edit_parser.take() {
        for ev in parser.finish() {
            ai_handle_live_edit_event(tabular, ev);
        }
    }
    tabular.ai_live_edit_active = None;
    tabular.ai_cancel = None;
    tabular.ai_context_job = None;
    tabular.ai_stream_receiver = None;
    tabular.ai_is_loading = false;
    if let Some(msg) = tabular.ai_chat.last_mut() {
        msg.streaming = false;
        for step in &mut msg.progress_steps {
            if step.status == crate::agent::harness::ProgressStatus::Active {
                step.status = crate::agent::harness::ProgressStatus::Done;
            }
        }
    }
    ai_record_turn_to_engram(tabular);
    // K6: simpan sesi setelah tiap giliran selesai.
    tabular.ai_history_autosave();
}

/// Catat giliran yang selesai tanpa error (pertanyaan + jawaban) ke Engram.
fn ai_record_turn_to_engram(tabular: &window_egui::Tabular) {
    let n = tabular.ai_chat.len();
    if n < 2 {
        return;
    }
    let (question, answer) = (&tabular.ai_chat[n - 2], &tabular.ai_chat[n - 1]);
    if !matches!(question.role, crate::models::structs::AiChatRole::User) || answer.error.is_some()
    {
        return;
    }
    let project = crate::window_egui::project_ui::current_project(tabular).map(|p| p.name.clone());
    crate::engram::record_chat(project.as_deref(), &question.text, &answer.text);
}

fn ai_poll_stream(tabular: &mut window_egui::Tabular, ctx: &egui::Context) {
    let Some(rx) = tabular.ai_stream_receiver.take() else {
        return;
    };
    crate::window_egui::ai_mcp_ui::poll_tool_updates(tabular);
    let mut finished = false;
    loop {
        match rx.try_recv() {
            Ok(ev) => {
                if ai_handle_agent_event(tabular, ev) {
                    finished = true;
                    break;
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => break,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if let Some(msg) = tabular.ai_chat.last_mut()
                    && msg.streaming
                {
                    msg.error
                        .get_or_insert_with(|| "The AI backend stopped unexpectedly.".to_string());
                }
                finished = true;
                break;
            }
        }
    }
    if finished {
        ai_finish_turn(tabular);
    } else {
        tabular.ai_stream_receiver = Some(rx);
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
    }
}

fn ai_send_message(tabular: &mut window_egui::Tabular) {
    use crate::models::structs::{AiChatMessage, AiChatRole};

    let text = tabular.ai_input.trim().to_string();
    if text.is_empty() || tabular.ai_stream_receiver.is_some() || tabular.ai_context_job.is_some() {
        return;
    }
    let target = tabular.effective_chat_target();
    if let Err(e) = crate::gui_glue::ai::backend_ready_for(tabular, target) {
        tabular.ai_error = Some(e);
        return;
    }
    tabular.ai_obsidian_save_message = None;
    let cfg = crate::gui_glue::ai::chat_backend_for(tabular, target);
    let native_session = crate::ai_assistant::session_for(tabular.ai_session.as_ref(), target);
    let has_native_session = native_session.is_some();
    let parts =
        crate::gui_glue::ai::build_chat_prompt_parts(tabular, &cfg, &text, has_native_session);
    let agent_label = crate::gui_glue::ai::backend_label_for(tabular, target);

    let initial_step = match cfg.backend {
        crate::config::AiBackend::Api => crate::agent::harness::ProgressStep {
            step_index: Some(1),
            description: format!("Connecting to {}…", cfg.provider.display_name()),
            detail: None,
            status: crate::agent::harness::ProgressStatus::Active,
            tool_name: Some("api_call".to_string()),
        },
        crate::config::AiBackend::Cli => crate::agent::harness::ProgressStep {
            step_index: Some(0),
            description: format!("Starting {} agent…", cfg.cli.kind.display_name()),
            detail: None,
            status: crate::agent::harness::ProgressStatus::Active,
            tool_name: None,
        },
    };

    tabular.ai_chat.push(AiChatMessage {
        role: AiChatRole::User,
        text,
        ..Default::default()
    });
    tabular.ai_chat.push(AiChatMessage {
        role: AiChatRole::Assistant,
        streaming: true,
        agent_label: Some(agent_label),
        progress_steps: vec![initial_step],
        ..Default::default()
    });
    tabular.ai_input.clear();
    tabular.ai_error = None;
    tabular.ai_turn_target = Some(target);

    let session_id = native_session.map(|s| s.to_string());
    // Konteks tambahan (relasi, API, kode, git, history) dirakit di thread
    // latar; giliran dikirim begitu konteks siap.
    crate::window_egui::ai_context_jobs::start(tabular, cfg, parts, session_id);
}

/// "Review with AI" (K8): kirim SQL terpilih (atau statement di kursor, atau
/// seluruh tab) ke panel AI Assistant dengan prompt review, memakai backend
/// chat yang sedang dipilih. Panel dibuka bila tertutup.
pub(crate) fn ai_review_sql(tabular: &mut window_egui::Tabular, selected: String) {
    let mut sql = selected.trim().to_string();
    if sql.is_empty() {
        sql = extract_query_from_cursor(tabular).trim().to_string();
    }
    if sql.is_empty() {
        sql = tabular.editor.text.trim().to_string();
    }
    if sql.is_empty() {
        tabular.toasts.info("Write or select some SQL to review.");
        return;
    }
    let engine = window_egui::ai_fix::active_engine(tabular);
    tabular.show_ai_panel = true;
    tabular.ai_input = crate::ai_query_fix::review_prompt(&sql, engine);
    if tabular.ai_stream_receiver.is_some() {
        // Giliran lain masih berjalan: prompt disiapkan, user kirim sendiri.
        tabular.toasts.info(
            "The AI Assistant is still answering. The review request is ready in the chat box.",
        );
        return;
    }
    log::info!("[AI] review SQL dikirim ke panel AI Assistant");
    ai_send_message(tabular);
}

fn ai_stop_turn(tabular: &mut window_egui::Tabular) {
    if crate::window_egui::ai_context_jobs::cancel(tabular) {
        // Konteks masih dirakit; giliran belum sampai ke backend.
        if let Some(msg) = tabular.ai_chat.last_mut()
            && msg.streaming
        {
            msg.error = Some("Stopped by user.".to_string());
        }
        ai_finish_turn(tabular);
        return;
    }
    if let Some(cancel) = &tabular.ai_cancel {
        // Thread pembaca akan mengirim Error("Stopped by user.") lalu selesai.
        cancel.cancel();
    } else if tabular.ai_stream_receiver.is_some() {
        if let Some(msg) = tabular.ai_chat.last_mut()
            && msg.streaming
        {
            msg.error = Some("Stopped by user.".to_string());
        }
        ai_finish_turn(tabular);
    }
}

pub(crate) fn ai_new_chat(tabular: &mut window_egui::Tabular) {
    ai_stop_turn(tabular);
    tabular.ai_history_detach();
    tabular.ai_chat.clear();
    tabular.ai_session = None;
    tabular.ai_turn_target = None;
    tabular.ai_error = None;
}

/// Ambil semua blok ```sql dari jawaban (termasuk blok live edit); bila tidak
/// ada, kembalikan teks apa adanya.
fn ai_extract_sql_blocks(text: &str) -> String {
    let mut out = String::new();
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_block && trimmed.starts_with("```") {
            let info = trimmed.trim_start_matches('`').trim().to_ascii_lowercase();
            if info.is_empty() || info.starts_with("sql") || info.contains("tabular:tab=") {
                in_block = true;
            }
            continue;
        }
        if in_block && trimmed == "```" {
            in_block = false;
            if !out.ends_with("\n\n") {
                out.push('\n');
            }
            continue;
        }
        if in_block {
            out.push_str(line);
            out.push('\n');
        }
    }
    let out = out.trim_end().to_string();
    if out.is_empty() {
        text.trim().to_string()
    } else {
        out
    }
}

fn ai_apply_edit_record(
    tabular: &mut window_egui::Tabular,
    msg_idx: usize,
    edit_idx: usize,
    revert: bool,
) {
    let Some(rec) = tabular
        .ai_chat
        .get(msg_idx)
        .and_then(|m| m.edits.get(edit_idx))
        .cloned()
    else {
        return;
    };
    let Some(idx) = ai_tab_index_by_id(tabular, rec.tab_id) else {
        tabular
            .toasts
            .error(format!("Tab \"{}\" is no longer open", rec.tab_title));
        return;
    };
    let new_text = if revert {
        rec.original.clone()
    } else {
        rec.applied_text.clone()
    };
    ai_write_tab_content(tabular, idx, new_text, true);
    if let Some(r) = tabular
        .ai_chat
        .get_mut(msg_idx)
        .and_then(|m| m.edits.get_mut(edit_idx))
    {
        r.applied = !revert;
        r.reverted = revert;
    }
    if revert {
        tabular
            .toasts
            .info(format!("Reverted AI edit in \"{}\"", rec.tab_title));
    } else {
        tabular
            .toasts
            .success(format!("Applied AI edit to \"{}\"", rec.tab_title));
    }
}

// ─── Rapikan markdown jawaban (khusus tampilan) ─────────────────────────────

/// Rapikan markdown jawaban AI khusus untuk tampilan; `msg.text` asli tidak
/// diubah (live edit, Copy, Insert SQL, dan export tetap memakai teks mentah).
///
/// `egui_commonmark` merender isi list item di dalam `horizontal_wrapped`,
/// sehingga code block di dalam bullet hanya mendapat sisa lebar baris dan
/// terpotong menjadi kolom sempit. Karena itu:
/// 1. fenced code block yang ter-indent (di dalam list) di-dedent ke kolom 0,
///    begitu juga lanjutan item setelahnya, agar blok mendapat lebar penuh;
/// 2. inline code SQL yang panjang dipromosikan menjadi blok ```sql.
fn ai_normalize_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    // (karakter fence, panjang fence, indentasi pembuka)
    let mut fence: Option<(char, usize, usize)> = None;
    // Indentasi yang ikut dibuang dari baris lanjutan setelah blok di-dedent.
    let mut carry: Option<usize> = None;

    for raw in text.lines() {
        let body = raw.trim_start();

        if let Some((ch, len, indent)) = fence {
            if ai_is_fence_close(body, ch, len) {
                out.push_str(body.trim_end());
                out.push('\n');
                if indent > 0 {
                    out.push('\n');
                    carry = Some(indent);
                }
                fence = None;
            } else {
                out.push_str(ai_strip_indent(raw, indent));
                out.push('\n');
            }
            continue;
        }

        if let Some((ch, len)) = ai_fence_open(body) {
            let indent = ai_indent_width(raw);
            if indent > 0 && !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(body.trim_end());
            out.push('\n');
            fence = Some((ch, len, indent));
            continue;
        }

        let mut line = raw;
        if let Some(c) = carry
            && !raw.trim().is_empty()
        {
            if ai_indent_width(raw) >= c {
                line = ai_strip_indent(raw, c);
            } else {
                carry = None;
            }
        }

        match ai_promote_inline_sql(line) {
            Some(promoted) => out.push_str(&promoted),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Lebar indentasi awal baris (tab dihitung 4 kolom).
fn ai_indent_width(line: &str) -> usize {
    let mut col = 0;
    for c in line.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col += 4,
            _ => break,
        }
    }
    col
}

/// Buang indentasi awal hingga `width` kolom.
fn ai_strip_indent(line: &str, width: usize) -> &str {
    let mut col = 0;
    for (i, c) in line.char_indices() {
        if col >= width {
            return &line[i..];
        }
        match c {
            ' ' => col += 1,
            '\t' => col += 4,
            _ => return &line[i..],
        }
    }
    ""
}

/// Pembuka fence: (karakter, panjang) bila `body` diawali ``` atau ~~~.
fn ai_fence_open(body: &str) -> Option<(char, usize)> {
    let ch = body.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let len = body.chars().take_while(|c| *c == ch).count();
    if len < 3 || (ch == '`' && body[len..].contains('`')) {
        return None;
    }
    Some((ch, len))
}

fn ai_is_fence_close(body: &str, ch: char, len: usize) -> bool {
    let run = body.chars().take_while(|c| *c == ch).count();
    run >= len && body[run..].trim().is_empty()
}

/// Inline code yang layak jadi blok: statement SQL utuh yang panjang.
/// Potongan pendek (nama tabel, `SELECT id FROM t`) tetap inline.
fn ai_is_long_sql(code: &str) -> bool {
    const MIN_CHARS: usize = 80;
    code.trim().chars().count() >= MIN_CHARS && ai_starts_with_sql_keyword(code)
}

/// Kata pertama `code` adalah keyword pembuka statement SQL.
fn ai_starts_with_sql_keyword(code: &str) -> bool {
    const KEYWORDS: [&str; 12] = [
        "SELECT", "WITH", "INSERT", "UPDATE", "DELETE", "CREATE", "ALTER", "DROP", "TRUNCATE",
        "EXPLAIN", "SHOW", "SET",
    ];
    let first = code.split_whitespace().next().unwrap_or("");
    KEYWORDS.iter().any(|k| first.eq_ignore_ascii_case(k))
}

// ─── Render markdown berwarna ───────────────────────────────────────────────

/// Potongan jawaban untuk dirender. Judul dan code block tingkat atas digambar
/// sendiri (berwarna, dengan syntax highlight); sisanya ke `egui_commonmark`.
#[derive(Debug, PartialEq)]
enum AiMdBlock {
    Prose(String),
    Heading { level: u8, text: String },
    Code { lang: String, code: String },
}

/// Pecah markdown (yang sudah dinormalisasi) menjadi prosa, judul, dan code
/// block. Hanya fence/judul di kolom 0 yang dipisah; blok di dalam list atau
/// blockquote tetap bagian dari prosa. Fence yang belum tertutup (masih
/// streaming) tetap menjadi `Code`.
fn ai_split_markdown_blocks(text: &str) -> Vec<AiMdBlock> {
    fn flush(prose: &mut String, blocks: &mut Vec<AiMdBlock>) {
        let trimmed = prose.trim_matches('\n');
        if !trimmed.trim().is_empty() {
            blocks.push(AiMdBlock::Prose(trimmed.to_string()));
        }
        prose.clear();
    }

    let mut blocks = Vec::new();
    let mut prose = String::new();
    // (karakter fence, panjang fence, bahasa, isi)
    let mut code: Option<(char, usize, String, String)> = None;

    for line in text.lines() {
        if let Some((ch, len, lang, body)) = &mut code {
            if ai_is_fence_close(line.trim_start(), *ch, *len) {
                blocks.push(AiMdBlock::Code {
                    lang: std::mem::take(lang),
                    code: std::mem::take(body),
                });
                code = None;
            } else {
                if !body.is_empty() {
                    body.push('\n');
                }
                body.push_str(line);
            }
            continue;
        }
        if let Some((ch, len)) = ai_fence_open(line) {
            flush(&mut prose, &mut blocks);
            let lang = line[len..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            code = Some((ch, len, lang, String::new()));
            continue;
        }
        if let Some((level, title)) = ai_parse_heading(line) {
            flush(&mut prose, &mut blocks);
            if !title.is_empty() {
                blocks.push(AiMdBlock::Heading { level, text: title });
            }
            continue;
        }
        prose.push_str(line);
        prose.push('\n');
    }
    if let Some((_, _, lang, body)) = code {
        blocks.push(AiMdBlock::Code { lang, code: body });
    }
    flush(&mut prose, &mut blocks);
    blocks
}

/// Judul ATX (`# Judul`) di kolom 0 → (level, teks tanpa penanda inline).
fn ai_parse_heading(line: &str) -> Option<(u8, String)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    // Judul digambar sebagai teks biasa, jadi penanda inline dibuang.
    let title = title.replace("**", "").replace("__", "").replace('`', "");
    Some((hashes as u8, title))
}

/// Bahasa code block diperlakukan sebagai SQL (label eksplisit, atau tanpa
/// label tetapi isinya diawali keyword SQL).
fn ai_is_sql_lang(lang: &str, code: &str) -> bool {
    matches!(
        lang,
        "sql"
            | "mysql"
            | "mariadb"
            | "postgres"
            | "postgresql"
            | "pgsql"
            | "plsql"
            | "tsql"
            | "sqlite"
            | "mssql"
    ) || (lang.is_empty() && ai_starts_with_sql_keyword(code))
}

/// Label dan warna badge bahasa di bilah judul code block.
fn ai_code_lang_badge(ctx: &egui::Context, lang: &str, code: &str) -> (String, egui::Color32) {
    use crate::window_egui::style;
    if ai_is_sql_lang(lang, code) {
        return ("SQL".to_string(), style::theme_info(ctx));
    }
    match lang {
        "" => ("CODE".to_string(), style::theme_muted_text(ctx)),
        "json" => ("JSON".to_string(), style::theme_warning(ctx)),
        "bash" | "sh" | "shell" | "zsh" | "console" | "curl" => {
            ("SHELL".to_string(), style::theme_success(ctx))
        }
        other => (other.to_ascii_uppercase(), style::ai_heading_color(ctx, 3)),
    }
}

/// Syntax highlight code block memakai highlighter yang sudah ada di app
/// (SQL = warna editor, JSON/kode = highlighter HTTP client).
fn ai_highlight_code(ui: &egui::Ui, lang: &str, code: &str) -> egui::text::LayoutJob {
    use crate::models::structs::CodeLang;

    let dark = ui.visuals().dark_mode;
    let font = egui::FontId::monospace(12.0);
    if ai_is_sql_lang(lang, code) {
        let mut job =
            crate::syntax_ts::highlight_text(code, crate::syntax_ts::LanguageKind::Sql, dark);
        crate::syntax_ts::apply_font(&mut job, &font);
        return job;
    }
    let code_lang = match lang {
        "json" => return crate::http_client::highlight_body_json(code, dark, font),
        "python" | "py" => Some(CodeLang::Python),
        "js" | "javascript" | "ts" | "typescript" | "jsx" | "tsx" => Some(CodeLang::JavaScript),
        "go" | "golang" => Some(CodeLang::Go),
        "php" => Some(CodeLang::Php),
        "rust" | "rs" => Some(CodeLang::Rust),
        "bash" | "sh" | "shell" | "zsh" | "console" | "curl" => Some(CodeLang::Curl),
        _ => None,
    };
    match code_lang {
        Some(cl) => crate::http_client::highlight_code(code, &cl, dark, font),
        None => egui::text::LayoutJob::simple(
            code.to_string(),
            font,
            ui.visuals().text_color(),
            f32::INFINITY,
        ),
    }
}

/// Code block sebagai kartu: bilah judul (bahasa + Copy/Insert) dan isi
/// ber-highlight yang bisa di-scroll ke samping alih-alih di-wrap.
fn ai_render_code_block(
    ui: &mut egui::Ui,
    id: (usize, usize),
    lang: &str,
    code: &str,
    actions: &mut Vec<AiPanelAction>,
) {
    use crate::window_egui::style;
    use egui_icons::icons;

    let ctx = ui.ctx().clone();
    let (label, badge) = ai_code_lang_badge(&ctx, lang, code);
    let is_sql = ai_is_sql_lang(lang, code);

    ui.add_space(4.0);
    egui::Frame::new()
        .fill(style::ai_code_bg(&ctx))
        .stroke(egui::Stroke::new(1.0, style::ai_border(&ctx)))
        .corner_radius(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;

            egui::Frame::new()
                .fill(style::ai_code_header_bg(&ctx))
                .corner_radius(egui::CornerRadius {
                    nw: 8,
                    ne: 8,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(egui::Margin {
                    left: 10,
                    right: 4,
                    top: 1,
                    bottom: 1,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(label).size(10.5).strong().color(badge));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if style::ai_icon_button(
                                ui,
                                icons::ICON_CONTENT_COPY.codepoint,
                                "Copy code",
                            )
                            .clicked()
                            {
                                actions.push(AiPanelAction::Copy(code.to_string()));
                            }
                            if is_sql
                                && style::ai_icon_button(
                                    ui,
                                    icons::ICON_INPUT.codepoint,
                                    "Insert at the cursor of the active tab",
                                )
                                .clicked()
                            {
                                actions.push(AiPanelAction::InsertAtCursor(code.to_string()));
                            }
                        });
                    });
                });

            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt(("ai_code_block", id.0, id.1))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(ai_highlight_code(ui, lang, code)).extend());
                        });
                });
        });
    ui.add_space(6.0);
}

fn ai_render_heading(ui: &mut egui::Ui, level: u8, text: &str, first: bool) {
    let color = crate::window_egui::style::ai_heading_color(ui.ctx(), level);
    let size = match level {
        1 => 17.0,
        2 => 15.5,
        3 => 14.0,
        _ => 13.0,
    };
    if !first {
        ui.add_space(if level <= 2 { 10.0 } else { 6.0 });
    }
    ui.add(egui::Label::new(egui::RichText::new(text).size(size).strong().color(color)).wrap());
    if level <= 2 {
        // Garis bawah tipis sewarna judul untuk memisahkan bagian.
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 0.0, color.gamma_multiply(0.35));
    }
    ui.add_space(4.0);
}

/// Warnai elemen inline prosa: link biru, **tebal** amber, `inline code` berlatar ungu tipis.
fn ai_tint_markdown_visuals(ui: &mut egui::Ui) {
    let dark = ui.visuals().dark_mode;
    let v = ui.visuals_mut();
    v.hyperlink_color = if dark {
        egui::Color32::from_rgb(96, 165, 250)
    } else {
        egui::Color32::from_rgb(37, 99, 235)
    };
    v.code_bg_color = if dark {
        egui::Color32::from_rgb(50, 40, 72)
    } else {
        egui::Color32::from_rgb(240, 233, 252)
    };
    // `RichText::strong()` memakai warna teks widget "active".
    v.widgets.active.fg_stroke.color = if dark {
        egui::Color32::from_rgb(251, 191, 36)
    } else {
        egui::Color32::from_rgb(180, 83, 9)
    };
}

/// Render jawaban: prosa lewat `egui_commonmark`, judul dan code block digambar sendiri.
fn ai_render_markdown(
    ui: &mut egui::Ui,
    mi: usize,
    text: &str,
    cache: &mut egui_commonmark::CommonMarkCache,
    actions: &mut Vec<AiPanelAction>,
) {
    for (bi, block) in ai_split_markdown_blocks(text).iter().enumerate() {
        match block {
            AiMdBlock::Prose(md) => {
                ui.scope(|ui| {
                    ai_tint_markdown_visuals(ui);
                    egui_commonmark::CommonMarkViewer::new()
                        .max_image_width(Some(320))
                        .show(ui, cache, md);
                });
            }
            AiMdBlock::Heading { level, text } => ai_render_heading(ui, *level, text, bi == 0),
            AiMdBlock::Code { lang, code } => {
                ai_render_code_block(ui, (mi, bi), lang, code, actions)
            }
        }
    }
}

/// Pecah baris yang berisi inline code SQL panjang menjadi teks + blok ```sql.
/// `None` bila tidak ada yang dipromosikan.
fn ai_promote_inline_sql(line: &str) -> Option<String> {
    // Baris tabel markdown dibiarkan: blok kode akan merusak tabelnya.
    if line.trim_start().starts_with('|') {
        return None;
    }
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut promoted = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let open_start = i;
        while i < bytes.len() && bytes[i] == b'`' {
            i += 1;
        }
        let run = i - open_start;
        // Penutup code span = deret backtick dengan panjang yang sama.
        let mut j = i;
        let mut close = None;
        while j < bytes.len() {
            if bytes[j] == b'`' {
                let s = j;
                while j < bytes.len() && bytes[j] == b'`' {
                    j += 1;
                }
                if j - s == run {
                    close = Some((s, j));
                    break;
                }
            } else {
                j += 1;
            }
        }
        let Some((close_start, close_end)) = close else {
            continue;
        };
        let code = &line[i..close_start];
        if ai_is_long_sql(code) {
            let seg = &line[last..open_start];
            // Segmen pertama mempertahankan indentasi/penanda list.
            let seg = if promoted { seg.trim() } else { seg.trim_end() };
            if !seg.trim().is_empty() {
                out.push_str(seg);
                out.push_str("\n\n");
            }
            out.push_str("```sql\n");
            out.push_str(code.trim());
            out.push_str("\n```\n\n");
            last = close_end;
            promoted = true;
        }
        i = close_end;
    }
    if !promoted {
        return None;
    }
    let rest = line[last..].trim();
    // Sisa yang hanya tanda baca (mis. titik penutup kalimat) dibuang.
    if rest.chars().any(char::is_alphanumeric) {
        out.push_str(rest);
    }
    Some(out.trim_end().to_string())
}

// ─── Panel UI ───────────────────────────────────────────────────────────────

/// Id input composer (dipakai untuk fokus setelah memilih contoh prompt).
const AI_COMPOSER_INPUT_ID: &str = "ai_composer_input";
/// Tinggi maksimum area ketik sebelum input mulai di-scroll.
const AI_COMPOSER_MAX_HEIGHT: f32 = 160.0;
/// Masa berlaku cache badge skema.
const AI_SCHEMA_BADGE_TTL: std::time::Duration = std::time::Duration::from_secs(15);
/// Jendela konfirmasi tombol "New chat".
const AI_CONFIRM_CLEAR_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);
/// Contoh prompt di empty state: (label tombol, isi input).
const AI_PROMPT_SUGGESTIONS: [(&str, &str); 3] = [
    (
        "Explain this query",
        "Explain what the query in the active tab does, step by step.",
    ),
    (
        "Optimize this query",
        "Review the query in the active tab for performance problems and suggest an optimized version.",
    ),
    (
        "Review table structure",
        "Analyze the structure of the tables in this database and suggest missing indexes or schema improvements.",
    ),
];

/// Hitung jumlah tabel dari keluaran `build_schema_context`
/// (termasuk baris ringkasan "-- ... and N more tables").
fn ai_count_schema_tables(schema: &str) -> usize {
    schema
        .lines()
        .map(|line| {
            if line.starts_with("-- Table") {
                1
            } else if let Some(rest) = line.strip_prefix("-- ... and ") {
                rest.split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0)
            } else {
                0
            }
        })
        .sum()
}

/// Jumlah tabel + pratinjau skema untuk badge header. Di-cache karena
/// `build_schema_context` menjalankan query SQLite yang blocking di UI thread.
fn ai_schema_badge(tabular: &mut window_egui::Tabular) -> (usize, String) {
    let key = (
        tabular.current_connection_id,
        tabular
            .query_tabs
            .get(tabular.active_tab_index)
            .and_then(|t| t.database_name.clone())
            .unwrap_or_default(),
    );
    let fresh = tabular
        .ai_schema_badge
        .as_ref()
        .is_some_and(|b| b.key == key && b.computed_at.elapsed() < AI_SCHEMA_BADGE_TTL);
    if !fresh {
        let schema = crate::gui_glue::ai::build_schema_context(tabular, 30);
        tabular.ai_schema_badge = Some(crate::models::structs::AiSchemaBadge {
            key,
            table_count: ai_count_schema_tables(&schema),
            preview: schema.chars().take(600).collect(),
            computed_at: std::time::Instant::now(),
        });
    }
    tabular
        .ai_schema_badge
        .as_ref()
        .map(|b| (b.table_count, b.preview.clone()))
        .unwrap_or_default()
}

/// Potong label panjang (judul tab) dengan elipsis.
fn ai_short_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let head: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

/// Nama tool unik (urutan pertama kali dipakai), tanpa prefiks MCP Tabular.
fn ai_unique_tools(tools: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for t in tools {
        let t = t.trim_start_matches("mcp__tabular__");
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

fn ai_export_chat(tabular: &mut window_egui::Tabular) {
    let target = tabular.effective_chat_target();
    let mut meta: Vec<(&str, String)> = vec![
        (
            "Exported",
            chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        ),
        (
            "Backend",
            crate::gui_glue::ai::backend_label_for(tabular, target),
        ),
    ];
    if let Some(conn) = tabular
        .current_connection_id
        .and_then(|id| tabular.connections.iter().find(|c| c.id == Some(id)))
    {
        meta.push(("Connection", conn.name.clone()));
    }
    if let Some(db) = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.database_name.clone())
        .filter(|d| !d.is_empty())
    {
        meta.push(("Database", db));
    }
    match crate::export::export_ai_chat_to_markdown(&tabular.ai_chat, &meta) {
        Ok(Some(path)) => tabular
            .toasts
            .success(format!("Chat exported to {}", path.display())),
        Ok(None) => {}
        Err(e) => tabular.toasts.error(e),
    }
}

fn ai_render_header(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui, busy: bool) {
    use crate::window_egui::style;
    use egui_icons::icons;

    let accent = style::theme_accent(ui.ctx());
    let muted = style::theme_muted_text(ui.ctx());
    let has_chat = !tabular.ai_chat.is_empty();

    // Baris 1: judul + aksi
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(icons::ICON_AUTO_AWESOME.codepoint)
                .size(16.0)
                .color(accent),
        );
        ui.label(egui::RichText::new("AI Assistant").strong().size(13.5));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if style::ai_icon_button(
                ui,
                icons::ICON_CLOSE.codepoint,
                &format!(
                    "Close panel ({})",
                    tabular.keymap.label(crate::keymap::Action::ToggleAiPanel)
                ),
            )
            .clicked()
            {
                tabular.show_ai_panel = false;
            }
            if style::ai_icon_button(ui, icons::ICON_SETTINGS.codepoint, "AI settings").clicked() {
                tabular.show_settings_window = true;
                tabular.settings_active_pref_tab = crate::window_egui::PrefTab::AiAssistant;
            }
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);

            tabular.render_ai_history_button(ui, busy);

            let export = ui
                .add_enabled_ui(has_chat && !busy, |ui| {
                    style::ai_icon_button(
                        ui,
                        icons::ICON_FILE_DOWNLOAD.codepoint,
                        "Export chat as Markdown (.md)",
                    )
                })
                .inner;
            if export.clicked() {
                ai_export_chat(tabular);
            }

            // "New chat" butuh dua klik agar percakapan tidak terhapus tanpa sengaja.
            let confirming = tabular
                .ai_confirm_clear_until
                .is_some_and(|t| std::time::Instant::now() < t);
            if confirming {
                let danger = style::theme_danger(ui.ctx());
                let clear = ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Clear chat?")
                                .size(11.5)
                                .color(egui::Color32::WHITE),
                        )
                        .fill(danger)
                        .corner_radius(5.0),
                    )
                    .on_hover_text("Click again to clear this conversation");
                if clear.clicked() {
                    tabular.ai_confirm_clear_until = None;
                    ai_new_chat(tabular);
                }
                ui.ctx().request_repaint_after(AI_CONFIRM_CLEAR_WINDOW);
            } else {
                tabular.ai_confirm_clear_until = None;
                let new_chat = ui
                    .add_enabled_ui(has_chat, |ui| {
                        style::ai_icon_button(ui, icons::ICON_ADD_COMMENT.codepoint, "New chat")
                    })
                    .inner;
                if new_chat.clicked() {
                    tabular.ai_confirm_clear_until =
                        Some(std::time::Instant::now() + AI_CONFIRM_CLEAR_WINDOW);
                }
            }
        });
    });

    // Baris 2: status backend + konteks skema
    let (table_count, schema_preview) = ai_schema_badge(tabular);
    let enabled_targets = tabular.enabled_chat_targets();
    let current_target = tabular.effective_chat_target();
    let backend = crate::gui_glue::ai::backend_label_for(tabular, current_target);
    let (backend_icon, backend_tip) = match current_target {
        crate::config::ChatTarget::Api => {
            (icons::ICON_CLOUD.codepoint, "Backend: HTTP API".to_string())
        }
        crate::config::ChatTarget::Cli(kind) => (
            icons::ICON_TERMINAL.codepoint,
            format!(
                "Backend: CLI agent ({}). Live edit: {}",
                kind.display_name(),
                if tabular.ai_cli_auto_apply_edits {
                    "on"
                } else {
                    "off"
                }
            ),
        ),
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        if enabled_targets.len() > 1 {
            let mut selected = current_target;
            ui.add_enabled_ui(!busy, |ui| {
                egui::ComboBox::from_id_salt("ai_chat_target_picker")
                    .selected_text(format!("{backend_icon} {backend}"))
                    .show_ui(ui, |ui| {
                        for target in &enabled_targets {
                            let icon = match target {
                                crate::config::ChatTarget::Api => icons::ICON_CLOUD.codepoint,
                                crate::config::ChatTarget::Cli(_) => icons::ICON_TERMINAL.codepoint,
                            };
                            let label = crate::gui_glue::ai::backend_label_for(tabular, *target);
                            ui.selectable_value(&mut selected, *target, format!("{icon} {label}"));
                        }
                    });
            });
            if selected != tabular.ai_chat_target {
                tabular.ai_chat_target = selected;
                tabular.save_ai_prefs();
            }
        } else {
            style::ai_chip(
                ui,
                egui::RichText::new(format!("{backend_icon} {backend}")).color(muted),
                egui::Sense::hover(),
            )
            .on_hover_text(backend_tip);
        }
        if table_count == 0 {
            style::ai_chip(
                ui,
                egui::RichText::new(format!("{} No schema", icons::ICON_WARNING.codepoint))
                    .color(style::theme_warning(ui.ctx())),
                egui::Sense::hover(),
            )
            .on_hover_text(
                "No table schema found in cache. Browse a table first to populate the schema cache.",
            );
        } else {
            style::ai_chip(
                ui,
                egui::RichText::new(format!(
                    "{} {table_count} tables",
                    icons::ICON_STORAGE.codepoint
                ))
                .color(style::theme_success(ui.ctx())),
                egui::Sense::hover(),
            )
            .on_hover_text(format!(
                "Schema context sent with every prompt:\n\n{schema_preview}"
            ));
        }
    });
}

fn ai_render_empty_state(ui: &mut egui::Ui, actions: &mut Vec<AiPanelAction>) {
    use crate::window_egui::style;

    let accent = style::theme_accent(ui.ctx());
    let muted = style::theme_muted_text(ui.ctx());
    let surface = style::ai_surface(ui.ctx());
    let border = style::ai_border(ui.ctx());

    ui.add_space(28.0);
    ui.vertical_centered(|ui| {
        ui.label(
            egui::RichText::new(egui_icons::icons::ICON_AUTO_AWESOME.codepoint)
                .size(30.0)
                .color(accent),
        );
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("How can I help with your database?")
                .size(14.0)
                .strong(),
        );
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "The active tab and your schema are sent as context. Ask a question, or tell the agent to write a query into a tab.",
                )
                .size(11.5)
                .color(muted),
            )
            .wrap(),
        );
        ui.add_space(14.0);
        let width = (ui.available_width() - 16.0).clamp(160.0, 260.0);
        for (label, prompt) in AI_PROMPT_SUGGESTIONS {
            let btn = ui.add(
                egui::Button::new(egui::RichText::new(label).size(12.0))
                    .fill(surface)
                    .stroke(egui::Stroke::new(1.0, border))
                    .corner_radius(14.0)
                    .min_size(egui::vec2(width, 28.0)),
            );
            if btn.clicked() {
                actions.push(AiPanelAction::SetInput(prompt.to_string()));
            }
            ui.add_space(4.0);
        }
    });
}

fn ai_render_user_message(ui: &mut egui::Ui, msg: &crate::models::structs::AiChatMessage) {
    let bubble = crate::window_egui::style::ai_user_bubble(ui.ctx());
    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
        let max_w = (ui.available_width() * 0.85 - 20.0).max(120.0);
        egui::Frame::new()
            .fill(bubble)
            .corner_radius(egui::CornerRadius {
                nw: 12,
                ne: 12,
                sw: 12,
                se: 4,
            })
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                ui.add(
                    egui::Label::new(egui::RichText::new(&msg.text).size(12.5))
                        .wrap()
                        .halign(egui::Align::Min),
                );
            });
    });
}

fn ai_render_tool_chips(ui: &mut egui::Ui, tools: &[String]) {
    const MAX_CHIPS: usize = 4;
    let muted = crate::window_egui::style::theme_muted_text(ui.ctx());
    let unique = ai_unique_tools(tools);
    let resp = ui
        .horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for t in unique.iter().take(MAX_CHIPS) {
                crate::window_egui::style::ai_chip(
                    ui,
                    egui::RichText::new(format!("{} {t}", egui_icons::icons::ICON_BUILD.codepoint))
                        .size(10.5)
                        .color(muted),
                    egui::Sense::hover(),
                );
            }
            if unique.len() > MAX_CHIPS {
                crate::window_egui::style::ai_chip(
                    ui,
                    egui::RichText::new(format!("+{}", unique.len() - MAX_CHIPS)).color(muted),
                    egui::Sense::hover(),
                );
            }
        })
        .response;
    resp.on_hover_text(format!(
        "Tools used ({} calls):\n{}",
        tools.len(),
        unique.join("\n")
    ));
}

fn ai_render_edit_card(
    ui: &mut egui::Ui,
    mi: usize,
    ei: usize,
    rec: &crate::agent::live_edit::LiveEditRecord,
    actions: &mut Vec<AiPanelAction>,
) {
    use crate::window_egui::style;

    let ctx = ui.ctx().clone();
    let muted = style::theme_muted_text(&ctx);
    let (status, status_color) = if rec.reverted {
        ("Reverted", muted)
    } else if rec.applied {
        ("Applied", style::theme_success(&ctx))
    } else {
        ("Not applied", style::theme_warning(&ctx))
    };

    egui::Frame::new()
        .fill(style::ai_surface(&ctx))
        .stroke(egui::Stroke::new(1.0, style::ai_border(&ctx)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let apply = !rec.applied || rec.reverted;
                if ui
                    .small_button(if apply { "Apply" } else { "Revert" })
                    .clicked()
                {
                    actions.push(if apply {
                        AiPanelAction::ApplyEdit(mi, ei)
                    } else {
                        AiPanelAction::RevertEdit(mi, ei)
                    });
                }
                ui.label(
                    egui::RichText::new(status)
                        .size(10.5)
                        .strong()
                        .color(status_color),
                );
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(egui_icons::icons::ICON_EDIT_NOTE.codepoint)
                            .size(14.0)
                            .color(muted),
                    );
                    ui.add(
                        egui::Label::new(egui::RichText::new(&rec.tab_title).size(12.0).strong())
                            .truncate(),
                    )
                    .on_hover_text(format!(
                        "{} · {}",
                        rec.tab_title,
                        rec.mode.label()
                    ));
                });
            });
            if let Some(note) = &rec.note {
                ui.add(egui::Label::new(egui::RichText::new(note).size(10.5).color(muted)).wrap());
            }
        });
    ui.add_space(4.0);
}

fn ai_render_progress_steps(
    ui: &mut egui::Ui,
    msg_idx: usize,
    msg: &crate::models::structs::AiChatMessage,
) {
    use crate::agent::harness::ProgressStatus;
    use crate::window_egui::style;
    use egui_icons::icons;

    let ctx = ui.ctx().clone();
    let accent = style::theme_accent(&ctx);
    let muted = style::theme_muted_text(&ctx);
    let success = style::theme_success(&ctx);
    let danger = style::theme_danger(&ctx);

    if msg.progress_steps.is_empty() {
        return;
    }

    let total = msg.progress_steps.len();
    let active = msg
        .progress_steps
        .iter()
        .find(|s| s.status == ProgressStatus::Active);

    let id = ui.make_persistent_id(format!("ai_msg_progress_{}", msg_idx));
    let user_toggled = ui.data(|d| d.get_temp::<bool>(id));
    let is_open = user_toggled.unwrap_or(msg.streaming);

    let header_text = if msg.streaming {
        if let Some(act) = active {
            if let Some(idx) = act.step_index {
                format!("Step {idx}: {}", act.description)
            } else {
                act.description.clone()
            }
        } else {
            "Thinking…".to_string()
        }
    } else {
        let done_count = msg
            .progress_steps
            .iter()
            .filter(|s| s.status == ProgressStatus::Done)
            .count();
        format!(
            "{done_count} step{} completed",
            if done_count == 1 { "" } else { "s" }
        )
    };

    egui::Frame::new()
        .fill(style::ai_surface(&ctx))
        .stroke(egui::Stroke::new(1.0, style::ai_border(&ctx)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if msg.streaming {
                    ui.add(egui::Spinner::new().size(11.0));
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&header_text)
                                .size(11.5)
                                .strong()
                                .color(accent),
                        )
                        .truncate(),
                    );
                } else {
                    ui.label(
                        egui::RichText::new(icons::ICON_CHECK.codepoint)
                            .size(12.0)
                            .color(success),
                    );
                    ui.add(
                        egui::Label::new(egui::RichText::new(&header_text).size(11.5).color(muted))
                            .truncate(),
                    );
                }

                if total > 1 || !msg.streaming {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let toggle_icon = if is_open {
                            icons::ICON_KEYBOARD_ARROW_DOWN.codepoint
                        } else {
                            icons::ICON_CHEVRON_RIGHT.codepoint
                        };
                        let btn_text = format!("{} {total} steps", toggle_icon);
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(btn_text).size(10.5).color(muted),
                                )
                                .frame(false),
                            )
                            .on_hover_text("Click to toggle steps list")
                            .clicked()
                        {
                            ui.data_mut(|d| d.insert_temp(id, !is_open));
                        }
                    });
                }
            });

            if is_open && (total > 1 || !msg.streaming) {
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(2.0);

                for step in &msg.progress_steps {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        match step.status {
                            ProgressStatus::Active => {
                                ui.add(egui::Spinner::new().size(10.0));
                            }
                            ProgressStatus::Done => {
                                ui.label(
                                    egui::RichText::new(icons::ICON_CHECK.codepoint)
                                        .size(10.5)
                                        .color(success),
                                );
                            }
                            ProgressStatus::Error => {
                                ui.label(
                                    egui::RichText::new(icons::ICON_CLOSE.codepoint)
                                        .size(10.5)
                                        .color(danger),
                                );
                            }
                        }

                        let prefix = step
                            .step_index
                            .map(|idx| format!("Step {idx}: "))
                            .unwrap_or_default();
                        let text = format!("{}{}", prefix, step.description);
                        let color = match step.status {
                            ProgressStatus::Active => accent,
                            ProgressStatus::Done => muted,
                            ProgressStatus::Error => danger,
                        };
                        let label_resp = ui.add(
                            egui::Label::new(egui::RichText::new(&text).size(11.0).color(color))
                                .truncate(),
                        );
                        if let Some(detail) = &step.detail {
                            label_resp.on_hover_text(detail);
                        }
                    });
                }
            }
        });
    ui.add_space(4.0);
}

fn ai_render_assistant_message(
    ui: &mut egui::Ui,
    mi: usize,
    msg: &crate::models::structs::AiChatMessage,
    cache: &mut egui_commonmark::CommonMarkCache,
    can_save_note: bool,
    actions: &mut Vec<AiPanelAction>,
) {
    use crate::window_egui::style;
    use egui_icons::icons;

    let ctx = ui.ctx().clone();
    let accent = style::theme_accent(&ctx);
    let muted = style::theme_muted_text(&ctx);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            egui::RichText::new(icons::ICON_AUTO_AWESOME.codepoint)
                .size(13.0)
                .color(accent),
        );
        let title = match &msg.agent_label {
            Some(label) => format!("Assistant ({label})"),
            None => "Assistant".to_string(),
        };
        ui.label(egui::RichText::new(title).size(11.5).strong().color(accent));
        if msg.streaming {
            ui.add(egui::Spinner::new().size(12.0));
        }
    });

    if !msg.progress_steps.is_empty() {
        ui.add_space(3.0);
        ai_render_progress_steps(ui, mi, msg);
    } else if !msg.tool_activity.is_empty() {
        ui.add_space(2.0);
        ai_render_tool_chips(ui, &msg.tool_activity);
    }
    if !msg.tool_calls.is_empty() {
        ui.add_space(3.0);
        let mut decisions = Vec::new();
        crate::window_egui::ai_mcp_ui::render_tool_calls(ui, mi, &msg.tool_calls, &mut decisions);
        actions.extend(
            decisions
                .into_iter()
                .map(|(id, ok)| AiPanelAction::ToolDecision(id, ok)),
        );
    }
    ui.add_space(2.0);

    if !msg.text.is_empty() {
        let display = ai_normalize_markdown(&msg.text);
        ai_render_markdown(ui, mi, &display, cache, actions);
    } else if msg.streaming && msg.progress_steps.is_empty() {
        // Satu-satunya indikator status selama giliran berjalan.
        let status = msg
            .tool_activity
            .last()
            .map(|t| format!("Running {}…", t.trim_start_matches("mcp__tabular__")))
            .unwrap_or_else(|| "Thinking…".to_string());
        ui.label(
            egui::RichText::new(status)
                .size(11.5)
                .italics()
                .color(muted),
        );
    }

    if let Some(err) = &msg.error {
        let danger = style::theme_danger(&ctx);
        ui.add_space(4.0);
        style::ai_notice_frame(danger).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("{} {err}", icons::ICON_ERROR_OUTLINE.codepoint))
                        .size(11.5)
                        .color(danger),
                )
                .wrap(),
            );
        });
    }

    if !msg.edits.is_empty() {
        ui.add_space(4.0);
        for (ei, rec) in msg.edits.iter().enumerate() {
            ai_render_edit_card(ui, mi, ei, rec, actions);
        }
    }

    if !msg.streaming && !msg.text.trim().is_empty() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if style::ai_icon_button(ui, icons::ICON_CONTENT_COPY.codepoint, "Copy answer (Markdown)")
                .clicked()
            {
                actions.push(AiPanelAction::Copy(msg.text.clone()));
            }
            if style::ai_icon_button(
                ui,
                icons::ICON_INPUT.codepoint,
                "Insert the SQL code blocks of this answer at the cursor of the active tab",
            )
            .clicked()
            {
                actions.push(AiPanelAction::InsertAtCursor(ai_extract_sql_blocks(&msg.text)));
            }
            if can_save_note
                && style::ai_icon_button(
                    ui,
                    icons::ICON_BOOKMARK_ADD.codepoint,
                    "Save this answer as a note in your Obsidian vault (Tabular Memory) so the AI remembers it",
                )
                .clicked()
            {
                actions.push(AiPanelAction::SaveToVault(mi));
            }
            if let Some(usage) = &msg.usage {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(usage).size(10.0).color(muted));
            }
            if let Some(summary) = &msg.context_summary {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!("Context: {summary}"))
                        .size(10.0)
                        .color(muted),
                )
                .on_hover_text(
                    "What Tabular added to this request besides the schema: relationships, API \
                     endpoints, business processes, notes, code and git history, past queries. \
                     Toggle the API / Git / History chips above the input to change it.",
                );
            }
        });
    }
}

fn ai_render_transcript(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    actions: &mut Vec<AiPanelAction>,
) {
    use crate::models::structs::AiChatRole;

    let chat = std::mem::take(&mut tabular.ai_chat);
    let mut cache = std::mem::take(&mut tabular.ai_markdown_cache);
    // Tombol ini aksi eksplisit user, jadi cukup vault aktif (tidak perlu izin
    // "Allow AI to save notes" yang mengatur tool `save_note` milik agent).
    let can_save_note = tabular.obsidian_root().is_some();

    if chat.is_empty() {
        ai_render_empty_state(ui, actions);
    }

    for (mi, msg) in chat.iter().enumerate() {
        match msg.role {
            AiChatRole::User => ai_render_user_message(ui, msg),
            AiChatRole::Assistant => {
                ai_render_assistant_message(ui, mi, msg, &mut cache, can_save_note, actions)
            }
        }
        ui.add_space(14.0);
    }

    if let Some(result) = &tabular.ai_obsidian_save_message {
        let ctx = ui.ctx().clone();
        let (color, text) = match result {
            Ok(path) => (
                crate::window_egui::style::theme_muted_text(&ctx),
                format!("Saved to vault: {path}"),
            ),
            Err(e) => (
                crate::window_egui::style::theme_danger(&ctx),
                format!("Could not save note: {e}"),
            ),
        };
        ui.add(egui::Label::new(egui::RichText::new(text).size(11.0).color(color)).wrap());
        ui.add_space(6.0);
    }

    tabular.ai_chat = chat;
    tabular.ai_markdown_cache = cache;
}

/// Chip konteks di bagian atas composer: tab aktif, tab lampiran, dan "+ Add tab".
fn ai_render_context_row(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    use crate::window_egui::style;
    use egui_icons::icons;

    const MAX_TITLE: usize = 24;
    let muted = style::theme_muted_text(ui.ctx());
    let active_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| t.id);
    let mut remove: Option<usize> = None;
    let mut toggles: Vec<(usize, bool)> = Vec::new();

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        match tabular.query_tabs.get(tabular.active_tab_index) {
            Some(active) if crate::gui_glue::ai::is_sql_tab(active) => {
                style::ai_chip(
                    ui,
                    egui::RichText::new(format!(
                        "{} {}",
                        icons::ICON_DESCRIPTION.codepoint,
                        ai_short_label(&active.title, MAX_TITLE)
                    )),
                    egui::Sense::hover(),
                )
                .on_hover_text(format!(
                    "{}\nActive tab — always included (with the current selection, if any)",
                    active.title
                ));
            }
            _ => {
                style::ai_chip(
                    ui,
                    egui::RichText::new("No SQL tab active").color(muted),
                    egui::Sense::hover(),
                );
            }
        }
        for id in &tabular.ai_attached_tab_ids {
            if Some(*id) == active_id {
                continue;
            }
            if let Some(tab) = tabular.query_tabs.iter().find(|t| t.id == *id) {
                if style::ai_chip(
                    ui,
                    egui::RichText::new(format!(
                        "{} {}  {}",
                        icons::ICON_ATTACH_FILE.codepoint,
                        ai_short_label(&tab.title, MAX_TITLE),
                        icons::ICON_CLOSE.codepoint
                    )),
                    egui::Sense::click(),
                )
                .on_hover_text(format!("{}\nClick to remove from the context", tab.title))
                .clicked()
                {
                    remove = Some(*id);
                }
            } else {
                // Tab sudah ditutup; bersihkan diam-diam.
                remove = Some(*id);
            }
        }
        ui.menu_button(
            egui::RichText::new(format!("{} Add tab", icons::ICON_ADD.codepoint))
                .size(11.0)
                .color(muted),
            |ui| {
                let mut any = false;
                for tab in tabular.query_tabs.iter() {
                    if Some(tab.id) == active_id || !crate::gui_glue::ai::is_sql_tab(tab) {
                        continue;
                    }
                    any = true;
                    let mut checked = tabular.ai_attached_tab_ids.contains(&tab.id);
                    if ui.checkbox(&mut checked, &tab.title).changed() {
                        toggles.push((tab.id, checked));
                    }
                }
                if !any {
                    ui.label(
                        egui::RichText::new("No other SQL tabs open")
                            .size(11.0)
                            .color(muted),
                    );
                }
            },
        )
        .response
        .on_hover_text("Attach another SQL tab as context");

        // Chip konteks tambahan: cepat mematikan satu bagian untuk pertanyaan
        // berikutnya tanpa membuka Settings (nilainya tetap dipersist).
        let accent = style::theme_accent(ui.ctx());
        let mut changed = false;
        for (flag, label, icon, hint) in [
            (
                &mut tabular.ai_context_api,
                "API",
                icons::ICON_API.codepoint,
                "Endpoints, business processes and integration tests that touch the tables you ask about",
            ),
            (
                &mut tabular.ai_context_git,
                "Git",
                icons::ICON_CODE.codepoint,
                "Where the linked code uses the tables, with recent commits and uncommitted changes",
            ),
            (
                &mut tabular.ai_context_history,
                "History",
                icons::ICON_HISTORY.codepoint,
                "Similar queries you ran before on this connection",
            ),
        ] {
            let color = if *flag { accent } else { muted };
            let chip = style::ai_chip(
                ui,
                egui::RichText::new(format!("{icon} {label}")).color(color),
                egui::Sense::click(),
            )
            .on_hover_text(format!(
                "{hint}\nClick to turn {} for the next questions",
                if *flag { "off" } else { "on" }
            ));
            if chip.clicked() {
                *flag = !*flag;
                changed = true;
            }
        }
        if changed {
            tabular.save_ai_prefs();
        }
    });

    if let Some(id) = remove {
        tabular.ai_attached_tab_ids.retain(|t| *t != id);
    }
    for (id, checked) in toggles {
        if checked {
            if !tabular.ai_attached_tab_ids.contains(&id) {
                tabular.ai_attached_tab_ids.push(id);
            }
        } else {
            tabular.ai_attached_tab_ids.retain(|t| *t != id);
        }
    }
}

/// Composer: chip konteks, input yang tumbuh sesuai isi, dan satu tombol
/// Send/Stop. Enter mengirim, Shift+Enter menambah baris.
fn ai_render_composer(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui, busy: bool) {
    use crate::window_egui::style;
    use egui_icons::icons;

    let ctx = ui.ctx().clone();
    let accent = style::theme_accent(&ctx);
    let muted = style::theme_muted_text(&ctx);
    let input_id = egui::Id::new(AI_COMPOSER_INPUT_ID);
    let focused = ctx.memory(|m| m.has_focus(input_id));
    let border = if focused {
        accent.gamma_multiply(0.7)
    } else {
        style::ai_border(&ctx)
    };

    egui::Frame::new()
        .fill(style::ai_surface(&ctx))
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ai_render_context_row(tabular, ui);
            ui.add_space(4.0);

            let input = egui::ScrollArea::vertical()
                .id_salt("ai_composer_scroll")
                .max_height(AI_COMPOSER_MAX_HEIGHT)
                .auto_shrink([false, true])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut tabular.ai_input)
                            .id(input_id)
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::symmetric(2, 2))
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .hint_text("Ask anything about your SQL or schema…")
                            .font(egui::TextStyle::Body)
                            // Shift+Enter = baris baru; Enter polos dipakai untuk mengirim.
                            .return_key(egui::KeyboardShortcut::new(
                                egui::Modifiers::SHIFT,
                                egui::Key::Enter,
                            )),
                    )
                })
                .inner;
            let enter_send = input.has_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);

            ui.add_space(2.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let round = egui::vec2(28.0, 28.0);
                if busy {
                    let stop = ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(icons::ICON_STOP.codepoint)
                                    .size(16.0)
                                    .color(style::ai_panel_bg(&ctx)),
                            )
                            .fill(ui.visuals().strong_text_color())
                            .corner_radius(14.0)
                            .min_size(round),
                        )
                        .on_hover_text("Stop generating");
                    if stop.clicked() {
                        ai_stop_turn(tabular);
                    }
                } else {
                    let can_send = !tabular.ai_input.trim().is_empty();
                    let send = ui
                        .add_enabled(
                            can_send,
                            egui::Button::new(
                                egui::RichText::new(icons::ICON_ARROW_UPWARD.codepoint)
                                    .size(16.0)
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if can_send {
                                accent
                            } else {
                                muted.gamma_multiply(0.35)
                            })
                            .corner_radius(14.0)
                            .min_size(round),
                        )
                        .on_hover_text("Send (Enter)");
                    if (send.clicked() || enter_send) && can_send {
                        ai_send_message(tabular);
                        ctx.memory_mut(|m| m.request_focus(input_id));
                        ctx.request_repaint();
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let hint = if busy {
                        "Working… press Stop to cancel"
                    } else {
                        "Enter to send · Shift+Enter for new line"
                    };
                    ui.add(
                        egui::Label::new(egui::RichText::new(hint).size(10.0).color(muted))
                            .truncate(),
                    );
                });
            });
        });
}

pub(crate) fn render_ai_panel(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    use crate::config::ChatTarget;
    use crate::window_egui::style;
    use egui_icons::icons;

    ui.set_min_width(ui.available_width().max(280.0));
    ui.take_available_width();

    let target = tabular.effective_chat_target();
    crate::window_egui::ai_context_jobs::poll(tabular, ui.ctx());
    ai_poll_stream(tabular, ui.ctx());
    if let ChatTarget::Cli(kind) = target {
        tabular.ensure_ai_mcp_check(kind);
    }
    tabular.poll_ai_cli_background(ui.ctx());

    let ready = crate::gui_glue::ai::backend_ready_for(tabular, target);
    let busy = tabular.ai_stream_receiver.is_some() || tabular.ai_context_job.is_some();
    let mut actions: Vec<AiPanelAction> = Vec::new();

    egui::Frame::new()
        .fill(style::ai_panel_bg(ui.ctx()))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width().max(280.0));
            ui.take_available_width();

            ai_render_header(tabular, ui, busy);
            ui.add_space(4.0);
            ui.separator();

            let warning = style::theme_warning(ui.ctx());
            if let Err(e) = &ready {
                ui.add_space(6.0);
                style::ai_notice_frame(warning).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("{} {e}", icons::ICON_WARNING.codepoint))
                                .size(12.0)
                                .color(warning),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    if ui.button("Open AI settings").clicked() {
                        tabular.show_settings_window = true;
                        tabular.settings_active_pref_tab =
                            crate::window_egui::PrefTab::AiAssistant;
                    }
                });
                return;
            }

            // Peringatan MCP untuk CLI yang butuh registrasi global.
            if let ChatTarget::Cli(kind) = target {
                if kind.needs_global_mcp_registration() && tabular.mcp_registered(kind) == Some(false) {
                    ui.add_space(6.0);
                    style::ai_notice_frame(warning).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "{} Tabular MCP server is not registered in this CLI — the agent cannot query your database.",
                                    icons::ICON_WARNING.codepoint
                                ))
                                .size(11.0)
                                .color(warning),
                            )
                            .wrap(),
                        );
                        if ui
                            .small_button("Register")
                            .on_hover_text("Runs `<cli> mcp add tabular …`")
                            .clicked()
                        {
                            tabular.start_ai_mcp_register(kind);
                        }
                    });
                }
            }

            // Composer dipin di bawah; transkrip mengisi sisa ruang di atasnya.
            egui::Panel::bottom("ai_composer_panel")
                .frame(egui::Frame::new().inner_margin(egui::Margin {
                    left: 0,
                    right: 0,
                    top: 8,
                    bottom: 0,
                }))
                .resizable(false)
                .show_separator_line(false)
                .show(ui, |ui| {
                    if let Some(err) = tabular.ai_error.clone() {
                        let danger = style::theme_danger(ui.ctx());
                        style::ai_notice_frame(danger).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "{} {err}",
                                        icons::ICON_ERROR_OUTLINE.codepoint
                                    ))
                                    .size(11.5)
                                    .color(danger),
                                )
                                .wrap(),
                            );
                            if ui
                                .add(
                                    egui::Button::new(egui::RichText::new("Dismiss").size(10.5))
                                        .frame(false),
                                )
                                .clicked()
                            {
                                tabular.ai_error = None;
                            }
                        });
                        ui.add_space(6.0);
                    }
                    ai_render_composer(tabular, ui, busy);
                });

            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("ai_chat_scroll")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().max(260.0));
                    ui.take_available_width();
                    ai_render_transcript(tabular, ui, &mut actions);
                });
        });

    for action in actions {
        match action {
            AiPanelAction::Copy(text) => ui.ctx().copy_text(text),
            AiPanelAction::InsertAtCursor(text) => {
                let pos = tabular.cursor_position.min(tabular.editor.text.len());
                let pos = (0..=pos)
                    .rev()
                    .find(|&i| tabular.editor.text.is_char_boundary(i))
                    .unwrap_or(0);
                tabular.editor.text.insert_str(pos, &text);
                let new_cursor = pos + text.len();
                tabular.cursor_position = new_cursor;
                tabular.selection_start = new_cursor;
                tabular.selection_end = new_cursor;
                tabular.editor.mark_text_modified();
                tabular.highlight_cache.clear();
                if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                    tab.content = tabular.editor.text.clone();
                    tab.is_modified = true;
                }
                ui.ctx().request_repaint();
            }
            AiPanelAction::SaveToVault(mi) => {
                if let Some((title, content)) = ai_memory_note_from_chat(&tabular.ai_chat, mi) {
                    tabular.save_chat_to_vault(&title, &content);
                }
            }
            AiPanelAction::ApplyEdit(mi, ei) => ai_apply_edit_record(tabular, mi, ei, false),
            AiPanelAction::RevertEdit(mi, ei) => ai_apply_edit_record(tabular, mi, ei, true),
            AiPanelAction::ToolDecision(call_id, approve) => {
                crate::window_egui::ai_mcp_ui::send_tool_decision(tabular, &call_id, approve);
            }
            AiPanelAction::SetInput(text) => {
                tabular.ai_input = text;
                ui.ctx()
                    .memory_mut(|m| m.request_focus(egui::Id::new(AI_COMPOSER_INPUT_ID)));
            }
        }
    }
}

#[cfg(test)]
mod ai_panel_tests {
    use super::{
        AiMdBlock, ai_count_schema_tables, ai_extract_sql_blocks, ai_is_sql_lang,
        ai_normalize_markdown, ai_parse_heading, ai_split_markdown_blocks,
    };

    #[test]
    fn memory_note_uses_preceding_question_as_title_and_context() {
        use crate::models::structs::{AiChatMessage, AiChatRole};
        let mk = |role, text: &str| AiChatMessage {
            role,
            text: text.to_string(),
            ..Default::default()
        };
        let chat = vec![
            mk(AiChatRole::User, "what does status 3 mean?\nin trx_h"),
            mk(AiChatRole::Assistant, "Status 3 = void."),
            mk(AiChatRole::Assistant, "   "),
        ];
        let (title, content) = super::ai_memory_note_from_chat(&chat, 1).expect("note");
        assert_eq!(title, "what does status 3 mean?");
        assert_eq!(
            content,
            "> [!question] Asked in Tabular\n> what does status 3 mean?\n> in trx_h\n\nStatus 3 = void."
        );
        // Jawaban kosong atau index di luar jangkauan tidak menghasilkan catatan.
        assert!(super::ai_memory_note_from_chat(&chat, 2).is_none());
        assert!(super::ai_memory_note_from_chat(&chat, 9).is_none());
    }

    #[test]
    fn split_separates_headings_prose_and_code_in_order() {
        let text = "## 1. **Indexes**\nSome *text*.\n\n```sql tabular:tab=3 mode=replace\nSELECT 1;\nSELECT 2;\n```\nAfter.\n";
        assert_eq!(
            ai_split_markdown_blocks(text),
            vec![
                AiMdBlock::Heading {
                    level: 2,
                    text: "1. Indexes".to_string()
                },
                AiMdBlock::Prose("Some *text*.".to_string()),
                AiMdBlock::Code {
                    lang: "sql".to_string(),
                    code: "SELECT 1;\nSELECT 2;".to_string()
                },
                AiMdBlock::Prose("After.".to_string()),
            ]
        );
    }

    #[test]
    fn split_keeps_unclosed_fence_and_nested_blocks() {
        // Masih streaming: fence belum ditutup.
        assert_eq!(
            ai_split_markdown_blocks("Intro\n```json\n{\"a\": 1"),
            vec![
                AiMdBlock::Prose("Intro".to_string()),
                AiMdBlock::Code {
                    lang: "json".to_string(),
                    code: "{\"a\": 1".to_string()
                },
            ]
        );
        // Fence di dalam blockquote/indentasi tetap bagian dari prosa.
        let nested = "> ```sql\n> SELECT 1;\n> ```";
        assert_eq!(
            ai_split_markdown_blocks(nested),
            vec![AiMdBlock::Prose(nested.to_string())]
        );
    }

    #[test]
    fn parses_only_real_atx_headings() {
        assert_eq!(
            ai_parse_heading("# Title #"),
            Some((1, "Title".to_string()))
        );
        assert_eq!(
            ai_parse_heading("### `idx` fix"),
            Some((3, "idx fix".to_string()))
        );
        assert_eq!(ai_parse_heading("#hashtag"), None);
        assert_eq!(ai_parse_heading("####### seven"), None);
        assert_eq!(ai_parse_heading("plain"), None);
    }

    #[test]
    fn detects_sql_code_blocks() {
        assert!(ai_is_sql_lang("sql", "anything"));
        assert!(ai_is_sql_lang("mysql", ""));
        assert!(ai_is_sql_lang("", "  select * from t"));
        assert!(!ai_is_sql_lang("", "npm install"));
        assert!(!ai_is_sql_lang("python", "SELECT = 1"));
    }

    #[test]
    fn normalize_dedents_fenced_code_inside_list_items() {
        let text = "1. Missing index:\n   - Fix:\n     ```sql\n     CREATE INDEX a ON t (x);\n     ```\n2. Next item";
        let out = ai_normalize_markdown(text);
        assert!(out.starts_with("1. Missing index:\n   - Fix:\n"));
        assert!(
            out.contains("\n\n```sql\nCREATE INDEX a ON t (x);\n```\n\n"),
            "{out}"
        );
        assert!(out.contains("\n2. Next item\n"));
    }

    #[test]
    fn normalize_dedents_item_continuation_after_block() {
        // Tanpa ini, lanjutan ber-indent 5 spasi akan jadi indented code block.
        let text = "1. Item\n     ```sql\n     SELECT 1;\n     ```\n     Explanation text\n2. Next";
        let out = ai_normalize_markdown(text);
        assert!(out.contains("```\n\nExplanation text\n2. Next"), "{out}");
    }

    #[test]
    fn normalize_keeps_live_edit_blocks_and_plain_text_intact() {
        let live = "Done:\n```sql tabular:tab=3 mode=replace\nSELECT 1;\n```\n";
        assert_eq!(ai_normalize_markdown(live), live);
        let plain = "No code here.\n\n- a\n- b\n";
        assert_eq!(ai_normalize_markdown(plain), plain);
    }

    #[test]
    fn normalize_promotes_only_long_inline_sql() {
        let long = "CREATE INDEX idx_panen_histories_project_id ON panen_histories (kandang_project_id, created_at);";
        let text = format!("   - Fix: `{long}` done");
        let out = ai_normalize_markdown(&text);
        assert!(
            out.contains(&format!("   - Fix:\n\n```sql\n{long}\n```\n\ndone")),
            "{out}"
        );

        // Potongan pendek dan inline non-SQL tetap apa adanya.
        let short =
            "Query `SELECT id FROM products WHERE type = ? AND deleted_at IS NULL` is slow.\n";
        assert_eq!(ai_normalize_markdown(short), short);
        let prose = format!("Use `{}` here.\n", "x".repeat(120));
        assert_eq!(ai_normalize_markdown(&prose), prose);
    }

    #[test]
    fn normalize_drops_trailing_punctuation_after_promoted_sql() {
        let long =
            "ALTER TABLE stock_opnames DROP FOREIGN KEY stock_opnames_ibfk_5, ADD INDEX idx_x (x);";
        let out = ai_normalize_markdown(&format!("Run `{long}`."));
        assert_eq!(out, format!("Run\n\n```sql\n{long}\n```\n"));
    }

    #[test]
    fn counts_schema_tables_including_truncated_rest() {
        let schema = "-- Database: shop\n-- Table: a\nCREATE TABLE a (\n  id int\n);\n\n-- Table b: (columns not cached yet — browse the table first)\n\n-- ... and 12 more tables (showing first 2)\n";
        assert_eq!(ai_count_schema_tables(schema), 14);
        assert_eq!(ai_count_schema_tables(""), 0);
    }

    #[test]
    fn extracts_sql_fences_including_live_edit_blocks() {
        let text = "Here:\n```sql tabular:tab=3 mode=replace\nSELECT 1;\n```\nand\n```sql\nSELECT 2;\n```\n";
        assert_eq!(ai_extract_sql_blocks(text), "SELECT 1;\n\nSELECT 2;");
        assert_eq!(ai_extract_sql_blocks("no code here"), "no code here");
        let other = "```python\nprint(1)\n```";
        assert_eq!(ai_extract_sql_blocks(other), other);
    }

    #[test]
    fn test_panel_width_behavior() {
        let ctx = eframe::egui::Context::default();
        let mut recorded_widths = Vec::new();
        let mut cache = egui_commonmark::CommonMarkCache::default();

        let mut chat: Vec<crate::models::structs::AiChatMessage> = Vec::new();

        for frame_idx in 0..15 {
            if frame_idx == 1 {
                chat.push(crate::models::structs::AiChatMessage {
                    role: crate::models::structs::AiChatRole::User,
                    text: "how to clean database".to_string(),
                    ..Default::default()
                });
                chat.push(crate::models::structs::AiChatMessage {
                    role: crate::models::structs::AiChatRole::Assistant,
                    text: "".to_string(),
                    streaming: true,
                    ..Default::default()
                });
            } else if frame_idx > 1 && frame_idx < 10 {
                if let Some(msg) = chat.last_mut() {
                    msg.text.push_str(" some token");
                }
            }

            let mut out = ctx.run_ui(eframe::egui::RawInput::default(), |root_ui| {
                // Left sidebar
                eframe::egui::Panel::left("sidebar")
                    .resizable(true)
                    .default_size(340.0)
                    .min_size(260.0)
                    .max_size(600.0)
                    .show(root_ui, |ui| {
                        ui.allocate_exact_size(eframe::egui::vec2(ui.available_width(), 28.0), eframe::egui::Sense::hover());
                    });

                // Right panel
                eframe::egui::Panel::right("ai_right_panel")
                    .resizable(true)
                    .default_size(350.0)
                    .min_size(280.0)
                    .max_size(600.0)
                    .show(root_ui, |ui| {
                        recorded_widths.push(ui.available_width());
                        let panel_bg = eframe::egui::Color32::from_rgb(28, 30, 40);
                        eframe::egui::Frame::new()
                            .fill(panel_bg)
                            .inner_margin(eframe::egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("✨ AI Assistant");
                                    ui.with_layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                                        let _ = ui.small_button(egui_icons::icons::ICON_CLOSE.codepoint);
                                    });
                                });

                                let transcript_height = 200.0;
                                eframe::egui::ScrollArea::vertical()
                                    .id_salt("ai_chat_scroll")
                                    .max_height(transcript_height)
                                    .auto_shrink([false, false])
                                    .stick_to_bottom(true)
                                    .show(ui, |ui| {
                                        if chat.is_empty() {
                                            ui.label("Ask about your SQL, your schema, or tell the agent to write a query into a tab.");
                                        } else {
                                            for msg in &chat {
                                                eframe::egui::Frame::new()
                                                    .fill(eframe::egui::Color32::from_rgb(32, 34, 44))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        if !msg.text.is_empty() {
                                                            egui_commonmark::CommonMarkViewer::new()
                                                                .max_image_width(Some(320))
                                                                .show(ui, &mut cache, &msg.text);
                                                        }
                                                    });
                                            }
                                        }
                                    });

                                ui.add(
                                    eframe::egui::TextEdit::multiline(&mut String::new())
                                        .desired_width(f32::INFINITY),
                                );
                            });
                    });

                // Central panel
                eframe::egui::CentralPanel::default().show(root_ui, |ui| {
                    ui.label("central");
                });
            });
            out.textures_delta.clear();
        }
        for w in &recorded_widths {
            assert!(*w >= 280.0, "Panel width dropped below 280px: {}", w);
        }
    }
}

/// Preserves caret and selection where possible.
pub(crate) fn reformat_current_sql(tabular: &mut window_egui::Tabular, ui: &egui::Ui) {
    let id = editor_widget_id(tabular);
    // Helper: convert char idx -> byte idx
    let to_b = |s: &str, ci: usize| -> usize {
        match s.char_indices().nth(ci) {
            Some((b, _)) => b,
            None => s.len(),
        }
    };
    // Try to read selection from egui state first (in chars), then map to bytes
    let text_len = tabular.editor.text.len();
    let (start_b, end_b) = if let Some(rng) =
        crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
    {
        let s_b = to_b(&tabular.editor.text, rng.start).min(text_len);
        let e_b = to_b(&tabular.editor.text, rng.end).min(text_len);
        (s_b.min(e_b), s_b.max(e_b))
    } else {
        // Fallback to stored selection (bytes)
        let s = tabular.selection_start.min(text_len);
        let e = tabular.selection_end.min(text_len);
        (s.min(e), s.max(e))
    };

    let (range_start, range_end) = if start_b < end_b {
        (start_b, end_b)
    } else {
        (0, text_len)
    };
    let original = &tabular.editor.text[range_start..range_end];
    let mut opts = crate::query_tools::default_sqlformat_options();
    match tabular.advanced_editor.keyword_casing {
        crate::models::enums::KeywordCasing::Upper => opts.uppercase = Some(true),
        crate::models::enums::KeywordCasing::Lower => opts.uppercase = Some(false),
        crate::models::enums::KeywordCasing::Preserve => opts.uppercase = None,
    }
    let formatted = sqlfmt(original, &QueryParams::None, &opts);
    if formatted == original {
        return; // no change
    }

    // Replace in editor text using rope-friendly method
    tabular
        .editor
        .apply_single_replace(range_start..range_end, &formatted);

    // Update caret and selection: select the newly formatted block
    let new_end = range_start + formatted.len();
    tabular.selection_start = range_start;
    tabular.selection_end = new_end;
    tabular.cursor_position = new_end;

    // Sync egui selection/caret using char indices
    let to_ci = |s: &str, bi: usize| -> usize { s[..bi.min(s.len())].chars().count() };
    let start_ci = to_ci(&tabular.editor.text, range_start);
    let end_ci = to_ci(&tabular.editor.text, new_end);
    crate::editor_state_adapter::EditorStateAdapter::set_selection(
        ui.ctx(),
        id,
        start_ci,
        end_ci,
        end_ci,
    );
    ui.memory_mut(|m| m.request_focus(id));

    // Mark tab modified and keep content synced
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.content = tabular.editor.text.clone();
        tab.is_modified = true;
    } else {
        tabular.editor.mark_text_modified();
    }

    // Recompute autocomplete, lint etc. if needed
    editor_autocomplete::update_autocomplete(tabular);
}

/// Toggle line comment (CMD/CTRL + /) for SQL queries
/// Supports both single line and multi-line selections
pub(crate) fn toggle_line_comment(tabular: &mut window_egui::Tabular) {
    let text_len = tabular.editor.text.len();
    if text_len == 0 {
        return;
    }

    let (new_text, new_start, new_end) = crate::query_tools::text_actions::toggle_line_comments(
        &tabular.editor.text,
        tabular.selection_start,
        tabular.selection_end,
    );

    if new_text == tabular.editor.text {
        return;
    }

    tabular.editor.apply_single_replace(0..text_len, &new_text);

    tabular.selection_start = new_start;
    tabular.selection_end = new_end;
    tabular.cursor_position = new_end;

    // Mark tab as modified
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.content = tabular.editor.text.clone();
        tab.is_modified = true;
    } else {
        tabular.editor.mark_text_modified();
    }

    // Update autocomplete
    editor_autocomplete::update_autocomplete(tabular);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorSearchMatch {
    pub start: usize,
    pub end: usize,
}

pub fn get_search_matches(
    text: &str,
    pattern: &str,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    in_selection: bool,
    selection_range: Option<(usize, usize)>,
) -> Result<Vec<EditorSearchMatch>, String> {
    if pattern.is_empty() {
        return Ok(Vec::new());
    }

    let (scope_start, scope_end) = if in_selection {
        if let Some((s, e)) = selection_range {
            let s_clamped = s.min(text.len());
            let e_clamped = e.min(text.len());
            if s_clamped < e_clamped {
                (s_clamped, e_clamped)
            } else {
                (0, text.len())
            }
        } else {
            (0, text.len())
        }
    } else {
        (0, text.len())
    };

    let scoped_text = &text[scope_start..scope_end];

    if use_regex {
        let pattern_to_compile = if whole_word {
            format!(r"\b(?:{})\b", pattern)
        } else {
            pattern.to_string()
        };

        let re = regex::RegexBuilder::new(&pattern_to_compile)
            .case_insensitive(!case_sensitive)
            .multi_line(true)
            .build()
            .map_err(|e| e.to_string())?;

        let matches = re
            .find_iter(scoped_text)
            .map(|m| EditorSearchMatch {
                start: scope_start + m.start(),
                end: scope_start + m.end(),
            })
            .collect();
        Ok(matches)
    } else if whole_word {
        let escaped = regex::escape(pattern);
        let pattern_to_compile = format!(r"\b{}\b", escaped);
        let re = regex::RegexBuilder::new(&pattern_to_compile)
            .case_insensitive(!case_sensitive)
            .build()
            .map_err(|e| e.to_string())?;

        let matches = re
            .find_iter(scoped_text)
            .map(|m| EditorSearchMatch {
                start: scope_start + m.start(),
                end: scope_start + m.end(),
            })
            .collect();
        Ok(matches)
    } else if case_sensitive {
        let mut matches = Vec::new();
        let pat_len = pattern.len();
        if pat_len == 0 {
            return Ok(matches);
        }
        let mut cursor = 0;
        while let Some(pos) = scoped_text[cursor..].find(pattern) {
            let start = scope_start + cursor + pos;
            let end = start + pat_len;
            matches.push(EditorSearchMatch { start, end });
            cursor += pos + pat_len.max(1);
            if cursor >= scoped_text.len() {
                break;
            }
        }
        Ok(matches)
    } else {
        let mut matches = Vec::new();
        let pat_lower = pattern.to_lowercase();
        let scoped_lower = scoped_text.to_lowercase();
        let pat_len = pattern.len();
        if pat_len == 0 {
            return Ok(matches);
        }
        let mut cursor = 0;
        while let Some(pos) = scoped_lower[cursor..].find(&pat_lower) {
            let start = scope_start + cursor + pos;
            let end = start + pat_len;
            matches.push(EditorSearchMatch { start, end });
            cursor += pos + pat_len.max(1);
            if cursor >= scoped_lower.len() {
                break;
            }
        }
        Ok(matches)
    }
}

pub(crate) fn find_next_match(tabular: &mut window_egui::Tabular, ui: &egui::Ui) {
    let matches = match get_search_matches(
        &tabular.editor.text,
        &tabular.advanced_editor.find_text,
        tabular.advanced_editor.case_sensitive,
        tabular.advanced_editor.whole_word,
        tabular.advanced_editor.use_regex,
        tabular.advanced_editor.in_selection,
        tabular.advanced_editor.selection_range,
    ) {
        Ok(m) => m,
        Err(e) => {
            tabular.advanced_editor.regex_error = Some(e);
            return;
        }
    };
    tabular.advanced_editor.regex_error = None;
    tabular.advanced_editor.match_count = matches.len();

    if matches.is_empty() {
        return;
    }

    let next_idx = if tabular.advanced_editor.current_match_index + 1 >= matches.len() {
        0
    } else {
        tabular.advanced_editor.current_match_index + 1
    };
    tabular.advanced_editor.current_match_index = next_idx;
    let target = &matches[next_idx];

    // Select the match in the editor
    tabular.selection_start = target.start;
    tabular.selection_end = target.end;
    tabular.cursor_position = target.end;
    tabular.pending_cursor_set = Some(target.end);
    tabular.selected_text = tabular.editor.text[target.start..target.end].to_string();

    let id = editor_widget_id(tabular);
    let to_char_index = |s: &str, byte_idx: usize| -> usize {
        let b = byte_idx.min(s.len());
        s[..b].chars().count()
    };
    let start_ci = to_char_index(&tabular.editor.text, target.start);
    let end_ci = to_char_index(&tabular.editor.text, target.end);
    crate::editor_state_adapter::EditorStateAdapter::set_selection(
        ui.ctx(),
        id,
        start_ci,
        end_ci,
        end_ci,
    );
    ui.ctx().request_repaint();
}

pub(crate) fn find_previous_match(tabular: &mut window_egui::Tabular, ui: &egui::Ui) {
    let matches = match get_search_matches(
        &tabular.editor.text,
        &tabular.advanced_editor.find_text,
        tabular.advanced_editor.case_sensitive,
        tabular.advanced_editor.whole_word,
        tabular.advanced_editor.use_regex,
        tabular.advanced_editor.in_selection,
        tabular.advanced_editor.selection_range,
    ) {
        Ok(m) => m,
        Err(e) => {
            tabular.advanced_editor.regex_error = Some(e);
            return;
        }
    };
    tabular.advanced_editor.regex_error = None;
    tabular.advanced_editor.match_count = matches.len();

    if matches.is_empty() {
        return;
    }

    let prev_idx = if tabular.advanced_editor.current_match_index == 0 {
        matches.len().saturating_sub(1)
    } else {
        tabular.advanced_editor.current_match_index - 1
    };
    tabular.advanced_editor.current_match_index = prev_idx;
    let target = &matches[prev_idx];

    // Select the match in the editor
    tabular.selection_start = target.start;
    tabular.selection_end = target.end;
    tabular.cursor_position = target.end;
    tabular.pending_cursor_set = Some(target.end);
    tabular.selected_text = tabular.editor.text[target.start..target.end].to_string();

    let id = editor_widget_id(tabular);
    let to_char_index = |s: &str, byte_idx: usize| -> usize {
        let b = byte_idx.min(s.len());
        s[..b].chars().count()
    };
    let start_ci = to_char_index(&tabular.editor.text, target.start);
    let end_ci = to_char_index(&tabular.editor.text, target.end);
    crate::editor_state_adapter::EditorStateAdapter::set_selection(
        ui.ctx(),
        id,
        start_ci,
        end_ci,
        end_ci,
    );
    ui.ctx().request_repaint();
}

pub(crate) fn perform_replace_current(tabular: &mut window_egui::Tabular, ui: &egui::Ui) {
    if tabular.advanced_editor.find_text.is_empty() {
        return;
    }
    let matches = match get_search_matches(
        &tabular.editor.text,
        &tabular.advanced_editor.find_text,
        tabular.advanced_editor.case_sensitive,
        tabular.advanced_editor.whole_word,
        tabular.advanced_editor.use_regex,
        tabular.advanced_editor.in_selection,
        tabular.advanced_editor.selection_range,
    ) {
        Ok(m) => m,
        Err(e) => {
            tabular.advanced_editor.regex_error = Some(e);
            return;
        }
    };
    tabular.advanced_editor.regex_error = None;
    tabular.advanced_editor.match_count = matches.len();

    if matches.is_empty() {
        return;
    }

    let cur_idx = tabular
        .advanced_editor
        .current_match_index
        .min(matches.len() - 1);
    let target = &matches[cur_idx];

    let replacement = if tabular.advanced_editor.use_regex {
        if let Ok(re) = regex::RegexBuilder::new(&tabular.advanced_editor.find_text)
            .case_insensitive(!tabular.advanced_editor.case_sensitive)
            .build()
        {
            let matched_slice = &tabular.editor.text[target.start..target.end];
            re.replace(matched_slice, &tabular.advanced_editor.replace_text)
                .to_string()
        } else {
            tabular.advanced_editor.replace_text.clone()
        }
    } else {
        tabular.advanced_editor.replace_text.clone()
    };

    let rep_len = replacement.len();
    let old_range = target.start..target.end;
    tabular.editor.apply_single_replace(old_range, &replacement);
    tabular.highlight_cache.clear();

    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.content = tabular.editor.text.clone();
        tab.is_modified = true;
    }

    // After replacing, compute new matches and advance cursor to next match
    let new_matches = get_search_matches(
        &tabular.editor.text,
        &tabular.advanced_editor.find_text,
        tabular.advanced_editor.case_sensitive,
        tabular.advanced_editor.whole_word,
        tabular.advanced_editor.use_regex,
        tabular.advanced_editor.in_selection,
        tabular.advanced_editor.selection_range,
    )
    .unwrap_or_default();

    tabular.advanced_editor.match_count = new_matches.len();
    if !new_matches.is_empty() {
        let next_idx = cur_idx.min(new_matches.len() - 1);
        tabular.advanced_editor.current_match_index = next_idx;
        let next_target = &new_matches[next_idx];
        tabular.selection_start = next_target.start;
        tabular.selection_end = next_target.end;
        tabular.cursor_position = next_target.end;
        tabular.pending_cursor_set = Some(next_target.end);
        tabular.selected_text = tabular.editor.text[next_target.start..next_target.end].to_string();

        let id = editor_widget_id(tabular);
        let to_char_index = |s: &str, byte_idx: usize| -> usize {
            let b = byte_idx.min(s.len());
            s[..b].chars().count()
        };
        let start_ci = to_char_index(&tabular.editor.text, next_target.start);
        let end_ci = to_char_index(&tabular.editor.text, next_target.end);
        crate::editor_state_adapter::EditorStateAdapter::set_selection(
            ui.ctx(),
            id,
            start_ci,
            end_ci,
            end_ci,
        );
    } else {
        tabular.advanced_editor.current_match_index = 0;
        tabular.cursor_position = target.start + rep_len;
        tabular.selection_start = tabular.cursor_position;
        tabular.selection_end = tabular.cursor_position;
    }
    ui.ctx().request_repaint();
}

pub(crate) fn perform_replace_all(tabular: &mut window_egui::Tabular) {
    if tabular.advanced_editor.find_text.is_empty() {
        return;
    }

    let matches = match get_search_matches(
        &tabular.editor.text,
        &tabular.advanced_editor.find_text,
        tabular.advanced_editor.case_sensitive,
        tabular.advanced_editor.whole_word,
        tabular.advanced_editor.use_regex,
        tabular.advanced_editor.in_selection,
        tabular.advanced_editor.selection_range,
    ) {
        Ok(m) => m,
        Err(e) => {
            tabular.advanced_editor.regex_error = Some(e);
            return;
        }
    };
    tabular.advanced_editor.regex_error = None;

    if matches.is_empty() {
        return;
    }

    let find_text = tabular.advanced_editor.find_text.clone();
    let replace_text = tabular.advanced_editor.replace_text.clone();
    let use_regex = tabular.advanced_editor.use_regex;

    let regex_compiled = if use_regex {
        let pattern_to_compile = if tabular.advanced_editor.whole_word {
            format!(r"\b(?:{})\b", find_text)
        } else {
            find_text.clone()
        };
        regex::RegexBuilder::new(&pattern_to_compile)
            .case_insensitive(!tabular.advanced_editor.case_sensitive)
            .build()
            .ok()
    } else {
        None
    };

    for m in matches.into_iter().rev() {
        let rep = if let Some(ref re) = regex_compiled {
            let matched_slice = &tabular.editor.text[m.start..m.end];
            re.replace(matched_slice, &replace_text).to_string()
        } else {
            replace_text.clone()
        };
        tabular.editor.apply_single_replace(m.start..m.end, &rep);
    }

    tabular.highlight_cache.clear();
    tabular.cursor_position = tabular.cursor_position.min(tabular.editor.text.len());
    tabular.selection_start = tabular.cursor_position;
    tabular.selection_end = tabular.cursor_position;
    tabular.selected_text.clear();
    tabular.advanced_editor.match_count = 0;
    tabular.advanced_editor.current_match_index = 0;

    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.content = tabular.editor.text.clone();
        tab.is_modified = true;
    }
}

fn render_toggle_button(
    ui: &mut egui::Ui,
    is_active: &mut bool,
    text: &str,
    tooltip: &str,
) -> egui::Response {
    let active = *is_active;
    let bg = if active {
        if ui.visuals().dark_mode {
            egui::Color32::from_rgb(37, 99, 235)
        } else {
            egui::Color32::from_rgb(59, 130, 246)
        }
    } else {
        egui::Color32::TRANSPARENT
    };
    let fg = if active {
        egui::Color32::WHITE
    } else {
        ui.visuals().weak_text_color()
    };
    let stroke = if active {
        egui::Stroke::new(1.0, egui::Color32::from_rgb(96, 165, 250))
    } else {
        egui::Stroke::NONE
    };

    let btn = egui::Button::new(egui::RichText::new(text).monospace().size(11.0).color(fg))
        .fill(bg)
        .stroke(stroke)
        .min_size(egui::vec2(22.0, 20.0))
        .corner_radius(egui::CornerRadius::same(3u8));

    let resp = ui.add(btn).on_hover_text(tooltip);
    if resp.clicked() {
        *is_active = !*is_active;
    }
    resp
}

pub(crate) fn render_find_replace_floating_panel(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    _editor_rect: egui::Rect,
) {
    let visible_rect = ui.clip_rect();
    let panel_pos = egui::pos2(
        (visible_rect.max.x - 16.0).max(visible_rect.min.x + 300.0),
        visible_rect.min.y + 8.0,
    );

    let area_id = egui::Id::new("floating_find_replace_panel");
    let mut close_requested = false;
    let mut find_next_requested = false;
    let mut find_prev_requested = false;
    let mut replace_current_requested = false;
    let mut replace_all_requested = false;

    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(panel_pos)
        .show(ui.ctx(), |area_ui| {
            let is_dark = area_ui.visuals().dark_mode;
            let bg_color = if is_dark {
                egui::Color32::from_rgb(26, 28, 35)
            } else {
                egui::Color32::from_rgb(248, 249, 252)
            };
            let border_color = if is_dark {
                egui::Color32::from_rgb(55, 62, 78)
            } else {
                egui::Color32::from_rgb(210, 216, 228)
            };
            let shadow_color = if is_dark {
                egui::Color32::from_black_alpha(120)
            } else {
                egui::Color32::from_black_alpha(40)
            };

            egui::Frame::new()
                .fill(bg_color)
                .stroke(egui::Stroke::new(1.0, border_color))
                .corner_radius(egui::CornerRadius::same(7u8))
                .shadow(egui::Shadow {
                    offset: [0, 4],
                    blur: 12,
                    spread: 0,
                    color: shadow_color,
                })
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(area_ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);

                    // Row 1: Find Row
                    ui.horizontal(|ui| {
                        // Chevron toggle for replace row
                        let chevron_icon = if tabular.advanced_editor.show_replace_row {
                            egui_icons::icons::ICON_EXPAND_MORE
                        } else {
                            egui_icons::icons::ICON_CHEVRON_RIGHT
                        };
                        let chevron_btn = egui::Button::new(
                            chevron_icon
                                .rich_text()
                                .size(13.0)
                                .color(ui.visuals().weak_text_color()),
                        )
                        .fill(egui::Color32::TRANSPARENT)
                        .stroke(egui::Stroke::NONE)
                        .min_size(egui::vec2(16.0, 20.0));

                        if ui
                            .add(chevron_btn)
                            .on_hover_text(format!(
                                "Toggle Replace ({})",
                                crate::keymap::fixed_label("Cmd+H")
                            ))
                            .clicked()
                        {
                            tabular.advanced_editor.show_replace_row =
                                !tabular.advanced_editor.show_replace_row;
                        }

                        // Find Input Field
                        let find_input_id = ui.make_persistent_id("editor_find_input");
                        let find_resp = window_egui::style::commit_search_on_enter(
                            ui,
                            find_input_id,
                            &mut tabular.advanced_editor.find_text,
                            |ui, draft| {
                                ui.add(
                                    egui::TextEdit::singleline(draft)
                                        .id(find_input_id)
                                        .hint_text("Find")
                                        .desired_width(150.0),
                                )
                            },
                        );

                        if tabular.advanced_editor.focus_find_input {
                            find_resp.request_focus();
                            tabular.advanced_editor.focus_find_input = false;
                        }

                        // Keyboard shortcuts when Find input is focused
                        if find_resp.has_focus() {
                            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                if ui.input(|i| i.modifiers.shift) {
                                    find_prev_requested = true;
                                } else {
                                    find_next_requested = true;
                                }
                            }
                            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                close_requested = true;
                            }
                        }

                        // Toggle Buttons (Aa, \b, .*, ☵)
                        render_toggle_button(
                            ui,
                            &mut tabular.advanced_editor.case_sensitive,
                            "Aa",
                            "Match Case (Alt+C)",
                        );
                        render_toggle_button(
                            ui,
                            &mut tabular.advanced_editor.whole_word,
                            "\\b",
                            "Match Whole Word (Alt+W)",
                        );
                        render_toggle_button(
                            ui,
                            &mut tabular.advanced_editor.use_regex,
                            ".*",
                            "Use Regular Expression (Alt+R)",
                        );

                        let in_sel_changed = render_toggle_button(
                            ui,
                            &mut tabular.advanced_editor.in_selection,
                            "☵",
                            "Find in Selection (Alt+L)",
                        )
                        .changed();
                        if in_sel_changed && tabular.advanced_editor.in_selection {
                            if tabular.selection_start < tabular.selection_end {
                                tabular.advanced_editor.selection_range =
                                    Some((tabular.selection_start, tabular.selection_end));
                            } else {
                                tabular.advanced_editor.selection_range = None;
                            }
                        }

                        // Match Count or Status
                        let count_text = if tabular.advanced_editor.regex_error.is_some() {
                            egui::RichText::new("⚠️ Regex error")
                                .size(11.0)
                                .color(egui::Color32::from_rgb(239, 68, 68))
                        } else if tabular.advanced_editor.find_text.is_empty() {
                            egui::RichText::new("").size(11.0)
                        } else if tabular.advanced_editor.match_count > 0 {
                            let curr = tabular.advanced_editor.current_match_index + 1;
                            let total = tabular.advanced_editor.match_count;
                            egui::RichText::new(format!("{} of {}", curr, total))
                                .size(11.0)
                                .color(ui.visuals().weak_text_color())
                        } else {
                            egui::RichText::new("No results")
                                .size(11.0)
                                .color(egui::Color32::from_rgb(239, 68, 68))
                        };

                        let count_label = ui.add_sized([55.0, 20.0], egui::Label::new(count_text));
                        if let Some(ref err) = tabular.advanced_editor.regex_error {
                            count_label.on_hover_text(format!("Regex error: {}", err));
                        }

                        // Previous / Next buttons
                        let prev_btn = egui::Button::new(
                            egui_icons::icons::ICON_KEYBOARD_ARROW_UP
                                .rich_text()
                                .size(13.0),
                        )
                        .min_size(egui::vec2(22.0, 20.0));
                        if ui
                            .add(prev_btn)
                            .on_hover_text("Previous Match (Shift+Enter)")
                            .clicked()
                        {
                            find_prev_requested = true;
                        }

                        let next_btn = egui::Button::new(
                            egui_icons::icons::ICON_KEYBOARD_ARROW_DOWN
                                .rich_text()
                                .size(13.0),
                        )
                        .min_size(egui::vec2(22.0, 20.0));
                        if ui
                            .add(next_btn)
                            .on_hover_text("Next Match (Enter)")
                            .clicked()
                        {
                            find_next_requested = true;
                        }

                        // Close Button
                        let close_btn =
                            egui::Button::new(egui_icons::icons::ICON_CLOSE.rich_text().size(12.0))
                                .fill(egui::Color32::TRANSPARENT)
                                .stroke(egui::Stroke::NONE)
                                .min_size(egui::vec2(20.0, 20.0));
                        if ui.add(close_btn).on_hover_text("Close (Escape)").clicked() {
                            close_requested = true;
                        }
                    });

                    // Row 2: Replace Row (if enabled)
                    if tabular.advanced_editor.show_replace_row {
                        ui.horizontal(|ui| {
                            // Empty spacing to align with chevron
                            ui.allocate_exact_size(egui::vec2(16.0, 20.0), egui::Sense::hover());

                            let replace_input_id = ui.make_persistent_id("editor_replace_input");
                            let replace_edit = egui::TextEdit::singleline(
                                &mut tabular.advanced_editor.replace_text,
                            )
                            .id(replace_input_id)
                            .hint_text("Replace")
                            .desired_width(150.0);

                            let replace_resp = ui.add(replace_edit);

                            if replace_resp.has_focus() {
                                let alt_pressed = ui.input(|i| i.modifiers.alt);

                                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                    if alt_pressed {
                                        replace_all_requested = true;
                                    } else {
                                        replace_current_requested = true;
                                    }
                                }
                                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    close_requested = true;
                                }
                            }

                            // Replace buttons
                            let rep_btn =
                                egui::Button::new(egui::RichText::new("Replace").size(11.0))
                                    .min_size(egui::vec2(58.0, 20.0));
                            if ui.add(rep_btn).on_hover_text("Replace (Enter)").clicked() {
                                replace_current_requested = true;
                            }

                            let rep_all_btn =
                                egui::Button::new(egui::RichText::new("Replace All").size(11.0))
                                    .min_size(egui::vec2(76.0, 20.0));
                            if ui
                                .add(rep_all_btn)
                                .on_hover_text("Replace All (Alt+Enter)")
                                .clicked()
                            {
                                replace_all_requested = true;
                            }
                        });
                    }
                });
        });

    if close_requested {
        tabular.advanced_editor.show_find_replace = false;
        let id = editor_widget_id(tabular);
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
    }
    if find_next_requested {
        find_next_match(tabular, ui);
    }
    if find_prev_requested {
        find_previous_match(tabular, ui);
    }
    if replace_current_requested {
        perform_replace_current(tabular, ui);
    }
    if replace_all_requested {
        perform_replace_all(tabular);
    }
}

pub(crate) fn navigate_command_palette(tabular: &mut window_egui::Tabular, direction: i32) {
    // Filter commands based on current input
    let filtered_commands: Vec<String> = if tabular.command_palette_input.is_empty() {
        tabular.command_palette_items.clone()
    } else {
        tabular
            .command_palette_items
            .iter()
            .filter(|cmd| {
                cmd.to_lowercase()
                    .contains(&tabular.command_palette_input.to_lowercase())
            })
            .cloned()
            .collect()
    };

    if filtered_commands.is_empty() {
        return;
    }

    // Update selected index with wrapping
    if direction > 0 {
        // Down arrow
        tabular.command_palette_selected_index =
            (tabular.command_palette_selected_index + 1) % filtered_commands.len();
    } else {
        // Up arrow
        if tabular.command_palette_selected_index == 0 {
            tabular.command_palette_selected_index = filtered_commands.len() - 1;
        } else {
            tabular.command_palette_selected_index -= 1;
        }
    }
}

pub(crate) fn execute_selected_command(tabular: &mut window_egui::Tabular) {
    tabular.is_table_browse_mode = false;
    // Filter commands based on current input
    let filtered_commands: Vec<String> = if tabular.command_palette_input.is_empty() {
        tabular.command_palette_items.clone()
    } else {
        tabular
            .command_palette_items
            .iter()
            .filter(|cmd| {
                cmd.to_lowercase()
                    .contains(&tabular.command_palette_input.to_lowercase())
            })
            .cloned()
            .collect()
    };

    if tabular.command_palette_selected_index < filtered_commands.len() {
        let selected_command = filtered_commands[tabular.command_palette_selected_index].clone();
        execute_command(tabular, &selected_command);
    }
}

pub(crate) fn navigate_theme_selector(tabular: &mut window_egui::Tabular, direction: i32) {
    // There are 3 themes available
    let theme_count = 3;

    // Update selected index with wrapping
    if direction > 0 {
        // Down arrow
        tabular.theme_selector_selected_index =
            (tabular.theme_selector_selected_index + 1) % theme_count;
    } else {
        // Up arrow
        if tabular.theme_selector_selected_index == 0 {
            tabular.theme_selector_selected_index = theme_count - 1;
        } else {
            tabular.theme_selector_selected_index -= 1;
        }
    }
}

pub(crate) fn select_current_theme(tabular: &mut window_egui::Tabular) {
    // Map index to theme
    let theme = match tabular.theme_selector_selected_index {
        0 => models::structs::EditorColorTheme::GithubDark,
        1 => models::structs::EditorColorTheme::GithubLight,
        2 => models::structs::EditorColorTheme::Gruvbox,
        _ => models::structs::EditorColorTheme::GithubDark, // fallback
    };

    tabular.advanced_editor.theme = theme;
    tabular.show_theme_selector = false;
}

/// Id field pencarian command palette (dipakai juga oleh handler Enter global).
pub(crate) fn command_palette_search_id() -> egui::Id {
    egui::Id::new("command_palette_search_field")
}

pub(crate) fn render_command_palette(tabular: &mut window_egui::Tabular, ctx: &egui::Context) {
    let progress = window_egui::style::render_modal_backdrop(
        ctx,
        "command_palette",
        tabular.show_command_palette,
    );
    if progress <= 0.01 {
        return;
    }

    let screen_rect = ctx.content_rect();
    let modal_width = 580.0;
    let modal_x = (screen_rect.width() - modal_width) / 2.0;
    let base_y = 100.0;
    let animated_y = base_y + (1.0 - progress) * -20.0;

    egui::Area::new(egui::Id::new("command_palette_spotlight"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(modal_x, animated_y))
        .show(ctx, |ui| {
            let is_dark = ui.visuals().dark_mode;
            let bg_color = if is_dark {
                egui::Color32::from_rgb(26, 28, 36)
            } else {
                egui::Color32::from_rgb(255, 255, 255)
            };
            let stroke_color = if is_dark {
                egui::Color32::from_rgb(58, 62, 78)
            } else {
                egui::Color32::from_rgb(210, 215, 225)
            };

            egui::Frame::new()
                .fill(bg_color)
                .stroke(egui::Stroke::new(1.0, stroke_color))
                .corner_radius(egui::CornerRadius::same(12u8))
                .shadow(egui::Shadow {
                    offset: [0, 10],
                    blur: 24,
                    spread: 0,
                    color: egui::Color32::from_black_alpha(120),
                })
                .inner_margin(egui::Margin::same(0))
                .show(ui, |ui| {
                    ui.set_width(modal_width);
                    ui.vertical(|ui| {
                        // Top Search Bar Header
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(14, 12))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("🔍")
                                            .size(16.0)
                                            .color(ui.visuals().text_color().linear_multiply(0.7)),
                                    );
                                    ui.add_space(4.0);

                                    let search_id = command_palette_search_id();
                                    let response = window_egui::style::commit_search_on_enter(
                                        ui,
                                        search_id,
                                        &mut tabular.command_palette_input,
                                        |ui, draft| {
                                            let text_edit = egui::TextEdit::singleline(draft)
                                                .id(search_id)
                                                .hint_text("Type a command or search tables... (⌘P / ⌘K)")
                                                .frame(egui::Frame::NONE)
                                                .font(egui::FontId::proportional(15.0));
                                            ui.add_sized([modal_width - 80.0, 26.0], text_edit)
                                        },
                                    );

                                    if response.changed() {
                                        tabular.command_palette_selected_index = 0;
                                    }

                                    if tabular.command_palette_input.is_empty() {
                                        response.request_focus();
                                    }
                                });
                            });

                        // 1px Divider
                        let cur_min = ui.cursor().min;
                        ui.painter().hline(
                            cur_min.x..=(cur_min.x + modal_width),
                            cur_min.y,
                            egui::Stroke::new(1.0, stroke_color),
                        );
                        ui.add_space(4.0);

                        // Filter commands based on input
                        let filtered_commands: Vec<String> =
                            if tabular.command_palette_input.is_empty() {
                                tabular.command_palette_items.clone()
                            } else {
                                tabular
                                    .command_palette_items
                                    .iter()
                                    .filter(|cmd| {
                                        cmd.to_lowercase()
                                            .contains(&tabular.command_palette_input.to_lowercase())
                                    })
                                    .cloned()
                                    .collect()
                            };

                        if tabular.command_palette_selected_index >= filtered_commands.len()
                            && !filtered_commands.is_empty()
                        {
                            tabular.command_palette_selected_index = 0;
                        }

                        // Command List Container
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(340.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        if filtered_commands.is_empty() {
                                            ui.add_space(20.0);
                                            ui.vertical_centered(|ui| {
                                                ui.label(
                                                    egui::RichText::new("No matching commands or tables found")
                                                        .size(13.0)
                                                        .color(ui.visuals().text_color().linear_multiply(0.5)),
                                                );
                                            });
                                            ui.add_space(20.0);
                                        } else {
                                            let mut last_category = "";
                                            for (index, command) in filtered_commands.iter().enumerate() {
                                                let is_selected = index == tabular.command_palette_selected_index;

                                                // Parse category & shortcut
                                                let (cat, icon) = if command.starts_with("Table: ") {
                                                    ("Tables & Views", egui_icons::icons::MDI_TABLE.codepoint)
                                                } else if command.starts_with("View: ") {
                                                    ("Tables & Views", egui_icons::icons::ICON_VISIBILITY.codepoint)
                                                } else if command.starts_with("Preferences: ") {
                                                    ("Preferences", egui_icons::icons::ICON_SETTINGS.codepoint)
                                                } else if command.starts_with("Data: ") {
                                                    ("Data Tools", egui_icons::icons::ICON_BAR_CHART.codepoint)
                                                } else if command.starts_with("Transaction: ") {
                                                    ("Transactions", egui_icons::icons::ICON_LOCK.codepoint)
                                                } else {
                                                    ("Actions", egui_icons::icons::ICON_BOLT.codepoint)
                                                };

                                                if cat != last_category && tabular.command_palette_input.is_empty() {
                                                    last_category = cat;
                                                    ui.add_space(6.0);
                                                    ui.label(
                                                        egui::RichText::new(cat)
                                                            .size(11.0)
                                                            .strong()
                                                            .color(window_egui::style::theme_accent(ctx)),
                                                    );
                                                    ui.add_space(2.0);
                                                }

                                                // Split label and shortcut hint
                                                let (label, shortcut_opt) = if let Some(pos) = command.find("  ") {
                                                    let label = command[..pos].trim();
                                                    let shortcut = command[pos..].trim();
                                                    (label, Some(shortcut))
                                                } else {
                                                    (command.as_str(), None)
                                                };

                                                let item_bg = if is_selected {
                                                    if is_dark {
                                                        egui::Color32::from_rgb(46, 50, 66)
                                                    } else {
                                                        egui::Color32::from_rgb(230, 236, 245)
                                                    }
                                                } else {
                                                    egui::Color32::TRANSPARENT
                                                };

                                                let item_frame = egui::Frame::new()
                                                    .fill(item_bg)
                                                    .corner_radius(egui::CornerRadius::same(6u8))
                                                    .inner_margin(egui::Margin::symmetric(10, 6));

                                                let item_resp = item_frame.show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label(egui::RichText::new(icon).size(13.0));
                                                        ui.add_space(4.0);

                                                        let title_text = if is_selected {
                                                            egui::RichText::new(label).strong().size(13.5).color(
                                                                if is_dark { egui::Color32::WHITE } else { egui::Color32::BLACK },
                                                            )
                                                        } else {
                                                            egui::RichText::new(label).size(13.5)
                                                        };
                                                        ui.label(title_text);

                                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                            if let Some(sc) = shortcut_opt {
                                                                window_egui::style::render_shortcut_badge(ui, sc);
                                                            }
                                                        });
                                                    });
                                                }).response;

                                                let clicked = item_resp.interact(egui::Sense::click()).clicked();
                                                if is_selected {
                                                    item_resp.scroll_to_me(Some(egui::Align::Center));
                                                }

                                                if clicked {
                                                    execute_command(tabular, command);
                                                }
                                            }
                                        }
                                    });
                            });

                        // 1px Divider before footer
                        let footer_cur_min = ui.cursor().min;
                        ui.painter().hline(
                            footer_cur_min.x..=(footer_cur_min.x + modal_width),
                            footer_cur_min.y,
                            egui::Stroke::new(1.0, stroke_color),
                        );

                        // Footer with keyboard navigation guidance
                        egui::Frame::new()
                            .fill(if is_dark { egui::Color32::from_rgb(20, 21, 28) } else { egui::Color32::from_rgb(245, 246, 250) })
                            .corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 12, se: 12 })
                            .inner_margin(egui::Margin::symmetric(14, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("Tabular Spotlight")
                                            .size(11.0)
                                            .color(ui.visuals().text_color().linear_multiply(0.5)),
                                    );

                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        window_egui::style::render_shortcut_badge(ui, "Esc");
                                        ui.label(egui::RichText::new("Close").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                        ui.add_space(6.0);

                                        window_egui::style::render_shortcut_badge(ui, "↵");
                                        ui.label(egui::RichText::new("Select").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                        ui.add_space(6.0);

                                        window_egui::style::render_shortcut_badge(ui, "↑↓");
                                        ui.label(egui::RichText::new("Navigate").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                    });
                                });
                            });
                    });
                });
        });
}

/// Nama tabel/view untuk item quick open `"Table: x"` / `"View: x"`. Perintah
/// menu yang kebetulan berawalan `"View: "` (Toggle Sidebar, Refresh, ...)
/// bukan nama view dan menghasilkan `None`.
pub(crate) fn browse_target(key: &str) -> Option<&str> {
    if let Some(table) = key.strip_prefix("Table: ") {
        return Some(table.trim());
    }
    let view = key.strip_prefix("View: ")?;
    let is_command = key == "View: Refresh"
        || window_egui::app_menu::command_keys().any(|command| command == key);
    (!is_command).then(|| view.trim())
}

pub(crate) fn execute_command(tabular: &mut window_egui::Tabular, command: &str) {
    // Strip trailing shortcut hint (everything after first "  " sequence of spaces) for matching
    let cmd = command.trim_end();
    let key = if let Some(pos) = cmd.find("  ") {
        cmd[..pos].trim()
    } else {
        cmd
    };

    tabular.show_command_palette = false;
    tabular.command_palette_input.clear();
    tabular.command_palette_selected_index = 0;

    if let Some(table_name) = browse_target(key) {
        if !table_name.is_empty() {
            let query = format!("SELECT * FROM {} LIMIT 100;", table_name);
            let title = table_name.to_string();
            create_new_tab_with_connection_and_database(
                tabular,
                title,
                query,
                tabular.current_connection_id,
                None,
            );
        }
        return;
    }

    match key {
        "Query: Run" => {
            execute_query(tabular);
        }
        "Query: Format SQL" => {
            // reformat_current_sql requires a Ui reference; hint shown, user uses ⌘⇧F keyboard shortcut
        }
        "Query: Explain" => {
            let text = tabular.editor.text.clone();
            explain_current_query(tabular, text);
        }
        "Query: New Tab" => {
            create_new_tab(tabular, String::new(), String::new());
        }
        "Query: Close Tab" => {
            if !tabular.query_tabs.is_empty() {
                // Tab panel yang fokus (bisa panel kanan split view).
                let idx = window_egui::split_view::focused_tab_index(tabular);
                crate::session_restore::request_close_tab(tabular, idx);
            }
        }
        "Query: Save Tab" => {
            let focused = window_egui::split_view::focused_tab_index(tabular);
            if focused == tabular.active_tab_index {
                let _ = save_current_tab(tabular);
            } else if let Err(e) = save_tab_at(tabular, focused) {
                tabular.toasts.error(e);
            }
        }
        "Query: Open SQL File..." => {
            crate::sidebar_query::prompt_open_sql_file(tabular, None);
        }
        "File: Open File..." => {
            window_egui::file_viewer_ui::open_dialog(tabular);
        }
        "Editor: Edit SQL Snippets..." => match crate::user_snippets::ensure_file() {
            Ok(path) => window_egui::file_viewer_ui::open_path(tabular, &path),
            Err(e) => tabular
                .toasts
                .error(format!("Could not create the snippets file: {e}")),
        },
        "Editor: Toggle Fold" => run_fold_command(tabular, FoldCommand::ToggleFold),
        "Editor: Fold All" => run_fold_command(tabular, FoldCommand::FoldAll),
        "Editor: Unfold All" => run_fold_command(tabular, FoldCommand::UnfoldAll),
        "Editor: Toggle Bookmark" => run_fold_command(tabular, FoldCommand::ToggleBookmark),
        "Editor: Next Bookmark" => run_fold_command(tabular, FoldCommand::NextBookmark),
        "Editor: Previous Bookmark" => run_fold_command(tabular, FoldCommand::PrevBookmark),
        "Editor: Go to Bookmark..." => run_fold_command(tabular, FoldCommand::GoToBookmark),
        "Editor: Go to Definition" => {
            go_to_definition(tabular);
        }
        "Editor: Rename Symbol" => {
            begin_rename_symbol(tabular);
        }
        "Editor: Next Problem" => {
            window_egui::diagnostics_jobs::goto_problem(tabular, true);
        }
        "Editor: Previous Problem" => {
            window_egui::diagnostics_jobs::goto_problem(tabular, false);
        }
        "Editor: Quick Fix" => {
            window_egui::diagnostics_jobs::quick_fix_at_cursor(tabular);
        }
        "Editor: Show Problems" => {
            window_egui::diagnostics_ui::open_problems(tabular);
        }
        "Editor: Show Hover Info" => {
            show_hover_info(tabular);
        }
        "Editor: Toggle Lint Suggestions" => {
            tabular.live_lints = !tabular.live_lints;
            tabular.diagnostics.needs_merge = true;
            tabular.prefs_dirty = true;
            tabular.try_save_prefs();
            tabular.toasts.info(if tabular.live_lints {
                "Style and performance suggestions are on."
            } else {
                "Style and performance suggestions are off."
            });
        }
        "Editor: Toggle Live Error Checking" => {
            tabular.live_diagnostics = !tabular.live_diagnostics;
            tabular.prefs_dirty = true;
            tabular.try_save_prefs();
            tabular.toasts.info(if tabular.live_diagnostics {
                "Error checking while typing is on."
            } else {
                "Error checking while typing is off."
            });
        }
        "Editor: Toggle Find & Replace" => {
            tabular.advanced_editor.show_find_replace = !tabular.advanced_editor.show_find_replace;
        }
        "Editor: Toggle Word Wrap" => {
            tabular.advanced_editor.word_wrap = !tabular.advanced_editor.word_wrap;
        }
        "Editor: Toggle Line Numbers" => {
            tabular.advanced_editor.show_line_numbers = !tabular.advanced_editor.show_line_numbers;
        }
        "Data: Export CSV" => {
            crate::export::export_to_csv(
                &tabular.all_table_data,
                &tabular.current_table_headers,
                &tabular.current_table_name,
            );
        }
        "Data: Export JSON" => {
            crate::export::export_to_json(
                &tabular.all_table_data,
                &tabular.current_table_headers,
                &tabular.current_table_name,
            );
        }
        "Data: Export SQL Inserts" => {
            let db_type = tabular
                .current_connection_id
                .and_then(|id| tabular.connections.iter().find(|c| c.id == Some(id)))
                .map(|c| c.connection_type.clone());
            crate::export::export_to_sql_inserts(
                &tabular.all_table_data,
                &tabular.current_table_headers,
                &tabular.current_table_name,
                db_type.as_ref(),
            );
        }
        "Data: Export Markdown" => {
            crate::export::export_to_markdown(
                &tabular.all_table_data,
                &tabular.current_table_headers,
                &tabular.current_table_name,
            );
        }
        "Data: Export with Options" => {
            tabular
                .transfer_ui
                .request(crate::window_egui::transfer_ui::TransferAction::ExportResult);
        }
        "Data: Open Data File" => {
            tabular
                .transfer_ui
                .request(crate::window_egui::transfer_ui::TransferAction::OpenDataFile(None));
        }
        "Data: Decrypt Exported File" => {
            tabular
                .transfer_ui
                .request(crate::window_egui::transfer_ui::TransferAction::DecryptFile);
        }
        "Data: Transfer Tables" | "Data: Compare Data" | "Data: Export Database Objects" => {
            use crate::window_egui::transfer_ui::TransferAction;
            // Mulai dari koneksi dan database tab aktif bila ada.
            let conn_id = tabular.current_connection_id;
            let database = tabular
                .query_tabs
                .get(tabular.active_tab_index)
                .and_then(|tab| tab.database_name.clone());
            tabular.transfer_ui.request(match key {
                "Data: Transfer Tables" => TransferAction::Transfer {
                    conn_id,
                    database,
                    table: None,
                },
                "Data: Compare Data" => TransferAction::CompareData {
                    conn_id,
                    database,
                    table: None,
                },
                _ => TransferAction::ExportObjects {
                    conn_id,
                    database,
                    preselect: None,
                },
            });
        }
        "Export All Data (ZIP)" | "File: Export All Data (ZIP)" => {
            tabular.show_export_all_dialog = true;
        }
        "Import All Data (ZIP)" | "File: Import All Data (ZIP)" => {
            tabular.show_import_all_dialog = true;
        }
        "Data: Import CSV" => {
            if let Some(conn_id) = tabular.current_connection_id {
                let db_type = tabular
                    .connections
                    .iter()
                    .find(|c| c.id == Some(conn_id))
                    .map(|c| c.connection_type.clone())
                    .unwrap_or(crate::models::enums::DatabaseType::MySQL);
                tabular.show_csv_import_dialog = true;
                tabular.csv_import_state = Some(crate::models::structs::CsvImportState {
                    source: Default::default(),
                    connection_id: conn_id,
                    database_name: None,
                    table_name: tabular.current_table_name.clone(),
                    db_type,
                    file_path: None,
                    delimiter: ',',
                    has_header_row: true,
                    null_value: String::new(),
                    preview_headers: Vec::new(),
                    preview_rows: Vec::new(),
                    table_columns: tabular.current_table_headers.clone(),
                    column_mappings: Vec::new(),
                    status: crate::models::structs::CsvImportStatus::Idle,
                    progress_message: String::new(),
                });
            }
        }
        "Transaction: Begin / Toggle" => {
            if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                tab.tx_mode = !tab.tx_mode;
            }
        }
        "Transaction: Commit" => {
            send_session_tx_command(tabular, true);
        }
        "Transaction: Rollback" => {
            send_session_tx_command(tabular, false);
        }
        "DBA: Live Process Monitor" => {
            if let Some(conn_id) = tabular.current_connection_id {
                open_dba_monitor_tab(tabular, conn_id, models::enums::DbaMonitorTab::Processlist);
            } else if let Some(first_conn) = tabular.connections.first().and_then(|c| c.id) {
                open_dba_monitor_tab(
                    tabular,
                    first_conn,
                    models::enums::DbaMonitorTab::Processlist,
                );
            }
        }
        "Query: Insights (Most Run / Slowest)" => {
            tabular.open_query_insights();
        }
        "DBA: Server Dashboard" => {
            if let Some(conn_id) = tabular
                .current_connection_id
                .or_else(|| tabular.connections.first().and_then(|c| c.id))
            {
                open_dba_monitor_tab(tabular, conn_id, models::enums::DbaMonitorTab::Dashboard);
            }
        }
        "DBA: Deadlock & Lock Tree" => {
            if let Some(conn_id) = tabular.current_connection_id {
                open_dba_monitor_tab(tabular, conn_id, models::enums::DbaMonitorTab::LockTree);
            } else if let Some(first_conn) = tabular.connections.first().and_then(|c| c.id) {
                open_dba_monitor_tab(tabular, first_conn, models::enums::DbaMonitorTab::LockTree);
            }
        }
        "DBA: Manage Users & Privileges" => {
            if let Some(conn_id) = tabular.current_connection_id {
                open_user_manager_tab(tabular, conn_id, crate::user_manager::UserManagerTab::Users);
            } else if let Some(first_conn) = tabular.connections.first().and_then(|c| c.id) {
                open_user_manager_tab(
                    tabular,
                    first_conn,
                    crate::user_manager::UserManagerTab::Users,
                );
            }
        }
        "DBA: Create New User" => {
            if let Some(conn_id) = tabular.current_connection_id {
                open_user_manager_tab(
                    tabular,
                    conn_id,
                    crate::user_manager::UserManagerTab::CreateUser,
                );
            } else if let Some(first_conn) = tabular.connections.first().and_then(|c| c.id) {
                open_user_manager_tab(
                    tabular,
                    first_conn,
                    crate::user_manager::UserManagerTab::CreateUser,
                );
            }
        }
        "Plugins: Extensibility & Wasm Automation" | "Plugins: Open Plugins Manager" => {
            tabular.settings_active_pref_tab = crate::window_egui::PrefTab::Plugins;
            tabular.show_settings_window = true;
        }
        "View: Refresh" => {
            crate::data_table::refresh_current_table_data(tabular);
        }
        "Preferences: Color Theme" => {
            tabular.request_theme_selector = true;
            tabular.theme_selector_selected_index = 0;
        }
        "Preferences: Settings" => {
            tabular.show_settings_window = true;
        }
        "Help: Keyboard Shortcuts" => {
            tabular.show_shortcuts_window = true;
        }
        _ => {
            if !window_egui::app_menu::run_extra_command(tabular, key) {
                debug!("Unknown command: {}", key);
            }
        }
    }
}

/// Extract the identifier word at `pos` in `text` (SQL identifier chars: alphanumeric + _).
fn word_at_cursor(text: &str, pos: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    if len == 0 || pos > len {
        return None;
    }
    // Clamp to last char if pos == len
    let p = pos.min(len.saturating_sub(1));
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if !is_ident(bytes[p]) {
        return None;
    }
    let start = (0..=p).rev().take_while(|&i| is_ident(bytes[i])).last()?;
    let end = (p..len)
        .take_while(|&i| is_ident(bytes[i]))
        .last()
        .map(|i| i + 1)
        .unwrap_or(p + 1);
    Some(&text[start..end])
}

/// Find first tree node whose name (case-insensitive) matches `name` and is a table/view.
fn find_table_in_tree<'a>(
    nodes: &'a [crate::models::structs::TreeNode],
    name: &str,
) -> Option<&'a crate::models::structs::TreeNode> {
    use crate::models::enums::NodeType;
    for node in nodes {
        if matches!(node.node_type, NodeType::Table | NodeType::View)
            && node.name.to_lowercase() == name.to_lowercase()
        {
            return Some(node);
        }
        if let Some(found) = find_table_in_tree(&node.children, name) {
            return Some(found);
        }
    }
    None
}

/// Go-to-definition: finds the word under the editor cursor and navigates the sidebar
/// to the matching table/view. Shows a toast if nothing is found.
/// Perintah "Show Hover Info": buka kartu penjelasan untuk diagnostik di
/// kursor (nanti juga untuk nama tabel/kolom/fungsi di kursor).
pub(crate) fn show_hover_info(tabular: &mut window_egui::Tabular) {
    if !window_egui::diagnostics_jobs::show_hover_at_cursor(tabular) {
        tabular.toasts.info("Nothing to explain at the cursor.");
    }
}

pub(crate) fn go_to_definition(tabular: &mut window_egui::Tabular) {
    let cursor = tabular.cursor_position;
    let text = tabular.editor.text.clone();
    let word = match word_at_cursor(&text, cursor) {
        Some(w) => w.to_string(),
        None => {
            tabular
                .toasts
                .info("Go to definition: no identifier at cursor");
            return;
        }
    };

    // Search sidebar tree for a matching table/view
    let tree = tabular.items_tree.clone();
    if let Some(node) = find_table_in_tree(&tree, &word) {
        // Navigate: set the connection from the node's context
        if let Some(conn_id) = node.connection_id {
            tabular.current_connection_id = Some(conn_id);
        }
        tabular.current_table_name = node.name.clone();
        // Expand the tree to reveal the node
        expand_tree_to_table(&mut tabular.items_tree, &word);
        tabular
            .toasts
            .info(format!("Go to definition: navigated to '{}'", word));
    } else {
        tabular
            .toasts
            .info(format!("Go to definition: '{}' not found in schema", word));
    }
}

/// Recursively expand tree nodes until a Table/View named `target` is found.
fn expand_tree_to_table(nodes: &mut [crate::models::structs::TreeNode], target: &str) -> bool {
    use crate::models::enums::NodeType;
    for node in nodes.iter_mut() {
        if matches!(node.node_type, NodeType::Table | NodeType::View)
            && node.name.to_lowercase() == target.to_lowercase()
        {
            node.is_expanded = true;
            return true;
        }
        if expand_tree_to_table(&mut node.children, target) {
            node.is_expanded = true;
            return true;
        }
    }
    false
}

/// Begin rename: extract word at cursor and open the rename dialog.
pub(crate) fn begin_rename_symbol(tabular: &mut window_egui::Tabular) {
    let cursor = tabular.cursor_position;
    let text = tabular.editor.text.clone();
    match word_at_cursor(&text, cursor) {
        Some(w) => {
            tabular.rename_symbol_old = w.to_string();
            tabular.rename_symbol_new = w.to_string();
            tabular.rename_symbol_active = true;
        }
        None => {
            tabular.toasts.info("Rename: no identifier at cursor");
        }
    }
}

/// Apply the rename: replace all whole-word occurrences of `old` with `new` in the current tab.
pub(crate) fn commit_rename_symbol(tabular: &mut window_egui::Tabular) {
    let old = tabular.rename_symbol_old.clone();
    let new = tabular.rename_symbol_new.clone();
    tabular.rename_symbol_active = false;

    if old.is_empty() || new.is_empty() || old == new {
        return;
    }

    // Replace whole-word occurrences (not inside longer identifiers)
    let text = tabular.editor.text.clone();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut result = String::with_capacity(text.len());
    let mut i = 0;
    let chars: Vec<char> = text.chars().collect();
    let old_chars: Vec<char> = old.chars().collect();
    let olen = old_chars.len();

    while i < chars.len() {
        if chars[i..].starts_with(&old_chars) {
            let before_ok = i == 0 || !is_ident(chars[i - 1]);
            let after_ok = (i + olen) >= chars.len() || !is_ident(chars[i + olen]);
            if before_ok && after_ok {
                result.push_str(&new);
                i += olen;
                continue;
            }
        }
        result.push(chars[i]);
        i += 1;
    }

    tabular.editor.text = result;
    tabular
        .toasts
        .info(format!("Renamed '{}' → '{}'", old, new));
}

/// Render the floating rename-symbol dialog.
pub(crate) fn render_rename_symbol_dialog(tabular: &mut window_egui::Tabular, ctx: &egui::Context) {
    let mut commit = false;
    let mut cancel = false;

    egui::Area::new(egui::Id::new("rename_symbol_dialog"))
        .fixed_pos(egui::pos2(
            ctx.content_rect().center().x - 200.0,
            ctx.content_rect().center().y - 60.0,
        ))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::default()
                .fill(ui.style().visuals.window_fill)
                .stroke(ui.style().visuals.window_stroke)
                .shadow(egui::epaint::Shadow::default())
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.set_min_width(400.0);
                    ui.label(
                        egui::RichText::new(format!("Rename '{}'", tabular.rename_symbol_old))
                            .strong(),
                    );
                    ui.add_space(8.0);
                    let resp = ui.add_sized(
                        [380.0, 24.0],
                        egui::TextEdit::singleline(&mut tabular.rename_symbol_new)
                            .hint_text("New name…"),
                    );
                    resp.request_focus();
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Rename").clicked() {
                            commit = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
        });

    // Check Enter/Escape outside the closure (no borrow conflict)
    ctx.input(|i| {
        if i.key_pressed(egui::Key::Enter) {
            commit = true;
        }
        if i.key_pressed(egui::Key::Escape) {
            cancel = true;
        }
    });

    if commit {
        commit_rename_symbol(tabular);
    } else if cancel {
        tabular.rename_symbol_active = false;
        tabular.rename_symbol_old.clear();
        tabular.rename_symbol_new.clear();
    }
}

pub(crate) fn render_theme_selector(tabular: &mut window_egui::Tabular, ctx: &egui::Context) {
    // Create a centered modal dialog for theme selection
    egui::Area::new(egui::Id::new("theme_selector"))
        .fixed_pos(egui::pos2(
            ctx.content_rect().center().x - 200.0,
            ctx.content_rect().center().y - 150.0,
        ))
        .show(ctx, |ui| {
            egui::Frame::default()
                .fill(ui.style().visuals.window_fill)
                .stroke(ui.style().visuals.window_stroke)
                .shadow(egui::epaint::Shadow::default())
                .inner_margin(egui::Margin::same(15))
                .show(ui, |ui| {
                    ui.set_min_size(egui::vec2(400.0, 300.0));

                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("Select Color Theme").heading());
                        ui.separator();

                        ui.spacing_mut().item_spacing.y = 8.0;

                        // Available themes with descriptions
                        let themes = [
                            (
                                models::structs::EditorColorTheme::GithubDark,
                                "GitHub Dark",
                                "Dark theme with blue accents",
                            ),
                            (
                                models::structs::EditorColorTheme::GithubLight,
                                "GitHub Light",
                                "Light theme with subtle colors",
                            ),
                            (
                                models::structs::EditorColorTheme::Gruvbox,
                                "Gruvbox",
                                "Retro warm theme with earthy colors",
                            ),
                        ];

                        for (index, (theme, name, description)) in themes.iter().enumerate() {
                            let is_current = tabular.advanced_editor.theme == *theme;
                            let is_selected = index == tabular.theme_selector_selected_index;

                            // Create horizontal layout for theme item
                            ui.horizontal(|ui| {
                                // Current theme indicator (checkmark)
                                if is_current {
                                    ui.label(egui_icons::icons::ICON_CHECK.codepoint);
                                } else {
                                    ui.label(" "); // Space for alignment
                                }

                                // Theme name with different styling based on selection
                                let text = if is_selected {
                                    // Highlight the selected item for keyboard navigation
                                    egui::RichText::new(*name)
                                        .size(16.0)
                                        .background_color(ui.style().visuals.selection.bg_fill)
                                        .color(ui.style().visuals.selection.stroke.color)
                                } else if is_current {
                                    // Bold text for current theme
                                    egui::RichText::new(*name)
                                        .size(16.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(0, 150, 255))
                                // Blue for current
                                } else {
                                    // Normal text for other themes
                                    egui::RichText::new(*name).size(16.0)
                                };

                                let response = ui.label(text);

                                // Handle click to select theme
                                if response.clicked() && !is_current {
                                    tabular.advanced_editor.theme = *theme;
                                    tabular.show_theme_selector = false;
                                }
                            });

                            // Show description with indentation
                            ui.horizontal(|ui| {
                                ui.add_space(20.0); // Indent description
                                ui.label(egui::RichText::new(*description).size(12.0).weak());
                            });
                            ui.add_space(5.0);
                        }

                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label("Use");
                            ui.code("↑↓");
                            ui.label("to navigate,");
                            ui.code("Enter");
                            ui.label("to select,");
                            ui.code("Escape");
                            ui.label("to close");
                        });
                    });
                });
        });
}

pub(crate) fn execute_query_with_text(tabular: &mut window_egui::Tabular, selected_text: String) {
    tabular.is_table_browse_mode = false;
    tabular.extend_query_icon_hold();

    let text_hash = format!("{:x}", md5::compute(&selected_text));
    log::debug!(
        "🚀 EXECUTE - Received (len {}, hash {}): '{}'",
        selected_text.len(),
        text_hash,
        selected_text.chars().take(150).collect::<String>()
    );
    log::debug!(
        "   pending_query: '{}'",
        tabular.pending_query.chars().take(50).collect::<String>()
    );
    log::debug!(
        "   tabular.selected_text field: '{}'",
        tabular.selected_text.chars().take(100).collect::<String>()
    );

    let mut used_pending_query = false;
    let query = if !tabular.pending_query.trim().is_empty() {
        used_pending_query = true;
        log::debug!("   Using pending_query");
        tabular.pending_query.trim().to_string()
    } else if !selected_text.trim().is_empty() {
        log::debug!(
            "   Using provided selected_text (len: {})",
            selected_text.len()
        );
        let result = selected_text.trim().to_string();
        log::debug!("   After trim, query length: {}", result.len());
        result
    } else {
        log::debug!("   ⚠️ Falling back to cursor/full text");
        let cursor_query = extract_query_from_cursor(tabular);
        if !cursor_query.trim().is_empty() {
            log::debug!("   Using cursor query");
            cursor_query
        } else {
            log::debug!("   Using full editor text");
            tabular.editor.text.trim().to_string()
        }
    };

    if used_pending_query && tabular.selected_text.trim().is_empty() {
        tabular.selected_text = query.clone();
    }

    log::debug!(
        "   Final query (len {}): '{}'",
        query.len(),
        query.chars().take(150).collect::<String>()
    );

    execute_query_internal(tabular, query);
}

/// Jalankan hanya statement di posisi kursor, mengabaikan seleksi.
pub(crate) fn run_statement_at_cursor(tabular: &mut window_egui::Tabular) {
    let query = extract_query_from_cursor(tabular);
    if query.trim().is_empty() {
        tabular.toasts.info("There is no statement at the cursor");
        return;
    }
    tabular.pending_query.clear();
    tabular.query_execution_in_progress = true;
    execute_query_with_text(tabular, query);
}

/// Jalankan seluruh isi editor sebagai satu batch, mengabaikan seleksi dan
/// posisi kursor.
pub(crate) fn run_all(tabular: &mut window_egui::Tabular) {
    let text = tabular.editor.text.trim().to_string();
    if text.is_empty() {
        tabular.toasts.info("The editor is empty");
        return;
    }
    tabular.pending_query.clear();
    tabular.query_execution_in_progress = true;
    execute_query_with_text(tabular, text);
}

/// Seperti Run (seleksi > statement di kursor > seluruh editor), tapi batas
/// baris preferensi dinaikkan ke `UNCAPPED_RUN_MAX_ROWS` untuk run ini saja.
/// Bila koneksi belum siap, run ditunda dan override tidak dipakai.
pub(crate) fn run_without_row_limit(tabular: &mut window_egui::Tabular) {
    tabular.next_run_max_rows = Some(crate::config::UNCAPPED_RUN_MAX_ROWS);
    tabular.query_execution_in_progress = true;
    execute_query(tabular);
    tabular.next_run_max_rows = None;
}

/// Run the engine-appropriate EXPLAIN for the current statement
/// (selection > statement at cursor > full editor text). The plan comes
/// back through the normal result grid.
pub(crate) fn explain_current_query(tabular: &mut window_egui::Tabular, selected_text: String) {
    tabular.is_table_browse_mode = false;
    tabular.extend_query_icon_hold();

    let raw = if !selected_text.trim().is_empty() {
        selected_text.trim().to_string()
    } else {
        let cursor_query = extract_query_from_cursor(tabular);
        if !cursor_query.trim().is_empty() {
            cursor_query
        } else {
            tabular.editor.text.trim().to_string()
        }
    };
    if raw.is_empty() {
        return;
    }

    let connection_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id)
        .or(tabular.current_connection_id);
    let Some(connection_id) = connection_id else {
        tabular
            .toasts
            .error("Pick a connection before running EXPLAIN".to_string());
        return;
    };
    let connection_type = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .map(|c| c.connection_type.clone());

    // EXPLAIN applies to a single statement: take the first one.
    let is_mysql = matches!(
        connection_type,
        Some(crate::models::enums::DatabaseType::MySQL)
    );
    let stmt = connection::split_sql_statements(&raw, is_mysql)
        .into_iter()
        .next()
        .unwrap_or(raw);

    // `EXPLAIN ANALYZE` (PostgreSQL) dan `SET STATISTICS XML ON` (SQL Server)
    // benar-benar menjalankan statement-nya. Untuk statement yang mengubah
    // data, pakai estimasi saja atau tolak, supaya "lihat rencana" tidak
    // diam-diam menghapus/mengubah baris.
    let modifies_data = statement_modifies_data(&stmt);
    let prefix = match connection_type {
        Some(crate::models::enums::DatabaseType::PostgreSQL) => {
            if modifies_data {
                tabular.toasts.info(
                    "Showing the estimated plan: EXPLAIN ANALYZE would execute this statement."
                        .to_string(),
                );
                "EXPLAIN (FORMAT JSON) "
            } else {
                "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) "
            }
        }
        Some(crate::models::enums::DatabaseType::MySQL) => "EXPLAIN FORMAT=JSON ",
        Some(crate::models::enums::DatabaseType::SQLite) => "EXPLAIN QUERY PLAN ",
        Some(crate::models::enums::DatabaseType::MsSQL) => {
            if modifies_data {
                tabular.toasts.error(
                    "EXPLAIN on SQL Server runs the statement to collect the plan. Wrap it in a transaction you roll back, or EXPLAIN the equivalent SELECT."
                        .to_string(),
                );
                return;
            }
            "SET STATISTICS XML ON; "
        }
        _ => {
            tabular
                .toasts
                .error("EXPLAIN is not supported for this connection type yet".to_string());
            return;
        }
    };

    let explain_sql = if stmt.trim_start().to_uppercase().starts_with("EXPLAIN") {
        stmt
    } else {
        format!("{}{}", prefix, stmt)
    };
    execute_query_internal(tabular, explain_sql);
}

/// Apakah statement berpotensi mengubah data bila dijalankan. Selain SELECT
/// dan SHOW dianggap mengubah; `WITH ... INSERT/UPDATE/DELETE/MERGE` ikut
/// terdeteksi lewat kata kunci di level teratas.
pub(crate) fn statement_modifies_data(stmt: &str) -> bool {
    use crate::models::structs::StatementType;
    match StatementType::from_sql(stmt) {
        StatementType::Select | StatementType::Show => ["INSERT", "UPDATE", "DELETE", "MERGE"]
            .iter()
            .any(|kw| connection::sql::has_top_level_keyword(stmt, kw)),
        _ => true,
    }
}

pub(crate) fn execute_query(tabular: &mut window_egui::Tabular) {
    tabular.is_table_browse_mode = false;
    tabular.extend_query_icon_hold();

    // Priority: 1) Pending query (auto-run after connection), 2) Selected text (already captured),
    // 3) Query from cursor position, 4) Full editor text
    // NOTE: selected_text is already refreshed by capture_current_editor_selection before this call
    log::debug!("🚀 execute_query called");
    log::debug!(
        "   pending_query: '{}'",
        tabular.pending_query.chars().take(50).collect::<String>()
    );
    log::debug!(
        "   selected_text: '{}'",
        tabular.selected_text.chars().take(50).collect::<String>()
    );

    let mut used_pending_query = false;
    let query = if !tabular.pending_query.trim().is_empty() {
        used_pending_query = true;
        log::debug!("   Using pending_query");
        tabular.pending_query.trim().to_string()
    } else if !tabular.selected_text.trim().is_empty() {
        log::debug!("   Using selected_text");
        tabular.selected_text.trim().to_string()
    } else {
        let cursor_query = extract_query_from_cursor(tabular);
        if !cursor_query.trim().is_empty() {
            log::debug!("   Using cursor query");
            cursor_query
        } else {
            log::debug!("   Using full editor text");
            tabular.editor.text.trim().to_string()
        }
    };

    if used_pending_query && tabular.selected_text.trim().is_empty() {
        tabular.selected_text = query.clone();
    }

    log::debug!(
        "   Final query to execute: '{}'",
        query.chars().take(100).collect::<String>()
    );

    execute_query_internal(tabular, query);
}

fn execute_query_internal(tabular: &mut window_egui::Tabular, mut query: String) {
    query = query.trim().to_string();

    // Reset pagination state for each fresh execution; we will re-enable if heuristics say so.
    tabular.use_server_pagination = false;
    tabular.current_base_query.clear();
    tabular.current_page = 0;
    tabular.actual_total_rows = None;

    if tabular.live_diagnostics && tabular.live_lints {
        // Lint dan saran index sudah tampil sebagai squiggle saat mengetik;
        // toast eksekusi hanya akan mengulanginya.
        tabular.lint_messages.clear();
    } else {
        tabular.lint_messages = query_tools::lint_sql(&query);
        // Rekomendasi index/performa (kolom JOIN/WHERE/GROUP BY tanpa index, dsb.)
        let index_advice = editor_autocomplete::index_advice_for_execution(tabular, &query);
        tabular.lint_messages.extend(index_advice);
    }
    if tabular.lint_messages.is_empty() {
        tabular.show_lint_panel = false;
    }

    if tabular.auto_format_on_execute
        && let Some(formatted) = query_tools::format_sql(&query)
        && formatted != query
    {
        let executed_full_editor = tabular.editor.text.trim() == query;
        query = formatted.clone();
        if executed_full_editor {
            tabular.editor.set_text(formatted);
            let new_len = tabular.editor.text.len();
            tabular.cursor_position = tabular.cursor_position.min(new_len);
            tabular.multi_selection.clear();
            tabular
                .multi_selection
                .add_collapsed(tabular.cursor_position);
            tabular.last_editor_text = tabular.editor.text.clone();
        }
    }

    if query.is_empty() {
        tabular.query_execution_in_progress = false;
        tabular.extend_query_icon_hold();
        tabular.current_table_name = "No query to execute".to_string();
        tabular.current_table_headers.clear();
        tabular.current_table_data.clear();
        return;
    }

    // Parameter diisi lebih dulu supaya mode keamanan menilai SQL final, bukan
    // teks berisi placeholder.
    if !tabular.show_parameter_dialog {
        let names = crate::query_params::names(&query);
        if !names.is_empty() {
            open_parameter_dialog(tabular, query, names);
            return;
        }
    }

    execute_query_with_safety(tabular, query);
}

/// Buka dialog parameter. Nilai yang pernah diisi untuk nama yang sama dipakai
/// ulang supaya menjalankan ulang query tidak perlu mengetik semuanya lagi.
fn open_parameter_dialog(tabular: &mut window_egui::Tabular, query: String, names: Vec<String>) {
    let previous = std::mem::take(&mut tabular.parameter_inputs);
    tabular.parameter_inputs = names
        .into_iter()
        .map(|name| {
            previous
                .iter()
                .find(|v| v.name == name)
                .cloned()
                .unwrap_or_else(|| crate::query_params::ParamValue::new(name))
        })
        .collect();
    tabular.parameter_error = None;
    tabular.show_parameter_dialog = true;
    tabular.parameter_dialog_query = query;
    tabular.query_execution_in_progress = false;
    tabular.extend_query_icon_hold();
}

/// Hasil substitusi `{{KEY}}` dari environment aktif project pemilik koneksi.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EnvResolved {
    /// Teks setelah substitusi (variabel tak dikenal dibiarkan apa adanya).
    pub text: String,
    /// Nama yang tidak ada di environment aktif.
    pub unknown: Vec<String>,
    /// Nama yang diganti nilainya.
    pub used: Vec<String>,
    /// Nama variabel secret: tidak pernah tersedia untuk SQL.
    pub secret: Vec<String>,
    /// Environment yang dipakai; `None` = koneksi tanpa project/environment.
    pub environment: Option<String>,
}

/// Ganti `{{KEY}}` dengan variabel non-secret environment aktif project
/// pemilik koneksi. Koneksi tanpa project atau environment: teks tidak diubah
/// dan tidak ada nama yang dianggap tak dikenal.
pub(crate) fn resolve_env_vars(
    tabular: &window_egui::Tabular,
    connection_id: i64,
    text: &str,
) -> EnvResolved {
    let unchanged = || EnvResolved {
        text: text.to_string(),
        ..Default::default()
    };
    if !text.contains("{{") {
        return unchanged();
    }
    let Some(conn) = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
    else {
        return unchanged();
    };
    let Some(project) = window_egui::project_ui::project_for_connection(tabular, conn) else {
        return unchanged();
    };
    let Some(env) = project.active_environment() else {
        return unchanged();
    };
    let vars = window_egui::project_ui::sql_vars_for_connection(tabular, conn);
    let mut out = EnvResolved {
        text: crate::project::substitute(text, &vars),
        environment: Some(env.name.clone()),
        ..Default::default()
    };
    for name in crate::http_tests::unresolved_vars(text) {
        if vars.contains_key(&name) {
            out.used.push(name);
        } else if env
            .variables
            .iter()
            .any(|v| v.secret && v.key.trim() == name)
        {
            out.secret.push(name);
        } else {
            out.unknown.push(name);
        }
    }
    out
}

/// Pesan penolakan bila ada variabel yang tidak bisa diganti; `None` = boleh
/// jalan. Mengirim `{{x}}` ke server tidak pernah berguna.
fn env_block_message(resolved: &EnvResolved) -> Option<String> {
    let env = resolved
        .environment
        .as_deref()
        .unwrap_or("the active environment");
    if let Some(name) = resolved.secret.first() {
        return Some(format!(
            "Variable {{{{{name}}}}} is a secret in environment {env}; secret variables are not available in SQL"
        ));
    }
    match resolved.unknown.as_slice() {
        [] => None,
        [one] => Some(format!(
            "Unknown variable {{{{{one}}}}} in environment {env}"
        )),
        many => Some(format!(
            "Unknown variables {} in environment {env}",
            many.iter()
                .map(|n| format!("{{{{{n}}}}}"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// [`resolve_env_vars`] lalu tolak (pesan + toast) bila ada variabel yang
/// tidak bisa diganti. `Some(teks)` = teks siap dinilai dan dijalankan.
pub(crate) fn env_or_block(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    text: &str,
) -> Option<String> {
    let resolved = resolve_env_vars(tabular, connection_id, text);
    match env_block_message(&resolved) {
        Some(reason) => {
            block_query(tabular, reason);
            None
        }
        None => Some(resolved.text),
    }
}

/// [`env_or_block`] untuk koneksi tab aktif (tanpa koneksi: teks apa adanya).
fn env_or_block_active_tab(tabular: &mut window_egui::Tabular, text: &str) -> Option<String> {
    match tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id)
    {
        Some(cid) => env_or_block(tabular, cid, text),
        None => Some(text.to_string()),
    }
}

/// Nama variabel environment aktif untuk koneksi `connection_id` (lint
/// variabel tak dikenal); `None` bila koneksi tidak punya environment.
pub(crate) fn env_var_names(
    tabular: &window_egui::Tabular,
    connection_id: i64,
) -> Option<Vec<String>> {
    let conn = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))?;
    let project = window_egui::project_ui::project_for_connection(tabular, conn)?;
    project.active_environment()?;
    Some(
        window_egui::project_ui::sql_vars_for_connection(tabular, conn)
            .into_keys()
            .collect(),
    )
}

/// Jalankan query setelah dinilai mode keamanan koneksi: semua statement (bukan
/// hanya yang pertama) dinilai dengan aturan yang sama seperti agent MCP.
pub(crate) fn execute_query_with_safety(tabular: &mut window_egui::Tabular, query: String) {
    // `{{KEY}}` diganti sebelum dinilai: mode keamanan menilai SQL yang
    // benar-benar dikirim. Dialog konfirmasi tetap memegang teks asli.
    let Some(resolved) = env_or_block_active_tab(tabular, &query) else {
        return;
    };
    match assess_query_for_active_tab(tabular, &resolved) {
        crate::connection_safety::Verdict::Allow => {}
        crate::connection_safety::Verdict::Confirm { title, reason } => {
            tabular.show_unsafe_dml_dialog = true;
            tabular.unsafe_dml_bound = None;
            tabular.unsafe_dml_query = query;
            tabular.unsafe_dml_type = title;
            tabular.unsafe_dml_reason = reason;
            tabular.query_execution_in_progress = false;
            tabular.extend_query_icon_hold();
            return;
        }
        crate::connection_safety::Verdict::Block { reason } => {
            block_query(tabular, reason);
            return;
        }
    }
    execute_query_bypass_checks(tabular, query);
}

/// Jalankan statement hasil [`crate::query_params::bind`] setelah dinilai
/// mode keamanan per statement (placeholder tetap di tempatnya; nilai diikat
/// driver). `history` sejajar dengan `statements`.
pub(crate) fn execute_bound_with_safety(
    tabular: &mut window_egui::Tabular,
    statements: Vec<crate::query_params::BoundStatement>,
    history: Vec<String>,
) {
    let mut statements = statements;
    for statement in &mut statements {
        let Some(resolved) = env_or_block_active_tab(tabular, &statement.sql) else {
            return;
        };
        statement.sql = resolved;
    }
    let mut confirm: Option<(String, String)> = None;
    for statement in &statements {
        match assess_query_for_active_tab(tabular, &statement.sql) {
            crate::connection_safety::Verdict::Allow => {}
            crate::connection_safety::Verdict::Confirm { title, reason } => {
                confirm.get_or_insert((title, reason));
            }
            crate::connection_safety::Verdict::Block { reason } => {
                tabular.unsafe_dml_bound = None;
                block_query(tabular, reason);
                return;
            }
        }
    }
    if let Some((title, reason)) = confirm {
        tabular.show_unsafe_dml_dialog = true;
        // Dialog menampilkan teks `:nama`, bukan nilai parameter.
        tabular.unsafe_dml_query = history.join(";\n\n");
        tabular.unsafe_dml_type = title;
        tabular.unsafe_dml_reason = reason;
        tabular.unsafe_dml_bound = Some((statements, history));
        tabular.query_execution_in_progress = false;
        tabular.extend_query_icon_hold();
        return;
    }
    execute_bound_bypass_checks(tabular, statements, history);
}

/// Jalankan statement ber-parameter tanpa konfirmasi (sudah dikonfirmasi),
/// tetapi read-only tetap dinilai ulang. Pagination server tidak dipakai:
/// halaman berikutnya tidak bisa diulang tanpa nilai parameternya.
pub(crate) fn execute_bound_bypass_checks(
    tabular: &mut window_egui::Tabular,
    statements: Vec<crate::query_params::BoundStatement>,
    history: Vec<String>,
) {
    for statement in &statements {
        if let crate::connection_safety::Verdict::Block { reason } =
            assess_query_for_active_tab(tabular, &statement.sql)
        {
            block_query(tabular, reason);
            return;
        }
    }
    if statements.is_empty() {
        return;
    }
    let Some(connection_id) = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id)
    else {
        tabular
            .toasts
            .error("Choose a connection for this tab, then run the query again".to_string());
        tabular.query_execution_in_progress = false;
        tabular.extend_query_icon_hold();
        return;
    };
    if !tabular.connection_pool_ready(connection_id) {
        crate::gui_glue::connection::ensure_background_pool_creation(tabular, connection_id);
        tabular
            .toasts
            .info("Connecting… run the query again when the connection is open".to_string());
        tabular.query_execution_in_progress = false;
        tabular.extend_query_icon_hold();
        return;
    }

    tabular.use_server_pagination = false;
    tabular.sort_column = None;
    tabular.current_base_query.clear();
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        // Result yang di-pin bertahan; result batch baru ditambahkan di belakangnya.
        tab.results.retain(|r| r.pinned);
        tab.active_result_index = 0;
        tab.mongo_find = None;
    }

    let total = statements.len();
    let mut jobs = Vec::with_capacity(total);
    let mut job_ids = Vec::with_capacity(total);
    for (idx, statement) in statements.into_iter().enumerate() {
        let job_id = tabular.jobs.allocate_id();
        let shown = history.get(idx).unwrap_or(&statement.sql);
        let preview: String = shown.chars().take(72).collect();
        let mut job = match crate::gui_glue::connection::prepare_query_job(
            tabular,
            connection_id,
            statement.sql.clone(),
            job_id,
        ) {
            Ok(job) => job,
            Err(err) => {
                for id in &job_ids {
                    tabular.jobs.active.remove(id);
                }
                report_query_start_failure(tabular, &err);
                return;
            }
        };
        job.options.params = statement.params;
        if let Some(text) = history.get(idx) {
            tabular
                .jobs
                .history_text
                .insert(job.options.query.clone(), text.clone());
        }
        tabular.jobs.active.insert(
            job_id,
            connection::QueryJobStatus {
                job_id,
                connection_id,
                query_preview: if total > 1 {
                    format!("[{}/{}] {}", idx + 1, total, preview)
                } else {
                    preview
                },
                started_at: Instant::now(),
                completed: false,
            },
        );
        job_ids.push(job_id);
        jobs.push(job);
    }

    tabular.query_execution_in_progress = true;
    if jobs.len() == 1 {
        let job = jobs.remove(0);
        let job_id = job_ids[0];
        match crate::gui_glue::connection::spawn_query_job(
            tabular,
            job,
            tabular.query_result_sender.clone(),
        ) {
            Ok(handle) => {
                tabular.jobs.handles.insert(job_id, handle);
                tabular.current_table_name = "Running query…".to_string();
            }
            Err(err) => {
                tabular.jobs.active.remove(&job_id);
                report_query_start_failure(tabular, &err);
            }
        }
        return;
    }
    match crate::gui_glue::connection::spawn_query_job_batch(
        tabular,
        jobs,
        tabular.query_result_sender.clone(),
    ) {
        Ok(handle) => {
            let last_id = *job_ids.last().expect("jobs not empty");
            tabular.jobs.batches.push((job_ids, handle.abort_handle()));
            tabular.jobs.handles.insert(last_id, handle);
            tabular.current_table_name = format!("Running {} queries…", total);
        }
        Err(err) => {
            for job_id in &job_ids {
                tabular.jobs.active.remove(job_id);
            }
            report_query_start_failure(tabular, &err);
        }
    }
}

/// Tipe database koneksi tab aktif, bila ada.
pub(crate) fn active_tab_db_type(
    tabular: &window_egui::Tabular,
) -> Option<crate::models::enums::DatabaseType> {
    let conn_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id)?;
    tabular
        .connections
        .iter()
        .find(|c| c.id == Some(conn_id))
        .map(|c| c.connection_type.clone())
}

/// Nilai query terhadap mode keamanan koneksi tab aktif.
pub(crate) fn assess_query_for_active_tab(
    tabular: &window_egui::Tabular,
    query: &str,
) -> crate::connection_safety::Verdict {
    let Some(conn_id) = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id)
    else {
        return crate::connection_safety::Verdict::Allow;
    };
    let Some(db_type) = tabular
        .connections
        .iter()
        .find(|c| c.id == Some(conn_id))
        .map(|c| c.connection_type.clone())
    else {
        return crate::connection_safety::Verdict::Allow;
    };
    crate::connection_safety::assess(&db_type, query, tabular.connection_safety_mode(conn_id))
}

/// Tolak query (mode read-only) dan tampilkan alasannya di panel pesan.
fn block_query(tabular: &mut window_egui::Tabular, reason: String) {
    tabular.query_execution_in_progress = false;
    tabular.extend_query_icon_hold();
    tabular.query_message = reason.clone();
    tabular.query_message_is_error = true;
    tabular.show_message_panel = true;
    tabular.toasts.error(reason);
}

pub(crate) fn execute_query_bypass_checks(tabular: &mut window_egui::Tabular, query: String) {
    let query = query.trim().to_string();
    if query.is_empty() {
        return;
    }
    let Some(resolved_query) = env_or_block_active_tab(tabular, &query) else {
        return;
    };
    // Konfirmasi boleh dilewati di sini, tetapi read-only tidak pernah.
    if let crate::connection_safety::Verdict::Block { reason } =
        assess_query_for_active_tab(tabular, &resolved_query)
    {
        block_query(tabular, reason);
        return;
    }

    // Reset pagination state before evaluating auto-pagination rules
    tabular.use_server_pagination = false;
    tabular.sort_column = None;

    // We no longer branch on first execution; per-tab connection must always be set explicitly.

    // Strict per-tab connection: always use the tab's own connection_id (no global fallback)
    let connection_id = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id);

    // If tab has no connection, show connection selector (first time OR after user cleared it)
    if connection_id.is_none() {
        debug!("Query execution requested but tab has no connection - opening selector");
        tabular.pending_query = query;
        tabular.auto_execute_after_connection = true;
        tabular.show_connection_selector = true;
        tabular.query_execution_in_progress = false;
        tabular.extend_query_icon_hold();
        return;
    }

    // Check if we have an active connection
    if let Some(connection_id) = connection_id {
        // Clear pending query since we're executing now
        tabular.pending_query.clear();

        // Clear existing results in the active tab since we are running a new batch
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            // Result yang di-pin bertahan; result batch baru ditambahkan di belakangnya.
            tab.results.retain(|r| r.pinned);
            tab.active_result_index = 0;
            // Kunci dokumen hasil find lama tidak boleh dipakai untuk grid baru.
            tab.mongo_find = None;
        }

        // Split the script into statements (quote/comment aware). '#' starts
        // a line comment only on MySQL, where it is not an operator.
        let hash_is_comment = tabular
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .map(|c| matches!(c.connection_type, crate::models::enums::DatabaseType::MySQL))
            .unwrap_or(false);
        let is_mssql = tabular
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .map(|c| matches!(c.connection_type, crate::models::enums::DatabaseType::MsSQL))
            .unwrap_or(false);
        // MsSQL: script dengan separator `GO` dijalankan per batch utuh (body
        // procedure/IF tidak dipecah di `;`), seperti SSMS/sqlcmd.
        let go_batches = if is_mssql {
            connection::sql::split_mssql_go_batches(&query)
        } else {
            None
        };
        let is_mongo = tabular
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .is_some_and(|c| {
                matches!(
                    c.connection_type,
                    crate::models::enums::DatabaseType::MongoDB
                )
            });
        // MongoDB: satu perintah per objek JSON, persis yang dinilai
        // `connection_safety::assess` (pemecah SQL tidak dipakai).
        let mut statements = match go_batches {
            Some(batches) => batches,
            None if is_mongo => crate::data_transfer::mongo_source::split_mongo_commands(&query),
            None => connection::split_sql_statements(&query, hash_is_comment),
        };

        if statements.is_empty() {
            // Should not happen as we checked query.is_empty() above
            statements.push(query.clone());
        }

        // Dipecah dari teks asli lalu diganti per statement: nilai variabel
        // berisi `;` tidak memecah statement, dan riwayat menyimpan teks
        // sebelum substitusi (pasangan teks terkirim → teks asli).
        let mut history_pairs: Vec<(String, String)> = Vec::new();
        let mut statements: Vec<String> = statements
            .into_iter()
            .map(|stmt| {
                let resolved = resolve_env_vars(tabular, connection_id, &stmt).text;
                if resolved != stmt {
                    history_pairs.push((resolved.clone(), stmt));
                }
                resolved
            })
            .collect();
        if resolved_query != query {
            history_pairs.push((resolved_query.clone(), query.clone()));
        }

        // Mode autocommit: BEGIN tanpa COMMIT di-rollback diam-diam saat
        // koneksi kembali ke pool. Beri tahu, jangan biarkan user mengira
        // perubahannya tersimpan.
        let tx_mode = tabular
            .query_tabs
            .get(tabular.active_tab_index)
            .is_some_and(|t| t.tx_mode);
        if !tx_mode {
            let verbs: Vec<connection::sql::TxVerb> = statements
                .iter()
                .filter_map(|s| connection::sql::transaction_verb(s))
                .collect();
            let opens = verbs.contains(&connection::sql::TxVerb::Begin);
            let closes = verbs.iter().any(|v| {
                matches!(
                    v,
                    connection::sql::TxVerb::Commit | connection::sql::TxVerb::Rollback
                )
            });
            if opens && !closes {
                tabular.toasts.warning(
                    "BEGIN without COMMIT: the transaction is rolled back when the connection is released. Add COMMIT or enable manual-commit mode."
                        .to_string(),
                );
            }
        }

        tabular.jobs.history_text.extend(history_pairs);
        tabular.query_execution_in_progress = true;

        // If a pool creation is already in progress for this connection, show loading and queue the query
        if tabular.pending_connection_pools.contains(&connection_id) {
            log::debug!(
                "⏳ Pool creation in progress for {}, queueing query and showing loading",
                connection_id
            );
            tabular.pool_wait_in_progress = true;
            tabular.pool_wait_connection_id = Some(connection_id);
            tabular.pool_wait_query = resolved_query.clone();
            tabular.pool_wait_started_at = Some(std::time::Instant::now());
            // Friendly status message; keep current data intact
            tabular.current_table_name = "Connecting… waiting for pool".to_string();
            // Do not execute now
            return;
        }

        // If no pool exists yet, trigger background creation; show loading
        if !tabular.connection_pools.contains_key(&connection_id) {
            log::debug!(
                "🔧 Pool not ready for {}, triggering background creation and queuing",
                connection_id
            );

            // Trigger creation (safe to call multiple times, handles dedup)
            crate::gui_glue::connection::ensure_background_pool_creation(tabular, connection_id);

            // Set wait state so the UI shows a spinner and we retry later
            tabular.pool_wait_in_progress = true;
            tabular.pool_wait_connection_id = Some(connection_id);
            tabular.pool_wait_query = resolved_query.clone();
            tabular.pool_wait_started_at = Some(std::time::Instant::now());
            tabular.current_table_name = "Connecting… waiting for pool".to_string();
            return;
        }

        debug!("=== EXECUTING {} QUERIES ===", statements.len());
        debug!("Connection ID: {}", connection_id);

        // Manual-commit mode: route statements to the tab's dedicated session
        // connection so BEGIN/COMMIT and session state persist across runs.
        let tx_mode_active = tabular
            .query_tabs
            .get(tabular.active_tab_index)
            .map(|t| t.tx_mode)
            .unwrap_or(false);
        if tx_mode_active {
            let supported = tabular
                .connections
                .iter()
                .find(|c| c.id == Some(connection_id))
                .map(|c| crate::connection::session::supports_transactions(&c.connection_type))
                .unwrap_or(false);
            if supported {
                execute_statements_in_session(tabular, connection_id, statements);
                return;
            }
        }

        if statements.len() == 1 {
            let stmt = statements.remove(0);

            // Auto-enable server-side pagination when the query does not specify
            // LIMIT/TOP/OFFSET/FETCH. Only applicable to a single statement.
            if connection::should_enable_auto_pagination(&stmt) {
                let base_query = stmt.trim().trim_end_matches(';').to_string();

                tabular.use_server_pagination = true;
                tabular.current_base_query = base_query.clone();
                tabular.current_page = 0;
                // Total belum diketahui; dihitung hanya jika user meminta (Count rows).
                tabular.actual_total_rows = None;

                if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                    tab.base_query = base_query;
                    tab.current_page = tabular.current_page;
                    tab.page_size = tabular.page_size;
                }

                debug!(
                    "🚀 Auto server-pagination enabled (simple SELECT). Executing first page..."
                );
                // Halaman berikutnya memakai job berpaginasi yang sengaja tidak
                // dicatat; query dasarnya dicatat sekali di sini supaya SELECT
                // paling umum tetap masuk riwayat dan melatih autocomplete.
                sidebar_history::save_query_to_history(tabular, &stmt, connection_id);
                tabular.execute_paginated_query();
                return;
            }

            let job_id = tabular.jobs.allocate_id();

            match crate::gui_glue::connection::prepare_query_job(
                tabular,
                connection_id,
                stmt.clone(),
                job_id,
            ) {
                Ok(job) => {
                    let status = connection::QueryJobStatus {
                        job_id,
                        connection_id,
                        query_preview: stmt.chars().take(80).collect(),
                        started_at: Instant::now(),
                        completed: false,
                    };
                    tabular.jobs.active.insert(job_id, status);

                    match crate::gui_glue::connection::spawn_query_job(
                        tabular,
                        job,
                        tabular.query_result_sender.clone(),
                    ) {
                        Ok(handle) => {
                            tabular.jobs.handles.insert(job_id, handle);
                            tabular.current_table_name = "Running query…".to_string();
                        }
                        Err(err) => {
                            tabular.jobs.active.remove(&job_id);
                            report_query_start_failure(tabular, &err);
                        }
                    }
                }
                Err(err) => {
                    report_query_start_failure(tabular, &err);
                }
            }
        } else {
            // Sequential batch: prepare every statement first, then run them
            // in order on ONE background task so script-like input behaves
            // like a script (no races between pool connections). Results
            // arrive per statement, in statement order.
            let total = statements.len();
            let mut jobs = Vec::with_capacity(total);
            let mut job_ids = Vec::with_capacity(total);

            for (idx, stmt) in statements.into_iter().enumerate() {
                debug!("Preparing statement {}/{}: {}", idx + 1, total, stmt);
                let job_id = tabular.jobs.allocate_id();

                match crate::gui_glue::connection::prepare_query_job(
                    tabular,
                    connection_id,
                    stmt.clone(),
                    job_id,
                ) {
                    Ok(job) => {
                        let preview: String = stmt.chars().take(72).collect();
                        let status = connection::QueryJobStatus {
                            job_id,
                            connection_id,
                            query_preview: format!("[{}/{}] {}", idx + 1, total, preview),
                            started_at: Instant::now(),
                            completed: false,
                        };
                        tabular.jobs.active.insert(job_id, status);
                        job_ids.push(job_id);
                        jobs.push(job);
                    }
                    Err(err) => {
                        // Tanpa statement ini urutan script jadi tidak utuh,
                        // jadi batalkan seluruh batch daripada menjalankan sebagian.
                        for job_id in &job_ids {
                            tabular.jobs.active.remove(job_id);
                        }
                        log::warn!(
                            "Failed to prepare statement {}/{}: {:?}",
                            idx + 1,
                            total,
                            err
                        );
                        report_query_start_failure(tabular, &err);
                        return;
                    }
                }
            }

            if jobs.is_empty() {
                tabular.query_execution_in_progress = false;
                return;
            }

            match crate::gui_glue::connection::spawn_query_job_batch(
                tabular,
                jobs,
                tabular.query_result_sender.clone(),
            ) {
                Ok(handle) => {
                    // The whole batch runs on one task; cancelling any member
                    // job id aborts the entire batch (see cancel_active_query_job).
                    let last_id = *job_ids.last().expect("jobs not empty");
                    tabular.jobs.batches.push((job_ids, handle.abort_handle()));
                    tabular.jobs.handles.insert(last_id, handle);
                    tabular.current_table_name = format!("Running {} queries…", total);
                }
                Err(err) => {
                    for job_id in &job_ids {
                        tabular.jobs.active.remove(job_id);
                    }
                    report_query_start_failure(tabular, &err);
                }
            }
        }
    }
}

/// Tampilkan alasan query gagal dimulai dan kembalikan status eksekusi ke idle.
/// Sebelumnya kegagalan ini hanya masuk ke log debug, sehingga tombol Run
/// terlihat tidak melakukan apa-apa dan spinner bisa terus berputar.
fn report_query_start_failure(
    tabular: &mut window_egui::Tabular,
    err: &connection::types::QueryPreparationError,
) {
    use connection::types::QueryPreparationError as E;
    let reason = match err {
        E::ConnectionNotFound => "the connection for this tab no longer exists",
        E::PoolUnavailable => "the database connection is not open yet — try again in a moment",
        E::RuntimeUnavailable => "the background runtime is not available",
        E::UnsupportedDatabase => "this database type does not support running queries here",
    };
    log::warn!("Query could not be started: {:?}", err);
    tabular
        .toasts
        .error(format!("Query could not be started: {}", reason));
    if tabular.jobs.active.is_empty() {
        tabular.query_execution_in_progress = false;
        tabular.current_table_name.clear();
        tabular.extend_query_icon_hold();
    }
}

/// Send statements to the active tab's dedicated session connection
/// (manual-commit mode), creating or replacing the session as needed.
fn execute_statements_in_session(
    tabular: &mut window_egui::Tabular,
    connection_id: i64,
    statements: Vec<String>,
) {
    let database_name = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.database_name.clone());

    // (Re)create the session when missing, dead, or bound to another connection.
    let needs_new = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| match &t.session {
            Some(s) => s.connection_id != connection_id || s.sender.is_closed(),
            None => true,
        })
        .unwrap_or(true);
    if needs_new {
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index)
            && let Some(old) = tab.session.take()
        {
            old.close();
            tab.tx_active = false;
        }
        let new_session =
            crate::gui_glue::connection::spawn_session(tabular, connection_id, database_name);
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            tab.session = new_session;
        }
    }

    let Some(session) = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.session.clone())
    else {
        tabular
            .toasts
            .error("Cannot start a session connection for manual-commit mode".to_string());
        tabular.query_execution_in_progress = false;
        return;
    };

    let total = statements.len();
    for (idx, stmt) in statements.into_iter().enumerate() {
        let job_id = tabular.jobs.allocate_id();
        let preview: String = stmt.chars().take(72).collect();
        let status = connection::QueryJobStatus {
            job_id,
            connection_id,
            query_preview: if total > 1 {
                format!("[tx {}/{}] {}", idx + 1, total, preview)
            } else {
                format!("[tx] {}", preview)
            },
            started_at: Instant::now(),
            completed: false,
        };
        tabular.jobs.active.insert(job_id, status);

        if !session.send(crate::connection::session::SessionCommand::Execute { job_id, sql: stmt })
        {
            tabular.jobs.active.remove(&job_id);
            tabular.toasts.error(
                "Session connection is gone; toggle manual commit off and on again".to_string(),
            );
            tabular.query_execution_in_progress = false;
            return;
        }
    }

    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.tx_active = true;
    }
    tabular.current_table_name = if total > 1 {
        format!("Running {} queries (tx)…", total)
    } else {
        "Running query (tx)…".to_string()
    };
}

/// Send COMMIT or ROLLBACK to the active tab's session (manual-commit mode).
pub(crate) fn send_session_tx_command(tabular: &mut window_egui::Tabular, commit: bool) {
    let Some(session) = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.session.clone())
    else {
        return;
    };
    let job_id = tabular.jobs.allocate_id();
    let verb = if commit { "COMMIT" } else { "ROLLBACK" };
    let status = connection::QueryJobStatus {
        job_id,
        connection_id: session.connection_id,
        query_preview: format!("[tx] {}", verb),
        started_at: Instant::now(),
        completed: false,
    };
    tabular.jobs.active.insert(job_id, status);
    tabular.query_execution_in_progress = true;

    let command = if commit {
        crate::connection::session::SessionCommand::Commit { job_id }
    } else {
        crate::connection::session::SessionCommand::Rollback { job_id }
    };
    if !session.send(command) {
        tabular.jobs.active.remove(&job_id);
        tabular.query_execution_in_progress = false;
    }
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.tx_active = false;
    }
}

pub(crate) fn process_query_result(
    tabular: &mut window_egui::Tabular,
    query: &str,
    connection_id: i64,
    result: Option<(Vec<String>, Vec<Vec<String>>)>,
    column_metadata: Option<Vec<models::structs::ColumnMetadata>>,
) {
    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.has_executed_query = true;
        tab.last_executed_sql = query.to_string();
        tab.last_statement_type = models::structs::StatementType::from_sql(query);
    }
    tabular.last_executed_sql = query.to_string();
    tabular.last_statement_type = models::structs::StatementType::from_sql(query);

    if let Some((headers, data)) = result {
        let is_error_result = headers.first().map(|h| h == "Error").unwrap_or(false);
        debug!("=== QUERY RESULT SUCCESS ===");
        debug!("Headers received: {} - {:?}", headers.len(), headers);
        debug!("Data rows received: {}", data.len());
        if !data.is_empty() {
            debug!("First row sample: {:?}", data[0]);
        }

        tabular.current_table_headers = headers;
        tabular.current_column_metadata = column_metadata;

        // Use pagination for query results
        data_table::update_pagination_data(tabular, data);

        if tabular.total_rows == 0 {
            if tabular.last_statement_type.is_mutation() {
                tabular.current_table_name = format!(
                    "{} completed successfully",
                    tabular.last_statement_type.as_str()
                );
            } else {
                tabular.current_table_name = "Query executed successfully (0 rows)".to_string();
            }
        } else {
            tabular.current_table_name = format!(
                "Query Results ({} total rows, showing page {} of {})",
                tabular.total_rows,
                tabular.current_page + 1,
                data_table::get_total_pages(tabular)
            );
        }
        debug!(
            "After update_pagination_data - total_rows: {}, all_table_data.len(): {}",
            tabular.total_rows,
            tabular.all_table_data.len()
        );
        debug!("============================");

        // Set the base query for pagination - this is crucial for regular queries!
        // For regular queries, we set the base query to the executed query (without LIMIT)
        let base_query_for_pagination = if !is_error_result && tabular.total_rows > 0 {
            // Simple LIMIT removal for pagination - remove LIMIT clause if present
            let mut clean_query = query.to_string();
            if let Some(limit_pos) = clean_query.to_uppercase().rfind("LIMIT") {
                // Find the end of the LIMIT clause (look for semicolon or end of string)
                if let Some(semicolon_pos) = clean_query[limit_pos..].find(';') {
                    clean_query = format!(
                        "{}{}",
                        clean_query[..limit_pos].trim(),
                        &clean_query[limit_pos + semicolon_pos..]
                    );
                } else {
                    clean_query = clean_query[..limit_pos].trim().to_string();
                }
            }
            clean_query
        } else {
            String::new()
        };

        // Query ber-parameter tidak bisa diulang per halaman tanpa nilainya.
        let allows_auto_pagination = !tabular.jobs.history_text.contains_key(query)
            && connection::should_enable_auto_pagination(&base_query_for_pagination);

        if allows_auto_pagination {
            tabular.current_base_query = base_query_for_pagination.clone();
            debug!(
                "📝 Set base_query for pagination: '{}'",
                base_query_for_pagination
            );
        } else {
            tabular.current_base_query.clear();
            debug!("📝 Skipping base_query persistence (not eligible for auto pagination)");
        }

        // Save query to history hanya jika bukan hasil error
        if !is_error_result {
            sidebar_history::save_query_to_history(tabular, query, connection_id);
        } else {
            debug!("Skip saving to history karena hasil error");
        }
        // Detect EXPLAIN output JSON/XML/text and set active view to Explain
        let is_explain = looks_like_explain_output(
            query,
            &tabular.current_table_headers,
            &tabular.current_table_data,
        );
        // Teks plan (kolom pertama semua baris) hanya dirangkai bila memang
        // hasil EXPLAIN; untuk hasil biasa ini dulu menyalin kolom pertama
        // seluruh result set pada setiap query.
        let all_text = if is_explain {
            explain_output_text(&tabular.current_table_data)
        } else {
            String::new()
        };

        if is_explain && !all_text.trim().is_empty() {
            tabular.table_bottom_view = models::structs::TableBottomView::Explain;
            tabular.show_message_panel = false;
            tabular.show_lint_panel = false;
            // Riwayat plan per query untuk view Compare.
            if data_table::looks_like_plan(query, &all_text) {
                data_table::record_explain_plan(tabular, connection_id, query, &all_text);
            }
        }

        // Persist into tab state
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            if is_explain && !all_text.trim().is_empty() {
                tab.explain_plan_json = Some(all_text.clone());
            }
            tab.result_headers = tabular.current_table_headers.clone();
            // Salinan ini BUKAN redundan: beberapa jalur mengganti tab aktif
            // tanpa menukar state tampilan ke tab lama (`create_new_tab`,
            // buka file query, tab HTTP), lalu `switch_to_tab` memulihkan
            // data dari field ini. Menghapusnya membuat hasil tab hilang.
            tab.result_rows = tabular.current_table_data.clone();
            tab.result_all_rows = tabular.all_table_data.clone();
            tab.result_table_name = tabular.current_table_name.clone();
            tab.is_table_browse_mode = tabular.is_table_browse_mode;
            tab.current_page = tabular.current_page;
            tab.page_size = tabular.page_size;
            tab.total_rows = tabular.total_rows;
            if allows_auto_pagination {
                tab.base_query = tabular.current_base_query.clone();
            } else {
                tab.base_query.clear();
            }
        }
    } else {
        tabular.current_table_name = "Query execution failed".to_string();
        tabular.current_table_headers.clear();
        tabular.current_table_data.clear();
        tabular.all_table_data.clear();
        tabular.total_rows = 0;
        if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
            tab.result_headers.clear();
            tab.result_rows.clear();
            tab.result_all_rows.clear();
            tab.result_table_name = tabular.current_table_name.clone();
            tab.total_rows = 0;
            tab.current_page = 0;
            tab.base_query.clear(); // Clear base query on failure
        }
    }

    tabular.query_execution_in_progress = false;
    tabular.extend_query_icon_hold();
}

/// True bila hasil query terlihat seperti keluaran EXPLAIN / showplan: dari
/// teks query, nama header, atau isi kolom pertama. Tidak mengalokasikan per
/// baris; huruf besar query dihitung sekali.
fn looks_like_explain_output(query: &str, headers: &[String], rows: &[Vec<String>]) -> bool {
    let query_upper = query.to_uppercase();
    if query_upper.trim_start().starts_with("EXPLAIN")
        || query_upper.contains("STATISTICS XML")
        || query_upper.contains("SHOWPLAN_XML")
    {
        return true;
    }
    if headers.iter().any(|h| {
        let h = h.to_uppercase();
        h.contains("EXPLAIN") || h.contains("QUERY PLAN")
    }) {
        return true;
    }
    let first_cell = rows
        .first()
        .and_then(|r| r.first())
        .map(|s| s.trim())
        .unwrap_or("");
    if first_cell.starts_with('[') || first_cell.starts_with('{') {
        return true;
    }
    // Showplan XML bisa berada di baris mana pun pada kolom pertama.
    rows.iter()
        .any(|r| r.first().is_some_and(|c| c.contains("<ShowPlanXML")))
}

/// Teks plan: kolom pertama semua baris, satu baris per baris hasil.
fn explain_output_text(rows: &[Vec<String>]) -> String {
    if rows.len() > 1 {
        rows.iter()
            .map(|r| r.first().map(|s| s.as_str()).unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        rows.first()
            .and_then(|r| r.first())
            .cloned()
            .unwrap_or_default()
    }
}

pub(crate) fn extract_query_from_cursor(tabular: &mut window_egui::Tabular) -> String {
    if tabular.editor.text.is_empty() {
        return String::new();
    }
    let text = &tabular.editor.text;
    let cursor_pos = tabular.cursor_position.min(text.len());
    // MongoDB: perintah = objek JSON di bawah kursor (pemecah SQL tidak
    // paham JSON).
    if active_tab_db_type(tabular) == Some(crate::models::enums::DatabaseType::MongoDB) {
        return crate::data_transfer::mongo_source::command_at_cursor(text, cursor_pos)
            .unwrap_or(text)
            .trim()
            .to_string();
    }
    // Lexer yang paham dialek (dollar-quote PostgreSQL, backtick MySQL,
    // bracket SQL Server) adalah sumber tunggal batas statement; splitter
    // lama tetap jadi cadangan untuk koneksi non-SQL.
    if let Some(dialect) = active_dialect(tabular) {
        let probe = statement_probe_cursor(text, cursor_pos);
        let (s0, s1) = crate::autocomplete::lexer::statement_bounds(text, probe, dialect);
        let stmt = text[s0..s1.max(s0)].trim();
        if !stmt.is_empty() {
            return stmt.to_string();
        }
    }
    extract_statement_at_cursor_from_text(text, cursor_pos)
}

/// Dialek SQL tab aktif untuk lexer; `None` untuk koneksi non-SQL.
fn active_dialect(tabular: &window_egui::Tabular) -> Option<crate::autocomplete::lexer::Dialect> {
    let cid = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id)
        .or(tabular.current_connection_id);
    crate::editor_autocomplete::dialect_for(tabular, cid)
}

/// Kursor tepat setelah `;` masih milik statement sebelumnya.
fn statement_probe_cursor(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.len());
    if cursor > 0 && text.as_bytes()[cursor - 1] == b';' {
        cursor - 1
    } else {
        cursor
    }
}

/// Rentang (awal, akhir) setiap statement yang tidak kosong, tanpa spasi di
/// tepi, memakai lexer dialek. Dipakai navigasi statement dan run-and-advance.
pub(crate) fn statement_spans(
    text: &str,
    dialect: crate::autocomplete::lexer::Dialect,
) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut pos = 0;
    while pos <= text.len() {
        let (s0, s1) = crate::autocomplete::lexer::statement_bounds(text, pos, dialect);
        let s1 = s1.max(s0).min(text.len());
        let piece = &text[s0..s1];
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            let lead = piece.len() - piece.trim_start().len();
            spans.push((s0 + lead, s0 + lead + trimmed.len()));
        }
        if s1 >= text.len() {
            break;
        }
        pos = s1 + 1;
    }
    spans
}

/// Pindahkan kursor editor (dan seleksi) ke `pos`.
pub(crate) fn move_cursor_to(tabular: &mut window_egui::Tabular, pos: usize) {
    let pos = clamp_char_boundary_left(&tabular.editor.text, pos.min(tabular.editor.text.len()));
    tabular.multi_selection.clear();
    tabular.multi_selection.add_collapsed(pos);
    tabular.cursor_position = pos;
    tabular.selection_start = pos;
    tabular.selection_end = pos;
    tabular.selection_force_clear = true;
    tabular.pending_cursor_set = Some(pos);
    tabular.editor_focus_boost_frames = tabular.editor_focus_boost_frames.max(6);
}

/// Awal statement berikutnya setelah kursor, bila ada.
fn next_statement_start(spans: &[(usize, usize)], cursor: usize) -> Option<usize> {
    spans.iter().find(|(s, _)| *s > cursor).map(|(s, _)| *s)
}

/// Awal statement saat ini bila kursor belum di awalnya; kalau sudah, awal
/// statement sebelumnya.
fn prev_statement_start(spans: &[(usize, usize)], cursor: usize) -> Option<usize> {
    spans
        .iter()
        .rev()
        .find(|(s, _)| *s < cursor)
        .map(|(s, _)| *s)
}

/// Perintah lipatan dan bookmark (shortcut, menu, palette).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FoldCommand {
    ToggleFold,
    FoldAll,
    UnfoldAll,
    ToggleBookmark,
    NextBookmark,
    PrevBookmark,
    GoToBookmark,
}

/// Jalankan perintah lipatan/bookmark pada tab aktif.
pub(crate) fn run_fold_command(tabular: &mut window_egui::Tabular, cmd: FoldCommand) {
    let cursor = tabular.cursor_position.min(tabular.editor.text.len());
    let line = crate::editor_folding::line_for_byte(&tabular.editor.text, cursor);
    match cmd {
        FoldCommand::ToggleFold => {
            if !tabular.editor_folds.toggle_at_cursor(line) {
                tabular.toasts.info("Nothing to fold at the cursor");
            }
        }
        FoldCommand::FoldAll => tabular.editor_folds.fold_all(),
        FoldCommand::UnfoldAll => tabular.editor_folds.unfold_all(),
        FoldCommand::ToggleBookmark => {
            crate::editor_bookmarks::toggle(&mut tabular.editor_bookmarks, line);
        }
        FoldCommand::NextBookmark | FoldCommand::PrevBookmark => {
            let target = if cmd == FoldCommand::NextBookmark {
                crate::editor_bookmarks::next_after(&tabular.editor_bookmarks, line)
            } else {
                crate::editor_bookmarks::prev_before(&tabular.editor_bookmarks, line)
            };
            match target {
                Some(l) => jump_to_line(tabular, l),
                None => tabular.toasts.info("There are no bookmarks in this tab"),
            }
        }
        FoldCommand::GoToBookmark => {
            if tabular.editor_bookmarks.is_empty() {
                tabular.toasts.info("There are no bookmarks in this tab");
            } else {
                tabular.show_bookmark_list = true;
            }
        }
    }
}

/// Pindahkan kursor ke awal baris (0-based); lipatan yang menutupinya dibuka.
fn jump_to_line(tabular: &mut window_egui::Tabular, line: usize) {
    tabular.editor_folds.unfold_containing(line);
    let pos = tabular.editor.line_start(line);
    move_cursor_to(tabular, pos);
}

/// Daftar bookmark tab aktif sebagai `line N: <teks>`; klik melompat.
fn render_bookmark_list_popup(tabular: &mut window_egui::Tabular, ui: &egui::Ui) {
    let mut open = tabular.show_bookmark_list;
    let mut jump: Option<usize> = None;
    let rows: Vec<(usize, String)> = tabular
        .editor_bookmarks
        .iter()
        .map(|&l| {
            let text = tabular.editor.text.lines().nth(l).unwrap_or("").trim();
            let short: String = text.chars().take(80).collect();
            (l, short)
        })
        .collect();
    egui::Window::new("Bookmarks")
        .id(egui::Id::new("bookmark_list_popup"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 48.0))
        .open(&mut open)
        .show(ui.ctx(), |ui| {
            if rows.is_empty() {
                ui.label("There are no bookmarks in this tab.");
            }
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (l, text) in &rows {
                        let label = format!("line {}: {}", l + 1, text);
                        if ui.add(egui::Button::new(label).frame(false)).clicked() {
                            jump = Some(*l);
                        }
                    }
                });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                jump = None;
                tabular.show_bookmark_list = false;
            }
        });
    if let Some(l) = jump {
        jump_to_line(tabular, l);
        open = false;
    }
    tabular.show_bookmark_list = open && tabular.show_bookmark_list;
}

/// Popup "Go to line": Enter melompat, Esc menutup.
fn render_goto_line_popup(tabular: &mut window_egui::Tabular, ui: &egui::Ui) {
    let mut open = tabular.advanced_editor.show_goto_line;
    let mut jump: Option<usize> = None;
    let mut close = false;
    egui::Window::new("Go to line")
        .id(egui::Id::new("goto_line_popup"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 48.0))
        .open(&mut open)
        .show(ui.ctx(), |ui| {
            let total = tabular.editor.line_count().max(1);
            ui.label(format!("Line number (1 to {})", total));
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut tabular.advanced_editor.goto_line_text)
                        .desired_width(120.0),
                );
                if tabular.advanced_editor.focus_goto_line {
                    response.request_focus();
                    tabular.advanced_editor.focus_goto_line = false;
                }
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
                if enter || ui.button("Go").clicked() {
                    if let Ok(n) = tabular
                        .advanced_editor
                        .goto_line_text
                        .trim()
                        .parse::<usize>()
                    {
                        jump = Some(n.clamp(1, total));
                    }
                    close = true;
                }
            });
        });
    if let Some(line) = jump {
        let pos = tabular.editor.line_start(line - 1);
        move_cursor_to(tabular, pos);
    }
    tabular.advanced_editor.show_goto_line = open && !close;
}

pub(crate) fn extract_statement_at_cursor_from_text(text: &str, cursor_pos: usize) -> String {
    if text.trim().is_empty() {
        return String::new();
    }

    if let Some(stmt) =
        crate::query_tools::statement_parser::find_statement_at_cursor(text, cursor_pos)
    {
        return stmt.text;
    }

    let statements = split_sql_statements_with_spans(text);
    if statements.is_empty() {
        return text.trim().to_string();
    }

    for (start, end, stmt_str) in &statements {
        let trimmed = stmt_str.trim();
        if trimmed.is_empty() {
            continue;
        }
        if cursor_pos >= *start && cursor_pos <= *end {
            return trimmed.to_string();
        }
    }

    text.trim().to_string()
}

pub(crate) fn split_sql_statements_with_spans(text: &str) -> Vec<(usize, usize, &str)> {
    // Lexer bersama; `#` diperlakukan sebagai komentar seperti sebelumnya.
    crate::connection::sql::split_sql_segments(text, true)
        .into_iter()
        .filter(|seg| !text[seg.raw.clone()].trim().is_empty())
        .map(|seg| (seg.raw.start, seg.raw.end, &text[seg.raw]))
        .collect()
}

pub(crate) fn close_tabs_for_file(tabular: &mut window_egui::Tabular, file_path: &str) {
    // Find all tabs that have this file open and close them
    let mut indices_to_close = Vec::new();

    for (index, tab) in tabular.query_tabs.iter().enumerate() {
        if tab.file_path.as_deref() == Some(file_path) {
            indices_to_close.push(index);
        }
    }

    // Close tabs in reverse order to maintain correct indices
    for &index in indices_to_close.iter().rev() {
        editor::close_tab(tabular, index);
    }
}

pub(crate) fn jump_to_definition_at_cursor(tabular: &mut window_egui::Tabular) {
    let text = tabular.editor.text.clone();
    let text_len = text.len();
    if text_len == 0 {
        return;
    }

    // Prefer active selection if present; otherwise extract word at cursor
    let raw_symbol =
        if tabular.selection_start < tabular.selection_end && tabular.selection_end <= text_len {
            text[tabular.selection_start..tabular.selection_end].to_string()
        } else {
            let cursor = tabular.cursor_position.min(text_len);
            let bytes = text.as_bytes();

            let mut start = cursor;
            while start > 0 {
                let b = bytes[start - 1];
                if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' {
                    start -= 1;
                } else {
                    break;
                }
            }
            let mut end = cursor;
            while end < bytes.len() {
                let b = bytes[end];
                if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' {
                    end += 1;
                } else {
                    break;
                }
            }
            if start < end {
                text[start..end].to_string()
            } else {
                String::new()
            }
        };

    let symbol = raw_symbol
        .split('.')
        .next_back()
        .unwrap_or(&raw_symbol)
        .trim_matches(|c| {
            c == '"'
                || c == '`'
                || c == '['
                || c == ']'
                || c == '\''
                || c == ';'
                || c == '('
                || c == ')'
        })
        .trim();

    if symbol.is_empty() {
        return;
    }

    let active_cid = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.connection_id)
        .or(tabular.current_connection_id);
    let active_db = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.database_name.clone())
        .unwrap_or_default();

    // Only proceed if symbol matches a known database table / view (skip column names & SQL keywords)
    let target_table = match active_cid {
        Some(cid) => {
            let mut found = None;
            for tt in &["BASE TABLE", "TABLE", "VIEW"] {
                if let Some(tables) =
                    crate::cache_data::get_tables_from_cache(tabular, cid, &active_db, tt)
                    && let Some(m) = tables.into_iter().find(|t| t.eq_ignore_ascii_case(symbol))
                {
                    found = Some(m);
                    break;
                }
            }
            if found.is_none() {
                let all = crate::editor_autocomplete_new::get_all_tables(tabular);
                if let Some(m) = all.into_iter().find(|t| t.eq_ignore_ascii_case(symbol)) {
                    found = Some(m);
                }
            }
            found
        }
        None => None,
    };

    let Some(target_table) = target_table else {
        log::debug!(
            "🔍 [Go-To-Definition] Symbol '{}' is not a known table/view, ignoring",
            symbol
        );
        return;
    };

    log::info!(
        "🔍 [Go-To-Definition] Opening DDL / Structure for table '{}' (cid: {:?}, db: '{}')",
        target_table,
        active_cid,
        active_db
    );

    let tab_title = format!("Table: {}", target_table);
    let view_tab_title = format!("View: {}", target_table);

    // Only match dedicated table browse tabs (avoid matching regular query tabs that ran queries on this table)
    let existing_tab_idx = tabular.query_tabs.iter().position(|tab| {
        tab.is_table_browse_mode && (tab.title == tab_title || tab.title == view_tab_title)
    });

    if let Some(idx) = existing_tab_idx {
        tabular.active_tab_index = idx;
    } else {
        let query_content = format!("SELECT *\nFROM {};", target_table);
        create_new_tab_with_connection_and_database(
            tabular,
            tab_title.clone(),
            query_content,
            active_cid,
            if active_db.is_empty() {
                None
            } else {
                Some(active_db.clone())
            },
        );
    }

    if let Some(tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
        tab.is_table_browse_mode = true;
        let formatted_name = format!(
            "Table: {} (Database: {})",
            target_table,
            if active_db.is_empty() {
                "Unknown"
            } else {
                &active_db
            }
        );
        tab.result_table_name = formatted_name.clone();
        tabular.current_table_name = formatted_name;
    }

    if let Some(cid) = active_cid {
        tabular.current_connection_id = Some(cid);
    }

    tabular.table_bottom_view = models::structs::TableBottomView::Structure;
    tabular.structure_sub_view = models::structs::StructureSubView::Columns;
    tabular.last_structure_target = None;
    data_table::load_structure_info_for_current_table(tabular);

    tabular
        .toasts
        .info(format!("Opened Structure for table '{}'", target_table));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_pua(c: char) -> bool {
        matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
    }

    mod split_lifecycle {
        use super::*;
        use crate::window_egui::split_view::tests::{Kind, add, fresh};
        use crate::window_egui::split_view::{SplitPane, SplitView, prune};

        fn split_on(t: &mut window_egui::Tabular, idx: usize) {
            t.split = Some(SplitView {
                secondary_tab_id: t.query_tabs[idx].id,
                focus: SplitPane::Secondary,
                ratio: 0.5,
            });
        }

        #[test]
        fn switching_to_secondary_swaps_or_ends_split() {
            let mut t = fresh();
            create_new_tab(&mut t, "q".into(), "select 1".into());
            let http = add(&mut t, Kind::Http);
            let diagram = add(&mut t, Kind::Diagram);
            split_on(&mut t, http);
            switch_to_tab(&mut t, http);
            assert_eq!(t.active_tab_index, http);
            let s = t.split.clone().expect("panel ditukar, split tetap");
            assert_eq!(s.secondary_tab_id, t.query_tabs[diagram].id);
            assert_eq!(s.focus, SplitPane::Primary);
            assert_eq!(t.query_tabs[0].content, "select 1");

            // Tab aktif SQL (bukan pane-capable): split berakhir.
            switch_to_tab(&mut t, 0);
            split_on(&mut t, http);
            switch_to_tab(&mut t, http);
            assert_eq!(t.active_tab_index, http);
            assert!(t.split.is_none());
            assert_eq!(t.editor.text, "");
            assert_eq!(t.query_tabs[0].content, "select 1");
        }

        #[test]
        fn cycle_skips_secondary_tab() {
            let mut t = fresh();
            let sql = add(&mut t, Kind::Sql);
            let http = add(&mut t, Kind::Http);
            let diagram = add(&mut t, Kind::Diagram);
            switch_to_tab(&mut t, sql);
            split_on(&mut t, http);
            cycle_tab(&mut t, true);
            assert_eq!(t.active_tab_index, diagram);
            cycle_tab(&mut t, true);
            assert_eq!(t.active_tab_index, sql);

            // Hanya dua tab dan satu di panel kanan: tidak terjadi apa-apa.
            let mut t = fresh();
            let sql = add(&mut t, Kind::Sql);
            let http = add(&mut t, Kind::Http);
            switch_to_tab(&mut t, sql);
            split_on(&mut t, http);
            cycle_tab(&mut t, true);
            assert_eq!(t.active_tab_index, sql);
            assert!(t.split.is_some());
        }

        #[test]
        fn close_command_closes_focused_pane_tab() {
            let mut t = fresh();
            let sql = add(&mut t, Kind::Sql);
            let http = add(&mut t, Kind::Http);
            switch_to_tab(&mut t, sql);
            let sql_id = t.query_tabs[sql].id;
            let http_id = t.query_tabs[http].id;
            split_on(&mut t, http);
            execute_command(&mut t, "Query: Close Tab");
            assert!(t.query_tabs.iter().all(|q| q.id != http_id));
            window_egui::split_view::prune(&mut t);
            assert!(t.split.is_none());
            assert_eq!(t.query_tabs[t.active_tab_index].id, sql_id);
        }

        #[test]
        fn closing_secondary_tab_ends_split() {
            let mut t = fresh();
            let sql = add(&mut t, Kind::Sql);
            let http = add(&mut t, Kind::Http);
            add(&mut t, Kind::Diagram);
            switch_to_tab(&mut t, sql);
            let active_id = t.query_tabs[t.active_tab_index].id;
            split_on(&mut t, http);
            close_tab(&mut t, http);
            prune(&mut t);
            assert!(t.split.is_none());
            assert_eq!(t.query_tabs[t.active_tab_index].id, active_id);
        }
    }

    #[test]
    fn save_filename_drops_icon_glyphs() {
        let title = format!(
            "{} Users: pg",
            egui_icons::icons::ICON_ACCOUNT_GROUP.codepoint
        );
        assert_eq!(save_filename_from_title(&title), "Users: pg.sql");
        assert_eq!(save_filename_from_title("Untitled Query"), "new_query.sql");
        assert_eq!(save_filename_from_title("report.sql"), "report.sql");
    }

    #[test]
    fn special_tab_titles_use_icon_font() {
        let monitor = dba_monitor_tab_title("pg");
        assert!(monitor.starts_with(egui_icons::icons::ICON_MONITOR_HEART.codepoint));
        assert!(monitor.ends_with("Monitor: pg"));
        let users = user_manager_tab_title("pg");
        assert!(users.starts_with(egui_icons::icons::ICON_ACCOUNT_GROUP.codepoint));
        assert!(users.ends_with("Users: pg"));
        for title in [&monitor, &users] {
            for c in title.chars() {
                assert!(
                    c.is_ascii() || is_pua(c),
                    "karakter non-ikon {c:?} di {title:?}"
                );
            }
        }
    }

    #[test]
    fn initial_blank_tab_ignores_tool_tabs() {
        let mut t = crate::window_egui::Tabular::new();
        t.query_tabs.truncate(1);
        t.query_tabs[0].welcome_state = Some(crate::window_egui::welcome_ui::WelcomeTabState);
        assert_eq!(find_initial_blank_tab(&t), None);
    }

    #[test]
    fn every_view_menu_command_runs_instead_of_opening_a_table() {
        for key in crate::window_egui::app_menu::command_keys().filter(|k| k.starts_with("View: "))
        {
            let mut t = crate::window_egui::Tabular::new();
            execute_command(&mut t, key);
            assert!(
                t.query_tabs
                    .iter()
                    .all(|tab| !tab.content.starts_with("SELECT * FROM ")),
                "{key} opened a table browse tab"
            );
        }
    }

    #[test]
    fn browse_target_still_opens_real_views() {
        assert_eq!(browse_target("View: active_users"), Some("active_users"));
        assert_eq!(browse_target("View: Toggle Sidebar"), None);
        assert_eq!(browse_target("View: Refresh"), None);
        assert_eq!(browse_target("Table: orders"), Some("orders"));
        assert_eq!(browse_target("Query: Run"), None);
    }

    #[test]
    fn test_extract_statement_at_cursor_with_quotes() {
        let sql = "SELECT * FROM users WHERE name = 'John;Doe'; SELECT * FROM orders;";
        // Cursor on first query
        let stmt1 = extract_statement_at_cursor_from_text(sql, 10);
        assert_eq!(stmt1, "SELECT * FROM users WHERE name = 'John;Doe';");

        // Cursor on second query
        let stmt2 = extract_statement_at_cursor_from_text(sql, 50);
        assert_eq!(stmt2, "SELECT * FROM orders;");
    }

    mod env_vars {
        use super::*;
        use crate::connection_safety::SafetyMode;

        fn app(mode: SafetyMode) -> window_egui::Tabular {
            let mut t = window_egui::Tabular::new();
            t.connections.push(models::structs::ConnectionConfig {
                id: Some(41),
                name: "env-conn".into(),
                connection_type: models::enums::DatabaseType::SQLite,
                ..Default::default()
            });
            let mut project = crate::project::Project::new("EnvProj");
            project.linked_connections = vec!["env-conn".into()];
            project.environments = vec![crate::project::ProjectEnv {
                name: "Dev".into(),
                variables: vec![
                    crate::project::EnvVar {
                        key: "t".into(),
                        value: "orders".into(),
                        ..Default::default()
                    },
                    crate::project::EnvVar {
                        key: "pw".into(),
                        secret: true,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }];
            project.active_env = Some("Dev".into());
            t.projects.list = vec![project];
            t.query_tabs.clear();
            create_new_tab_with_connection_and_database(
                &mut t,
                "Q".to_string(),
                String::new(),
                Some(41),
                None,
            );
            t.platform_ui.connection_safety.insert(41, mode);
            t
        }

        /// Tab manual-commit dengan sesi palsu; perintah ke sesi bisa dibaca.
        fn with_fake_session(
            t: &mut window_egui::Tabular,
        ) -> tokio::sync::mpsc::UnboundedReceiver<crate::connection::session::SessionCommand>
        {
            let rt = crate::runtime::shared().expect("runtime");
            let _guard = rt.enter();
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .connect_lazy("sqlite::memory:")
                .expect("lazy pool");
            t.connection_pools.insert(
                41,
                models::enums::DatabasePool::SQLite(std::sync::Arc::new(pool)),
            );
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let abort = rt.spawn(async {}).abort_handle();
            let idx = t.active_tab_index;
            t.query_tabs[idx].tx_mode = true;
            t.query_tabs[idx].session = Some(crate::connection::session::SessionHandle {
                connection_id: 41,
                sender: tx,
                abort,
                backend_pid: Default::default(),
                tx_open: Default::default(),
            });
            rx
        }

        #[test]
        fn resolve_reports_used_unknown_and_secret() {
            let t = app(SafetyMode::Standard);
            let r = resolve_env_vars(&t, 41, "select {{t}}, {{x}}, {{pw}}");
            assert_eq!(r.text, "select orders, {{x}}, {{pw}}");
            assert_eq!(r.used, vec!["t".to_string()]);
            assert_eq!(r.unknown, vec!["x".to_string()]);
            assert_eq!(r.secret, vec!["pw".to_string()]);
            assert_eq!(r.environment.as_deref(), Some("Dev"));
            // Koneksi tanpa project: teks apa adanya, tidak ada yang diblokir.
            let r = resolve_env_vars(&t, 99, "select '{{x}}'");
            assert_eq!(r.text, "select '{{x}}'");
            assert!(r.unknown.is_empty() && r.environment.is_none());
        }

        #[test]
        fn assess_runs_on_substituted_text() {
            let mut t = app(SafetyMode::ConfirmWrites);
            execute_query_with_safety(&mut t, "DELETE FROM {{t}}".to_string());
            assert!(t.show_unsafe_dml_dialog);
            assert!(
                t.unsafe_dml_reason.contains("orders"),
                "{}",
                t.unsafe_dml_reason
            );
        }

        #[test]
        fn unknown_variable_blocks_with_toast() {
            let mut t = app(SafetyMode::Standard);
            execute_query_with_safety(&mut t, "select * from {{nope}}".to_string());
            assert!(t.query_message_is_error);
            assert!(
                t.query_message.contains("{{nope}}") && t.query_message.contains("Dev"),
                "{}",
                t.query_message
            );
            assert!(t.jobs.active.is_empty());
            let mut t = app(SafetyMode::Standard);
            execute_query_with_safety(&mut t, "select {{pw}}".to_string());
            assert!(t.query_message.contains("secret"), "{}", t.query_message);
        }

        #[test]
        fn session_path_substitutes_vars() {
            let mut t = app(SafetyMode::Standard);
            let mut rx = with_fake_session(&mut t);
            execute_query_with_safety(&mut t, "select * from {{t}}".to_string());
            match rx.try_recv() {
                Ok(crate::connection::session::SessionCommand::Execute { sql, .. }) => {
                    assert_eq!(sql, "select * from orders")
                }
                other => panic!("expected Execute, got {other:?}"),
            }
        }

        #[test]
        fn history_keeps_unsubstituted_text() {
            let mut t = app(SafetyMode::Standard);
            let _rx = with_fake_session(&mut t);
            execute_query_with_safety(&mut t, "select * from {{t}}".to_string());
            assert_eq!(
                t.jobs
                    .history_text
                    .get("select * from orders")
                    .map(String::as_str),
                Some("select * from {{t}}")
            );
        }
    }

    mod bound_params {
        use super::*;
        use crate::connection_safety::SafetyMode;
        use crate::query_params::{BindValue, BoundStatement};

        fn app(mode: SafetyMode) -> window_egui::Tabular {
            let mut t = window_egui::Tabular::new();
            t.connections.push(models::structs::ConnectionConfig {
                id: Some(41),
                connection_type: models::enums::DatabaseType::SQLite,
                ..Default::default()
            });
            t.query_tabs.clear();
            create_new_tab_with_connection_and_database(
                &mut t,
                "Q".to_string(),
                String::new(),
                Some(41),
                None,
            );
            t.platform_ui.connection_safety.insert(41, mode);
            t
        }

        fn delete() -> (Vec<BoundStatement>, Vec<String>) {
            (
                vec![BoundStatement {
                    sql: "DELETE FROM t WHERE id = ?".into(),
                    params: vec![BindValue::Int(1)],
                }],
                vec!["DELETE FROM t WHERE id = :id\n-- params: :id".into()],
            )
        }

        #[test]
        fn bound_run_is_blocked_in_read_only() {
            let mut t = app(SafetyMode::ReadOnly);
            let (stmts, history) = delete();
            execute_bound_with_safety(&mut t, stmts, history);
            assert!(t.query_message_is_error, "{}", t.query_message);
            assert!(t.jobs.active.is_empty());
            assert!(t.unsafe_dml_bound.is_none());
        }

        #[test]
        fn bound_run_asks_before_a_write() {
            let mut t = app(SafetyMode::ConfirmWrites);
            let (stmts, history) = delete();
            execute_bound_with_safety(&mut t, stmts.clone(), history);
            assert!(t.show_unsafe_dml_dialog);
            assert!(t.unsafe_dml_query.contains(":id"), "{}", t.unsafe_dml_query);
            assert_eq!(
                t.unsafe_dml_bound.as_ref().map(|(s, _)| s.clone()),
                Some(stmts)
            );
            assert!(t.jobs.active.is_empty());
        }
    }

    #[test]
    fn reopen_closed_tab_restores_content_and_connection() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "Keep".to_string(), "SELECT 1".to_string());
        create_new_tab_with_connection_and_database(
            &mut tabular,
            "Orders".to_string(),
            "SELECT * FROM orders".to_string(),
            Some(7),
            Some("shop".to_string()),
        );
        // Isi tab aktif yang belum disimpan ke tab.content tetap ikut terekam.
        tabular
            .editor
            .set_text("SELECT * FROM orders WHERE id = 1".to_string());
        let idx = tabular.active_tab_index;
        close_tab(&mut tabular, idx);
        assert_eq!(tabular.query_tabs.len(), 1);

        reopen_closed_tab(&mut tabular);
        let tab = &tabular.query_tabs[tabular.active_tab_index];
        assert_eq!(tab.title, "Orders");
        assert_eq!(tab.content, "SELECT * FROM orders WHERE id = 1");
        assert_eq!(tab.connection_id, Some(7));
        assert_eq!(tab.database_name.as_deref(), Some("shop"));
        assert!(tabular.closed_tabs.is_empty());
    }

    #[test]
    fn empty_tabs_are_not_remembered_and_history_is_capped() {
        let mut history = Vec::new();
        for i in 0..(CLOSED_TAB_HISTORY + 5) {
            push_closed_tab(
                &mut history,
                ClosedTab {
                    title: format!("t{i}"),
                    content: "x".to_string(),
                    file_path: None,
                    connection_id: None,
                    database_name: None,
                    schema_name: None,
                },
            );
        }
        assert_eq!(history.len(), CLOSED_TAB_HISTORY);
        assert_eq!(
            history.last().unwrap().title,
            format!("t{}", CLOSED_TAB_HISTORY + 4)
        );

        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "SELECT 1".to_string());
        create_new_tab(&mut tabular, "Blank".to_string(), String::new());
        let idx = tabular.active_tab_index;
        close_tab(&mut tabular, idx);
        assert!(tabular.closed_tabs.is_empty());
    }

    #[test]
    fn switch_to_previous_tab_toggles_between_last_two() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), String::new());
        create_new_tab(&mut tabular, "B".to_string(), String::new());
        create_new_tab(&mut tabular, "C".to_string(), String::new());
        switch_to_tab(&mut tabular, 0);
        switch_to_previous_tab(&mut tabular);
        assert_eq!(tabular.query_tabs[tabular.active_tab_index].title, "C");
        switch_to_previous_tab(&mut tabular);
        assert_eq!(tabular.query_tabs[tabular.active_tab_index].title, "A");
        cycle_tab(&mut tabular, false);
        assert_eq!(tabular.query_tabs[tabular.active_tab_index].title, "C");
    }

    #[test]
    fn test_move_tab_and_active_index() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "Tab 0".to_string(), "0".to_string());
        create_new_tab(&mut tabular, "Tab 1".to_string(), "1".to_string());
        create_new_tab(&mut tabular, "Tab 2".to_string(), "2".to_string());
        create_new_tab(&mut tabular, "Tab 3".to_string(), "3".to_string());

        tabular.active_tab_index = 1; // Tab 1 is active

        // Move Tab 0 to index 2: [Tab 1, Tab 2, Tab 0, Tab 3]
        move_tab(&mut tabular, 0, 2);
        assert_eq!(tabular.query_tabs[0].title, "Tab 1");
        assert_eq!(tabular.query_tabs[1].title, "Tab 2");
        assert_eq!(tabular.query_tabs[2].title, "Tab 0");
        assert_eq!(tabular.query_tabs[3].title, "Tab 3");
        // Active tab was Tab 1 (index 1), shifted to index 0
        assert_eq!(tabular.active_tab_index, 0);
        assert_eq!(tabular.query_tabs[tabular.active_tab_index].title, "Tab 1");

        // Move active tab (Tab 1 at index 0) to index 3: [Tab 2, Tab 0, Tab 3, Tab 1]
        move_tab(&mut tabular, 0, 3);
        assert_eq!(tabular.query_tabs[3].title, "Tab 1");
        assert_eq!(tabular.active_tab_index, 3);
        assert_eq!(tabular.query_tabs[tabular.active_tab_index].title, "Tab 1");
    }

    #[test]
    fn test_reorder_tab_with_insert_slots() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "A".to_string());
        create_new_tab(&mut tabular, "B".to_string(), "B".to_string());
        create_new_tab(&mut tabular, "C".to_string(), "C".to_string());

        // Reorder B (from = 1) to insert_at = 3 (end): [A, C, B]
        reorder_tab(&mut tabular, 1, 3);
        assert_eq!(tabular.query_tabs[0].title, "A");
        assert_eq!(tabular.query_tabs[1].title, "C");
        assert_eq!(tabular.query_tabs[2].title, "B");

        // Reorder B (from = 2) to insert_at = 0 (beginning): [B, A, C]
        reorder_tab(&mut tabular, 2, 0);
        assert_eq!(tabular.query_tabs[0].title, "B");
        assert_eq!(tabular.query_tabs[1].title, "A");
        assert_eq!(tabular.query_tabs[2].title, "C");
    }

    #[test]
    fn test_pin_and_unpin_tab() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "T0".to_string(), "0".to_string());
        create_new_tab(&mut tabular, "T1".to_string(), "1".to_string());
        create_new_tab(&mut tabular, "T2".to_string(), "2".to_string());

        assert!(!tabular.query_tabs[0].is_pinned);
        assert!(!tabular.query_tabs[1].is_pinned);
        assert!(!tabular.query_tabs[2].is_pinned);

        // Pin T2: should become pinned and move to front (index 0)
        pin_tab(&mut tabular, 2);
        assert!(tabular.query_tabs[0].is_pinned);
        assert_eq!(tabular.query_tabs[0].title, "T2");
        assert_eq!(tabular.query_tabs[1].title, "T0");
        assert_eq!(tabular.query_tabs[2].title, "T1");

        // Pin T1 (currently at index 2): should become pinned and move to index 1
        pin_tab(&mut tabular, 2);
        assert!(tabular.query_tabs[0].is_pinned);
        assert_eq!(tabular.query_tabs[0].title, "T2");
        assert!(tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs[1].title, "T1");
        assert!(!tabular.query_tabs[2].is_pinned);
        assert_eq!(tabular.query_tabs[2].title, "T0");

        // Unpin T2 (at index 0): should unpin and move after pinned T1 (index 1)
        unpin_tab(&mut tabular, 0);
        assert!(tabular.query_tabs[0].is_pinned);
        assert_eq!(tabular.query_tabs[0].title, "T1");
        assert!(!tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs[1].title, "T2");

        // Toggle pin on T2: should pin it again
        toggle_pin_tab(&mut tabular, 1);
        assert!(tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs[1].title, "T2");
    }

    #[test]
    fn test_close_other_tabs_protects_pinned() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "P1".to_string(), "".to_string());
        create_new_tab(&mut tabular, "P2".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U1".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U2".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U3".to_string(), "".to_string());

        pin_tab(&mut tabular, 0);
        pin_tab(&mut tabular, 1);

        // Close others keeping U2 (index 3)
        close_other_tabs(&mut tabular, 3);

        // P1 and P2 should be preserved because they are pinned, U2 kept
        assert_eq!(tabular.query_tabs.len(), 3);
        assert_eq!(tabular.query_tabs[0].title, "P1");
        assert!(tabular.query_tabs[0].is_pinned);
        assert_eq!(tabular.query_tabs[1].title, "P2");
        assert!(tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs[2].title, "U2");
        assert!(!tabular.query_tabs[2].is_pinned);
        assert_eq!(tabular.active_tab_index, 2);

        // Close tabs to right of P1 (index 0)
        // P2 is pinned so it is not closed; U2 is unpinned so it closes
        close_tabs_to_the_right(&mut tabular, 0);
        assert_eq!(tabular.query_tabs.len(), 2);
        assert_eq!(tabular.query_tabs[0].title, "P1");
        assert_eq!(tabular.query_tabs[1].title, "P2");
    }

    #[test]
    fn test_filter_is_per_tab_and_cleared_on_close() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "Table: a".to_string(), "".to_string());
        tabular.sql_filter_text = "`address` = 'x'".to_string();
        tabular
            .visual_filter
            .conditions
            .push(models::structs::FilterCondition::default());
        tabular.visual_filter.is_open = true;

        // Tab baru mulai tanpa filter.
        create_new_tab(&mut tabular, "Table: b".to_string(), "".to_string());
        assert!(tabular.sql_filter_text.is_empty());
        assert!(tabular.visual_filter.conditions.is_empty());

        // Kembali ke tab a: filternya dipulihkan.
        switch_to_tab(&mut tabular, 0);
        assert_eq!(tabular.sql_filter_text, "`address` = 'x'");
        assert_eq!(tabular.visual_filter.conditions.len(), 1);

        // Tutup tab a yang aktif: filter tidak nyangkut ke tab b.
        close_tab(&mut tabular, 0);
        assert_eq!(tabular.query_tabs[0].title, "Table: b");
        assert!(tabular.sql_filter_text.is_empty());
        assert!(tabular.visual_filter.conditions.is_empty());
        assert!(!tabular.visual_filter.is_open);
    }

    #[test]
    fn test_pin_tab_shifts_active_index_correctly() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "P0".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U1".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U2".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U3".to_string(), "".to_string());

        pin_tab(&mut tabular, 0);
        // Active tab is U1 at index 1
        tabular.active_tab_index = 1;

        // Pin U3 (index 3). It should move to index 1 (end of pinned group).
        // Since active tab was at index 1 (>= first_unpinned and < tab_index),
        // active_tab_index should shift to 2 to remain pointing to U1.
        pin_tab(&mut tabular, 3);
        assert_eq!(tabular.query_tabs[0].title, "P0");
        assert_eq!(tabular.query_tabs[1].title, "U3");
        assert!(tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs[2].title, "U1");
        assert_eq!(tabular.query_tabs[3].title, "U2");
        assert_eq!(tabular.active_tab_index, 2);
        assert_eq!(tabular.query_tabs[tabular.active_tab_index].title, "U1");
    }

    #[test]
    fn test_unpin_tab_shifts_active_index_correctly() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "P0".to_string(), "".to_string());
        create_new_tab(&mut tabular, "P1".to_string(), "".to_string());
        create_new_tab(&mut tabular, "P2".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U3".to_string(), "".to_string());

        pin_tab(&mut tabular, 0);
        pin_tab(&mut tabular, 1);
        pin_tab(&mut tabular, 2);

        // Active tab is P1 at index 1
        tabular.active_tab_index = 1;

        // Unpin P0 (index 0). It moves to index 2 (after all remaining pinned tabs P1, P2).
        // Active tab was at index 1 (> tab_index and <= last_p),
        // active_tab_index should shift from 1 to 0 to remain pointing to P1.
        unpin_tab(&mut tabular, 0);
        assert_eq!(tabular.query_tabs[0].title, "P1");
        assert!(tabular.query_tabs[0].is_pinned);
        assert_eq!(tabular.query_tabs[1].title, "P2");
        assert!(tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs[2].title, "P0");
        assert!(!tabular.query_tabs[2].is_pinned);
        assert_eq!(tabular.active_tab_index, 0);
        assert_eq!(tabular.query_tabs[tabular.active_tab_index].title, "P1");
    }

    #[test]
    fn test_close_tabs_to_the_right_active_tab_switch() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "T0".to_string(), "".to_string());
        create_new_tab(&mut tabular, "T1".to_string(), "".to_string());
        create_new_tab(&mut tabular, "T2".to_string(), "".to_string());

        // Active tab is T2 (index 2)
        tabular.active_tab_index = 2;

        // Close tabs to right of T0 (index 0)
        // Since active tab (T2) is to the right and unpinned, it switches to T0 first,
        // then removes T1 and T2.
        close_tabs_to_the_right(&mut tabular, 0);
        assert_eq!(tabular.query_tabs.len(), 1);
        assert_eq!(tabular.query_tabs[0].title, "T0");
        assert_eq!(tabular.active_tab_index, 0);
    }

    #[test]
    fn test_move_tab_crossing_pinned_boundary_both_ways() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "P0".to_string(), "".to_string());
        create_new_tab(&mut tabular, "P1".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U2".to_string(), "".to_string());
        create_new_tab(&mut tabular, "U3".to_string(), "".to_string());

        pin_tab(&mut tabular, 0);
        pin_tab(&mut tabular, 1);
        assert!(tabular.query_tabs[0].is_pinned);
        assert!(tabular.query_tabs[1].is_pinned);
        assert!(!tabular.query_tabs[2].is_pinned);
        assert!(!tabular.query_tabs[3].is_pinned);

        // Move unpinned U3 (index 3) into pinned territory at index 1 (< pinned_count 2)
        // It must automatically become pinned.
        move_tab(&mut tabular, 3, 1);
        assert_eq!(tabular.query_tabs[1].title, "U3");
        assert!(tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs.iter().filter(|t| t.is_pinned).count(), 3);

        // Move pinned P0 (index 0) into unpinned territory at index 3 (>= pinned_count 3)
        // It must automatically become unpinned.
        move_tab(&mut tabular, 0, 3);
        assert_eq!(tabular.query_tabs[3].title, "P0");
        assert!(!tabular.query_tabs[3].is_pinned);
        assert_eq!(tabular.query_tabs.iter().filter(|t| t.is_pinned).count(), 2);
    }

    #[test]
    fn test_tab_bounds_safety() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "Tab0".to_string(), "".to_string());

        // Out of bounds operations should no-op safely without panicking
        move_tab(&mut tabular, 0, 10);
        move_tab(&mut tabular, 10, 0);
        move_tab(&mut tabular, 0, 0);
        reorder_tab(&mut tabular, 10, 0);
        pin_tab(&mut tabular, 10);
        unpin_tab(&mut tabular, 10);
        toggle_pin_tab(&mut tabular, 10);
        close_other_tabs(&mut tabular, 10);
        close_tabs_to_the_right(&mut tabular, 10);

        assert_eq!(tabular.query_tabs.len(), 1);
        assert_eq!(tabular.query_tabs[0].title, "Tab0");
    }

    #[test]
    fn test_reorder_tab_clears_dragged_tab_index() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "T0".to_string(), "".to_string());
        create_new_tab(&mut tabular, "T1".to_string(), "".to_string());
        create_new_tab(&mut tabular, "T2".to_string(), "".to_string());

        tabular.dragged_tab_index = Some(0);
        reorder_tab(&mut tabular, 0, 3);
        assert_eq!(tabular.dragged_tab_index, None);
        assert_eq!(tabular.query_tabs[2].title, "T0");
    }

    #[test]
    fn test_toggle_pin_tab_full_cycle() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        create_new_tab(&mut tabular, "B".to_string(), "".to_string());

        assert!(!tabular.query_tabs[0].is_pinned);
        assert!(!tabular.query_tabs[1].is_pinned);

        // Toggle B: pins B and moves it to front
        toggle_pin_tab(&mut tabular, 1);
        assert!(tabular.query_tabs[0].is_pinned);
        assert_eq!(tabular.query_tabs[0].title, "B");
        assert!(!tabular.query_tabs[1].is_pinned);
        assert_eq!(tabular.query_tabs[1].title, "A");

        // Toggle B again: unpins B
        toggle_pin_tab(&mut tabular, 0);
        assert!(!tabular.query_tabs[0].is_pinned);
        assert!(!tabular.query_tabs[1].is_pinned);
    }

    fn running_job(tabular: &mut window_egui::Tabular) -> u64 {
        let job_id = tabular.jobs.allocate_id();
        tabular.jobs.active.insert(
            job_id,
            connection::QueryJobStatus {
                job_id,
                connection_id: 1,
                query_preview: "SELECT pg_sleep(60)".to_string(),
                started_at: Instant::now(),
                completed: false,
            },
        );
        tabular.query_execution_in_progress = true;
        job_id
    }

    fn result_message(
        job_id: u64,
        tab_id: Option<usize>,
        rows: usize,
    ) -> connection::QueryResultMessage {
        let mut message = crate::window_egui::query_jobs::failed_query_message(
            job_id,
            1,
            "SELECT v FROM t",
            String::new(),
        );
        message.tab_id = tab_id;
        message.success = true;
        message.error = None;
        message.headers = vec!["v".to_string()];
        message.rows = (0..rows).map(|i| vec![i.to_string()]).collect();
        message
    }

    #[test]
    fn close_tab_cancels_running_query_of_that_tab() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        create_new_tab(&mut tabular, "B".to_string(), "".to_string());
        let tab_a = tabular.query_tabs[0].id;
        let tab_b = tabular.query_tabs[1].id;

        // Job dimulai dari tab B (aktif), lalu user pindah ke tab A.
        let job_b = running_job(&mut tabular);
        switch_to_tab(&mut tabular, 0);
        assert_eq!(tabular.jobs.tab_of.get(&job_b), Some(&tab_b));
        // Job lain berjalan di tab A dan harus tetap hidup.
        let job_a = running_job(&mut tabular);
        tabular.sync_job_tabs();
        assert_eq!(tabular.jobs.tab_of.get(&job_a), Some(&tab_a));

        close_tab(&mut tabular, 1);
        assert!(!tabular.jobs.active.contains_key(&job_b));
        assert!(tabular.jobs.cancelled.contains_key(&job_b));
        assert!(tabular.jobs.active.contains_key(&job_a));
        assert!(tabular.query_execution_in_progress);

        // Hasil yang terlambat dari job yang dibatalkan diabaikan.
        tabular.current_table_data = vec![vec!["keep".to_string()]];
        tabular.handle_query_result_message(result_message(job_b, Some(tab_b), 3));
        assert_eq!(tabular.current_table_data, vec![vec!["keep".to_string()]]);
        assert!(tabular.query_tabs[0].results.is_empty());
    }

    #[test]
    fn closing_active_tab_shows_result_of_next_active_tab() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        tabular.query_tabs[0].connection_id = Some(11);
        tabular.current_connection_id = Some(11);
        tabular.current_table_headers = vec!["a_col".to_string()];
        tabular.current_table_data = vec![vec!["a".to_string()]];
        tabular.query_message = "A done".to_string();

        create_new_tab(&mut tabular, "B".to_string(), "".to_string());
        // Hasil tab B (aktif) ada di tampilan global.
        tabular.query_tabs[1].connection_id = Some(22);
        tabular.current_connection_id = Some(22);
        tabular.current_table_headers = vec!["bw_betina_gr".to_string()];
        tabular.current_table_data = vec![vec!["1".to_string()]];
        tabular.all_table_data = vec![vec!["1".to_string()]];
        tabular.total_rows = 1;
        tabular.query_message = "B done".to_string();

        close_tab(&mut tabular, 1);

        assert_eq!(tabular.active_tab_index, 0);
        assert_eq!(tabular.current_table_headers, vec!["a_col".to_string()]);
        assert_eq!(tabular.current_table_data, vec![vec!["a".to_string()]]);
        assert_eq!(tabular.current_connection_id, Some(11));
        assert_eq!(tabular.query_message, "A done");
    }

    #[test]
    fn closing_active_tab_into_never_run_tab_shows_empty_result() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        create_new_tab(&mut tabular, "B".to_string(), "".to_string());
        tabular.current_table_headers = vec!["bw_jantan_gr".to_string()];
        tabular.current_table_data = vec![vec!["2".to_string()]];
        tabular.all_table_data = vec![vec!["2".to_string()]];
        tabular.total_rows = 1;
        tabular.query_message = "B done".to_string();

        close_tab(&mut tabular, 1);

        assert!(tabular.current_table_headers.is_empty());
        assert!(tabular.current_table_data.is_empty());
        assert!(tabular.all_table_data.is_empty());
        assert_eq!(tabular.total_rows, 0);
        assert!(tabular.query_message.is_empty());
    }

    #[test]
    fn closing_background_tab_keeps_active_result() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        create_new_tab(&mut tabular, "B".to_string(), "".to_string());
        tabular.current_table_headers = vec!["b_col".to_string()];
        tabular.current_table_data = vec![vec!["b".to_string()]];

        close_tab(&mut tabular, 0);

        assert_eq!(tabular.active_tab_index, 0);
        assert_eq!(tabular.query_tabs[0].title, "B");
        assert_eq!(tabular.current_table_headers, vec!["b_col".to_string()]);
        assert_eq!(tabular.current_table_data, vec![vec!["b".to_string()]]);
    }

    #[test]
    fn result_for_closed_tab_is_dropped_not_shown_in_active_tab() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        tabular.current_table_data = vec![vec!["keep".to_string()]];
        let missing_tab = tabular.query_tabs[0].id + 1000;

        tabular.query_execution_in_progress = true;
        tabular.handle_query_result_message(result_message(42, Some(missing_tab), 5));

        assert_eq!(tabular.current_table_data, vec![vec!["keep".to_string()]]);
        assert!(tabular.query_tabs[0].results.is_empty());
        assert!(!tabular.query_execution_in_progress);
    }

    #[test]
    fn result_for_background_tab_is_stored_without_extra_copies() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        create_new_tab(&mut tabular, "B".to_string(), "".to_string());
        let tab_a = tabular.query_tabs[0].id;
        tabular.query_tabs[0].page_size = 10;
        tabular.current_table_data = vec![vec!["active".to_string()]];

        tabular.handle_query_result_message(result_message(7, Some(tab_a), 25));

        // Tab aktif (B) tidak tersentuh.
        assert_eq!(tabular.current_table_data, vec![vec!["active".to_string()]]);
        let tab = &tabular.query_tabs[0];
        assert_eq!(tab.results.len(), 1);
        assert!(tab.results[0].rows.is_empty());
        assert_eq!(tab.results[0].all_rows.len(), 25);
        assert_eq!(tab.results[0].total_rows, 25);
        assert_eq!(tab.result_all_rows.len(), 25);
        assert_eq!(tab.result_rows.len(), 10);
        assert_eq!(tab.result_rows[9], vec!["9".to_string()]);
        assert_eq!(tab.total_rows, 25);

        // Statement kedua dari batch yang sama hanya menambah daftar result.
        tabular.handle_query_result_message(result_message(8, Some(tab_a), 4));
        let tab = &tabular.query_tabs[0];
        assert_eq!(tab.results.len(), 2);
        assert_eq!(tab.results[1].all_rows.len(), 4);
        assert_eq!(tab.result_all_rows.len(), 25);
    }

    #[test]
    fn active_tab_results_keep_rows_for_every_result() {
        let mut tabular = crate::window_egui::Tabular::new();
        tabular.query_tabs.clear();
        create_new_tab(&mut tabular, "A".to_string(), "".to_string());
        let tab_a = tabular.query_tabs[0].id;

        tabular.handle_query_result_message(result_message(1, Some(tab_a), 3));
        tabular.handle_query_result_message(result_message(2, Some(tab_a), 2));

        let tab = &tabular.query_tabs[0];
        assert_eq!(tab.results.len(), 2);
        assert_eq!(tab.results[0].all_rows.len(), 3);
        assert_eq!(tab.results[1].all_rows.len(), 2);
        // Result pertama yang ditampilkan.
        assert_eq!(tabular.all_table_data.len(), 3);
        assert_eq!(tabular.current_table_data.len(), 3);
    }

    #[test]
    fn explain_detection_matches_previous_rules() {
        let rows = |cells: &[&str]| -> Vec<Vec<String>> {
            cells
                .iter()
                .map(|c| vec![c.to_string(), "x".to_string()])
                .collect()
        };
        let headers = vec!["id".to_string(), "name".to_string()];
        assert!(!looks_like_explain_output(
            "SELECT * FROM t",
            &headers,
            &rows(&["1", "2"])
        ));
        assert!(looks_like_explain_output(
            "  explain select 1",
            &headers,
            &rows(&["1"])
        ));
        assert!(looks_like_explain_output(
            "SET STATISTICS XML ON",
            &headers,
            &[]
        ));
        assert!(looks_like_explain_output(
            "SELECT 1",
            &["QUERY PLAN".to_string()],
            &rows(&["Seq Scan"])
        ));
        assert!(looks_like_explain_output(
            "SELECT doc FROM t",
            &headers,
            &rows(&[" {\"a\":1}"])
        ));
        assert!(looks_like_explain_output(
            "SELECT 1",
            &headers,
            &rows(&["a", "b", "<ShowPlanXML xmlns=...>"])
        ));
        assert_eq!(explain_output_text(&rows(&["a", "b"])), "a\nb");
        assert_eq!(explain_output_text(&rows(&["only"])), "only");
        assert_eq!(explain_output_text(&[]), "");
    }
}
