//! Job sign-in OAuth 2.0 (authorization code) dan refresh manual: state job,
//! pembatalan saat salinan terakhir di-drop, dan penulisan token ke auth.
//! Penerapan ke tab/collection milik `Tabular` ada di `window_egui::http_oauth_jobs`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use crate::http_auth::oauth2_code::TokenSet;
use crate::http_auth::{HttpAuthExtra, OAuthUpdate};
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
    pub(crate) fn spawn(
        work: impl FnOnce(&AtomicBool) -> Result<TokenSet, String> + Send + 'static,
    ) -> Self {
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

/// Aksi tombol OAuth 2.0 di editor auth; dijalankan di luar render
/// (`http_oauth_jobs`), karena butuh thread latar dan penyimpanan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthEditorAction {
    GetToken,
    CancelSignIn,
    RefreshNow,
    ClearTokens,
}
