//! Scope "Active API" (ADR 0053): request yang dirancang untuk menemukan apa
//! yang tidak terlihat dari pemeriksaan pasif — BOLA dengan dua akun, mass
//! assignment lewat langkah suite, rate limit, dan probe injeksi deteksi.
//!
//! Aturan keras: hanya environment yang disetujui user (per environment,
//! gugur bila jenisnya berubah, dihapus/diganti nama, atau setelah 90 hari),
//! tidak pernah Production atau environment tanpa jenis, tanpa override.
//! [`allowed`] adalah satu-satunya gerbang; setiap pintu masuk memanggilnya.
//! Bukti tidak pernah memuat nilai dari respons.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::db_checks::CheckInfo;
use super::model::AuditSettings;
use crate::connection_env::Environment;
use crate::http_send::RequestSpec;
use crate::http_test_quick::{LOGIN_PASSWORD_VAR, LOGIN_USER_VAR, TOKEN_VAR};
use crate::http_tests::HttpTestStep;
use crate::models::structs::HttpClientResponse;
use crate::project::Project;

/// Persetujuan uji aktif untuk satu environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveConsent {
    pub environment: String,
    /// Jenis environment saat persetujuan (`Environment::key()`).
    pub kind: String,
    pub operator: String,
    /// RFC 3339.
    pub at: String,
}

/// Pengaturan uji aktif per project (disimpan di `AuditSettings`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActiveSetup {
    #[serde(default)]
    pub consents: Vec<ActiveConsent>,
    /// Request login (id di koleksi project) untuk kedua akun.
    #[serde(default)]
    pub login_request_id: Option<String>,
    /// Langkah suite untuk mass assignment: (suite id, step id).
    #[serde(default)]
    pub mass_assignment: Vec<(String, String)>,
    /// Request GET untuk uji rate limit (id); None = request GET pertama yang lolos dengan auth.
    #[serde(default)]
    pub rate_limit_request_id: Option<String>,
}

/// Registry cek scope Active API (diisi per probe).
pub const ACTIVE_CHECKS: &[CheckInfo] = &[];

pub const CONSENT_DAYS: i64 = 90;
pub const ACTIVE_BUDGET: usize = 300;
pub const ACTIVE_RPS: u32 = 10;
pub const USER_B_VAR: &str = "login_user_b";
pub const PASSWORD_B_VAR: &str = "login_password_b";

/// Jenis environment yang dikenali, atau pesan gerbang bila tidak boleh.
fn env_kind(project: &Project, env_name: &str) -> Result<Environment, String> {
    let env = project
        .env(env_name)
        .ok_or_else(|| format!("environment '{env_name}' not found"))?;
    let kind = env.environment().ok_or_else(|| {
        format!(
            "set the kind of environment '{env_name}' (Development, Testing, Staging or Local) before running active tests"
        )
    })?;
    if kind == Environment::Production {
        return Err("active API tests never run on Production".into());
    }
    Ok(kind)
}

/// Satu-satunya gerbang. Err berisi alasan English.
pub fn allowed(
    project: &Project,
    env_name: &str,
    settings: &AuditSettings,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let kind = env_kind(project, env_name)?;
    let consent = settings
        .active
        .consents
        .iter()
        .find(|c| c.environment == env_name)
        .ok_or_else(|| {
            format!(
                "active tests are not allowed on '{env_name}'; allow them in Project > Security Audit"
            )
        })?;
    if consent.kind != kind.key() {
        return Err(format!(
            "the kind of '{env_name}' changed since active tests were allowed; allow them again"
        ));
    }
    let at = chrono::DateTime::parse_from_rfc3339(&consent.at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .map_err(|_| format!("the permission for '{env_name}' expired; allow it again"))?;
    if now - at > chrono::Duration::days(CONSENT_DAYS) || at > now + chrono::Duration::days(1) {
        return Err(format!(
            "the permission for '{env_name}' expired; allow it again"
        ));
    }
    Ok(())
}

/// Simpan persetujuan untuk `env_name` (menggantikan yang lama). Menolak
/// Production dan environment tanpa jenis.
pub fn give_consent(
    settings: &mut AuditSettings,
    project: &Project,
    env_name: &str,
    operator: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let kind = env_kind(project, env_name)?;
    settings
        .active
        .consents
        .retain(|c| c.environment != env_name);
    settings.active.consents.push(ActiveConsent {
        environment: env_name.to_string(),
        kind: kind.key().to_string(),
        operator: operator.to_string(),
        at: now.to_rfc3339(),
    });
    Ok(())
}

/// Cabut persetujuan untuk `env_name`.
pub fn revoke_consent(settings: &mut AuditSettings, env_name: &str) {
    settings
        .active
        .consents
        .retain(|c| c.environment != env_name);
}

/// Persetujuan yang tersimpan untuk `env_name` (untuk ditampilkan).
pub fn consent_for<'a>(settings: &'a AuditSettings, env_name: &str) -> Option<&'a ActiveConsent> {
    settings
        .active
        .consents
        .iter()
        .find(|c| c.environment == env_name)
}

// ─── Sesi dua akun dan pembatas ───────────────────────────────────────────

/// Cara sesi membuktikan dirinya pada request berikutnya.
#[derive(Clone, PartialEq)]
pub enum SessionAuth {
    /// Tidak ada token maupun cookie (server tanpa sesi).
    None,
    Bearer(String),
    /// Header token khusus: (nama, nilai).
    Header(String, String),
    /// Isi header `Cookie`.
    Cookie(String),
}

/// Sesi satu akun: variabel tambahan (token) untuk request berikutnya.
/// Tidak pernah diserialisasi; `Debug` tidak menampilkan nilai.
pub struct Session {
    /// "A" | "B"
    pub label: &'static str,
    pub vars: HashMap<String, String>,
    pub auth: SessionAuth,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("label", &self.label)
            .field("vars", &self.vars.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Variabel cookie sesi (bila token tidak ditemukan).
pub const COOKIE_VAR: &str = "session_cookie";

impl Session {
    /// Request dengan kredensial sesi ini, menggantikan auth tersimpan.
    pub fn apply(&self, spec: RequestSpec) -> RequestSpec {
        let name = spec.api_key_name.clone();
        let mut spec = super::api::strip_auth(spec, &name);
        match &self.auth {
            SessionAuth::None => {}
            SessionAuth::Bearer(t) => {
                spec.auth_type = crate::models::structs::HttpAuthType::BearerToken;
                spec.bearer_token = t.clone();
            }
            SessionAuth::Header(k, v) => spec.headers.push((k.clone(), v.clone())),
            SessionAuth::Cookie(c) => spec.headers.push(("Cookie".into(), c.clone())),
        }
        spec
    }
}

fn non_empty<'a>(vars: &'a HashMap<String, String>, key: &str) -> Option<&'a String> {
    vars.get(key).filter(|v| !v.trim().is_empty())
}

/// Login dengan `login_step` memakai kredensial akun (`login_user`/
/// `login_password` untuk A, `login_user_b`/`login_password_b` untuk B,
/// dipetakan ke variabel A sebelum dikirim). Satu request; token dibaca dari
/// respons yang sama. Error tidak pernah memuat password.
pub fn sign_in(
    login: &HttpTestStep,
    env_vars: &HashMap<String, String>,
    account_b: bool,
    send: &dyn Fn(RequestSpec) -> HttpClientResponse,
) -> Result<Session, String> {
    let mut vars = env_vars.clone();
    if account_b {
        let user = non_empty(env_vars, USER_B_VAR).ok_or_else(|| {
            format!("set {{{{{USER_B_VAR}}}}} and {{{{{PASSWORD_B_VAR}}}}} for this environment")
        })?;
        let pass = non_empty(env_vars, PASSWORD_B_VAR)
            .ok_or_else(|| format!("set {{{{{PASSWORD_B_VAR}}}}} for this environment"))?;
        vars.insert(LOGIN_USER_VAR.into(), user.clone());
        vars.insert(LOGIN_PASSWORD_VAR.into(), pass.clone());
    }
    let password = vars.get(LOGIN_PASSWORD_VAR).cloned().unwrap_or_default();
    let hide = |e: String| {
        if password.len() >= 3 {
            e.replace(&password, crate::http_ai::REDACTED)
        } else {
            e
        }
    };
    let captured: RefCell<Option<HttpClientResponse>> = RefCell::new(None);
    let probe = crate::http_test_quick::probe_login(login, &vars, &|spec| {
        let r = send(spec);
        *captured.borrow_mut() = Some(r.clone());
        r
    })
    .map_err(hide)?;
    let resp = captured
        .into_inner()
        .ok_or_else(|| "the sign-in request was not sent".to_string())?;
    let mut out = HashMap::new();
    let auth = match probe.token_target.as_deref() {
        Some(t) => {
            let v = crate::http_tests::read_target(&resp, t).unwrap_or_default();
            out.insert(TOKEN_VAR.to_string(), v.clone());
            if let Some(name) = t.strip_prefix("header:") {
                SessionAuth::Header(name.to_string(), v)
            } else if let Some(name) = t.strip_prefix("cookie:") {
                SessionAuth::Cookie(format!("{name}={v}"))
            } else {
                SessionAuth::Bearer(v)
            }
        }
        None => {
            // Tanpa token: semua cookie dari Set-Cookie menjadi header Cookie.
            let pairs: Vec<String> = resp
                .headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
                .flat_map(|(_, v)| v.split('\n').map(str::to_string).collect::<Vec<_>>())
                .filter_map(|line| {
                    let pair = line.split(';').next()?.trim().to_string();
                    pair.contains('=').then_some(pair)
                })
                .collect();
            if pairs.is_empty() {
                SessionAuth::None
            } else {
                SessionAuth::Cookie(pairs.join("; "))
            }
        }
    };
    if let SessionAuth::Cookie(c) = &auth {
        out.insert(COOKIE_VAR.to_string(), c.clone());
    }
    Ok(Session {
        label: if account_b { "B" } else { "A" },
        vars: out,
        auth,
    })
}

/// Alasan berhenti karena server tidak stabil.
pub const UNSTABLE_REASON: &str = "the server looks unstable; active tests stopped";
/// Error/5xx beruntun sebelum tahap berhenti.
const MAX_ERRORS_IN_ROW: usize = 5;

/// Pembatas: ≤ `rps` request per detik, ≤ `budget` request, berhenti setelah
/// 5 error/5xx beruntun.
pub struct Pacer {
    budget: usize,
    interval: Duration,
    used: usize,
    errors_in_row: usize,
    last: Option<Instant>,
}

impl Pacer {
    pub fn new(budget: usize, rps: u32) -> Self {
        Self {
            budget,
            interval: Duration::from_secs(1) / rps.max(1),
            used: 0,
            errors_in_row: 0,
            last: None,
        }
    }

    fn check(&self, cancel: &AtomicBool, n: usize) -> Result<(), String> {
        if cancel.load(Ordering::SeqCst) {
            return Err(super::model::CANCELLED_REASON.into());
        }
        if self.errors_in_row >= MAX_ERRORS_IN_ROW {
            return Err(UNSTABLE_REASON.into());
        }
        if self.used + n > self.budget {
            return Err(format!(
                "the budget of {} active requests per run was used",
                self.budget
            ));
        }
        Ok(())
    }

    /// Tunggu giliran; Err(alasan) bila anggaran habis, server tidak stabil,
    /// atau dibatalkan.
    pub fn acquire(&mut self, cancel: &AtomicBool) -> Result<(), String> {
        self.check(cancel, 1)?;
        if let Some(last) = self.last {
            let next = last + self.interval;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
        }
        self.last = Some(Instant::now());
        self.used += 1;
        Ok(())
    }

    /// Pesan `n` request sekaligus (burst rate limit) tanpa jeda per request.
    pub fn reserve(&mut self, n: usize, cancel: &AtomicBool) -> Result<(), String> {
        self.check(cancel, n)?;
        self.used += n;
        self.last = Some(Instant::now());
        Ok(())
    }

    pub fn record(&mut self, resp: &HttpClientResponse) {
        if resp.error.is_some() || resp.status == 0 || resp.status >= 500 {
            self.errors_in_row += 1;
        } else {
            self.errors_in_row = 0;
        }
    }

    pub fn used(&self) -> usize {
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::ProjectEnv;

    fn project(kind: Option<Environment>, name: &str) -> Project {
        Project {
            id: "p1".into(),
            name: "Shop".into(),
            environments: vec![ProjectEnv::new(name, kind)],
            ..Default::default()
        }
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-12-19T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    #[test]
    fn gate_refuses_production_and_unknown_kinds() {
        let s = AuditSettings::default();
        let prod = project(Some(Environment::Production), "Live");
        assert_eq!(
            allowed(&prod, "Live", &s, now()).unwrap_err(),
            "active API tests never run on Production"
        );
        // Nama tanpa petunjuk dan jenis kosong: tidak dikenal.
        let unknown = project(None, "Blue");
        assert!(
            allowed(&unknown, "Blue", &s, now())
                .unwrap_err()
                .starts_with("set the kind of environment 'Blue'")
        );
        // "Prod EU" tanpa jenis ditebak Production dari namanya.
        let disguised = project(None, "Prod EU");
        let err = allowed(&disguised, "Prod EU", &s, now()).unwrap_err();
        assert!(
            err == "active API tests never run on Production" || err.starts_with("set the kind"),
            "{err}"
        );
        let staging = project(Some(Environment::Staging), "Staging");
        assert!(
            allowed(&staging, "Staging", &s, now())
                .unwrap_err()
                .contains("not allowed on 'Staging'")
        );
    }

    #[test]
    fn consent_void_when_kind_changes_or_unknown() {
        let mut s = AuditSettings::default();
        let staging = project(Some(Environment::Staging), "QA");
        give_consent(&mut s, &staging, "QA", "tester", now()).unwrap();
        assert_eq!(allowed(&staging, "QA", &s, now()), Ok(()));

        let to_prod = project(Some(Environment::Production), "QA");
        assert_eq!(
            allowed(&to_prod, "QA", &s, now()).unwrap_err(),
            "active API tests never run on Production"
        );
        let to_dev = project(Some(Environment::Development), "QA");
        assert!(
            allowed(&to_dev, "QA", &s, now())
                .unwrap_err()
                .contains("changed")
        );
        let to_unknown = project(None, "QA");
        assert!(allowed(&to_unknown, "QA", &s, now()).is_err());

        let later = now() + chrono::Duration::days(91);
        assert!(
            allowed(&staging, "QA", &s, later)
                .unwrap_err()
                .contains("expired")
        );

        let renamed = project(Some(Environment::Staging), "QA 2");
        assert_eq!(
            allowed(&renamed, "QA", &s, now()).unwrap_err(),
            "environment 'QA' not found"
        );

        revoke_consent(&mut s, "QA");
        assert!(allowed(&staging, "QA", &s, now()).is_err());
    }

    pub(super) fn login_step() -> HttpTestStep {
        HttpTestStep {
            id: "s_login".into(),
            name: "Sign in".into(),
            request: crate::http_collection::SavedRequest {
                id: "login".into(),
                method: crate::models::structs::HttpMethod::POST,
                url: "https://api.test/login".into(),
                body_text: r#"{"username":"{{login_user}}","password":"{{login_password}}"}"#
                    .into(),
                ..Default::default()
            },
            enabled: true,
            ..Default::default()
        }
    }

    pub(super) fn ok(body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status: 200,
            body: body.into(),
            headers: vec![("content-type".into(), "application/json".into())],
            ..Default::default()
        }
    }

    pub(super) fn env_vars() -> HashMap<String, String> {
        [
            (LOGIN_USER_VAR, "alice"),
            (LOGIN_PASSWORD_VAR, "pw-alice-1"),
            (USER_B_VAR, "bob"),
            (PASSWORD_B_VAR, "pw-bob-22"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    #[test]
    fn sign_in_uses_account_b_credentials() {
        let send = |spec: RequestSpec| {
            if spec.body_text.contains("\"bob\"") {
                assert!(spec.body_text.contains("pw-bob-22"));
                ok(r#"{"token":"t-b-0123456789"}"#)
            } else {
                assert!(spec.body_text.contains("\"alice\""));
                ok(r#"{"token":"t-a-0123456789"}"#)
            }
        };
        let b = sign_in(&login_step(), &env_vars(), true, &send).unwrap();
        assert_eq!(b.label, "B");
        assert_eq!(b.vars[TOKEN_VAR], "t-b-0123456789");
        assert!(b.auth == SessionAuth::Bearer("t-b-0123456789".into()));
        let a = sign_in(&login_step(), &env_vars(), false, &send).unwrap();
        assert_eq!(a.vars[TOKEN_VAR], "t-a-0123456789");
        assert!(!format!("{a:?}").contains("t-a-0123456789"));
    }

    #[test]
    fn sign_in_error_hides_password() {
        let send = |_spec: RequestSpec| HttpClientResponse {
            status: 401,
            body: "invalid password pw-bob-22 for bob".into(),
            ..Default::default()
        };
        let err = sign_in(&login_step(), &env_vars(), true, &send).unwrap_err();
        assert!(!err.contains("pw-bob-22"), "{err}");
        let mut no_b = env_vars();
        no_b.remove(PASSWORD_B_VAR);
        let err = sign_in(&login_step(), &no_b, true, &send).unwrap_err();
        assert!(err.contains(PASSWORD_B_VAR), "{err}");
    }

    #[test]
    fn pacer_budget_rate_and_instability() {
        let cancel = AtomicBool::new(false);
        let mut p = Pacer::new(3, 1000);
        for _ in 0..3 {
            p.acquire(&cancel).unwrap();
        }
        assert!(p.acquire(&cancel).unwrap_err().contains("budget"));
        assert_eq!(p.used(), 3);

        let mut p = Pacer::new(100, 1000);
        let bad = HttpClientResponse {
            status: 503,
            ..Default::default()
        };
        for _ in 0..5 {
            p.acquire(&cancel).unwrap();
            p.record(&bad);
        }
        assert_eq!(p.acquire(&cancel).unwrap_err(), UNSTABLE_REASON);

        let mut p = Pacer::new(100, 10);
        let start = Instant::now();
        for _ in 0..11 {
            p.acquire(&cancel).unwrap();
        }
        assert!(
            start.elapsed() >= Duration::from_millis(990),
            "{:?}",
            start.elapsed()
        );
        cancel.store(true, Ordering::SeqCst);
        assert!(p.acquire(&cancel).is_err());
    }

    #[test]
    fn give_consent_refuses_production() {
        let mut s = AuditSettings::default();
        let prod = project(Some(Environment::Production), "Production");
        assert!(give_consent(&mut s, &prod, "Production", "t", now()).is_err());
        let unknown = project(None, "Blue");
        assert!(give_consent(&mut s, &unknown, "Blue", "t", now()).is_err());
        assert!(s.active.consents.is_empty());
    }
}
