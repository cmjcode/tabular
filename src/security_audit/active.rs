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
use super::model::{AuditSettings, Category, Finding, Scope, Severity, Skipped};
use crate::connection_env::Environment;
use crate::http_collection::SavedRequest;
use crate::http_send::RequestSpec;
use crate::http_test_quick::{LOGIN_PASSWORD_VAR, LOGIN_USER_VAR, TOKEN_VAR};
use crate::http_tests::HttpTestStep;
use crate::models::structs::{HttpClientResponse, HttpMethod};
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

const fn c(
    id: &'static str,
    title: &'static str,
    category: Category,
    reference: &'static str,
    advice: &'static str,
) -> CheckInfo {
    CheckInfo {
        id,
        title,
        category,
        reference,
        advice,
    }
}

/// Registry cek scope Active API.
pub const ACTIVE_CHECKS: &[CheckInfo] = &[
    c(
        "API-ACT-001",
        "Another user can read this object",
        Category::Access,
        "OWASP API1:2023 Broken Object Level Authorization; CWE-639",
        "Check in the handler that the object belongs to the signed-in user (or that the user may read it), and return 403 or 404 otherwise.",
    ),
    c(
        "API-ACT-002",
        "Login has no rate limit",
        Category::Authentication,
        "OWASP API4:2023 Unrestricted Resource Consumption; OWASP ASVS V2.2.1",
        "Limit failed sign-ins per account and per client (answer 429 with Retry-After), and add a delay or CAPTCHA after repeated failures.",
    ),
    c(
        "API-ACT-003",
        "API has no rate limit",
        Category::Configuration,
        "OWASP API4:2023 Unrestricted Resource Consumption",
        "Limit requests per client or token at the gateway or in the API, and answer 429 with Retry-After or RateLimit headers.",
    ),
];

fn info(id: &str) -> &'static CheckInfo {
    ACTIVE_CHECKS
        .iter()
        .find(|c| c.id == id)
        .expect("cek terdaftar di ACTIVE_CHECKS")
}

fn finding(id: &str, severity: Severity, target: String, evidence: String) -> Finding {
    super::db_checks::finding_from(info(id), Scope::ActiveApi, severity, target, evidence)
}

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

// ─── Fakta dan aturan ──────────────────────────────────────────────────────

/// Fakta scope Active API. Tidak memuat nilai dari respons.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActiveFacts {
    #[serde(default)]
    pub bola: Vec<BolaFact>,
    #[serde(default)]
    pub rate_limit: Vec<RateLimitFact>,
    #[serde(default)]
    pub injection: Vec<InjectionFact>,
    #[serde(default)]
    pub mass_assignment: Vec<MassAssignmentFact>,
    #[serde(default)]
    pub skipped: Vec<Skipped>,
    #[serde(default)]
    pub requests_sent: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BolaFact {
    /// "GET https://api.test/orders/{id}"
    pub target: String,
    pub status_a: u16,
    pub status_b: u16,
    /// Jumlah nama key JSON yang sama.
    pub shared_keys: usize,
    pub keys_a: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateLimitFact {
    pub target: String,
    pub kind: RateLimitKind,
    pub sent: usize,
    pub status_429: usize,
    pub limit_headers: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateLimitKind {
    Login,
    Read,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InjectionFact {
    pub target: String,
    pub param: String,
    /// Label payload (bukan nilainya).
    pub payload: String,
    pub baseline_status: u16,
    pub status: u16,
    /// "server error" | "sql error" | "stack trace" | "debug page" | "reflected markup" | "evaluated template"
    pub signal: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MassAssignmentFact {
    pub target: String,
    pub step: String,
    pub accepted_fields: Vec<String>,
    pub status: u16,
}

/// Request BOLA paling banyak per run.
pub const MAX_BOLA: usize = 50;

fn is_ok(status: u16) -> bool {
    (200..300).contains(&status)
}

/// Target tampilan: method, origin dan path dengan `{{x}}` menjadi `{x}`, tanpa query.
fn target_of(r: &SavedRequest) -> String {
    let url = r.url.split(['?', '#']).next().unwrap_or(&r.url);
    let url = crate::http_ai::redact_url(url);
    let shaped = url.replace("{{", "{").replace("}}", "}");
    format!("{} {shaped}", r.method.label())
}

/// Path (tanpa origin dan query) memuat `{{var}}`.
fn path_has_var(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    let path = path.split(['?', '#']).next().unwrap_or(path);
    path.contains("{{")
}

fn skip(check: &str, target: &str, reason: String) -> Skipped {
    Skipped {
        check: check.into(),
        target: target.into(),
        reason,
    }
}

/// Request GET tersimpan dengan parameter path (`{{var}}` di path) yang
/// dijawab 2xx untuk A, dikirim lagi dengan sesi B. Maks 50 request. Body
/// dibuang segera setelah nama key JSON diambil.
pub fn probe_bola(
    requests: &[SavedRequest],
    env_vars: &HashMap<String, String>,
    a: &Session,
    b: Result<&Session, String>,
    send: &dyn Fn(RequestSpec) -> HttpClientResponse,
    pacer: &mut Pacer,
    cancel: &AtomicBool,
) -> (Vec<BolaFact>, Vec<Skipped>) {
    let mut facts = Vec::new();
    let mut skipped = Vec::new();
    let b = match b {
        Ok(b) => b,
        Err(e) => {
            skipped.push(skip(
                "API-ACT-001",
                "object access",
                format!("account B could not sign in: {e}"),
            ));
            return (facts, skipped);
        }
    };
    let mut unresolved = 0usize;
    let candidates = requests
        .iter()
        .filter(|r| r.method == HttpMethod::GET && path_has_var(&r.url))
        .take(MAX_BOLA);
    for r in candidates {
        let spec = RequestSpec::from_saved(r).with_vars(env_vars);
        if !crate::http_tests::unresolved_vars(&spec.url).is_empty() {
            unresolved += 1;
            continue;
        }
        if let Err(e) = pacer.acquire(cancel) {
            skipped.push(skip("API-ACT-001", "object access", e));
            break;
        }
        let ra = send(a.apply(spec.clone()));
        pacer.record(&ra);
        let fa = super::api::response_facts(&ra);
        drop(ra);
        if !is_ok(fa.status) {
            continue;
        }
        if let Err(e) = pacer.acquire(cancel) {
            skipped.push(skip("API-ACT-001", "object access", e));
            break;
        }
        let rb = send(b.apply(spec));
        pacer.record(&rb);
        let fb = super::api::response_facts(&rb);
        drop(rb);
        let shared = fa
            .json_keys
            .iter()
            .filter(|k| fb.json_keys.contains(k))
            .count();
        facts.push(BolaFact {
            target: target_of(r),
            status_a: fa.status,
            status_b: fb.status,
            shared_keys: shared,
            keys_a: fa.json_keys.len(),
        });
    }
    if unresolved > 0 {
        skipped.push(skip(
            "API-ACT-001",
            "object access",
            format!(
                "{unresolved} request(s) with path variables that have no value in this environment were not sent"
            ),
        ));
    }
    (facts, skipped)
}

/// Jumlah request per burst rate limit.
pub const RATE_BURST: usize = 30;
/// Thread pengirim per burst (30 request dalam ≤ 3 detik).
const BURST_WORKERS: usize = 10;

fn has_limit_headers(resp: &HttpClientResponse) -> bool {
    resp.headers.iter().any(|(k, _)| {
        let k = k.to_ascii_lowercase();
        k == "retry-after" || k.starts_with("ratelimit") || k.starts_with("x-ratelimit")
    })
}

/// Kirim `spec` `RATE_BURST` kali secara serentak; body dibuang.
fn burst(
    spec: &RequestSpec,
    send_parallel: &(dyn Fn(RequestSpec) -> HttpClientResponse + Sync),
    cancel: &AtomicBool,
) -> (usize, usize, bool, u64) {
    let start = Instant::now();
    let per = RATE_BURST.div_ceil(BURST_WORKERS);
    let results: Vec<(usize, usize, bool)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..BURST_WORKERS)
            .map(|w| {
                scope.spawn(move || {
                    let mut out = (0usize, 0usize, false);
                    for i in 0..per {
                        if w * per + i >= RATE_BURST || cancel.load(Ordering::SeqCst) {
                            break;
                        }
                        let r = send_parallel(spec.clone());
                        out.0 += 1;
                        if r.status == 429 {
                            out.1 += 1;
                        }
                        out.2 |= has_limit_headers(&r);
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or((0, 0, false)))
            .collect()
    });
    let sent = results.iter().map(|r| r.0).sum();
    let s429 = results.iter().map(|r| r.1).sum();
    let headers = results.iter().any(|r| r.2);
    (sent, s429, headers, start.elapsed().as_millis() as u64)
}

/// Burst login dengan akun yang tidak ada (`tabular-ratelimit-<run>@invalid.example`)
/// dan burst satu request GET dengan sesi A. Masing-masing 30 request.
pub fn probe_rate_limit(
    login: Option<&HttpTestStep>,
    read: Option<&SavedRequest>,
    a: Option<&Session>,
    env_vars: &HashMap<String, String>,
    send_parallel: &(dyn Fn(RequestSpec) -> HttpClientResponse + Sync),
    cancel: &AtomicBool,
    run_id: &str,
) -> (Vec<RateLimitFact>, Vec<Skipped>) {
    let mut facts = Vec::new();
    let mut skipped = Vec::new();
    match login {
        Some(step) => {
            let mut vars = env_vars.clone();
            let id: String = run_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            // Akun yang tidak mungkin ada: tidak ada akun nyata yang terkunci.
            vars.insert(
                LOGIN_USER_VAR.into(),
                format!("tabular-ratelimit-{id}@invalid.example"),
            );
            vars.insert(
                LOGIN_PASSWORD_VAR.into(),
                crate::http_tests::generate_test_password(),
            );
            let req = crate::http_tests::resolve_request(&step.request, &vars);
            let spec = RequestSpec::from_saved(&req);
            let (sent, s429, headers, ms) = burst(&spec, send_parallel, cancel);
            facts.push(RateLimitFact {
                target: target_of(&step.request),
                kind: RateLimitKind::Login,
                sent,
                status_429: s429,
                limit_headers: headers,
                elapsed_ms: ms,
            });
        }
        None => skipped.push(skip(
            "API-ACT-002",
            "login",
            "no sign-in request was chosen".into(),
        )),
    }
    match (read, a) {
        (Some(r), Some(a)) => {
            let spec = a.apply(RequestSpec::from_saved(r).with_vars(env_vars));
            let (sent, s429, headers, ms) = burst(&spec, send_parallel, cancel);
            facts.push(RateLimitFact {
                target: target_of(r),
                kind: RateLimitKind::Read,
                sent,
                status_429: s429,
                limit_headers: headers,
                elapsed_ms: ms,
            });
        }
        (None, _) => skipped.push(skip(
            "API-ACT-003",
            "read endpoint",
            "no GET request answered account A".into(),
        )),
        (Some(_), None) => skipped.push(skip(
            "API-ACT-003",
            "read endpoint",
            "account A could not sign in".into(),
        )),
    }
    (facts, skipped)
}

/// Aturan atas fakta Active API.
pub fn check_active(facts: &ActiveFacts) -> (Vec<Finding>, Vec<Skipped>) {
    let mut out = Vec::new();
    let skipped = facts.skipped.clone();
    for f in &facts.bola {
        if is_ok(f.status_a) && is_ok(f.status_b) && f.shared_keys * 10 >= f.keys_a * 8 {
            out.push(finding(
                "API-ACT-001",
                Severity::High,
                f.target.clone(),
                format!(
                    "account B got HTTP {} with {} of the {} JSON key names of account A's answer (account A: HTTP {})",
                    f.status_b, f.shared_keys, f.keys_a, f.status_a
                ),
            ));
        }
    }
    for f in &facts.rate_limit {
        if f.sent == 0 || f.status_429 > 0 || f.limit_headers {
            continue;
        }
        let (id, severity) = match f.kind {
            RateLimitKind::Login => ("API-ACT-002", Severity::Medium),
            RateLimitKind::Read => ("API-ACT-003", Severity::Low),
        };
        out.push(finding(
            id,
            severity,
            f.target.clone(),
            format!(
                "{} requests in {} ms: no HTTP 429 and no Retry-After or RateLimit header",
                f.sent, f.elapsed_ms
            ),
        ));
    }
    // Aturan probe berikutnya.
    (out, skipped)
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

    pub(super) fn session(label: &'static str, token: &str) -> Session {
        Session {
            label,
            vars: HashMap::from([(TOKEN_VAR.to_string(), token.to_string())]),
            auth: SessionAuth::Bearer(token.to_string()),
        }
    }

    fn order_request() -> SavedRequest {
        SavedRequest {
            id: "o1".into(),
            method: HttpMethod::GET,
            url: "https://api.test/orders/{{order_id}}".into(),
            ..Default::default()
        }
    }

    fn bola_with(answer_b: HttpClientResponse) -> (ActiveFacts, Vec<Finding>) {
        let mut vars = env_vars();
        vars.insert("order_id".into(), "41".into());
        let a = session("A", "tok-a-0123456789");
        let b = session("B", "tok-b-0123456789");
        let send = |spec: RequestSpec| {
            assert_eq!(spec.url, "https://api.test/orders/41");
            if spec.bearer_token == "tok-a-0123456789" {
                ok(r#"{"id":41,"email":"alice@example.com","total":10,"items":[]}"#)
            } else {
                answer_b.clone()
            }
        };
        let mut pacer = Pacer::new(ACTIVE_BUDGET, 1000);
        let (bola, skipped) = probe_bola(
            &[order_request()],
            &vars,
            &a,
            Ok(&b),
            &send,
            &mut pacer,
            &AtomicBool::new(false),
        );
        let facts = ActiveFacts {
            bola,
            skipped,
            requests_sent: pacer.used(),
            ..Default::default()
        };
        let (f, _) = check_active(&facts);
        (facts, f)
    }

    #[test]
    fn bola_flags_shared_object() {
        let (facts, f) = bola_with(ok(
            r#"{"id":41,"email":"alice@example.com","total":10,"items":[]}"#,
        ));
        assert_eq!(facts.requests_sent, 2);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].check, "API-ACT-001");
        assert_eq!(f[0].target, "GET https://api.test/orders/{order_id}");
        assert_eq!(f[0].severity, Severity::High);
    }

    #[test]
    fn bola_respects_denial() {
        for status in [401, 403, 404] {
            let (_, f) = bola_with(HttpClientResponse {
                status,
                body: r#"{"error":"not yours"}"#.into(),
                ..Default::default()
            });
            assert!(f.is_empty(), "{status}");
        }
    }

    #[test]
    fn bola_skipped_when_second_login_fails() {
        let a = session("A", "tok-a-0123456789");
        let mut pacer = Pacer::new(ACTIVE_BUDGET, 1000);
        let (facts, skipped) = probe_bola(
            &[order_request()],
            &env_vars(),
            &a,
            Err("The server answered HTTP 401".into()),
            &|_| panic!("nothing is sent without account B"),
            &mut pacer,
            &AtomicBool::new(false),
        );
        assert!(facts.is_empty());
        assert_eq!(skipped.len(), 1);
        assert!(
            skipped[0]
                .reason
                .starts_with("account B could not sign in: ")
        );
    }

    #[test]
    fn active_evidence_never_contains_response_values() {
        let (facts, f) = bola_with(ok(
            r#"{"id":41,"email":"alice@example.com","total":10,"items":[]}"#,
        ));
        let run = super::super::model::AuditRun {
            run_id: "r1".into(),
            project_id: "p1".into(),
            scopes: vec![Scope::ActiveApi],
            findings: f.clone(),
            ..Default::default()
        };
        let doc = super::super::report::build(&run, &AuditSettings::default(), None);
        let md = String::from_utf8(super::super::report::render_for_path("r.md", &doc)).unwrap();
        let sarif = super::super::sarif::to_sarif(&run, &AuditSettings::default());
        for text in [
            serde_json::to_string(&facts).unwrap(),
            serde_json::to_string(&f).unwrap(),
            md,
            sarif,
        ] {
            assert!(!text.contains("alice@example.com"));
            assert!(!text.contains("tok-a-0123456789"));
        }
    }

    fn read_request() -> SavedRequest {
        SavedRequest {
            id: "r1".into(),
            method: HttpMethod::GET,
            url: "https://api.test/orders".into(),
            ..Default::default()
        }
    }

    fn rate_rules(
        answer: impl Fn(&RequestSpec) -> HttpClientResponse + Sync,
    ) -> (Vec<RateLimitFact>, Vec<Finding>) {
        let a = session("A", "tok-a-0123456789");
        let send = |spec: RequestSpec| answer(&spec);
        let (facts, _) = probe_rate_limit(
            Some(&login_step()),
            Some(&read_request()),
            Some(&a),
            &env_vars(),
            &send,
            &AtomicBool::new(false),
            "r1",
        );
        let (f, _) = check_active(&ActiveFacts {
            rate_limit: facts.clone(),
            ..Default::default()
        });
        (facts, f)
    }

    #[test]
    fn no_429_and_no_headers_is_a_finding() {
        let (facts, f) = rate_rules(|_| ok("{}"));
        assert_eq!(facts.len(), 2);
        assert!(facts.iter().all(|x| x.sent == RATE_BURST));
        let ids: Vec<&str> = f.iter().map(|x| x.check.as_str()).collect();
        assert_eq!(ids, ["API-ACT-002", "API-ACT-003"]);
        let (_, f) = rate_rules(|_| HttpClientResponse {
            status: 429,
            ..Default::default()
        });
        assert!(f.is_empty());
    }

    #[test]
    fn retry_after_header_counts_as_limit() {
        let (_, f) = rate_rules(|_| HttpClientResponse {
            status: 200,
            headers: vec![("Retry-After".into(), "1".into())],
            ..Default::default()
        });
        assert!(f.is_empty());
        let (_, f) = rate_rules(|_| HttpClientResponse {
            status: 200,
            headers: vec![("X-RateLimit-Remaining".into(), "3".into())],
            ..Default::default()
        });
        assert!(f.is_empty());
    }

    #[test]
    fn login_burst_never_uses_real_user() {
        let (_, _) = rate_rules(|spec| {
            if spec.url.ends_with("/login") {
                assert!(
                    spec.body_text.contains("@invalid.example\""),
                    "{}",
                    spec.body_text
                );
                assert!(!spec.body_text.contains("alice"));
                assert!(!spec.body_text.contains("pw-alice-1"));
            }
            ok("{}")
        });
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
