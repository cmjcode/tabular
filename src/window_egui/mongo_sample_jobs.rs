//! Sampel dokumen koleksi MongoDB diambil di latar saat koleksi dibuka dari
//! sidebar. Hasil diterapkan ke tab asal lewat id tab.

use super::Tabular;

type Sample = Option<(Vec<String>, Vec<Vec<String>>)>;

impl Tabular {
    /// Ambil sampel `limit` dokumen untuk tab `tab_id` yang baru dibuat.
    pub(crate) fn start_mongo_sample(
        &mut self,
        tab_id: usize,
        connection_id: i64,
        database_name: String,
        collection_name: String,
        title: String,
    ) {
        self.current_table_name = format!("Loading {collection_name}…");
        let source = self.pool_source(connection_id);
        crate::gui_glue::connection::ensure_background_pool_creation(self, connection_id);
        let collection = collection_name.clone();
        self.spawn_then(
            async move {
                let pool = match source {
                    Some(source) => source.pool().await.ok(),
                    None => None,
                };
                crate::driver_mongodb::sample_collection_documents_with_pool(
                    pool,
                    database_name,
                    collection_name,
                    100,
                )
                .await
            },
            move |t, sample| apply_mongo_sample(t, tab_id, &title, &collection, sample),
        );
    }
}

/// Terapkan sampel ke tab `tab_id`. Grid utama hanya diisi bila tab itu
/// masih aktif; tab yang sudah ditutup diabaikan.
pub(crate) fn apply_mongo_sample(
    t: &mut Tabular,
    tab_id: usize,
    title: &str,
    collection: &str,
    sample: Sample,
) {
    let Some(index) = t.query_tabs.iter().position(|tab| tab.id == tab_id) else {
        return;
    };
    let Some((headers, rows)) = sample else {
        if index == t.active_tab_index {
            t.current_table_name.clear();
        }
        t.toasts
            .error(format!("Could not load documents from '{collection}'"));
        return;
    };
    let is_active = index == t.active_tab_index;
    let page_size = t.page_size;
    if is_active {
        super::result_tabs::replace_live_view(t);
    }
    if let Some(tab) = t.query_tabs.get_mut(index) {
        // Sampel koleksi adalah live view tab ini (untuk tab latar, field
        // hasil tab-lah yang menjadi tampilannya).
        tab.result_shown = false;
        tab.live_stash = None;
        tab.live_pinned = false;
        tab.awaiting_first_result = false;
        tab.result_headers = headers.clone();
        tab.result_rows = rows.clone();
        tab.result_all_rows = rows.clone();
        tab.result_table_name = title.to_string();
        tab.current_page = 0;
        tab.page_size = page_size;
        tab.total_rows = rows.len();
    }
    if is_active {
        t.current_table_headers = headers;
        t.current_table_data = rows.clone();
        t.all_table_data = rows;
        t.current_table_name = title.to_string();
        t.total_rows = t.all_table_data.len();
        t.current_page = 0;
        let browse = t.is_table_browse_mode;
        if let Some(tab) = t.query_tabs.get_mut(index) {
            tab.is_table_browse_mode = browse;
        }
    }
}

/// Teks awal tab koleksi: perintah find yang sama dengan sampel, jadi Run
/// memberi tampilan yang sama (dengan kolom datar).
pub(crate) fn mongo_query_template(collection: &str) -> String {
    let name = serde_json::Value::String(collection.to_string());
    format!("{{\"collection\": {name}, \"filter\": {{}}, \"limit\": 100}}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses() {
        for name in ["orders", "weird \"name\""] {
            let text = mongo_query_template(name);
            let cmd = crate::data_transfer::mongo_source::parse_mongo_command(&text)
                .expect("template parses");
            assert_eq!(cmd.collection(), name);
            assert_eq!(cmd.op_name(), "find");
        }
    }

    fn sample() -> Sample {
        Some((vec!["_json".into()], vec![vec!["{\"a\":1}".into()]]))
    }

    #[test]
    fn mongo_sample_ignored_when_tab_closed() {
        let mut t = Tabular::new();
        t.current_table_data = vec![vec!["keep".into()]];
        apply_mongo_sample(&mut t, 987_654, "Collection: db.c", "c", sample());
        assert_eq!(t.current_table_data, vec![vec!["keep".to_string()]]);
        assert!(t.query_tabs.iter().all(|tab| tab.result_rows.is_empty()));
    }

    #[test]
    fn mongo_sample_fills_background_tab_without_touching_active_grid() {
        let mut t = Tabular::new();
        let target = crate::editor::create_new_tab(&mut t, "Collection".into(), String::new());
        crate::editor::create_new_tab(&mut t, "Other".into(), String::new());
        t.current_table_data = vec![vec!["keep".into()]];
        apply_mongo_sample(&mut t, target, "Collection: db.c", "c", sample());
        let tab = t.query_tabs.iter().find(|tab| tab.id == target).unwrap();
        assert_eq!(tab.result_rows.len(), 1);
        assert_eq!(t.current_table_data, vec![vec!["keep".to_string()]]);
    }
}
