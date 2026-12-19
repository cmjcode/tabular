//! Preview key Redis diambil di latar (klik key di sidebar dan di Redis
//! browser). Hasil diterapkan ke tab asal lewat id tab, tidak pernah ke tab
//! yang kebetulan aktif.

use super::Tabular;
use crate::models::structs::RedisBrowserPreview;

impl Tabular {
    /// Pilih `key_name` di Redis browser tab `tab_id` dan ambil preview-nya.
    pub(crate) fn start_redis_browser_preview(
        &mut self,
        tab_id: usize,
        connection_id: i64,
        database_name: String,
        key_name: String,
        key_type: String,
    ) {
        if let Some(cached) = crate::cache_data::get_redis_browser_preview_from_cache(
            self,
            connection_id,
            &database_name,
            &key_name,
        ) {
            // Cache langsung tampil, lalu preview segar (dengan halaman nilai
            // yang tidak di-cache) tetap diambil di latar.
            mark_selected(self, tab_id, &key_name, false);
            apply_redis_preview(self, tab_id, &key_name, &key_type, Ok(cached));
        }
        let Some(connection) = self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .cloned()
        else {
            mark_selected(self, tab_id, &key_name, false);
            apply_redis_preview(
                self,
                tab_id,
                &key_name,
                &key_type,
                Err(format!("Redis connection {} not found", connection_id)),
            );
            return;
        };
        mark_selected(self, tab_id, &key_name, true);
        let key = key_name.clone();
        let fallback_type = key_type.clone();
        self.spawn_then(
            crate::driver_redis::redis_browser_preview_async(
                connection,
                database_name,
                key_name,
                key_type,
            ),
            move |t, result| {
                if let Ok(preview) = &result {
                    crate::cache_data::save_redis_browser_preview_to_cache(
                        t,
                        connection_id,
                        preview,
                    );
                }
                apply_redis_preview(t, tab_id, &key, &fallback_type, result);
            },
        );
    }

    /// Buka tab berisi nilai key Redis (JSON). Tab langsung dibuat dengan
    /// teks "Loading", lalu isinya diganti saat hasil datang.
    pub(crate) fn open_redis_key_tab(
        &mut self,
        title: String,
        connection_id: i64,
        database_name: Option<String>,
        keyspace: String,
        key_name: String,
        key_type: String,
    ) {
        let tab_id = crate::editor::create_new_tab_with_connection_and_database(
            self,
            title,
            format!("// Loading key {key_name}…"),
            Some(connection_id),
            database_name,
        );
        let Some(connection) = self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .cloned()
        else {
            let text = redis_error_json(
                &key_name,
                &key_type,
                &keyspace,
                &format!("Redis connection {} not found", connection_id),
            );
            set_tab_text(self, tab_id, text);
            return;
        };
        let (k, kt, ks) = (key_name.clone(), key_type.clone(), keyspace.clone());
        self.spawn_then(
            crate::driver_redis::redis_key_pretty_json_async(
                connection, keyspace, key_name, key_type,
            ),
            move |t, result| {
                let text = match result {
                    Ok(json) => json,
                    Err(error) => redis_error_json(&k, &kt, &ks, &error),
                };
                set_tab_text(t, tab_id, text);
            },
        );
    }
}

fn redis_error_json(key: &str, key_type: &str, database: &str, error: &str) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "key": key,
        "type": key_type,
        "database": database,
        "error": error,
    }))
    .unwrap_or_else(|_| "{\n  \"error\": \"Failed to build Redis preview\"\n}".to_string())
}

/// Ganti isi tab `tab_id` (dan teks editor bila tab itu aktif).
fn set_tab_text(t: &mut Tabular, tab_id: usize, text: String) {
    let Some(index) = t.query_tabs.iter().position(|tab| tab.id == tab_id) else {
        return;
    };
    if index == t.active_tab_index {
        t.editor.set_text(text.clone());
    }
    if let Some(tab) = t.query_tabs.get_mut(index) {
        tab.content = text;
        tab.is_modified = false;
    }
}

fn mark_selected(t: &mut Tabular, tab_id: usize, key_name: &str, loading: bool) {
    if let Some(state) = t
        .query_tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .and_then(|tab| tab.redis_browser_state.as_mut())
    {
        state.selected_key = Some(key_name.to_string());
        state.preview_loading = loading;
    }
}

/// Terapkan hasil preview ke Redis browser tab `tab_id`, hanya bila key yang
/// dipilih di tab itu masih `key_name`.
pub(crate) fn apply_redis_preview(
    t: &mut Tabular,
    tab_id: usize,
    key_name: &str,
    fallback_type: &str,
    result: Result<RedisBrowserPreview, String>,
) {
    let Some(state) = t
        .query_tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .and_then(|tab| tab.redis_browser_state.as_mut())
    else {
        return;
    };
    if state.selected_key.as_deref() != Some(key_name) {
        return;
    }
    state.preview_loading = false;
    match result {
        Ok(preview) => {
            state.selected_key_type = Some(preview.key_type.clone());
            // Isian edit milik key sebelumnya tidak dibawa ke key lain.
            let same_key = state
                .preview
                .as_ref()
                .is_some_and(|p| p.key_name == preview.key_name);
            if !same_key || preview.page.is_some() {
                state.edit_buffer = None;
                state.row_edit = None;
                state.rename_input = None;
            }
            if !same_key {
                state.new_row.clear();
                state.ttl_input.clear();
            }
            // Cache tanpa halaman tidak menimpa preview segar yang sudah ada.
            let keep_page = same_key
                && preview.page.is_none()
                && state.preview.as_ref().is_some_and(|p| p.page.is_some());
            if !keep_page {
                state.preview = Some(preview);
            }
            state.last_error = None;
        }
        Err(error) => {
            state.selected_key_type = Some(fallback_type.to_string());
            state.last_error = Some(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::RedisBrowserState;

    fn preview(key: &str) -> RedisBrowserPreview {
        RedisBrowserPreview {
            key_name: key.into(),
            key_type: "string".into(),
            ..Default::default()
        }
    }

    #[test]
    fn redis_preview_lands_in_origin_tab_only() {
        let mut t = Tabular::new();
        let origin = crate::editor::create_new_tab(&mut t, "Redis A".into(), String::new());
        let other = crate::editor::create_new_tab(&mut t, "Redis B".into(), String::new());
        for tab in t.query_tabs.iter_mut() {
            tab.redis_browser_state = Some(RedisBrowserState {
                selected_key: Some("k1".into()),
                preview_loading: true,
                ..Default::default()
            });
        }
        // Tab aktif = `other`; hasil untuk `origin` tidak boleh mendarat di sana.
        apply_redis_preview(&mut t, origin, "k1", "string", Ok(preview("k1")));
        let state_of = |t: &Tabular, id: usize| {
            t.query_tabs
                .iter()
                .find(|tab| tab.id == id)
                .and_then(|tab| tab.redis_browser_state.clone())
                .unwrap()
        };
        assert!(state_of(&t, origin).preview.is_some());
        assert!(!state_of(&t, origin).preview_loading);
        assert!(state_of(&t, other).preview.is_none());

        // User sudah pindah ke key lain: hasil lama dibuang.
        if let Some(tab) = t.query_tabs.iter_mut().find(|tab| tab.id == other) {
            tab.redis_browser_state.as_mut().unwrap().selected_key = Some("k2".into());
        }
        apply_redis_preview(&mut t, other, "k1", "string", Ok(preview("k1")));
        assert!(state_of(&t, other).preview.is_none());
    }
}
