//! Job latar riwayat respons REST client: muat, tambah, dan hapus berkas
//! riwayat di luar thread UI; hasil diterapkan ke tab berdasarkan id tab.
//! Draft (request belum disimpan) menyimpan riwayatnya di memori saja.

use std::sync::Arc;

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

/// Daftar riwayat dari disk sebagai entri bersama (`Arc`).
fn shared(list: Vec<HistoryEntry>) -> Vec<Arc<HistoryEntry>> {
    list.into_iter().map(Arc::new).collect()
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
        state.history_action = None;
        return;
    }
    let route = route_pending(state.saved_request_id.as_deref());
    let pending = state.history_pending.take();
    let action = state.history_action.take();
    let compare = match &action {
        Some(HistoryAction::Compare(a, b)) => Some((a.clone(), b.clone())),
        _ => None,
    };

    match route {
        HistoryRoute::Memory => {
            let list = state.history.get_or_insert_with(Vec::new);
            if let Some(e) = pending {
                http_history::push_capped(list, e);
            }
            if matches!(action, Some(HistoryAction::Clear)) {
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
            match action {
                Some(HistoryAction::Clear) => start_clear(t, tab_id, request_id, false),
                Some(HistoryAction::MoveAside) => start_clear(t, tab_id, request_id, true),
                _ => {}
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
            if let Some(state) = state_by_tab_id(t, tab_id)
                && state.saved_request_id.as_deref() == Some(request_id.as_str())
            {
                state.history_loading = false;
                // Hasil append yang lebih baru sudah mengisi daftar: jangan timpa.
                if state.history.is_none() {
                    match result {
                        Ok(list) => {
                            state.history = Some(shared(list));
                            state.history_error = None;
                        }
                        // Berkas rusak: tab History menampilkan error dengan
                        // pilihan Clear History / Move Aside.
                        Err(e) => {
                            state.history = Some(Vec::new());
                            state.history_error = Some(e);
                        }
                    }
                }
            }
        },
    );
}

fn start_append(t: &mut Tabular, tab_id: usize, request_id: String, entry: Arc<HistoryEntry>) {
    let rid = request_id.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                http_history::append_to(
                    &http_history::history_dir(),
                    &rid,
                    Arc::unwrap_or_clone(entry),
                )
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        move |t, result: Result<Vec<HistoryEntry>, String>| match result {
            Ok(list) => {
                if let Some(state) = state_by_tab_id(t, tab_id)
                    && state.saved_request_id.as_deref() == Some(request_id.as_str())
                {
                    state.history = Some(shared(list));
                    state.history_error = None;
                }
            }
            Err(e) => t
                .toasts
                .error(format!("Could not save response history: {e}")),
        },
    );
}

/// Hapus berkas riwayat (`move_aside` = pindahkan ke `.corrupt`).
fn start_clear(t: &mut Tabular, tab_id: usize, request_id: String, move_aside: bool) {
    let rid = request_id.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                let dir = http_history::history_dir();
                if move_aside {
                    http_history::move_aside_in(&dir, &rid).map(|_| ())
                } else {
                    http_history::clear_in(&dir, &rid)
                }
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
                    state.history_error = None;
                    state.viewing_history = None;
                    state.history_checked.clear();
                }
                t.toasts.success(if move_aside {
                    "Unreadable history file moved aside"
                } else {
                    "Response history cleared"
                });
            }
            Err(e) => t
                .toasts
                .error(format!("Could not clear response history: {e}")),
        },
    );
}

/// Hapus riwayat request yang baru dihapus dari collection (latar).
pub(crate) fn forget(t: &mut Tabular, request_ids: Vec<String>) {
    if request_ids.is_empty() {
        return;
    }
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                http_history::remove_many_in(&http_history::history_dir(), &request_ids)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        |t, result: Result<(), String>| {
            if let Err(e) = result {
                t.toasts
                    .warning(format!("Could not delete response history: {e}"));
            }
        },
    );
}

/// Sapu berkas riwayat yatim dan pratinjau HTML lama saat collection
/// selesai dimuat (sekali per startup).
pub(crate) fn sweep_at_startup(t: &mut Tabular) {
    let mut known: std::collections::HashSet<String> = t
        .yaak_workspaces
        .iter()
        .flat_map(http_history::ids_in_workspace)
        .collect();
    known.extend(
        t.query_tabs
            .iter()
            .filter_map(|tab| tab.http_client_state.as_ref()?.saved_request_id.clone()),
    );
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                crate::http_preview::clear_preview_dir();
                http_history::sweep_orphans_in(
                    &http_history::history_dir(),
                    &known,
                    http_history::ORPHAN_MIN_AGE,
                )
            })
            .await
            .unwrap_or(0)
        },
        |_t, removed: usize| {
            if removed > 0 {
                log::info!("[HTTP] removed {removed} orphan response history files");
            }
        },
    );
}

/// Dua entri terbaru riwayat tab yang difokuskan, untuk perintah
/// "Compare Last Two Responses": (lama, baru).
pub(crate) fn last_two(t: &Tabular) -> Option<(Arc<HistoryEntry>, Arc<HistoryEntry>)> {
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
        state.history_pending = Some(Arc::new(entry(1)));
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
            .history_pending = Some(Arc::new(entry(2)));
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
            history_pending: Some(Arc::new(entry(1))),
            ..Default::default()
        };
        t.query_tabs[idx].http_client_state = Some(state);
        tick(&mut t, idx);
        let state = t.query_tabs[idx].http_client_state.as_ref().unwrap();
        assert!(state.history.is_none());
        assert!(state.history_pending.is_none());
    }
}
