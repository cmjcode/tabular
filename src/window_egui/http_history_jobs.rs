//! Job latar riwayat respons REST client: muat, tambah, dan hapus berkas
//! riwayat di luar thread UI; hasil diterapkan ke tab berdasarkan id tab.
//! Draft (request belum disimpan) menyimpan riwayatnya di memori saja.

use super::Tabular;
use crate::http_history::{self, HistoryEntry};
use crate::models::structs::HistoryAction;

/// Ke mana entri riwayat baru disimpan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HistoryRoute {
    /// Draft: hanya di memori, hilang saat tab ditutup.
    Memory,
    /// Request tersimpan: berkas `<data dir>/http_history/<id>.json`.
    Disk(String),
}

pub(crate) fn route_pending(saved_request_id: Option<&str>) -> HistoryRoute {
    match saved_request_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => HistoryRoute::Disk(id.to_string()),
        None => HistoryRoute::Memory,
    }
}

/// State HTTP tab dengan id `tab_id` (bila masih ada).
fn state_by_tab_id(
    t: &mut Tabular,
    tab_id: usize,
) -> Option<&mut crate::models::structs::HttpClientState> {
    t.query_tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .and_then(|tab| tab.http_client_state.as_mut())
}

/// Dipanggil di akhir `render_http_tab`: muat riwayat bila perlu, simpan
/// entri yang menunggu, dan jalankan aksi riwayat (hapus, bandingkan).
pub(crate) fn tick(t: &mut Tabular, idx: usize) {
    let Some(tab) = t.query_tabs.get_mut(idx) else {
        return;
    };
    let tab_id = tab.id;
    let Some(state) = tab.http_client_state.as_mut() else {
        return;
    };
    // Tab langkah suite tidak punya riwayat.
    if state.test_step.is_some() {
        state.history_pending = None;
        return;
    }
    let route = route_pending(state.saved_request_id.as_deref());
    let pending = state.history_pending.take();
    let action = state.history_action.take();
    let compare = match &action {
        Some(HistoryAction::Compare(a, b)) => Some(((**a).clone(), (**b).clone())),
        _ => None,
    };
    let clear = matches!(action, Some(HistoryAction::Clear));

    match route {
        HistoryRoute::Memory => {
            let list = state.history.get_or_insert_with(Vec::new);
            if let Some(e) = pending {
                http_history::push_capped(list, e);
            }
            if clear {
                list.clear();
                state.viewing_history = None;
                state.history_checked.clear();
            }
        }
        HistoryRoute::Disk(request_id) => {
            if state.history.is_none() && !state.history_loading {
                state.history_loading = true;
                start_load(t, tab_id, request_id.clone());
            }
            if let Some(e) = pending {
                start_append(t, tab_id, request_id.clone(), e);
            }
            if clear {
                start_clear(t, tab_id, request_id);
            }
        }
    }
    if let Some((a, b)) = compare {
        super::http_diff_ui::open(t, a, b);
    }
}

fn start_load(t: &mut Tabular, tab_id: usize, request_id: String) {
    let key = format!("http_history_load:{tab_id}:{request_id}");
    let rid = request_id.clone();
    t.spawn_then_once(
        key,
        async move {
            tokio::task::spawn_blocking(move || {
                http_history::load_from(&http_history::history_dir(), &rid)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        move |t, result: Result<Vec<HistoryEntry>, String>| {
            let mut error = None;
            if let Some(state) = state_by_tab_id(t, tab_id)
                && state.saved_request_id.as_deref() == Some(request_id.as_str())
            {
                state.history_loading = false;
                // Hasil append yang lebih baru sudah mengisi daftar: jangan timpa.
                if state.history.is_none() {
                    match result {
                        Ok(list) => state.history = Some(list),
                        Err(e) => {
                            state.history = Some(Vec::new());
                            error = Some(e);
                        }
                    }
                }
            }
            if let Some(e) = error {
                t.toasts
                    .error(format!("Could not load response history: {e}"));
            }
        },
    );
}

fn start_append(t: &mut Tabular, tab_id: usize, request_id: String, entry: HistoryEntry) {
    let rid = request_id.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                http_history::append_to(&http_history::history_dir(), &rid, entry)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        move |t, result: Result<Vec<HistoryEntry>, String>| match result {
            Ok(list) => {
                if let Some(state) = state_by_tab_id(t, tab_id)
                    && state.saved_request_id.as_deref() == Some(request_id.as_str())
                {
                    state.history = Some(list);
                }
            }
            Err(e) => t
                .toasts
                .error(format!("Could not save response history: {e}")),
        },
    );
}

fn start_clear(t: &mut Tabular, tab_id: usize, request_id: String) {
    let rid = request_id.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                http_history::clear_in(&http_history::history_dir(), &rid)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        move |t, result: Result<(), String>| match result {
            Ok(()) => {
                if let Some(state) = state_by_tab_id(t, tab_id)
                    && state.saved_request_id.as_deref() == Some(request_id.as_str())
                {
                    state.history = Some(Vec::new());
                    state.viewing_history = None;
                    state.history_checked.clear();
                }
                t.toasts.success("Response history cleared");
            }
            Err(e) => t
                .toasts
                .error(format!("Could not clear response history: {e}")),
        },
    );
}

/// Dua entri terbaru riwayat tab yang difokuskan, untuk perintah
/// "Compare Last Two Responses": (lama, baru).
pub(crate) fn last_two(t: &Tabular) -> Option<(HistoryEntry, HistoryEntry)> {
    let idx = super::split_view::focused_tab_index(t);
    let list = t
        .query_tabs
        .get(idx)?
        .http_client_state
        .as_ref()?
        .history
        .as_ref()?;
    match list.as_slice() {
        [newest, older, ..] => Some((older.clone(), newest.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(at_ms: i64) -> HistoryEntry {
        HistoryEntry {
            at_ms,
            method: "GET".into(),
            url: "https://h/".into(),
            status: 200,
            error: None,
            time_ms: 1,
            size_bytes: 1,
            headers: Vec::new(),
            body: "{}".into(),
            body_truncated: false,
        }
    }

    #[test]
    fn draft_history_stays_in_memory() {
        let mut t = Tabular::new();
        let idx = t.active_tab_index;
        t.query_tabs[idx].http_client_state = Some(Default::default());
        let state = t.query_tabs[idx].http_client_state.as_mut().unwrap();
        state.history_pending = Some(entry(1));
        tick(&mut t, idx);
        let state = t.query_tabs[idx].http_client_state.as_ref().unwrap();
        assert_eq!(state.history.as_ref().map(Vec::len), Some(1));
        assert!(state.history_pending.is_none());
        assert!(!state.history_loading);
        assert_eq!(route_pending(None), HistoryRoute::Memory);
        assert_eq!(route_pending(Some("  ")), HistoryRoute::Memory);

        // Dua entri → perintah Compare Last Two punya pasangan (lama, baru).
        t.query_tabs[idx]
            .http_client_state
            .as_mut()
            .unwrap()
            .history_pending = Some(entry(2));
        tick(&mut t, idx);
        let (older, newer) = last_two(&t).expect("two entries");
        assert_eq!((older.at_ms, newer.at_ms), (1, 2));

        // Clear pada draft mengosongkan memori.
        t.query_tabs[idx]
            .http_client_state
            .as_mut()
            .unwrap()
            .history_action = Some(HistoryAction::Clear);
        tick(&mut t, idx);
        let state = t.query_tabs[idx].http_client_state.as_ref().unwrap();
        assert_eq!(state.history.as_ref().map(Vec::len), Some(0));
    }

    #[test]
    fn saved_request_routes_to_disk() {
        assert_eq!(
            route_pending(Some("r1")),
            HistoryRoute::Disk("r1".to_string())
        );
    }

    #[test]
    fn test_step_tab_records_nothing() {
        let mut t = Tabular::new();
        let idx = t.active_tab_index;
        let state = crate::models::structs::HttpClientState {
            test_step: Some(Default::default()),
            history_pending: Some(entry(1)),
            ..Default::default()
        };
        t.query_tabs[idx].http_client_state = Some(state);
        tick(&mut t, idx);
        let state = t.query_tabs[idx].http_client_state.as_ref().unwrap();
        assert!(state.history.is_none());
        assert!(state.history_pending.is_none());
    }
}
