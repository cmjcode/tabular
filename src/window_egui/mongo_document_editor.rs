//! Editor dokumen MongoDB: Edit/Duplicate/Delete dari menu sel grid hasil
//! find, Insert dari menu latar grid. Dokumen dimuat utuh berdasarkan `_id`
//! (bukan dari teks grid yang diratakan), setiap tulisan dinilai
//! `connection_safety::assess`, lalu query tab dijalankan ulang.

use crate::window_egui::style::WindowFit as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use eframe::egui;

use super::Tabular;
use super::style::{self, ConfirmChoice, ConfirmSpec, ConfirmTone, Tone, tokens};
use crate::connection_safety::Verdict;
use crate::data_transfer::mongo_edit::{self, EjsonMode};
use crate::data_transfer::mongo_source::{self, MongoCommand};
use crate::models::enums::{DatabasePool, DatabaseType};
use egui_icons::icons as i;
use mongodb::bson::Document;

/// Tindakan dari menu grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MongoDocAction {
    Edit,
    Duplicate,
    Delete,
    Insert,
}

/// Koleksi yang ditampilkan tab aktif (hasil find terakhir).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MongoTabTarget {
    pub tab_id: usize,
    pub connection_id: i64,
    pub database: String,
    pub collection: String,
}

/// Nomor editor berikutnya: hasil muat/simpan hanya berlaku untuk editor
/// yang memulainya.
static NEXT_EDITOR_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) struct MongoDocEditor {
    /// Identitas editor ini (lihat [`NEXT_EDITOR_ID`]).
    pub id: u64,
    pub tab_id: usize,
    pub connection_id: i64,
    pub database: String,
    pub collection: String,
    /// `_id` dokumen yang diedit; `None` = dokumen baru (insert/duplicate).
    pub row_key: Option<String>,
    pub text: String,
    /// Dokumen yang dimuat dari server: sumber kebenaran selama teks belum
    /// diubah (ganti mode tidak boleh menurunkan NumberLong jadi Int32).
    pub loaded: Option<Document>,
    /// Teks terakhir yang dirender dari `loaded`; sama dengan `text` = belum diubah.
    pub rendered: String,
    pub mode: EjsonMode,
    pub error: Option<String>,
    pub saving: bool,
    pub loading: bool,
    /// Konfirmasi mode Safety yang menunggu: (judul, alasan, perintah).
    pub confirm: Option<(String, String, MongoCommand)>,
}

/// Hapus dokumen yang menunggu konfirmasi.
pub(crate) struct MongoDocDelete {
    pub target: MongoTabTarget,
    pub row_key: String,
    pub body: String,
}

/// Target tab aktif, atau alasan editor tidak tersedia.
pub(crate) fn mongo_tab_target(t: &Tabular) -> Result<MongoTabTarget, String> {
    let tab = t
        .query_tabs
        .get(t.active_tab_index)
        .ok_or("No active tab")?;
    let connection_id = tab.connection_id.ok_or("This tab has no connection")?;
    let conn = t
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .ok_or("The connection of this tab no longer exists")?;
    if conn.connection_type != DatabaseType::MongoDB {
        return Err("Documents can only be edited on a MongoDB connection".to_string());
    }
    let find = tab
        .mongo_find
        .as_ref()
        .ok_or("Documents can only be edited from a find result, not an aggregate or command")?;
    // Beberapa hasil di tab (beberapa perintah): grid yang tampil belum tentu
    // hasil find yang kuncinya tersimpan.
    // Result yang di-pin adalah snapshot run lama: tidak dihitung, dan tidak
    // bisa diedit saat sedang tampil.
    if tab.results.iter().filter(|r| !r.pinned).count() > 1 {
        return Err("Run a single find to edit its documents".to_string());
    }
    if tab.shown_result().is_some_and(|r| r.pinned) {
        return Err("A pinned result is a snapshot: run the find again to edit".to_string());
    }
    Ok(MongoTabTarget {
        tab_id: tab.id,
        connection_id,
        database: find.database.clone(),
        collection: find.collection.clone(),
    })
}

/// `_id` baris `row` (indeks halaman grid) tab aktif, dari sel `_id` baris
/// itu sendiri.
pub(crate) fn row_key_at(t: &Tabular, row: usize) -> Option<String> {
    let find = t.query_tabs.get(t.active_tab_index)?.mongo_find.as_ref()?;
    let cells = t.current_table_data.get(row)?;
    mongo_edit::row_key_for(&find.keys, &t.current_table_headers, cells)
}

/// Bisakah menu dokumen ditampilkan untuk tab aktif?
pub(crate) fn menu_available(t: &Tabular) -> bool {
    mongo_tab_target(t).is_ok()
}

/// Mulai tindakan dari menu grid. `row` = indeks baris halaman grid.
pub(crate) fn start(t: &mut Tabular, action: MongoDocAction, row: Option<usize>) {
    let target = match mongo_tab_target(t) {
        Ok(target) => target,
        Err(e) => {
            t.toasts.error(e);
            return;
        }
    };
    if action == MongoDocAction::Insert {
        t.mongo_doc_editor = Some(new_editor(&target, None, "{\n  \n}".to_string()));
        return;
    }
    let Some(row_key) = row.and_then(|r| row_key_at(t, r)) else {
        t.toasts
            .error("Cannot tell which document this row is; run the query again");
        return;
    };
    if action == MongoDocAction::Delete {
        let cmd = match mongo_edit::delete_command(&target.collection, &row_key) {
            Ok(cmd) => cmd,
            Err(e) => {
                t.toasts.error(e);
                return;
            }
        };
        let id = shown_id(&row_key);
        let body = match assess(t, target.connection_id, &cmd) {
            Verdict::Block { reason } => {
                t.toasts.error(reason);
                return;
            }
            Verdict::Confirm { reason, .. } => {
                format!("Delete document {id} from {}? {reason}", target.collection)
            }
            Verdict::Allow => format!("Delete document {id} from {}?", target.collection),
        };
        t.mongo_doc_delete = Some(MongoDocDelete {
            target,
            row_key,
            body,
        });
        return;
    }
    let duplicate = action == MongoDocAction::Duplicate;
    let mut editor = new_editor(
        &target,
        (!duplicate).then(|| row_key.clone()),
        String::new(),
    );
    editor.loading = true;
    let editor_id = editor.id;
    t.mongo_doc_editor = Some(editor);
    let source = t.pool_source(target.connection_id);
    let (database, collection) = (target.database.clone(), target.collection.clone());
    let key = row_key.clone();
    t.spawn_then(
        async move {
            let client = mongo_client(source).await?;
            mongo_edit::find_by_id(&client, &database, &collection, &key).await
        },
        move |t, result| apply_loaded(t, editor_id, duplicate, result),
    );
}

/// Pasang dokumen yang selesai dimuat ke editor yang memintanya.
fn apply_loaded(
    t: &mut Tabular,
    editor_id: u64,
    duplicate: bool,
    result: Result<Document, String>,
) {
    // Hasil untuk editor yang sudah ditutup/diganti dibuang.
    let Some(editor) = own_editor(t, editor_id) else {
        return;
    };
    if !editor.loading {
        return;
    }
    editor.loading = false;
    match result {
        Ok(mut doc) => {
            if duplicate {
                doc.remove("_id");
            }
            editor.text = mongo_edit::document_to_ejson(&doc, editor.mode);
            editor.rendered = editor.text.clone();
            editor.loaded = Some(doc);
        }
        Err(e) => editor.error = Some(e),
    }
}

fn new_editor(target: &MongoTabTarget, row_key: Option<String>, text: String) -> MongoDocEditor {
    MongoDocEditor {
        id: NEXT_EDITOR_ID.fetch_add(1, Ordering::Relaxed),
        tab_id: target.tab_id,
        connection_id: target.connection_id,
        database: target.database.clone(),
        collection: target.collection.clone(),
        row_key,
        text,
        loaded: None,
        rendered: String::new(),
        // Canonical menjaga tipe (NumberLong kecil tidak berubah jadi Int32).
        mode: EjsonMode::Canonical,
        error: None,
        saving: false,
        loading: false,
        confirm: None,
    }
}

/// `_id` untuk ditampilkan (teks yang sama dengan grid).
fn shown_id(row_key: &str) -> String {
    mongo_source::parse_id_key(row_key)
        .ok()
        .and_then(|b| mongo_source::cell_text(&b))
        .unwrap_or_else(|| row_key.to_string())
}

fn assess(t: &Tabular, connection_id: i64, cmd: &MongoCommand) -> Verdict {
    crate::connection_safety::assess(
        &DatabaseType::MongoDB,
        &mongo_edit::command_text(cmd),
        t.connection_safety_mode(connection_id),
    )
}

async fn mongo_client(
    source: Option<super::ui_tasks::PoolSource>,
) -> Result<std::sync::Arc<mongodb::Client>, String> {
    let pool = source
        .ok_or("The connection no longer exists")?
        .pool()
        .await?;
    match pool {
        DatabasePool::MongoDB(client) => Ok(client),
        _ => Err("Not a MongoDB connection".to_string()),
    }
}

/// Ganti mode Extended JSON editor.
fn switch_mode(editor: &mut MongoDocEditor, mode: EjsonMode) {
    editor.mode = mode;
    // Teks belum diubah: render ulang dari dokumen asli, tanpa melewati
    // teks Relaxed yang kehilangan tipe.
    if let Some(doc) = unmodified_document(editor) {
        editor.text = mongo_edit::document_to_ejson(doc, mode);
        editor.rendered = editor.text.clone();
    } else if let Ok(doc) = mongo_edit::ejson_to_document(&editor.text) {
        editor.text = mongo_edit::document_to_ejson(&doc, mode);
    }
}

/// Dokumen yang dimuat bila teks editor belum diubah sejak dirender.
fn unmodified_document(editor: &MongoDocEditor) -> Option<&Document> {
    editor
        .loaded
        .as_ref()
        .filter(|_| editor.text == editor.rendered)
}

/// Perintah simpan dari teks editor.
fn save_command(editor: &MongoDocEditor) -> Result<MongoCommand, String> {
    let doc = match unmodified_document(editor) {
        Some(doc) => doc.clone(),
        None => mongo_edit::ejson_to_document(&editor.text)?,
    };
    match &editor.row_key {
        Some(key) => mongo_edit::replace_command(&editor.collection, key, doc),
        None => Ok(mongo_edit::insert_command(&editor.collection, doc)),
    }
}

/// Tombol Save: nilai mode Safety lalu jalankan, konfirmasi, atau tolak.
fn request_save(t: &mut Tabular) {
    let Some(editor) = t.mongo_doc_editor.as_ref() else {
        return;
    };
    let connection_id = editor.connection_id;
    let cmd = match save_command(editor) {
        Ok(cmd) => cmd,
        Err(e) => {
            if let Some(editor) = t.mongo_doc_editor.as_mut() {
                editor.error = Some(e);
            }
            return;
        }
    };
    match assess(t, connection_id, &cmd) {
        Verdict::Allow => run_write(t, cmd, true),
        Verdict::Confirm { title, reason } => {
            if let Some(editor) = t.mongo_doc_editor.as_mut() {
                editor.confirm = Some((title, reason, cmd));
            }
        }
        Verdict::Block { reason } => {
            if let Some(editor) = t.mongo_doc_editor.as_mut() {
                editor.error = Some(reason);
            }
        }
    }
}

/// Jalankan perintah tulis di latar; `from_editor` = tutup editor bila berhasil.
fn run_write(t: &mut Tabular, cmd: MongoCommand, from_editor: bool) {
    let (tab_id, connection_id, database, editor_id) = if from_editor {
        let Some(editor) = t.mongo_doc_editor.as_mut() else {
            return;
        };
        editor.saving = true;
        editor.error = None;
        (
            editor.tab_id,
            editor.connection_id,
            editor.database.clone(),
            Some(editor.id),
        )
    } else {
        let Some(pending) = t.mongo_doc_delete.take() else {
            return;
        };
        (
            pending.target.tab_id,
            pending.target.connection_id,
            pending.target.database,
            None,
        )
    };
    let source = t.pool_source(connection_id);
    t.spawn_then(
        async move {
            let client = mongo_client(source).await?;
            mongo_source::run_command(&client, &database, &cmd, 1, &AtomicBool::new(false)).await
        },
        move |t, result| match result {
            Ok(out) => {
                let summary = out
                    .table
                    .rows
                    .first()
                    .and_then(|r| r.first())
                    .cloned()
                    .unwrap_or_else(|| "Saved".to_string());
                t.toasts.success(summary);
                if let Some(id) = editor_id {
                    close_editor(t, id);
                }
                if let Some(query) = rerun_text(t, tab_id) {
                    crate::editor::execute_query_with_safety(t, query);
                }
            }
            Err(e) => match editor_id.and_then(|id| own_editor(t, id)) {
                Some(editor) => {
                    editor.saving = false;
                    editor.error = Some(e);
                }
                None => t.toasts.error(e),
            },
        },
    );
}

/// Editor yang terbuka bila identitasnya `editor_id`.
fn own_editor(t: &mut Tabular, editor_id: u64) -> Option<&mut MongoDocEditor> {
    t.mongo_doc_editor.as_mut().filter(|e| e.id == editor_id)
}

/// Tutup editor `editor_id` setelah simpan berhasil (bukan editor lain).
fn close_editor(t: &mut Tabular, editor_id: u64) {
    if own_editor(t, editor_id).is_some() {
        t.mongo_doc_editor = None;
    }
}

/// Teks yang dijalankan ulang setelah simpan: find yang menghasilkan grid
/// tab asal, hanya bila tab itu masih aktif.
fn rerun_text(t: &Tabular, tab_id: usize) -> Option<String> {
    let tab = t.query_tabs.get(t.active_tab_index)?;
    if tab.id != tab_id {
        return None;
    }
    tab.mongo_find.as_ref().map(|f| f.find_text.clone())
}

/// Gambar jendela editor dan dialog konfirmasi. Dipanggil setiap frame.
pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    render_delete_dialog(t, ctx);
    render_confirm(t, ctx);
    let Some(editor) = t.mongo_doc_editor.as_mut() else {
        return;
    };
    let title = if editor.row_key.is_some() {
        "Edit Document"
    } else {
        "New Document"
    };
    let mut open = true;
    let mut save = false;
    let win_title = title.to_string();
    egui::Window::new(win_title.as_str())
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("mongo_doc_editor"))
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .default_height(520.0)
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                win_title.as_str(),
                &mut header_close,
            );
            if header_close {
                open = false;
            }

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("{}.{}", editor.database, editor.collection))
                        .size(tokens::TEXT_SMALL)
                        .weak(),
                );
                if let Some(key) = &editor.row_key {
                    ui.label(
                        egui::RichText::new(format!("_id {}", shown_id(key)))
                            .size(tokens::TEXT_SMALL)
                            .weak(),
                    );
                }
            });
            ui.horizontal(|ui| {
                let mut mode = editor.mode;
                ui.selectable_value(&mut mode, EjsonMode::Canonical, "Canonical");
                ui.selectable_value(&mut mode, EjsonMode::Relaxed, "Relaxed");
                if mode != editor.mode {
                    switch_mode(editor, mode);
                }
            });
            if editor.mode == EjsonMode::Relaxed {
                ui.label(
                    egui::RichText::new(
                        "Edits made in Relaxed save small NumberLong values as Int32. Use Canonical to keep every type.",
                    )
                    .size(tokens::TEXT_SMALL)
                    .weak(),
                );
            }
            ui.add_space(tokens::SPACE_XS);
            if editor.loading {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label("Loading document…");
                });
            } else {
                let changed = egui::ScrollArea::vertical()
                    .max_height((ui.available_height() - 64.0).max(120.0))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut editor.text)
                                .code_editor()
                                .desired_rows(18)
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    })
                    .inner;
                if changed {
                    editor.error = mongo_edit::ejson_to_document(&editor.text).err();
                }
            }
            if let Some(e) = &editor.error {
                ui.colored_label(
                    style::tone_color(ui.ctx(), Tone::Danger),
                    format!("{} {e}", i::ICON_ERROR.codepoint),
                );
            }
            ui.add_space(tokens::SPACE_SM);
            ui.horizontal(|ui| {
                let ready = !editor.loading && !editor.saving && editor.error.is_none();
                let label = if editor.saving {
                    "Saving…".to_string()
                } else {
                    format!("{} Save", i::ICON_SAVE.codepoint)
                };
                if ui
                    .add_enabled(ready, style::btn_primary_ctx(ui.ctx(), label))
                    .clicked()
                {
                    save = true;
                }
                if editor.saving {
                    ui.add(egui::Spinner::new());
                }
            });
        });
    if !open {
        t.mongo_doc_editor = None;
    } else if save {
        request_save(t);
    }
}

fn render_confirm(t: &mut Tabular, ctx: &egui::Context) {
    let Some((title, reason)) = t
        .mongo_doc_editor
        .as_ref()
        .and_then(|e| e.confirm.as_ref())
        .map(|(title, reason, _)| (title.clone(), reason.clone()))
    else {
        return;
    };
    let choice = style::confirm_dialog_with(
        ctx,
        "mongo_doc_confirm",
        &ConfirmSpec {
            title: &title,
            body: &reason,
            action_label: "Save",
            tone: ConfirmTone::Neutral,
            irreversible: false,
        },
    );
    match choice {
        ConfirmChoice::Pending => {}
        ConfirmChoice::Cancelled => {
            if let Some(editor) = t.mongo_doc_editor.as_mut() {
                editor.confirm = None;
            }
        }
        ConfirmChoice::Confirmed => {
            let cmd = t
                .mongo_doc_editor
                .as_mut()
                .and_then(|e| e.confirm.take())
                .map(|(_, _, cmd)| cmd);
            if let Some(cmd) = cmd {
                run_write(t, cmd, true);
            }
        }
    }
}

fn render_delete_dialog(t: &mut Tabular, ctx: &egui::Context) {
    let Some(pending) = t.mongo_doc_delete.as_ref() else {
        return;
    };
    let body = pending.body.clone();
    match style::confirm_dialog(ctx, "mongo_doc_delete", "Delete document?", &body, "Delete") {
        ConfirmChoice::Pending => {}
        ConfirmChoice::Cancelled => t.mongo_doc_delete = None,
        ConfirmChoice::Confirmed => {
            let Some(pending) = t.mongo_doc_delete.as_ref() else {
                return;
            };
            match mongo_edit::delete_command(&pending.target.collection, &pending.row_key) {
                Ok(cmd) => run_write(t, cmd, false),
                Err(e) => {
                    t.mongo_doc_delete = None;
                    t.toasts.error(e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_transfer::mongo_source::MongoFindSource;
    use crate::models::structs::ConnectionConfig;
    use mongodb::bson::{Bson, doc};

    const FIND: &str = r#"{"collection":"orders","filter":{}}"#;

    fn key(id: impl Into<Bson>) -> String {
        mongo_source::id_key(&doc! {"_id": id.into()}).unwrap()
    }

    /// Tab MongoDB dengan hasil find `orders` berkunci `ids`.
    fn mongo_tab(t: &mut Tabular, ids: &[&str]) {
        t.connections.push(ConnectionConfig {
            id: Some(501),
            name: "m".into(),
            connection_type: DatabaseType::MongoDB,
            database: "shop".into(),
            ..Default::default()
        });
        crate::editor::create_new_tab_with_connection_and_database(
            t,
            "Collection: shop.orders".into(),
            FIND.to_string(),
            Some(501),
            None,
        );
        let tab = &mut t.query_tabs[t.active_tab_index];
        tab.last_executed_sql = FIND.into();
        tab.mongo_find = Some(MongoFindSource {
            database: "shop".into(),
            collection: "orders".into(),
            find_text: FIND.into(),
            keys: ids.iter().map(|id| key(*id)).collect(),
        });
    }

    #[test]
    fn target_comes_from_the_find_result() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, &["x"]);
        // Teks terakhir di tab tidak dipakai: koleksi ikut hasil find.
        t.query_tabs[t.active_tab_index].last_executed_sql = r#"{"collection":"customers"}"#.into();
        let target = mongo_tab_target(&t).unwrap();
        assert_eq!(target.database, "shop");
        assert_eq!(target.collection, "orders");
        t.query_tabs[t.active_tab_index].mongo_find = None;
        assert!(mongo_tab_target(&t).unwrap_err().contains("find result"));
        assert!(!menu_available(&t));
    }

    #[test]
    fn sorted_grid_after_tab_switch_targets_the_shown_row() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, &["x", "y"]);
        t.current_table_headers = vec!["_id".into(), "n".into()];
        // Grid diurutkan terbalik, lalu status sort global di-reset oleh query
        // di tab lain: baris 0 tetap "y".
        t.current_table_data = vec![vec!["y".into(), "2".into()], vec!["x".into(), "1".into()]];
        t.sort_column = None;
        assert_eq!(row_key_at(&t, 0), Some(key("y")));
        assert_eq!(row_key_at(&t, 1), Some(key("x")));
        assert!(menu_available(&t));
    }

    #[test]
    fn failed_find_clears_stale_keys() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, &["x"]);
        // Find gagal di koleksi lain; pesan tanpa tab_id jatuh ke tab aktif.
        let failed = crate::window_egui::query_jobs::failed_query_message(
            9,
            501,
            r#"{"collection":"customers","filter":{"$bad":1}}"#,
            "unknown operator: $bad".into(),
        );
        t.handle_query_result_message(failed);
        assert_eq!(t.query_tabs[t.active_tab_index].mongo_find, None);
        assert!(!menu_available(&t));
    }

    #[test]
    fn save_reruns_the_find_not_the_last_command() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, &["x"]);
        let tab_id = t.query_tabs[t.active_tab_index].id;
        t.query_tabs[t.active_tab_index].last_executed_sql =
            r#"{"op":"deleteMany","collection":"orders","filter":{"a":1}}"#.into();
        assert_eq!(rerun_text(&t, tab_id), Some(FIND.to_string()));
        assert_eq!(rerun_text(&t, tab_id + 1000), None);
    }

    #[test]
    fn mode_round_trip_keeps_number_long() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, &["x"]);
        let target = mongo_tab_target(&t).unwrap();
        let mut editor = new_editor(&target, Some(key("x")), String::new());
        editor.loading = true;
        let id = editor.id;
        t.mongo_doc_editor = Some(editor);
        apply_loaded(&mut t, id, false, Ok(doc! {"_id": "x", "n": 5_i64}));
        let editor = t.mongo_doc_editor.as_mut().unwrap();
        switch_mode(editor, EjsonMode::Relaxed);
        // Belum diubah di Relaxed: simpan tetap memakai dokumen asli.
        let MongoCommand::Replace { replacement, .. } = save_command(editor).unwrap() else {
            panic!("replace");
        };
        assert_eq!(replacement.get("n"), Some(&Bson::Int64(5)));
        switch_mode(editor, EjsonMode::Canonical);
        assert!(editor.text.contains("$numberLong"), "{}", editor.text);
        let MongoCommand::Replace { replacement, .. } = save_command(editor).unwrap() else {
            panic!("replace");
        };
        assert_eq!(replacement.get("n"), Some(&Bson::Int64(5)));
    }

    #[test]
    fn late_load_and_save_results_only_touch_their_own_editor() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, &["x", "y"]);
        let target = mongo_tab_target(&t).unwrap();
        let mut first = new_editor(&target, Some(key("x")), String::new());
        first.loading = true;
        let first_id = first.id;
        let mut second = new_editor(&target, Some(key("y")), String::new());
        second.loading = true;
        let second_id = second.id;
        drop(first);
        t.mongo_doc_editor = Some(second);
        // Dokumen "x" selesai dimuat setelah user membuka "y".
        apply_loaded(&mut t, first_id, false, Ok(doc! {"_id": "x"}));
        let editor = t.mongo_doc_editor.as_ref().unwrap();
        assert!(editor.loading, "x must not fill the editor of y");
        assert!(editor.text.is_empty());
        // Simpan editor lama yang selesai belakangan tidak menutup editor baru.
        close_editor(&mut t, first_id);
        assert_eq!(t.mongo_doc_editor.as_ref().map(|e| e.id), Some(second_id));
        close_editor(&mut t, second_id);
        assert!(t.mongo_doc_editor.is_none());
    }

    #[test]
    fn read_only_blocks_save_before_running() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, &["x"]);
        t.platform_ui
            .connection_safety
            .insert(501, crate::connection_safety::SafetyMode::ReadOnly);
        let target = mongo_tab_target(&t).unwrap();
        let mut editor = new_editor(&target, None, "{\"a\": 1}".into());
        editor.mode = EjsonMode::Relaxed;
        t.mongo_doc_editor = Some(editor);
        request_save(&mut t);
        let editor = t.mongo_doc_editor.as_ref().unwrap();
        assert!(!editor.saving, "a blocked write must not start");
        assert!(
            editor
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("read-only")
        );
    }
}
