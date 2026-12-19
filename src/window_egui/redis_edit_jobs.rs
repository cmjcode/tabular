//! Perubahan key Redis dari browser dan "Load more" halaman nilai. Semua
//! panggilan Redis berjalan di latar (`spawn_then`); hasil diterapkan ke tab
//! asal lewat id tab.
//!
//! Alur perubahan: nilai Safety mode di thread UI (murni, tanpa I/O) →
//! Block = pesan error; Confirm atau perubahan destruktif = dialog
//! `style::confirm_dialog` → `apply_redis_edit` di latar (yang menilai ulang
//! Safety mode sebelum membuka koneksi).

use super::Tabular;
use crate::connection_safety::{SafetyMode, Verdict, assess};
use crate::models::enums::DatabaseType;
use crate::models::structs::RedisBrowserState;
use crate::redis_ops::{EditOutcome, NEEDS_CONFIRMATION, RedisEdit, render_command};

/// Hasil penilaian sekumpulan perubahan sebelum dikirim.
#[derive(Debug, PartialEq)]
pub(crate) enum EditGate {
    Run,
    Confirm(String),
    Blocked(String),
}

/// Nilai semua perubahan: satu Block menolak semuanya; Confirm atau
/// perubahan destruktif meminta konfirmasi (alasan pertama yang ditemukan).
pub(crate) fn gate_edits(edits: &[RedisEdit], mode: SafetyMode) -> EditGate {
    let mut confirm = None;
    for edit in edits {
        let text = render_command(&edit.argv());
        match assess(&DatabaseType::Redis, &text, mode) {
            Verdict::Block { reason } => return EditGate::Blocked(reason),
            Verdict::Confirm { reason, .. } => {
                confirm.get_or_insert(format!("{reason}\n\n{text}"));
            }
            Verdict::Allow if edit.is_destructive() => {
                confirm.get_or_insert(match edit {
                    RedisEdit::Delete { key } => {
                        format!("Delete key \"{key}\" and its whole value?")
                    }
                    _ => format!("This removes data:\n\n{text}"),
                });
            }
            Verdict::Allow => {}
        }
    }
    confirm.map_or(EditGate::Run, EditGate::Confirm)
}

fn browser_state(t: &mut Tabular, tab_id: usize) -> Option<&mut RedisBrowserState> {
    t.query_tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .and_then(|tab| tab.redis_browser_state.as_mut())
}

impl Tabular {
    /// Terapkan perubahan dari Redis browser tab `tab_id`. `confirmed` =
    /// user sudah menyetujui dialog konfirmasi.
    pub(crate) fn start_redis_edit(
        &mut self,
        tab_id: usize,
        connection_id: i64,
        edits: Vec<RedisEdit>,
        confirmed: bool,
    ) {
        if edits.is_empty() {
            return;
        }
        let mode = self.connection_safety_mode(connection_id);
        let connection = self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .cloned();
        let Some(state) = browser_state(self, tab_id) else {
            return;
        };
        if !confirmed {
            match gate_edits(&edits, mode) {
                EditGate::Blocked(reason) => {
                    state.last_error = Some(reason);
                    return;
                }
                EditGate::Confirm(reason) => {
                    state.pending_confirm = Some(edits);
                    state.pending_confirm_reason = Some(reason);
                    return;
                }
                EditGate::Run => {}
            }
        }
        let Some(connection) = connection else {
            state.last_error = Some(format!("Redis connection {connection_id} not found"));
            return;
        };
        let keyspace = state.keyspace_label.clone();
        let selected = state.selected_key.clone();
        state.edit_in_flight = true;
        state.last_error = None;
        let batch = edits.clone();
        self.spawn_then(
            async move {
                // Berurutan; berhenti pada hasil pertama yang bukan `Done`.
                for edit in &batch {
                    match crate::driver_redis::apply_redis_edit(
                        &connection,
                        &keyspace,
                        edit,
                        mode,
                        confirmed,
                    )
                    .await
                    {
                        Ok(EditOutcome::Done) => {}
                        other => return (edit.clone(), other),
                    }
                }
                let last = batch
                    .last()
                    .cloned()
                    .unwrap_or(RedisEdit::Persist { key: String::new() });
                (last, Ok(EditOutcome::Done))
            },
            move |t, (edit, result)| {
                t.finish_redis_edit(tab_id, connection_id, selected, edits, edit, result);
            },
        );
    }

    fn finish_redis_edit(
        &mut self,
        tab_id: usize,
        connection_id: i64,
        selected: Option<String>,
        edits: Vec<RedisEdit>,
        edit: RedisEdit,
        result: Result<EditOutcome, String>,
    ) {
        let Some(state) = browser_state(self, tab_id) else {
            return;
        };
        state.edit_in_flight = false;
        let keyspace = state.keyspace_label.clone();
        let key_type = state.selected_key_type.clone().unwrap_or_default();
        let mut reload_key = None;
        match result {
            Ok(EditOutcome::Done) => {
                state.status_text = "Saved".to_string();
                match &edit {
                    RedisEdit::Delete { key } => {
                        state.keys.retain(|k| &k.key_name != key);
                        state.selected_key = None;
                        state.selected_key_type = None;
                        state.preview = None;
                        state.status_text = format!("Deleted {key}");
                    }
                    RedisEdit::Rename { key, new_key } => {
                        for entry in state.keys.iter_mut().filter(|k| &k.key_name == key) {
                            entry.key_name = new_key.clone();
                        }
                        state.selected_key = Some(new_key.clone());
                        state.status_text = format!("Renamed {key} to {new_key}");
                        reload_key = Some(new_key.clone());
                    }
                    other => {
                        if let RedisEdit::Expire { seconds, .. } = other {
                            state.ttl_input.clear();
                            state.status_text = format!("TTL set to {seconds}s");
                        }
                        reload_key = selected;
                    }
                }
            }
            Ok(EditOutcome::RenameTargetExists) => {
                let new_key = match &edit {
                    RedisEdit::Rename { new_key, .. } => new_key.clone(),
                    _ => String::new(),
                };
                // Pilihan tetap di key lama.
                state.last_error =
                    Some(format!("Key {new_key} already exists; nothing was renamed"));
            }
            Ok(EditOutcome::KeyMissing) => {
                state.last_error = Some(format!("Key {} no longer exists", edit.key()));
            }
            Err(error) if error == NEEDS_CONFIRMATION => {
                state.pending_confirm = Some(edits);
                state.pending_confirm_reason = None;
            }
            Err(error) => {
                state.last_error = Some(error);
            }
        }
        if let Some(key) = reload_key {
            self.start_redis_browser_preview(tab_id, connection_id, keyspace, key, key_type);
        }
    }

    /// Muat halaman nilai berikutnya untuk key yang sedang dipreview.
    pub(crate) fn start_redis_load_more(&mut self, tab_id: usize, connection_id: i64, key: String) {
        let connection = self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .cloned();
        let Some(state) = browser_state(self, tab_id) else {
            return;
        };
        let Some(preview) = state.preview.as_ref().filter(|p| p.key_name == key) else {
            return;
        };
        let Some(cursor) = preview.page.as_ref().and_then(|p| p.cursor.clone()) else {
            return;
        };
        let Some(connection) = connection else {
            state.last_error = Some(format!("Redis connection {connection_id} not found"));
            return;
        };
        let (keyspace, key_type) = (preview.database_name.clone(), preview.key_type.clone());
        state.page_loading = true;
        let k = key.clone();
        self.spawn_then(
            async move {
                crate::driver_redis::redis_key_page_async(
                    &connection,
                    &keyspace,
                    &k,
                    &key_type,
                    Some(cursor),
                )
                .await
            },
            move |t, result| {
                let Some(state) = browser_state(t, tab_id) else {
                    return;
                };
                state.page_loading = false;
                match result {
                    Ok(next) => {
                        if let Some(page) = state
                            .preview
                            .as_mut()
                            .filter(|p| p.key_name == key)
                            .and_then(|p| p.page.as_mut())
                        {
                            page.append(next);
                        }
                    }
                    Err(error) => state.last_error = Some(error),
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_blocks_read_only_and_confirms_destructive() {
        let set = RedisEdit::SetString {
            key: "k".into(),
            value: "v".into(),
            keep_ttl: true,
        };
        let delete = RedisEdit::Delete { key: "k".into() };
        assert!(matches!(
            gate_edits(std::slice::from_ref(&set), SafetyMode::ReadOnly),
            EditGate::Blocked(_)
        ));
        assert_eq!(
            gate_edits(std::slice::from_ref(&set), SafetyMode::Standard),
            EditGate::Run
        );
        assert!(matches!(
            gate_edits(std::slice::from_ref(&set), SafetyMode::ConfirmWrites),
            EditGate::Confirm(_)
        ));
        assert!(matches!(
            gate_edits(&[delete], SafetyMode::Standard),
            EditGate::Confirm(_)
        ));
    }
}
