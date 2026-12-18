//! Editor dokumen MongoDB: Edit/Duplicate/Delete dari menu sel grid hasil
//! find, Insert dari menu latar grid. Dokumen dimuat utuh berdasarkan `_id`
//! (bukan dari teks grid yang diratakan), setiap tulisan dinilai
//! `connection_safety::assess`, lalu query tab dijalankan ulang.

use std::sync::atomic::AtomicBool;

use eframe::egui;

use super::Tabular;
use super::style::{self, ConfirmChoice, ConfirmSpec, ConfirmTone, Tone, tokens};
use crate::connection_safety::Verdict;
use crate::data_transfer::mongo_edit::{self, EjsonMode};
use crate::data_transfer::mongo_source::{self, MongoCommand};
use crate::models::enums::{DatabasePool, DatabaseType};
use egui_icons::icons as i;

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

pub(crate) struct MongoDocEditor {
    pub tab_id: usize,
    pub connection_id: i64,
    pub database: String,
    pub collection: String,
    /// `_id` dokumen yang diedit; `None` = dokumen baru (insert/duplicate).
    pub row_key: Option<String>,
    pub text: String,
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
    let database = tab
        .database_name
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or(conn.database.trim())
        .to_string();
    if database.is_empty() {
        return Err("Select a database for this MongoDB tab".to_string());
    }
    let source = if tab.last_executed_sql.trim().is_empty() {
        tab.content.as_str()
    } else {
        tab.last_executed_sql.as_str()
    };
    let collection = match mongo_source::parse_mongo_command(source) {
        Ok(cmd @ MongoCommand::Find { .. }) => cmd.collection().to_string(),
        Ok(_) => {
            return Err(
                "Documents can only be edited from a find result, not an aggregate or command"
                    .to_string(),
            );
        }
        Err(e) => return Err(e),
    };
    Ok(MongoTabTarget {
        tab_id: tab.id,
        connection_id,
        database,
        collection,
    })
}

/// `_id` baris `row` (indeks halaman grid) tab aktif.
pub(crate) fn row_key_at(t: &Tabular, row: usize) -> Option<String> {
    let keys = t
        .query_tabs
        .get(t.active_tab_index)?
        .mongo_row_keys
        .as_ref()?;
    let id_col = t.current_table_headers.iter().position(|h| h == "_id");
    let id_text = id_col
        .and_then(|c| t.current_table_data.get(row)?.get(c))
        .map(String::as_str)
        .filter(|v| !crate::data_table::grid_model::is_null_cell(v));
    let hint = t.current_page.saturating_mul(t.page_size) + row;
    mongo_edit::row_key_for(keys, id_text, hint, t.sort_column.is_some())
}

/// Bisakah menu dokumen ditampilkan untuk tab aktif?
pub(crate) fn menu_available(t: &Tabular) -> bool {
    t.query_tabs
        .get(t.active_tab_index)
        .is_some_and(|tab| tab.mongo_row_keys.is_some())
        && mongo_tab_target(t).is_ok()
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
    t.mongo_doc_editor = Some(editor);
    let source = t.pool_source(target.connection_id);
    let (database, collection) = (target.database.clone(), target.collection.clone());
    let key = row_key.clone();
    t.spawn_then(
        async move {
            let client = mongo_client(source).await?;
            mongo_edit::find_by_id(&client, &database, &collection, &key).await
        },
        move |t, result| {
            let Some(editor) = t.mongo_doc_editor.as_mut() else {
                return;
            };
            if editor.tab_id != target.tab_id || !editor.loading {
                return;
            }
            editor.loading = false;
            match result {
                Ok(mut doc) => {
                    if duplicate {
                        doc.remove("_id");
                    }
                    editor.text = mongo_edit::document_to_ejson(&doc, editor.mode);
                }
                Err(e) => editor.error = Some(e),
            }
        },
    );
}

fn new_editor(target: &MongoTabTarget, row_key: Option<String>, text: String) -> MongoDocEditor {
    MongoDocEditor {
        tab_id: target.tab_id,
        connection_id: target.connection_id,
        database: target.database.clone(),
        collection: target.collection.clone(),
        row_key,
        text,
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

/// Perintah simpan dari teks editor.
fn save_command(editor: &MongoDocEditor) -> Result<MongoCommand, String> {
    let doc = mongo_edit::ejson_to_document(&editor.text)?;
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
    let (tab_id, connection_id, database) = if from_editor {
        let Some(editor) = t.mongo_doc_editor.as_mut() else {
            return;
        };
        editor.saving = true;
        editor.error = None;
        (editor.tab_id, editor.connection_id, editor.database.clone())
    } else {
        let Some(pending) = t.mongo_doc_delete.take() else {
            return;
        };
        (
            pending.target.tab_id,
            pending.target.connection_id,
            pending.target.database,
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
                if from_editor {
                    t.mongo_doc_editor = None;
                }
                rerun_tab(t, tab_id);
            }
            Err(e) => {
                if from_editor && let Some(editor) = t.mongo_doc_editor.as_mut() {
                    editor.saving = false;
                    editor.error = Some(e);
                } else {
                    t.toasts.error(e);
                }
            }
        },
    );
}

/// Jalankan ulang query tab asal bila tab itu masih aktif.
fn rerun_tab(t: &mut Tabular, tab_id: usize) {
    let Some(tab) = t.query_tabs.get(t.active_tab_index) else {
        return;
    };
    if tab.id != tab_id || tab.last_executed_sql.trim().is_empty() {
        return;
    }
    let query = tab.last_executed_sql.clone();
    crate::editor::execute_query_with_safety(t, query);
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
    egui::Window::new(title)
        .id(egui::Id::new("mongo_doc_editor"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .default_height(520.0)
        .show(ctx, |ui| {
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
                let before = editor.mode;
                ui.selectable_value(&mut editor.mode, EjsonMode::Canonical, "Canonical");
                ui.selectable_value(&mut editor.mode, EjsonMode::Relaxed, "Relaxed");
                if editor.mode != before
                    && let Ok(doc) = mongo_edit::ejson_to_document(&editor.text)
                {
                    editor.text = mongo_edit::document_to_ejson(&doc, editor.mode);
                }
            });
            if editor.mode == EjsonMode::Relaxed {
                ui.label(
                    egui::RichText::new(
                        "Relaxed saves small NumberLong values as Int32. Use Canonical to keep every type.",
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
    use crate::models::structs::ConnectionConfig;

    fn mongo_tab(t: &mut Tabular, sql: &str) {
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
            sql.to_string(),
            Some(501),
            None,
        );
    }

    #[test]
    fn target_needs_a_find_result() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, r#"{"collection":"orders","filter":{}}"#);
        let target = mongo_tab_target(&t).unwrap();
        assert_eq!(target.database, "shop");
        assert_eq!(target.collection, "orders");
        let tab = &mut t.query_tabs[t.active_tab_index];
        tab.last_executed_sql = r#"{"collection":"orders","pipeline":[]}"#.into();
        assert!(mongo_tab_target(&t).unwrap_err().contains("find result"));
    }

    #[test]
    fn row_key_follows_the_id_column() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, r#"{"collection":"orders"}"#);
        let keys: Vec<String> = ["x", "y"]
            .iter()
            .map(|id| mongo_source::id_key(&mongodb::bson::doc! {"_id": *id}).unwrap())
            .collect();
        t.query_tabs[t.active_tab_index].mongo_row_keys = Some(keys.clone());
        t.current_table_headers = vec!["_id".into(), "n".into()];
        // Grid diurutkan terbalik: baris 0 = "y".
        t.current_table_data = vec![vec!["y".into(), "2".into()], vec!["x".into(), "1".into()]];
        t.sort_column = Some(1);
        assert_eq!(row_key_at(&t, 0), Some(keys[1].clone()));
        assert_eq!(row_key_at(&t, 1), Some(keys[0].clone()));
        assert!(menu_available(&t));
    }

    #[test]
    fn read_only_blocks_save_before_running() {
        let mut t = Tabular::new();
        mongo_tab(&mut t, r#"{"collection":"orders"}"#);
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
