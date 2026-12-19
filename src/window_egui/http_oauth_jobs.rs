//! Job latar sign-in OAuth 2.0 (authorization code) dan refresh manual,
//! plus penulisan token baru ke tab atau ke folder/collection sumber auth
//! warisan. Alur browser berjalan di thread sendiri, bukan di thread UI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use super::Tabular;
use crate::http_auth::oauth2_code::TokenSet;
use crate::http_auth::{HttpAuthExtra, OAuth2Grant, OAuthUpdate};
use crate::http_client_config::ClientSettings;
use crate::http_collection::HttpWorkspace;
use crate::models::structs::{HttpAuthType, HttpClientState};

/// Batas waktu menunggu callback browser.
pub(crate) const SIGN_IN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

/// Satu sign-in atau refresh yang sedang (atau baru saja) berjalan.
/// Salinan (`clone`) berbagi job yang sama; job dibatalkan saat salinan
/// terakhir di-drop (tab ditutup, dialog/flow dibuang) supaya listener
/// callback loopback tidak tertinggal memegang port sampai batas waktu.
#[derive(Clone)]
pub(crate) struct OAuthFlowJob {
    pub rx: Arc<Mutex<mpsc::Receiver<Result<TokenSet, String>>>>,
    pub cancel: Arc<AtomicBool>,
    /// Galat terakhir untuk ditampilkan editor; job selesai bila `done`.
    pub last_error: Option<String>,
    pub done: bool,
    /// Pemilik bersama; `Drop` pemilik terakhir menyalakan `cancel`.
    _owner: Arc<CancelOnDrop>,
}

/// Menyalakan flag batal saat di-drop.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for OAuthFlowJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthFlowJob")
            .field("done", &self.done)
            .field("last_error", &self.last_error)
            .finish()
    }
}

impl OAuthFlowJob {
    fn spawn(work: impl FnOnce(&AtomicBool) -> Result<TokenSet, String> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let spawned = std::thread::Builder::new()
            .name("oauth-sign-in".into())
            .spawn(move || {
                let _ = tx.send(work(&flag));
            });
        let mut job = Self {
            rx: Arc::new(Mutex::new(rx)),
            _owner: Arc::new(CancelOnDrop(cancel.clone())),
            cancel,
            last_error: None,
            done: false,
        };
        if let Err(e) = spawned {
            job.done = true;
            job.last_error = Some(format!("Could not start the sign-in: {e}"));
        }
        job
    }

    /// true selama job belum selesai.
    pub fn running(&self) -> bool {
        !self.done
    }

    /// Hasil job bila sudah ada (sekali saja).
    pub fn poll(&mut self) -> Option<Result<TokenSet, String>> {
        if self.done {
            return None;
        }
        let got = match self.rx.lock() {
            Ok(rx) => match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("The sign-in stopped unexpectedly".into()))
                }
            },
            Err(_) => Some(Err("The sign-in stopped unexpectedly".into())),
        };
        if let Some(r) = &got {
            self.done = true;
            self.last_error = r.as_ref().err().cloned();
        }
        got
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Dipanggil sebelum tab dibuang: sign-in tab itu dibatalkan meski masih
/// ada salinan state-nya di tempat lain.
pub(crate) fn on_tab_closed(state: Option<&HttpClientState>) {
    if let Some(job) = state.and_then(|s| s.oauth_flow.as_ref()) {
        job.cancel();
    }
}

/// Mulai sign-in browser (thread + `run_code_flow`, batas 180 detik).
pub(crate) fn start(auth: HttpAuthExtra, settings: Arc<ClientSettings>) -> OAuthFlowJob {
    OAuthFlowJob::spawn(move |cancel| {
        #[cfg(not(target_os = "ios"))]
        {
            crate::http_auth::oauth2_code::run_code_flow(
                &auth,
                &settings,
                cancel,
                &|url: &str| crate::url_opener::open_url(url),
                SIGN_IN_TIMEOUT,
            )
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (&auth, &settings, cancel);
            Err(IOS_HINT.to_string())
        }
    })
}

/// Petunjuk iPad: tidak ada callback loopback dari browser.
#[cfg(target_os = "ios")]
pub(crate) const IOS_HINT: &str =
    "Sign-in with a browser callback is not available on iPad; paste an access token instead.";

/// Refresh manual ("Refresh Now") di thread latar.
pub(crate) fn start_refresh(auth: HttpAuthExtra, settings: Arc<ClientSettings>) -> OAuthFlowJob {
    OAuthFlowJob::spawn(move |_cancel| {
        crate::http_auth::oauth2_code::refresh_blocking(&auth, &settings)
    })
}

/// Token baru dari hasil sign-in/refresh; refresh token lama dipertahankan
/// bila provider tidak mengirim yang baru.
pub(crate) fn update_from(set: TokenSet, old_refresh: &str) -> OAuthUpdate {
    OAuthUpdate {
        access_token: set.access_token,
        refresh_token: set.refresh_token.unwrap_or_else(|| old_refresh.to_string()),
        expires_at: set.expires_at.unwrap_or(0),
    }
}

/// Tulis token ke field auth.
pub(crate) fn write_tokens(a: &mut HttpAuthExtra, u: &OAuthUpdate) {
    a.oauth2_access_token = u.access_token.clone();
    a.oauth2_refresh_token = u.refresh_token.clone();
    a.oauth2_expires_at = u.expires_at;
}

/// Hapus token tersimpan ("Clear Tokens").
pub(crate) fn clear_tokens(a: &mut HttpAuthExtra) {
    a.oauth2_access_token.clear();
    a.oauth2_refresh_token.clear();
    a.oauth2_expires_at = 0;
}

/// Ke mana token baru ditulis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateTarget {
    /// Auth milik request di tab ini.
    Tab,
    /// Folder (atau collection bila `folder_id` kosong) sumber auth warisan.
    Parent {
        ws_id: String,
        folder_id: Option<String>,
    },
    Nowhere,
}

pub(crate) fn update_target(state: &HttpClientState, workspaces: &[HttpWorkspace]) -> UpdateTarget {
    match state.auth_type {
        HttpAuthType::OAuth2 => UpdateTarget::Tab,
        HttpAuthType::InheritParent => {
            let Some((ws_id, folder_id)) = crate::http_send::state_auth_scope(state, workspaces)
            else {
                return UpdateTarget::Nowhere;
            };
            let Some(ws) = workspaces.iter().find(|w| w.id == ws_id) else {
                return UpdateTarget::Nowhere;
            };
            let Some(at) =
                crate::http_collection::resolve_parent_auth_location(ws, folder_id.as_deref())
            else {
                return UpdateTarget::Nowhere;
            };
            let is_oauth = crate::http_collection::parent_auth_of(ws, at.as_deref())
                .is_some_and(|p| p.auth_type == HttpAuthType::OAuth2);
            if is_oauth {
                UpdateTarget::Parent {
                    ws_id,
                    folder_id: at,
                }
            } else {
                UpdateTarget::Nowhere
            }
        }
        _ => UpdateTarget::Nowhere,
    }
}

/// Auth OAuth 2.0 yang berlaku untuk tab (milik sendiri atau warisan).
pub(crate) fn effective_auth(state: &HttpClientState) -> Option<HttpAuthExtra> {
    let spec = crate::http_send::RequestSpec::from_state(state);
    (spec.auth_type == HttpAuthType::OAuth2).then_some(spec.auth)
}

/// Simpan workspace di latar; galat ditampilkan sebagai toast.
fn save_workspaces_in_background(t: &mut Tabular) {
    let snapshot = t.yaak_workspaces.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || crate::http_collection::save_workspaces(&snapshot))
                .await
                .unwrap_or_else(|e| Err(format!("the save task failed: {e}")))
        },
        |t, result: Result<(), String>| {
            if let Err(e) = result {
                t.toasts.error(format!("Could not save the new token: {e}"));
            }
        },
    );
}

/// Tulis token ke auth folder/collection lalu salin ke tab yang terbuka.
/// Mengembalikan false bila folder/collection sudah tidak ada.
fn write_parent(
    t: &mut Tabular,
    ws_id: &str,
    folder_id: Option<&str>,
    update: &OAuthUpdate,
) -> bool {
    let Some(mut parent) = t
        .yaak_workspaces
        .iter()
        .find(|w| w.id == ws_id)
        .and_then(|ws| crate::http_collection::parent_auth_of(ws, folder_id))
        .cloned()
    else {
        return false;
    };
    write_tokens(&mut parent.auth, update);
    if !crate::http_collection::set_parent_auth(
        &mut t.yaak_workspaces,
        ws_id,
        folder_id,
        Some(parent),
    ) {
        return false;
    }
    for tab in &mut t.query_tabs {
        if let Some(state) = &mut tab.http_client_state {
            state.workspaces = t.yaak_workspaces.clone();
        }
    }
    true
}

/// Tulis token ke tab (auth sendiri) atau ke folder/collection sumber auth
/// warisan, lalu simpan.
pub(crate) fn apply_update(t: &mut Tabular, tab_idx: usize, update: OAuthUpdate) {
    let Some(tab) = t.query_tabs.get_mut(tab_idx) else {
        return;
    };
    let conn_id = tab.connection_id;
    let Some(state) = tab.http_client_state.as_mut() else {
        return;
    };
    match update_target(state, &t.yaak_workspaces) {
        UpdateTarget::Tab => {
            write_tokens(&mut state.auth, &update);
            if let Some(id) = conn_id {
                // Token masuk secret store lewat save_http_state, di latar.
                let snapshot = state.clone();
                t.spawn_then(
                    async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            crate::http_client::save_http_state(id, &snapshot)
                        })
                        .await;
                    },
                    |_, ()| {},
                );
            }
        }
        UpdateTarget::Parent { ws_id, folder_id } => {
            if write_parent(t, &ws_id, folder_id.as_deref(), &update) {
                save_workspaces_in_background(t);
            } else {
                t.toasts
                    .error("Could not save the new token: the folder or collection is gone");
            }
        }
        UpdateTarget::Nowhere => {
            log::warn!("[HTTP] new OAuth 2.0 token has no auth to update");
        }
    }
}

fn state_at(t: &mut Tabular, idx: usize) -> Option<&mut HttpClientState> {
    t.query_tabs
        .get_mut(idx)
        .and_then(|tab| tab.http_client_state.as_mut())
}

/// Dipanggil di akhir `render_http_tab`: token baru hasil kirim, aksi editor
/// auth, dan hasil sign-in yang sedang berjalan.
pub(crate) fn tick(t: &mut Tabular, idx: usize) {
    use crate::http_client::AuthEditorAction;
    let settings = t.http_net.settings.clone();
    let Some(state) = state_at(t, idx) else {
        return;
    };
    let pending = state.pending_oauth_update.take();
    let action = state.oauth_action.take();
    let finished = state.oauth_flow.as_mut().and_then(OAuthFlowJob::poll);
    let running = state.oauth_flow.as_ref().is_some_and(OAuthFlowJob::running);
    let effective = effective_auth(state);
    let old_refresh = effective
        .as_ref()
        .map(|a| a.oauth2_refresh_token.clone())
        .unwrap_or_default();

    match action {
        Some(AuthEditorAction::GetToken) if !running => match effective {
            Some(a) => {
                if let Some(state) = state_at(t, idx) {
                    state.oauth_flow = Some(start(a, settings));
                }
            }
            None => t
                .toasts
                .warning("This request does not use OAuth 2.0 authorization code"),
        },
        Some(AuthEditorAction::RefreshNow) if !running => {
            if let (Some(a), Some(state)) = (effective, state_at(t, idx)) {
                state.oauth_flow = Some(start_refresh(a, settings));
            }
        }
        Some(AuthEditorAction::CancelSignIn) => {
            if let Some(job) = state_at(t, idx).and_then(|s| s.oauth_flow.as_ref()) {
                job.cancel();
            }
        }
        Some(AuthEditorAction::ClearTokens) => {
            let cleared = OAuthUpdate {
                access_token: String::new(),
                refresh_token: String::new(),
                expires_at: 0,
            };
            apply_update(t, idx, cleared);
            t.toasts.success("Tokens cleared");
        }
        _ => {}
    }
    if let Some(update) = pending {
        apply_update(t, idx, update);
    }
    match finished {
        Some(Ok(set)) => {
            apply_update(t, idx, update_from(set, &old_refresh));
            t.toasts.success("Signed in; the new access token is saved");
        }
        Some(Err(e)) if e == "Sign-in cancelled" => {}
        Some(Err(e)) => t.toasts.error(e),
        None => {}
    }
}

/// Aksi tombol sign-in pada dialog Edit Auth folder/collection.
pub(crate) fn dialog_action(
    t: &mut Tabular,
    ws_id: &str,
    folder_id: Option<&str>,
    draft: &HttpAuthExtra,
    action: crate::http_client::AuthEditorAction,
) {
    use crate::http_client::AuthEditorAction;
    let settings = t.http_net.settings.clone();
    let running = t
        .folder_oauth_flow
        .as_ref()
        .is_some_and(|(_, _, j)| j.running());
    match action {
        AuthEditorAction::GetToken if !running => {
            cancel_folder_flow(t);
            t.folder_oauth_flow = Some((
                ws_id.to_string(),
                folder_id.map(str::to_string),
                start(draft.clone(), settings),
            ));
        }
        AuthEditorAction::RefreshNow if !running => {
            cancel_folder_flow(t);
            t.folder_oauth_flow = Some((
                ws_id.to_string(),
                folder_id.map(str::to_string),
                start_refresh(draft.clone(), settings),
            ));
        }
        AuthEditorAction::CancelSignIn => {
            if let Some((_, _, job)) = &t.folder_oauth_flow {
                job.cancel();
            }
        }
        _ => {}
    }
}

/// Batalkan flow folder lama sebelum diganti/dibuang (salinan di dialog
/// tidak boleh membuatnya tetap hidup).
pub(crate) fn cancel_folder_flow(t: &mut Tabular) {
    if let Some((_, _, job)) = t.folder_oauth_flow.take() {
        job.cancel();
    }
}

/// Hasil sign-in dialog Edit Auth: ke draft bila dialog masih terbuka untuk
/// folder yang sama, kalau tidak langsung ke collection lalu simpan.
pub(crate) fn tick_dialog(t: &mut Tabular) {
    let Some((ws_id, folder_id, job)) = t.folder_oauth_flow.as_mut() else {
        return;
    };
    let Some(result) = job.poll() else {
        return;
    };
    let (ws_id, folder_id) = (ws_id.clone(), folder_id.clone());
    match result {
        Ok(set) => {
            let open_draft = t
                .pending_edit_http_auth
                .as_mut()
                .filter(|e| e.ws_id == ws_id && e.folder_id == folder_id);
            if let Some(edit) = open_draft {
                let update = update_from(set, &edit.draft.auth.oauth2_refresh_token);
                write_tokens(&mut edit.draft.auth, &update);
                t.toasts
                    .success("Signed in; click Save to keep the new access token");
            } else {
                let old = t
                    .yaak_workspaces
                    .iter()
                    .find(|w| w.id == ws_id)
                    .and_then(|ws| crate::http_collection::parent_auth_of(ws, folder_id.as_deref()))
                    .map(|p| p.auth.oauth2_refresh_token.clone())
                    .unwrap_or_default();
                let update = update_from(set, &old);
                if write_parent(t, &ws_id, folder_id.as_deref(), &update) {
                    save_workspaces_in_background(t);
                    t.toasts.success("Signed in; the new access token is saved");
                } else {
                    t.toasts
                        .error("Could not save the new token: the folder or collection is gone");
                }
            }
        }
        Err(e) if e == "Sign-in cancelled" => {}
        Err(e) => t.toasts.error(e),
    }
}

/// Status flow untuk editor auth tab.
pub(crate) fn flow_status(job: Option<&OAuthFlowJob>) -> crate::http_client::OAuthFlowStatus<'_> {
    crate::http_client::OAuthFlowStatus {
        running: job.is_some_and(OAuthFlowJob::running),
        last_error: job.and_then(|j| j.last_error.as_deref()),
    }
}

/// Grant authorization code berlaku untuk tab ini (dipakai perintah menu).
pub(crate) fn uses_code_grant(state: &HttpClientState) -> bool {
    effective_auth(state).is_some_and(|a| a.oauth2_grant == OAuth2Grant::AuthorizationCode)
}

/// Perintah menu "Get OAuth 2.0 Token" untuk tab HTTP yang fokus.
pub(crate) fn get_token_command(t: &mut Tabular) {
    let idx = super::split_view::focused_tab_index(t);
    let Some(state) = state_at(t, idx) else {
        t.toasts
            .warning("This request does not use OAuth 2.0 authorization code");
        return;
    };
    if uses_code_grant(state) {
        state.oauth_action = Some(crate::http_client::AuthEditorAction::GetToken);
    } else {
        t.toasts
            .warning("This request does not use OAuth 2.0 authorization code");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::{HttpFolder, ParentAuth, SavedRequest};

    fn blocking_job() -> (OAuthFlowJob, mpsc::Receiver<()>) {
        // Job yang menunggu sampai dibatalkan, seperti listener callback.
        let (stopped_tx, stopped_rx) = mpsc::channel();
        let job = OAuthFlowJob::spawn(move |cancel| {
            let started = std::time::Instant::now();
            while !cancel.load(Ordering::Relaxed) {
                if started.elapsed() > std::time::Duration::from_secs(10) {
                    return Err("timed out".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = stopped_tx.send(());
            Err("Sign-in cancelled".into())
        });
        (job, stopped_rx)
    }

    #[test]
    fn dropping_last_job_owner_cancels_the_flow() {
        let wait = std::time::Duration::from_secs(5);
        let (job, stopped) = blocking_job();
        let copy = job.clone();
        // Salinan (mis. dibuat dialog tiap frame) tidak membatalkan.
        drop(copy);
        assert!(!job.cancel.load(Ordering::Relaxed));
        assert!(stopped.try_recv().is_err());
        // Pemilik terakhir hilang (tab ditutup): job berhenti.
        drop(job);
        stopped
            .recv_timeout(wait)
            .expect("flow stops after the last owner drops");

        // Tab ditutup saat masih ada salinan state lain: tetap dibatalkan.
        let (job, stopped) = blocking_job();
        let state = HttpClientState {
            oauth_flow: Some(job),
            ..Default::default()
        };
        let tab_state = state.clone();
        on_tab_closed(Some(&tab_state));
        stopped
            .recv_timeout(wait)
            .expect("closing the tab cancels the flow");
        drop((state, tab_state));
    }

    fn oauth_parent() -> ParentAuth {
        ParentAuth {
            auth_type: HttpAuthType::OAuth2,
            auth: HttpAuthExtra {
                oauth2_grant: OAuth2Grant::AuthorizationCode,
                oauth2_access_token: "OLD".into(),
                oauth2_refresh_token: "R1".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// ws (Bearer) > fa (OAuth 2.0) > request r (Inherit); fb tanpa auth.
    fn collection() -> HttpWorkspace {
        let req = SavedRequest {
            id: "r".into(),
            workspace_id: "ws".into(),
            folder_id: Some("fa".into()),
            url: "http://h".into(),
            auth_type: HttpAuthType::InheritParent,
            ..Default::default()
        };
        HttpWorkspace {
            id: "ws".into(),
            name: "WS".into(),
            auth: Some(ParentAuth {
                auth_type: HttpAuthType::BearerToken,
                bearer_token: "W".into(),
                ..Default::default()
            }),
            folders: vec![
                HttpFolder {
                    id: "fa".into(),
                    name: "A".into(),
                    auth: Some(oauth_parent()),
                    requests: vec![req],
                    ..Default::default()
                },
                HttpFolder {
                    id: "fb".into(),
                    name: "B".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    fn inheriting_state(folder: &str) -> HttpClientState {
        HttpClientState {
            auth_type: HttpAuthType::InheritParent,
            saved_workspace_id: Some("ws".into()),
            saved_folder_id: Some(folder.into()),
            ..Default::default()
        }
    }

    #[test]
    fn update_target_tab_parent_nowhere() {
        let ws = vec![collection()];
        let own = HttpClientState {
            auth_type: HttpAuthType::OAuth2,
            ..Default::default()
        };
        assert_eq!(update_target(&own, &ws), UpdateTarget::Tab);
        assert_eq!(
            update_target(&inheriting_state("fa"), &ws),
            UpdateTarget::Parent {
                ws_id: "ws".into(),
                folder_id: Some("fa".into()),
            }
        );
        // Folder B mewarisi Bearer dari collection: bukan OAuth 2.0.
        assert_eq!(
            update_target(&inheriting_state("fb"), &ws),
            UpdateTarget::Nowhere
        );
        let unsaved = HttpClientState {
            auth_type: HttpAuthType::InheritParent,
            ..Default::default()
        };
        assert_eq!(update_target(&unsaved, &ws), UpdateTarget::Nowhere);
        let basic = HttpClientState {
            auth_type: HttpAuthType::BasicAuth,
            ..Default::default()
        };
        assert_eq!(update_target(&basic, &ws), UpdateTarget::Nowhere);
    }

    #[test]
    fn inherited_auth_update_writes_parent() {
        let mut t = Tabular::new();
        t.yaak_workspaces = vec![collection()];
        let mut state = inheriting_state("fa");
        state.workspaces = t.yaak_workspaces.clone();
        let idx = crate::window_egui::split_view::tests::add(
            &mut t,
            crate::window_egui::split_view::tests::Kind::Http,
        );
        t.query_tabs[idx].http_client_state = Some(state);
        apply_update(
            &mut t,
            idx,
            OAuthUpdate {
                access_token: "NEW".into(),
                refresh_token: "R2".into(),
                expires_at: 99,
            },
        );
        let fa = crate::http_collection::parent_auth_of(&t.yaak_workspaces[0], Some("fa"))
            .expect("folder auth");
        assert_eq!(fa.auth.oauth2_access_token, "NEW");
        assert_eq!(fa.auth.oauth2_refresh_token, "R2");
        assert_eq!(fa.auth.oauth2_expires_at, 99);
        // Tab yang terbuka melihat token baru lewat salinan collection-nya.
        let copy = &t.query_tabs[idx]
            .http_client_state
            .as_ref()
            .unwrap()
            .workspaces[0];
        assert_eq!(
            crate::http_collection::parent_auth_of(copy, Some("fa"))
                .unwrap()
                .auth
                .oauth2_access_token,
            "NEW"
        );
        // Request sendiri tetap "Inherit" tanpa token.
        let own = &t.query_tabs[idx].http_client_state.as_ref().unwrap().auth;
        assert!(own.oauth2_access_token.is_empty());
    }

    #[test]
    fn update_keeps_old_refresh_token_when_none_sent() {
        let u = update_from(
            TokenSet {
                access_token: "A".into(),
                refresh_token: None,
                expires_at: None,
            },
            "OLD",
        );
        assert_eq!((u.refresh_token.as_str(), u.expires_at), ("OLD", 0));
    }
}
