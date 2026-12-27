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
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::db_checks::CheckInfo;
use super::model::{AuditSettings, Category, Finding, Scope, Severity, Skipped};
use crate::connection_env::Environment;
use crate::http_collection::SavedRequest;
use crate::http_send::RequestSpec;
use crate::http_test_quick::{LOGIN_PASSWORD_VAR, LOGIN_USER_VAR, TOKEN_VAR};
use crate::http_tests::{HttpTestStep, HttpTestSuite, RunIo, RunScope};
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
    c(
        "API-ACT-004",
        "Input changes the server's behaviour (possible injection)",
        Category::Injection,
        "OWASP API8:2023; OWASP A03:2021 Injection; CWE-89 / CWE-79 / CWE-1336",
        "Validate the parameter against the expected type, pass it to queries as a bound parameter, escape it in HTML output, and never evaluate it as a template; return a 400 for bad input instead of a server error.",
    ),
    c(
        "API-ACT-005",
        "Privileged fields accepted on write (mass assignment)",
        Category::Access,
        "OWASP API3:2023 Broken Object Property Level Authorization; CWE-915",
        "Bind request bodies to an explicit input model that lists the fields a client may set; never bind directly to the stored entity.",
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

/// Alasan environment ini tidak pernah boleh (Production, tanpa jenis, tidak
/// ada); None bila jenisnya boleh (persetujuan masih perlu dicek).
pub fn env_blocked(project: &Project, env_name: &str) -> Option<String> {
    env_kind(project, env_name).err()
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

/// Payload deteksi saja; tidak ada payload yang mengubah data.
pub const INJECTION_PAYLOADS: [(&str, &str); 5] = [
    ("quote", "'"),
    ("double quote", "\""),
    ("quote pair", "'\""),
    ("template", "{{7*7}}${7*7}"),
    ("markup", super::api::INJECTION_MARKER),
];
/// Request probe injeksi paling banyak per run (baseline tidak dihitung).
pub const MAX_INJECTION: usize = 100;

/// Pindahkan query di URL ke `params` supaya bisa diganti satu per satu.
fn split_query(mut spec: RequestSpec) -> RequestSpec {
    if let Some((base, query)) = spec.url.clone().split_once('?') {
        let query = query.split('#').next().unwrap_or(query);
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let dec = |x: &str| {
                percent_encoding::percent_decode_str(&x.replace('+', " "))
                    .decode_utf8_lossy()
                    .into_owned()
            };
            spec.params.push((dec(k), dec(v)));
        }
        spec.url = base.to_string();
    }
    spec
}

/// Nilai skalar JSON per path (`a.b.0`), untuk membandingkan baseline dan probe.
fn scalars(v: &serde_json::Value, path: &str, out: &mut Vec<(String, serde_json::Value)>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, c) in m {
                scalars(c, &format!("{path}.{k}"), out);
            }
        }
        serde_json::Value::Array(a) => {
            for (i, c) in a.iter().enumerate().take(50) {
                scalars(c, &format!("{path}.{i}"), out);
            }
        }
        other => out.push((path.to_string(), other.clone())),
    }
}

fn json_of(resp: &HttpClientResponse) -> Vec<(String, serde_json::Value)> {
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
        scalars(&v, "$", &mut out);
    }
    out
}

/// Template dievaluasi: nilai 49 di key yang di baseline berisi teks parameter asli.
fn evaluated(
    baseline: &[(String, serde_json::Value)],
    probe: &[(String, serde_json::Value)],
    original: &str,
) -> bool {
    probe.iter().any(|(path, v)| {
        let is_49 = v.as_i64() == Some(49) || v.as_str() == Some("49");
        is_49
            && baseline.iter().any(|(bp, bv)| {
                bp == path
                    && match bv {
                        serde_json::Value::String(s) => s == original,
                        other => other == original,
                    }
            })
    })
}

/// Hanya request GET dengan parameter query; satu parameter sekali, baseline
/// dulu. Body dibuang setelah dibandingkan di memori. Maks 100 probe.
pub fn probe_injection(
    requests: &[SavedRequest],
    env_vars: &HashMap<String, String>,
    a: Option<&Session>,
    send: &dyn Fn(RequestSpec) -> HttpClientResponse,
    pacer: &mut Pacer,
    cancel: &AtomicBool,
) -> (Vec<InjectionFact>, Vec<Skipped>) {
    let mut facts = Vec::new();
    let mut skipped = Vec::new();
    let mut probes = 0usize;
    let mut over = 0usize;
    let mut stop: Option<String> = None;
    let apply = |spec: RequestSpec| match a {
        Some(s) => s.apply(spec),
        None => spec,
    };
    'requests: for r in requests.iter().filter(|r| r.method == HttpMethod::GET) {
        let base = split_query(RequestSpec::from_saved(r).with_vars(env_vars));
        if base.params.is_empty() || !crate::http_tests::unresolved_vars(&base.url).is_empty() {
            continue;
        }
        let base = apply(base);
        if let Err(e) = pacer.acquire(cancel) {
            stop = Some(e);
            break;
        }
        let rb = send(base.clone());
        pacer.record(&rb);
        let fb = super::api::response_facts(&rb);
        let bjson = json_of(&rb);
        drop(rb);
        for i in 0..base.params.len() {
            let (param, original) = base.params[i].clone();
            for (label, payload) in INJECTION_PAYLOADS {
                if probes >= MAX_INJECTION {
                    over += 1;
                    continue;
                }
                if let Err(e) = pacer.acquire(cancel) {
                    stop = Some(e);
                    break 'requests;
                }
                probes += 1;
                let mut spec = base.clone();
                spec.params[i].1 = payload.to_string();
                let rp = send(spec);
                pacer.record(&rp);
                let fp = super::api::response_facts(&rp);
                let pjson = json_of(&rp);
                drop(rp);
                let new_sig = fp
                    .error_signature
                    .clone()
                    .filter(|_| fb.error_signature.is_none());
                let signal = if let Some(sig) = new_sig {
                    Some(sig)
                } else if label == "template" && evaluated(&bjson, &pjson, &original) {
                    Some("evaluated template".to_string())
                } else if fp.status >= 500 && fb.status < 500 {
                    Some("server error".to_string())
                } else if label == "markup" && fp.marker_reflected {
                    Some("reflected markup".to_string())
                } else {
                    None
                };
                if let Some(signal) = signal {
                    facts.push(InjectionFact {
                        target: target_of(r),
                        param: param.clone(),
                        payload: label.to_string(),
                        baseline_status: fb.status,
                        status: fp.status,
                        signal,
                    });
                }
            }
        }
    }
    if let Some(e) = stop {
        skipped.push(skip("API-ACT-004", "query parameters", e));
    }
    if over > 0 {
        skipped.push(skip(
            "API-ACT-004",
            "query parameters",
            format!("{over} probe(s) were not sent (limit of {MAX_INJECTION} per run)"),
        ));
    }
    (facts, skipped)
}

fn injection_severity(signal: &str) -> Severity {
    match signal {
        "sql error" | "stack trace" | "evaluated template" => Severity::High,
        _ => Severity::Medium,
    }
}

/// Awal alasan Skipped bila cleanup suite meninggalkan data; membuat run tidak lengkap.
pub const RESIDUE_REASON: &str = "test data may be left behind";
/// Header penanda langkah target di salinan suite; dilepas sebelum dikirim.
const PROBE_HEADER: &str = "X-Tabular-Probe";

/// ("is_admin", true), ("isAdmin", true), ("role", "admin"), ("admin", true), ("verified", true)
pub fn privileged_fields() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        ("is_admin", serde_json::Value::Bool(true)),
        ("isAdmin", serde_json::Value::Bool(true)),
        ("role", serde_json::Value::String("admin".into())),
        ("admin", serde_json::Value::Bool(true)),
        ("verified", serde_json::Value::Bool(true)),
    ]
}

/// Jalankan salinan suite (hanya `select_for_step`), dengan body JSON objek
/// langkah target ditambah field istimewa yang belum ada. Cleanup suite
/// berlaku; residu → Skipped + run tidak lengkap.
pub fn probe_mass_assignment(
    suite: &HttpTestSuite,
    step_id: &str,
    env_vars: &HashMap<String, String>,
    io: &RunIo,
    cancel: &AtomicBool,
) -> (Option<MassAssignmentFact>, Vec<Skipped>) {
    let mut skipped = Vec::new();
    let label = |step: &str| format!("{} / {step}", suite.name);
    let Some(idx) = suite.step_index(step_id) else {
        skipped.push(skip(
            "API-ACT-005",
            &label(step_id),
            "the chosen step is no longer in the suite".into(),
        ));
        return (None, skipped);
    };
    let step = &suite.steps[idx];
    let method_ok = matches!(
        step.request.method,
        HttpMethod::POST | HttpMethod::PUT | HttpMethod::PATCH
    );
    let body = serde_json::from_str::<serde_json::Value>(&step.request.body_text).ok();
    let Some(serde_json::Value::Object(mut obj)) =
        body.filter(|_| method_ok && step.kind.is_http())
    else {
        skipped.push(skip(
            "API-ACT-005",
            &label(&step.name),
            "the chosen step has no JSON object body".into(),
        ));
        return (None, skipped);
    };
    let mut injected = Vec::new();
    for (k, v) in privileged_fields() {
        if !obj.contains_key(k) {
            obj.insert(k.to_string(), v.clone());
            injected.push((k, v));
        }
    }
    let mut copy = suite.clone();
    copy.steps[idx].request.body_text = serde_json::Value::Object(obj).to_string();
    copy.steps[idx]
        .request
        .headers
        .push((PROBE_HEADER.into(), "mass-assignment".into(), true));
    let captured: RefCell<Option<HttpClientResponse>> = RefCell::new(None);
    let send = |mut spec: RequestSpec| {
        let marked = spec
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(PROBE_HEADER));
        spec.headers
            .retain(|(k, _)| !k.eq_ignore_ascii_case(PROBE_HEADER));
        let r = (io.send)(spec);
        if marked {
            *captured.borrow_mut() = Some(r.clone());
        }
        r
    };
    let probe_io = RunIo {
        send: &send,
        send_parallel: io.send_parallel,
        db: io.db,
        contract: None,
        contract_enforce: false,
        load_ctx: None,
    };
    let scope = RunScope {
        include: Some(crate::http_tests::select_for_step(&copy, idx)),
        ..Default::default()
    };
    let vars = crate::http_tests::initial_vars_with(&copy, env_vars);
    let summary = crate::http_tests::run_suite_with(
        &copy,
        &scope,
        vars,
        &probe_io,
        cancel,
        &AtomicBool::new(false),
        &mut |_| {},
    );
    for r in &summary.residue {
        skipped.push(skip(
            "active",
            &label(&step.name),
            format!("{RESIDUE_REASON}: {}", r.step_name),
        ));
    }
    let Some(resp) = captured.into_inner() else {
        let note = summary
            .results
            .iter()
            .find(|r| r.index == idx)
            .and_then(|r| r.note.clone())
            .unwrap_or_else(|| "a step before it failed".into());
        skipped.push(skip(
            "API-ACT-005",
            &label(&step.name),
            format!("the chosen step did not run: {note}"),
        ));
        return (None, skipped);
    };
    let status = resp.status;
    let json = serde_json::from_str::<serde_json::Value>(&resp.body).ok();
    drop(resp);
    let mut accepted = Vec::new();
    if is_ok(status)
        && let Some(json) = &json
    {
        for (k, v) in &injected {
            let top = json.get(*k) == Some(v);
            let nested = json.get("data").and_then(|d| d.get(*k)) == Some(v);
            if top || nested {
                accepted.push(k.to_string());
            }
        }
    }
    (
        Some(MassAssignmentFact {
            target: target_of(&step.request),
            step: label(&step.name),
            accepted_fields: accepted,
            status,
        }),
        skipped,
    )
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
    // Satu temuan per (request, parameter): sinyal terkuat.
    let mut best: Vec<&InjectionFact> = Vec::new();
    for f in &facts.injection {
        match best
            .iter_mut()
            .find(|b| b.target == f.target && b.param == f.param)
        {
            Some(b) => {
                if injection_severity(&f.signal) > injection_severity(&b.signal) {
                    *b = f;
                }
            }
            None => best.push(f),
        }
    }
    for f in best {
        out.push(finding(
            "API-ACT-004",
            injection_severity(&f.signal),
            format!("{} (parameter {})", f.target, f.param),
            format!(
                "parameter {} with payload '{}': HTTP {} (baseline {}), {}",
                f.param, f.payload, f.status, f.baseline_status, f.signal
            ),
        ));
    }
    for f in &facts.mass_assignment {
        if f.accepted_fields.is_empty() {
            continue;
        }
        out.push(finding(
            "API-ACT-005",
            Severity::High,
            f.target.clone(),
            format!(
                "step {} answered HTTP {} and returned the extra fields Tabular sent: {}",
                f.step,
                f.status,
                f.accepted_fields.join(", ")
            ),
        ));
    }
    (out, skipped)
}

// ─── Rencana dan tahap ─────────────────────────────────────────────────────

/// Bahan stage Active yang sudah diperiksa gerbangnya (dibuat hanya oleh
/// pemanggil yang lolos [`allowed`]).
#[derive(Debug, Clone)]
pub struct ActivePlan {
    pub login: HttpTestStep,
    pub mass_assignment: Vec<(HttpTestSuite, String)>,
    pub rate_limit_request: Option<SavedRequest>,
}

/// Susun rencana dari pengaturan project: request login (pilihan atau yang
/// terdeteksi), langkah mass assignment, request rate limit. Murni.
pub fn build_plan(
    settings: &AuditSettings,
    requests: &[SavedRequest],
    suites: &[HttpTestSuite],
) -> Result<ActivePlan, String> {
    let catalog = crate::http_tests::FolderCatalog {
        folder_id: String::new(),
        folder_name: String::new(),
        base_var: String::new(),
        base_url: String::new(),
        requests: requests.to_vec(),
    };
    let catalogs = [catalog];
    let candidates = crate::http_test_quick::detect_login_requests(&catalogs);
    let chosen = match settings.active.login_request_id.as_deref() {
        Some(id) => candidates
            .iter()
            .find(|c| c.request_id == id)
            .cloned()
            .or_else(|| {
                requests
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| crate::http_test_quick::candidate_for(&catalogs[0], r))
            }),
        None => candidates.first().cloned(),
    }
    .ok_or_else(|| {
        "no sign-in request was found; choose one in Project > Security Audit > Active API tests"
            .to_string()
    })?;
    let req = requests
        .iter()
        .find(|r| r.id == chosen.request_id)
        .ok_or_else(|| "the chosen sign-in request no longer exists".to_string())?;
    // Tanpa kunci field kredensial yang dikenali (mis. request pilihan tangan
    // yang tidak terdeteksi) dan tanpa placeholder, kredensial literalnya
    // ikut terkirim untuk akun B (BOLA palsu, burst ke akun asli).
    let keys_known = chosen.user_key.is_some() || chosen.pass_key.is_some();
    if !keys_known && !mentions_login_vars(req) {
        return Err(format!(
            "the chosen sign-in request has no {{{{{LOGIN_USER_VAR}}}}} or {{{{{LOGIN_PASSWORD_VAR}}}}} placeholder; put {{{{{LOGIN_USER_VAR}}}}} and {{{{{LOGIN_PASSWORD_VAR}}}}} in the sign-in request"
        ));
    }
    let login = crate::http_test_quick::login_step(&catalogs[0], req, &chosen, None);
    let mass_assignment = settings
        .active
        .mass_assignment
        .iter()
        .filter_map(|(sid, step)| {
            suites
                .iter()
                .find(|s| &s.id == sid)
                .map(|s| (s.clone(), step.clone()))
        })
        .collect();
    let rate_limit_request = settings
        .active
        .rate_limit_request_id
        .as_deref()
        .and_then(|id| requests.iter().find(|r| r.id == id).cloned());
    Ok(ActivePlan {
        login,
        mass_assignment,
        rate_limit_request,
    })
}

/// Request memuat `{{login_user}}` atau `{{login_password}}` di mana pun
/// (URL, header, body, form, auth).
fn mentions_login_vars(r: &SavedRequest) -> bool {
    let text = serde_json::to_string(r).unwrap_or_default();
    crate::http_tests::unresolved_vars(&text)
        .iter()
        .any(|v| v == LOGIN_USER_VAR || v == LOGIN_PASSWORD_VAR)
}

/// Request GET pertama tanpa variabel yang belum terisi (untuk burst baca).
fn first_plain_get(
    requests: &[SavedRequest],
    env_vars: &HashMap<String, String>,
) -> Option<SavedRequest> {
    requests
        .iter()
        .filter(|r| r.method == HttpMethod::GET)
        .find(|r| {
            let spec = RequestSpec::from_saved(r).with_vars(env_vars);
            crate::http_tests::unresolved_vars(&spec.url).is_empty()
        })
        .cloned()
}

// ─── Batas origin ──────────────────────────────────────────────────────────

/// Origin `scheme://host[:port]` huruf kecil dari URL absolut; port bawaan
/// (80/443) dibuang. None bila bukan URL absolut atau host masih memuat `{{x}}`.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host).to_ascii_lowercase();
    let host = match (scheme.as_str(), host.rsplit_once(':')) {
        ("https", Some((h, "443"))) | ("http", Some((h, "80"))) => h.to_string(),
        _ => host.clone(),
    };
    if host.is_empty() || host.contains("{{") {
        return None;
    }
    Some(format!("{scheme}://{host}"))
}

/// Host tanpa port (`api.example.com:8443` → `api.example.com`).
fn without_port(host: &str) -> &str {
    host.rsplit_once(':')
        .filter(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        .map_or(host, |(h, _)| h)
}

/// Bagian origin dari templat URL: skema dan host (`https://{{host}}:8080`)
/// atau token di depan path (`{{base_url}}` dari `{{base_url}}/orders`).
fn origin_part(template: &str) -> &str {
    let t = template.trim_start();
    let cut = |s: &str| s.find(['/', '?', '#']).unwrap_or(s.len());
    match t.find("://") {
        Some(i) if !t[..i].contains(['/', '?', '#']) => &t[..i + 3 + cut(&t[i + 3..])],
        _ => &t[..cut(t)],
    }
}

/// Tanda origin di satu nilai variabel Production: origin lengkap, host,
/// host tanpa port; nilai tanpa skema yang mirip host juga dicatat.
fn production_marks(value: &str, out: &mut BTreeSet<String>) {
    let v = value.trim();
    if v.is_empty() || v.contains("{{") || v.contains(char::is_whitespace) {
        return;
    }
    let host = match origin_of(v) {
        Some(origin) => {
            let host = origin.split_once("://").map_or("", |(_, h)| h).to_string();
            out.insert(origin);
            host
        }
        None if !v.contains("://") => v
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase(),
        None => return,
    };
    if host.contains('.') || host.starts_with("localhost") {
        out.insert(without_port(&host).to_string());
        out.insert(host);
    }
}

/// Batas origin uji aktif: hanya origin dari variabel environment yang
/// disetujui, tidak pernah origin yang tercatat di environment Production.
#[derive(Debug, Clone, Default)]
pub struct OriginScope {
    /// Nama variabel yang didefinisikan environment yang disetujui.
    pub env_keys: BTreeSet<String>,
    /// Nilai variabel environment yang disetujui (untuk resolusi URL).
    pub env_vars: HashMap<String, String>,
    /// Origin dan host di nilai variabel semua environment Production project.
    pub production: BTreeSet<String>,
}

impl OriginScope {
    /// Dari project: kunci variabel environment `env_name`, nilainya
    /// (`env_vars`, sudah dengan secret), dan nilai variabel biasa semua
    /// environment Production (secret tidak dibaca dari keychain di sini).
    pub fn for_project(
        project: &Project,
        env_name: Option<&str>,
        env_vars: &HashMap<String, String>,
    ) -> Self {
        let env_keys: BTreeSet<String> = env_name
            .and_then(|n| project.env(n))
            .map(|e| {
                e.variables
                    .iter()
                    .map(|v| v.key.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let mut production = BTreeSet::new();
        for env in project
            .environments
            .iter()
            .filter(|e| e.environment() == Some(Environment::Production))
        {
            for v in &env.variables {
                production_marks(&v.value, &mut production);
            }
        }
        Self {
            env_keys,
            env_vars: env_vars.clone(),
            production,
        }
    }
}

/// Boleh-tidaknya URL (templat `{{x}}`) diprobe. Origin hasil resolusi dengan
/// variabel environment yang disetujui harus berasal dari environment itu:
/// bagian origin templat memakai `{{var}}` milik environment tersebut, atau
/// origin sama dengan origin di salah satu nilai variabelnya. Origin yang
/// tercatat di environment Production mana pun selalu ditolak. Murni.
pub fn probe_origin_allowed(url_template: &str, scope: &OriginScope) -> Result<(), String> {
    let resolved = crate::http_tests::substitute_known(url_template, &scope.env_vars);
    let origin = origin_of(&resolved).ok_or_else(|| {
        "the URL has no absolute origin with the consented environment's variables".to_string()
    })?;
    let host = origin.split_once("://").map_or("", |(_, h)| h);
    if scope.production.contains(&origin)
        || scope.production.contains(host)
        || scope.production.contains(without_port(host))
    {
        return Err(format!(
            "{origin} is used by a Production environment of this project"
        ));
    }
    let from_var = crate::http_tests::unresolved_vars(origin_part(url_template))
        .iter()
        .any(|k| scope.env_keys.contains(k));
    let from_value = scope
        .env_vars
        .iter()
        .filter(|(k, _)| scope.env_keys.contains(k.as_str()))
        .filter_map(|(_, v)| origin_of(v))
        .any(|o| o == origin);
    if from_var || from_value {
        Ok(())
    } else {
        Err(format!(
            "{origin} does not come from the consented environment's variables"
        ))
    }
}

/// Batasi rencana dan request ke origin yang boleh ([`probe_origin_allowed`]).
/// None bila request login sendiri di luar batas: tahap tidak mengirim apa pun.
pub fn limit_to_origins(
    plan: &ActivePlan,
    requests: &[SavedRequest],
    scope: &OriginScope,
) -> (Option<(ActivePlan, Vec<SavedRequest>)>, Vec<Skipped>) {
    let mut skipped = Vec::new();
    if let Err(e) = probe_origin_allowed(&plan.login.request.url, scope) {
        skipped.push(skip(
            "active",
            "all",
            format!(
                "the sign-in request is outside the consented environment, nothing was sent: {e}"
            ),
        ));
        return (None, skipped);
    }
    let mut kept = Vec::new();
    for r in requests {
        match probe_origin_allowed(&r.url, scope) {
            Ok(()) => kept.push(r.clone()),
            Err(e) => skipped.push(skip("active", &target_of(r), format!("not probed: {e}"))),
        }
    }
    let mut limited = plan.clone();
    if let Some(r) = &plan.rate_limit_request
        && let Err(e) = probe_origin_allowed(&r.url, scope)
    {
        skipped.push(skip(
            "API-ACT-002",
            &target_of(r),
            format!("the chosen rate limit request was not used: {e}"),
        ));
        limited.rate_limit_request = None;
    }
    limited.mass_assignment.retain(|(suite, _)| {
        // Variabel suite yang tidak kosong menimpa environment saat run.
        let overrides: HashMap<String, String> = suite
            .variables
            .iter()
            .filter(|(k, v)| !k.trim().is_empty() && !v.is_empty())
            .map(|(k, v)| (k.trim().to_string(), v.clone()))
            .collect();
        let mut suite_scope = scope.clone();
        for k in overrides.keys() {
            suite_scope.env_keys.remove(k);
        }
        let refused = suite
            .steps
            .iter()
            .filter(|s| s.enabled && s.kind.is_http())
            .find_map(|s| {
                let url = crate::http_tests::substitute_known(&s.request.url, &overrides);
                probe_origin_allowed(&url, &suite_scope).err()
            });
        match refused {
            Some(e) => {
                skipped.push(skip(
                    "API-ACT-005",
                    &suite.name,
                    format!("the suite was not run: {e}"),
                ));
                false
            }
            None => true,
        }
    });
    (Some((limited, kept)), skipped)
}

/// Tahap Active lengkap: login A dan B, lalu BOLA, rate limit, injeksi dan
/// mass assignment, berbagi satu [`Pacer`].
pub fn run_active(
    plan: &ActivePlan,
    requests: &[SavedRequest],
    env_vars: &HashMap<String, String>,
    send: &(dyn Fn(RequestSpec) -> HttpClientResponse + Sync),
    run_id: &str,
    cancel: &AtomicBool,
) -> ActiveFacts {
    let mut facts = ActiveFacts::default();
    let mut pacer = Pacer::new(ACTIVE_BUDGET, ACTIVE_RPS);
    let sign = |b: bool, pacer: &mut Pacer| -> Result<Session, String> {
        pacer.acquire(cancel)?;
        sign_in(&plan.login, env_vars, b, send)
    };
    let a = sign(false, &mut pacer);
    let b = sign(true, &mut pacer);
    match &a {
        Ok(a) => {
            let (bola, sk) = probe_bola(
                requests,
                env_vars,
                a,
                b.as_ref().map_err(|e| e.clone()),
                send,
                &mut pacer,
                cancel,
            );
            facts.bola = bola;
            facts.skipped.extend(sk);
        }
        Err(e) => facts.skipped.push(skip(
            "API-ACT-001",
            "object access",
            format!("account A could not sign in: {e}"),
        )),
    }
    let a = a.ok();
    match pacer.reserve(2 * RATE_BURST, cancel) {
        Ok(()) => {
            let read = plan
                .rate_limit_request
                .clone()
                .or_else(|| first_plain_get(requests, env_vars));
            let (rl, sk) = probe_rate_limit(
                Some(&plan.login),
                read.as_ref(),
                a.as_ref(),
                env_vars,
                send,
                cancel,
                run_id,
            );
            facts.rate_limit = rl;
            facts.skipped.extend(sk);
        }
        Err(e) => facts.skipped.push(skip("API-ACT-002", "login", e)),
    }
    let (inj, sk) = probe_injection(requests, env_vars, a.as_ref(), send, &mut pacer, cancel);
    facts.injection = inj;
    facts.skipped.extend(sk);
    for (suite, step) in &plan.mass_assignment {
        if let Err(e) = pacer.reserve(suite.steps.len().max(1), cancel) {
            facts.skipped.push(skip("API-ACT-005", &suite.name, e));
            break;
        }
        let io = RunIo {
            send,
            send_parallel: Some(send),
            db: None,
            contract: None,
            contract_enforce: false,
            load_ctx: None,
        };
        let (fact, sk) = probe_mass_assignment(suite, step, env_vars, &io, cancel);
        facts.mass_assignment.extend(fact);
        facts.skipped.extend(sk);
    }
    facts.requests_sent = pacer.used();
    facts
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

    fn search_request() -> SavedRequest {
        SavedRequest {
            id: "q1".into(),
            method: HttpMethod::GET,
            url: "https://api.test/search?q=shoes".into(),
            ..Default::default()
        }
    }

    fn param_q(spec: &RequestSpec) -> String {
        spec.params
            .iter()
            .find(|(k, _)| k == "q")
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    fn inject(
        requests: &[SavedRequest],
        send: &dyn Fn(RequestSpec) -> HttpClientResponse,
    ) -> (Vec<InjectionFact>, Vec<Finding>) {
        let mut pacer = Pacer::new(ACTIVE_BUDGET, 1000);
        let (facts, _) = probe_injection(
            requests,
            &env_vars(),
            None,
            send,
            &mut pacer,
            &AtomicBool::new(false),
        );
        let (f, _) = check_active(&ActiveFacts {
            injection: facts.clone(),
            ..Default::default()
        });
        (facts, f)
    }

    #[test]
    fn quote_causing_sql_error_is_high() {
        let send = |spec: RequestSpec| {
            if param_q(&spec).contains('\'') {
                HttpClientResponse {
                    status: 500,
                    body: "You have an error in your SQL syntax near 'shoes".into(),
                    ..Default::default()
                }
            } else {
                ok(r#"{"items":[]}"#)
            }
        };
        let (facts, f) = inject(&[search_request()], &send);
        assert!(
            facts
                .iter()
                .any(|x| x.payload == "quote" && x.signal == "sql error")
        );
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::High);
        assert!(f[0].evidence.contains("sql error"), "{}", f[0].evidence);
        assert!(f[0].evidence.starts_with("parameter q with payload '"));
    }

    #[test]
    fn reflected_markup_only_in_html() {
        let echo = |html: bool| {
            move |spec: RequestSpec| HttpClientResponse {
                status: 200,
                body: format!("<p>{}</p>", param_q(&spec)),
                headers: vec![(
                    "content-type".into(),
                    if html {
                        "text/html"
                    } else {
                        "application/json"
                    }
                    .into(),
                )],
                ..Default::default()
            }
        };
        let (facts, f) = inject(&[search_request()], &echo(true));
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].signal, "reflected markup");
        assert_eq!(f[0].severity, Severity::Medium);
        let (facts, _) = inject(&[search_request()], &echo(false));
        assert!(facts.is_empty());
    }

    #[test]
    fn no_signal_no_finding() {
        let (facts, f) = inject(&[search_request()], &|_| ok(r#"{"items":[]}"#));
        assert!(facts.is_empty() && f.is_empty());
    }

    #[test]
    fn only_get_requests_with_query_are_probed() {
        let mut post = search_request();
        post.method = HttpMethod::POST;
        let no_query = SavedRequest {
            id: "n".into(),
            method: HttpMethod::GET,
            url: "https://api.test/items".into(),
            ..Default::default()
        };
        let sent = RefCell::new(0usize);
        let send = |_spec: RequestSpec| {
            *sent.borrow_mut() += 1;
            ok("{}")
        };
        inject(&[post, no_query], &send);
        assert_eq!(*sent.borrow(), 0);
        inject(&[search_request()], &send);
        // Baseline + lima payload.
        assert_eq!(*sent.borrow(), 1 + INJECTION_PAYLOADS.len());
    }

    fn user_suite(with_cleanup: bool) -> HttpTestSuite {
        use crate::http_tests::{Extract, StepPhase};
        let mut create = HttpTestStep {
            id: "create".into(),
            name: "Create user".into(),
            phase: StepPhase::Test,
            request: SavedRequest {
                method: HttpMethod::POST,
                url: "https://api.test/users".into(),
                body_text: r#"{"name":"x"}"#.into(),
                ..Default::default()
            },
            enabled: true,
            ..Default::default()
        };
        let mut steps = Vec::new();
        if with_cleanup {
            create.extract.push(Extract {
                var: "user_id".into(),
                from: "json:$.id".into(),
            });
        }
        steps.push(create);
        if with_cleanup {
            steps.push(HttpTestStep {
                id: "delete".into(),
                name: "Delete user".into(),
                phase: StepPhase::Cleanup,
                cleanup_for: Some("create".into()),
                request: SavedRequest {
                    method: HttpMethod::DELETE,
                    url: "https://api.test/users/{{user_id}}".into(),
                    ..Default::default()
                },
                assertions: vec![crate::http_tests::Assertion {
                    target: "status".into(),
                    op: crate::http_tests::AssertOp::LessThan,
                    value: "300".into(),
                }],
                enabled: true,
                ..Default::default()
            });
        }
        HttpTestSuite {
            id: "s1".into(),
            name: "Users".into(),
            steps,
            ..Default::default()
        }
    }

    #[test]
    fn mass_assignment_detects_echoed_role() {
        let send = |spec: RequestSpec| {
            assert!(!spec.headers.iter().any(|(k, _)| k == PROBE_HEADER));
            HttpClientResponse {
                status: 201,
                body: spec.body_text.clone(),
                headers: vec![("content-type".into(), "application/json".into())],
                ..Default::default()
            }
        };
        let io = RunIo::http(&send);
        let (fact, skipped) = probe_mass_assignment(
            &user_suite(false),
            "create",
            &env_vars(),
            &io,
            &AtomicBool::new(false),
        );
        assert!(skipped.is_empty(), "{skipped:?}");
        let fact = fact.unwrap();
        assert!(fact.accepted_fields.contains(&"role".to_string()));
        let (f, _) = check_active(&ActiveFacts {
            mass_assignment: vec![fact],
            ..Default::default()
        });
        assert_eq!(f[0].check, "API-ACT-005");
        assert!(f[0].evidence.contains("role"));
    }

    #[test]
    fn mass_assignment_residue_makes_run_incomplete() {
        let send = |spec: RequestSpec| {
            if spec.method == HttpMethod::DELETE {
                HttpClientResponse {
                    status: 500,
                    ..Default::default()
                }
            } else {
                ok(r#"{"id":"u-77","name":"x"}"#)
            }
        };
        let io = RunIo::http(&send);
        let (_, skipped) = probe_mass_assignment(
            &user_suite(true),
            "create",
            &env_vars(),
            &io,
            &AtomicBool::new(false),
        );
        assert!(
            skipped
                .iter()
                .any(|s| s.check == "active" && s.reason.starts_with(RESIDUE_REASON)),
            "{skipped:?}"
        );
        let run = super::super::model::AuditRun {
            skipped,
            ..Default::default()
        };
        assert!(run.incomplete());
    }

    fn with_base(name: &str, kind: Environment, url: &str) -> ProjectEnv {
        let mut e = ProjectEnv::new(name, Some(kind));
        e.variables.push(crate::project::EnvVar {
            key: "base_url".into(),
            value: url.into(),
            ..Default::default()
        });
        e
    }

    /// Staging (`base_url` = https://staging.shop.test) dan Production
    /// (`base_url` = https://api.company.com).
    fn shop_scope(staging_url: &str) -> OriginScope {
        let p = Project {
            id: "p1".into(),
            name: "Shop".into(),
            environments: vec![
                with_base("Staging", Environment::Staging, staging_url),
                with_base("Live", Environment::Production, "https://api.company.com"),
            ],
            ..Default::default()
        };
        let vars = p.env_vars_with("Staging", |_| None);
        OriginScope::for_project(&p, Some("Staging"), &vars)
    }

    #[test]
    fn origin_hard_coded_production_host_is_refused() {
        let scope = shop_scope("https://staging.shop.test");
        let err =
            probe_origin_allowed("https://api.company.com/orders/{{id}}", &scope).unwrap_err();
        assert!(err.contains("Production"), "{err}");
        // Port bawaan dan huruf besar tidak mengelabui.
        assert!(probe_origin_allowed("HTTPS://API.company.com:443/x", &scope).is_err());
        // Host keras lain yang bukan dari environment juga ditolak.
        let err = probe_origin_allowed("https://other.example/orders", &scope).unwrap_err();
        assert!(err.contains("does not come from"), "{err}");
    }

    #[test]
    fn origin_from_staging_variable_is_allowed() {
        let scope = shop_scope("https://staging.shop.test");
        assert_eq!(
            probe_origin_allowed("{{base_url}}/orders/{{id}}", &scope),
            Ok(())
        );
        assert_eq!(probe_origin_allowed("{{ base_url }}?q=1", &scope), Ok(()));
        // Host keras yang sama dengan nilai variabel Staging juga boleh.
        assert_eq!(
            probe_origin_allowed("https://staging.shop.test/orders", &scope),
            Ok(())
        );
        // Variabel tanpa nilai: tidak ada origin, ditolak.
        assert!(probe_origin_allowed("{{api_host}}/orders", &scope).is_err());
        // Tanpa environment yang disetujui: semua ditolak.
        let none = OriginScope::default();
        assert!(probe_origin_allowed("https://staging.shop.test/orders", &none).is_err());
    }

    #[test]
    fn origin_of_production_refused_even_when_staging_has_it() {
        // Staging salah konfigurasi: base_url menunjuk host Production.
        let scope = shop_scope("https://api.company.com");
        assert!(
            probe_origin_allowed("https://api.company.com/orders", &scope)
                .unwrap_err()
                .contains("Production")
        );
        assert!(
            probe_origin_allowed("{{base_url}}/orders", &scope)
                .unwrap_err()
                .contains("Production")
        );
    }

    #[test]
    fn limit_to_origins_drops_outside_requests_and_suites() {
        let scope = shop_scope("https://staging.shop.test");
        let mut login = login_step();
        login.request.url = "{{base_url}}/login".into();
        let step = |url: &str| HttpTestStep {
            id: "s1".into(),
            enabled: true,
            request: SavedRequest {
                method: HttpMethod::POST,
                url: url.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let suite = |id: &str, url: &str, vars: Vec<(String, String)>| HttpTestSuite {
            id: id.into(),
            name: id.into(),
            variables: vars,
            steps: vec![step(url)],
            ..Default::default()
        };
        let plan = ActivePlan {
            login,
            mass_assignment: vec![
                (suite("ok", "{{base_url}}/users", vec![]), "s1".into()),
                (
                    suite("hard", "https://api.company.com/users", vec![]),
                    "s1".into(),
                ),
                // Variabel suite menimpa base_url environment ke Production.
                (
                    suite(
                        "override",
                        "{{base_url}}/users",
                        vec![("base_url".into(), "https://api.company.com".into())],
                    ),
                    "s1".into(),
                ),
            ],
            rate_limit_request: Some(SavedRequest {
                id: "rl".into(),
                method: HttpMethod::GET,
                url: "https://api.company.com/health".into(),
                ..Default::default()
            }),
        };
        let requests = vec![
            SavedRequest {
                id: "a".into(),
                method: HttpMethod::GET,
                url: "{{base_url}}/orders/{{id}}".into(),
                ..Default::default()
            },
            SavedRequest {
                id: "b".into(),
                method: HttpMethod::GET,
                url: "https://api.company.com/orders/{{id}}".into(),
                ..Default::default()
            },
        ];
        let (limited, skipped) = limit_to_origins(&plan, &requests, &scope);
        let (plan2, kept) = limited.expect("login is inside the environment");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, "a");
        assert!(plan2.rate_limit_request.is_none());
        let names: Vec<&str> = plan2
            .mass_assignment
            .iter()
            .map(|(s, _)| s.id.as_str())
            .collect();
        assert_eq!(names, ["ok"]);
        assert!(skipped.iter().any(|s| s.check == "active"));
        assert!(skipped.iter().any(|s| s.check == "API-ACT-002"));
        assert_eq!(
            skipped.iter().filter(|s| s.check == "API-ACT-005").count(),
            2
        );

        // Login di luar batas: tidak ada rencana sama sekali.
        let mut outside = plan.clone();
        outside.login.request.url = "https://api.company.com/login".into();
        let (limited, skipped) = limit_to_origins(&outside, &requests, &scope);
        assert!(limited.is_none());
        assert!(skipped[0].reason.contains("sign-in request is outside"));
    }

    #[test]
    fn hand_picked_login_without_placeholders_is_refused() {
        // Tidak terdeteksi (GET, tanpa kata login, tanpa field kredensial).
        let literal = SavedRequest {
            id: "auth".into(),
            method: HttpMethod::GET,
            url: "https://api.test/session?u=alice&p=secret".into(),
            ..Default::default()
        };
        let mut settings = AuditSettings::default();
        settings.active.login_request_id = Some("auth".into());
        let err = build_plan(&settings, std::slice::from_ref(&literal), &[]).unwrap_err();
        assert!(err.contains("{{login_user}}"), "{err}");
        assert!(err.contains("{{login_password}}"), "{err}");

        // Dengan placeholder: rencana jadi.
        let mut placeholder = literal.clone();
        placeholder.url = "https://api.test/session?u={{login_user}}&p={{login_password}}".into();
        let plan = build_plan(&settings, &[placeholder], &[]).expect("plan");
        assert!(plan.login.request.url.contains("{{login_user}}"));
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
