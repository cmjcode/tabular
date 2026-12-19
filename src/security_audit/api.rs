//! Probe REST API yang read-only dan cek keamanannya. Hanya request GET/HEAD
//! yang sudah tersimpan yang dikirim; request lain diperiksa statis.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use super::db_checks::{CheckInfo, finding_from, list_some};
use super::model::{Category, Finding, Scope, Severity, Skipped};
use crate::http_collection::{HttpWorkspace, SavedRequest};
use crate::http_send::RequestSpec;
use crate::models::structs::{HttpAuthType, HttpClientResponse};

pub const MAX_PROBES: usize = 200;
pub const ORIGIN_PROBE: &str = "https://audit.invalid";
/// Bagian body yang dibaca untuk nama kunci JSON dan tanda error.
const MAX_BODY_BYTES: usize = 256 * 1024;
const MAX_JSON_KEYS: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponseFacts {
    pub status: u16,
    /// Nama huruf kecil; nilai sudah lewat `redact_headers` (Set-Cookie hanya nama + atribut).
    pub headers: Vec<(String, String)>,
    /// Nama kunci JSON (semua tingkat, unik, terurut, maks 200), tanpa nilai.
    pub json_keys: Vec<String>,
    /// "stack trace" | "sql error" | "debug page"
    pub error_signature: Option<String>,
    /// Kegagalan transport.
    pub error: Option<String>,
    /// Penanda probe injeksi markup muncul tanpa di-escape di body `text/html`.
    #[serde(default)]
    pub marker_reflected: bool,
}

impl ResponseFacts {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn answered(&self) -> bool {
        self.error.is_none() && self.status > 0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestFact {
    pub request_id: String,
    pub name: String,
    pub method: String,
    /// `redact_url`, variabel sudah diisi.
    pub url: String,
    /// Path tanpa query.
    pub path: String,
    /// "none" | "inherit" | "bearer" | "basic" | "api_key" | "other"
    pub auth: String,
    /// Token/password ditulis langsung, bukan `{{variabel}}`.
    pub literal_secret: bool,
    /// Variabel `{{x}}` yang tidak punya nilai.
    pub unresolved: Vec<String>,
    /// None = tidak dikirim.
    pub with_auth: Option<ResponseFacts>,
    pub without_auth: Option<ResponseFacts>,
}

impl RequestFact {
    pub fn target(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    pub fn origin(&self) -> Option<String> {
        origin_of(&self.url)
    }

    fn responses(&self) -> impl Iterator<Item = &ResponseFacts> {
        self.with_auth.iter().chain(self.without_auth.iter())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiFacts {
    pub requests: Vec<RequestFact>,
    /// method, path, file:line
    pub routes: Vec<(String, String, String)>,
    pub skipped: Vec<Skipped>,
    /// Fakta TLS per origin HTTPS (diisi tahap API bila probing diizinkan).
    #[serde(default)]
    pub tls: Vec<super::tls::TlsFacts>,
}

/// Request di workspace HTTP milik project.
pub fn project_requests(
    project: &crate::project::Project,
    workspaces: &[HttpWorkspace],
) -> Vec<SavedRequest> {
    let Some(ws_id) = project.http_workspace_id.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ws in workspaces.iter().filter(|w| w.id == ws_id) {
        out.extend(ws.requests.iter().cloned());
        for f in &ws.folders {
            out.extend(f.all_requests().into_iter().cloned());
        }
    }
    // "Inherit from Parent" memakai auth folder/collection, sama seperti saat
    // request dikirim dari tab; tanpa ini cek dengan-auth terkirim tanpa auth.
    out.iter()
        .map(|r| crate::http_collection::with_inherited_auth(r, workspaces))
        .collect()
}

pub fn is_safe_method(method: &str) -> bool {
    matches!(method.to_ascii_uppercase().as_str(), "GET" | "HEAD")
}

fn is_credential_header(name: &str, api_key_name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    matches!(
        l.as_str(),
        "authorization" | "cookie" | "x-api-key" | "proxy-authorization"
    ) || (!api_key_name.trim().is_empty() && name.eq_ignore_ascii_case(api_key_name.trim()))
}

/// Buang semua kredensial: tanpa auth, token kosong, header kredensial dibuang.
pub fn strip_auth(mut spec: RequestSpec, api_key_name: &str) -> RequestSpec {
    spec.auth_type = HttpAuthType::NoAuth;
    spec.bearer_token.clear();
    spec.basic_user.clear();
    spec.basic_pass.clear();
    spec.api_key_value.clear();
    spec.auth = Default::default();
    spec.headers
        .retain(|(k, _)| !is_credential_header(k, api_key_name));
    spec
}

fn auth_label(t: &HttpAuthType) -> &'static str {
    match t {
        HttpAuthType::NoAuth => "none",
        HttpAuthType::InheritParent => "inherit",
        HttpAuthType::BearerToken | HttpAuthType::JwtBearer => "bearer",
        HttpAuthType::BasicAuth | HttpAuthType::DigestAuth => "basic",
        HttpAuthType::ApiKey => "api_key",
        _ => "other",
    }
}

/// Nama kunci JSON di semua tingkat.
fn json_keys(v: &serde_json::Value, out: &mut BTreeSet<String>) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                if out.len() < MAX_JSON_KEYS {
                    out.insert(k.clone());
                }
                json_keys(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for i in items {
                json_keys(i, out);
            }
        }
        _ => {}
    }
}

fn body_prefix(body: &str) -> &str {
    if body.len() <= MAX_BODY_BYTES {
        return body;
    }
    let mut end = MAX_BODY_BYTES;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    &body[..end]
}

pub(crate) fn error_signature(body: &str) -> Option<String> {
    let b = body_prefix(body);
    let lower = b.to_ascii_lowercase();
    const STACK: &[&str] = &[
        "traceback (most recent call last)",
        "exception in thread",
        "\n\tat java.",
        "\n    at java.",
        "stack trace:",
        "unhandled exception",
        "goroutine 1 [running]",
        "panicked at",
    ];
    const SQL: &[&str] = &[
        "you have an error in your sql syntax",
        "sqlstate[",
        "syntax error at or near",
        "unterminated quoted string",
        "ora-00933",
        "ora-01756",
        "sqlite3.operationalerror",
        "incorrect syntax near",
    ];
    const DEBUG: &[&str] = &[
        "werkzeug debugger",
        "whoops! there was an error",
        "you're seeing this error because you have <code>debug = true</code>",
        "laravel.log",
        "<title>action controller: exception caught</title>",
    ];
    if SQL.iter().any(|m| lower.contains(m)) {
        Some("sql error".into())
    } else if STACK.iter().any(|m| lower.contains(m)) {
        Some("stack trace".into())
    } else if DEBUG.iter().any(|m| lower.contains(m)) {
        Some("debug page".into())
    } else {
        None
    }
}

/// Pesan galat transport (reqwest menyertakan URL lengkap) tanpa kredensial
/// di URL: userinfo dan nilai query disamarkan.
pub(crate) fn redact_error(message: &str) -> String {
    static URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"[A-Za-z][A-Za-z0-9+.\-]*://[^\s)'"<>]+"#).expect("pola URL valid")
    });
    URL.replace_all(message, |c: &regex::Captures| {
        crate::http_ai::redact_url(c.get(0).map_or("", |m| m.as_str()))
    })
    .into_owned()
}

/// Fakta respons tanpa nilai body, cookie, atau header rahasia.
pub fn response_facts(resp: &HttpClientResponse) -> ResponseFacts {
    let lowered: Vec<(String, String)> = resp
        .headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();
    let headers = crate::http_tests::redact_headers(&lowered);
    let is_json = lowered
        .iter()
        .any(|(k, v)| k == "content-type" && v.to_ascii_lowercase().contains("json"));
    let mut keys = BTreeSet::new();
    if is_json && let Ok(v) = serde_json::from_str::<serde_json::Value>(body_prefix(&resp.body)) {
        json_keys(&v, &mut keys);
    }
    ResponseFacts {
        status: resp.status,
        headers,
        json_keys: keys.into_iter().collect(),
        error_signature: error_signature(&resp.body),
        error: resp.error.as_deref().map(redact_error),
        marker_reflected: lowered.iter().any(|(k, v)| {
            k == "content-type" && v.trim().to_ascii_lowercase().starts_with("text/html")
        }) && body_prefix(&resp.body).contains(INJECTION_MARKER),
    }
}

/// Penanda markup probe injeksi (Active API); tidak pernah dieksekusi.
pub const INJECTION_MARKER: &str = "<tabular-probe-7x>";

/// Nama variabel `{{x}}` yang masih tersisa di teks.
fn placeholders(text: &str, out: &mut BTreeSet<String>) {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let name = after[..end].trim();
        if !name.is_empty() {
            out.insert(name.to_string());
        }
        rest = &after[end + 2..];
    }
}

fn unresolved_in(spec: &RequestSpec) -> Vec<String> {
    let mut out = BTreeSet::new();
    placeholders(&spec.url, &mut out);
    for (k, v) in spec.params.iter().chain(spec.headers.iter()) {
        placeholders(k, &mut out);
        placeholders(v, &mut out);
    }
    for f in [
        &spec.bearer_token,
        &spec.basic_user,
        &spec.basic_pass,
        &spec.api_key_name,
        &spec.api_key_value,
    ] {
        placeholders(f, &mut out);
    }
    out.into_iter().collect()
}

/// Rahasia literal di request tersimpan (sebelum variabel diisi).
pub(crate) fn has_literal_secret(req: &SavedRequest) -> bool {
    let literal = |v: &str| !v.trim().is_empty() && !v.contains("{{");
    let by_auth = match req.auth_type {
        HttpAuthType::BearerToken | HttpAuthType::JwtBearer => literal(&req.bearer_token),
        HttpAuthType::BasicAuth | HttpAuthType::DigestAuth => literal(&req.basic_pass),
        HttpAuthType::ApiKey => literal(&req.api_key_value),
        _ => false,
    };
    by_auth
        || req.headers.iter().any(|(k, v, en)| {
            *en && is_credential_header(k, &req.api_key_name) && {
                // "Bearer {{token}}" bukan literal; "Bearer abc" literal.
                let value = v.trim();
                let token = value.split_whitespace().last().unwrap_or(value);
                literal(token)
            }
        })
}

/// `scheme://host[:port]` dari URL absolut.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    if host.is_empty() {
        return None;
    }
    Some(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        host.to_ascii_lowercase()
    ))
}

fn host_of(origin: &str) -> &str {
    let host = origin.split_once("://").map(|(_, h)| h).unwrap_or(origin);
    if host.starts_with('[') {
        return host.split(']').next().map(|h| &h[1..]).unwrap_or(host);
    }
    host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
}

/// Path tanpa query dari URL (absolut atau dengan variabel di depan).
fn path_of(url: &str) -> String {
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    let after_scheme = match no_query.split_once("://") {
        Some((_, rest)) => rest.find('/').map(|i| &rest[i..]).unwrap_or("/"),
        None => match no_query.find("}}") {
            // "{{base}}/d" -> "/d"
            Some(i) if no_query.starts_with("{{") => &no_query[i + 2..],
            _ => no_query,
        },
    };
    if after_scheme.is_empty() {
        "/".into()
    } else if after_scheme.starts_with('/') {
        after_scheme.to_string()
    } else {
        format!("/{after_scheme}")
    }
}

/// `send` menerima spec dan mengembalikan respons; tidak mengikuti redirect.
pub fn collect(
    requests: &[SavedRequest],
    vars: &HashMap<String, String>,
    routes: &[(String, String, String)],
    send: &dyn Fn(RequestSpec) -> HttpClientResponse,
    cancel: &AtomicBool,
) -> ApiFacts {
    let mut facts = ApiFacts {
        routes: routes.to_vec(),
        ..Default::default()
    };
    let mut probes = 0usize;
    let mut over_cap = 0usize;
    for req in requests {
        let spec = RequestSpec::from_saved(req).with_vars(vars);
        let method = req.method.label().to_string();
        let unresolved = unresolved_in(&spec);
        // URL untuk fakta: tanpa API key di query.
        let url = {
            let mut shown = spec.clone();
            shown.auth_type = HttpAuthType::NoAuth;
            crate::http_ai::redact_url(&shown.full_url())
        };
        let header_credentials = spec
            .headers
            .iter()
            .any(|(k, _)| is_credential_header(k, &spec.api_key_name));
        let auth = match auth_label(&req.auth_type) {
            // Kredensial lewat header manual.
            "none" | "inherit" if header_credentials => "other",
            a => a,
        };
        let mut fact = RequestFact {
            request_id: req.id.clone(),
            name: req.name.clone(),
            method: method.clone(),
            path: path_of(&spec.url),
            url,
            auth: auth.to_string(),
            literal_secret: has_literal_secret(req),
            unresolved: unresolved.clone(),
            with_auth: None,
            without_auth: None,
        };
        let target = fact.target();
        if !is_safe_method(&method) {
            facts.requests.push(fact);
            continue;
        }
        if let Some(var) = unresolved.first() {
            facts.skipped.push(Skipped {
                check: "probe".into(),
                target,
                reason: format!("variable {{{{{var}}}}} has no value"),
            });
            facts.requests.push(fact);
            continue;
        }
        if probes >= MAX_PROBES {
            over_cap += 1;
            facts.requests.push(fact);
            continue;
        }
        if cancel.load(Ordering::SeqCst) {
            facts.requests.push(fact);
            continue;
        }
        probes += 1;
        // `inherit` tanpa auth folder sama dengan tanpa auth: tidak ada
        // pembanding "tanpa kredensial" yang berarti.
        let carries_credentials = !matches!(auth, "none" | "inherit");
        let api_key_name = spec.api_key_name.clone();
        let mut first = spec.clone();
        first.headers.push(("Origin".into(), ORIGIN_PROBE.into()));
        let r = response_facts(&send(first));
        if let Some(e) = &r.error {
            facts.skipped.push(Skipped {
                check: "probe".into(),
                target: target.clone(),
                reason: e.clone(),
            });
        }
        fact.with_auth = Some(r);
        if carries_credentials && !cancel.load(Ordering::SeqCst) {
            let mut bare = strip_auth(spec, &api_key_name);
            bare.headers.push(("Origin".into(), ORIGIN_PROBE.into()));
            fact.without_auth = Some(response_facts(&send(bare)));
        }
        facts.requests.push(fact);
    }
    if over_cap > 0 {
        facts.skipped.push(Skipped {
            check: "probe".into(),
            target: "requests".into(),
            reason: format!(
                "{over_cap} more requests were not sent (limit of {MAX_PROBES} per run)"
            ),
        });
    }
    facts
}

/// Kirim satu request tanpa mengikuti redirect, timeout 20 detik.
pub fn no_redirect_send(spec: RequestSpec) -> HttpClientResponse {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_default();
    crate::runtime::block_on(async move { crate::http_send::send(&client, spec).await })
        .unwrap_or_else(|| HttpClientResponse {
            status: 0,
            status_text: String::new(),
            body: String::new(),
            headers: Vec::new(),
            time_ms: 0,
            size_bytes: 0,
            error: Some("Could not start HTTP runtime".into()),
            ..Default::default()
        })
}

const OWASP8: &str = "OWASP API8:2023 Security Misconfiguration";
const OWASP_TLS: &str = "OWASP API8:2023 Security Misconfiguration; CWE-295 / CWE-326";
const OWASP_HEADERS: &str =
    "OWASP API8:2023 Security Misconfiguration; OWASP Secure Headers Project";
const OWASP2: &str = "OWASP API2:2023 Broken Authentication";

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

pub const API_CHECKS: &[CheckInfo] = &[
    c(
        "API-TRN-001",
        "API reached over plain HTTP",
        Category::Transport,
        OWASP8,
        "Serve the API over HTTPS only and redirect or refuse plain HTTP, so tokens and data are not sent in clear text.",
    ),
    c(
        "API-HDR-001",
        "HTTPS responses without HSTS",
        Category::Configuration,
        OWASP8,
        "Send Strict-Transport-Security: max-age=31536000; includeSubDomains on every HTTPS response.",
    ),
    c(
        "API-HDR-002",
        "Responses without X-Content-Type-Options",
        Category::Configuration,
        OWASP8,
        "Send X-Content-Type-Options: nosniff on every response.",
    ),
    c(
        "API-HDR-003",
        "Server version disclosed in headers",
        Category::Exposure,
        OWASP8,
        "Remove version numbers from the Server and X-Powered-By headers (nginx: server_tokens off; Express: app.disable('x-powered-by')).",
    ),
    c(
        "API-HDR-004",
        "HTML responses without Content-Security-Policy",
        Category::Configuration,
        OWASP_HEADERS,
        "Send a Content-Security-Policy on HTML pages, starting with default-src 'self' and listing the other sources the page really uses.",
    ),
    c(
        "API-HDR-005",
        "HTML responses can be framed by other sites",
        Category::Configuration,
        OWASP_HEADERS,
        "Send Content-Security-Policy: frame-ancestors 'self' (or X-Frame-Options: DENY / SAMEORIGIN) so other sites cannot frame the page for clickjacking.",
    ),
    c(
        "API-HDR-006",
        "HTML responses without Referrer-Policy",
        Category::Configuration,
        OWASP_HEADERS,
        "Send Referrer-Policy: strict-origin-when-cross-origin (or no-referrer) so URLs with tokens or IDs do not leak to other sites.",
    ),
    c(
        "API-TLS-001",
        "Server accepts TLS 1.0 or 1.1",
        Category::Transport,
        OWASP_TLS,
        "Turn off TLS 1.0 and 1.1 on the server or load balancer and allow only TLS 1.2 and 1.3.",
    ),
    c(
        "API-TLS-002",
        "Certificate not trusted, expired or for another host",
        Category::Transport,
        OWASP_TLS,
        "Install a certificate from a trusted authority that covers this host name and is in date, with the full chain.",
    ),
    c(
        "API-TLS-003",
        "Certificate expires within 30 days",
        Category::Transport,
        OWASP_TLS,
        "Renew the certificate now, and automate renewal (ACME / your provider) so it does not lapse.",
    ),
    c(
        "API-CRS-001",
        "CORS allows any origin with credentials",
        Category::Configuration,
        OWASP8,
        "Return Access-Control-Allow-Origin only for a fixed list of trusted origins when credentials are allowed; never reflect the request's Origin.",
    ),
    c(
        "API-CRS-002",
        "CORS reflects any origin",
        Category::Configuration,
        OWASP8,
        "Check the Origin header against a list of trusted origins instead of echoing it back.",
    ),
    c(
        "API-CKE-001",
        "Cookie without security attributes",
        Category::Configuration,
        OWASP8,
        "Set cookies with Secure, HttpOnly and SameSite=Lax (or Strict).",
    ),
    c(
        "API-AUT-001",
        "Endpoint works without authentication",
        Category::Authentication,
        OWASP2,
        "Require authentication on this endpoint and return 401 when credentials are missing; check the route's middleware or guard.",
    ),
    c(
        "API-AUT-002",
        "Write request saved without authentication",
        Category::Authentication,
        OWASP2,
        "Confirm this endpoint requires authentication; if it does, save the request with its auth so tests reflect real use. It was not sent.",
    ),
    c(
        "API-ERR-001",
        "Error response reveals internal details",
        Category::Exposure,
        OWASP8,
        "Return a generic error message to clients and log the details on the server; turn off debug mode in production.",
    ),
    c(
        "API-EXP-001",
        "Response exposes a sensitive field",
        Category::SensitiveData,
        "OWASP API3:2023 Broken Object Property Level Authorization",
        "Remove the field from the response model (use an explicit response schema or serializer that lists allowed fields).",
    ),
    c(
        "API-GOV-001",
        "Routes in the code have no saved request",
        Category::Governance,
        "OWASP API9:2023 Improper Inventory Management",
        "Add the missing endpoints to the project's API collection, or remove routes that should no longer exist.",
    ),
    c(
        "API-GOV-002",
        "Secret written directly in a saved request",
        Category::Secrets,
        "Secret management",
        "Move the token or password into an environment variable ({{token}}) and keep its value out of shared collections.",
    ),
];

fn info(id: &str) -> &'static CheckInfo {
    API_CHECKS
        .iter()
        .find(|c| c.id == id)
        .expect("cek terdaftar di API_CHECKS")
}

fn api_finding(id: &str, severity: Severity, target: String, evidence: String) -> Finding {
    finding_from(info(id), Scope::Api, severity, target, evidence)
}

const SENSITIVE_KEYS: &[&str] = &[
    "password",
    "passwd",
    "password_hash",
    "secret",
    "private_key",
    "salt",
    "otp",
    "pin",
];

/// Bentuk path untuk dibandingkan: `{id}`, `:id`, `<id>` dan angka menjadi `{}`.
fn path_shape(path: &str) -> String {
    let segs: Vec<String> = path
        .trim()
        .trim_end_matches('/')
        .split('/')
        .map(|s| {
            let is_param = (s.starts_with('{') && s.ends_with('}'))
                || s.starts_with(':')
                || (s.starts_with('<') && s.ends_with('>'))
                || (!s.is_empty() && s.chars().all(|c| c.is_ascii_digit()));
            if is_param {
                "{}".to_string()
            } else {
                s.to_ascii_lowercase()
            }
        })
        .collect();
    let joined = segs.join("/");
    if joined.is_empty() {
        "/".into()
    } else {
        joined
    }
}

/// Atribut keamanan yang hilang dari satu baris Set-Cookie.
fn cookie_missing(line: &str) -> Option<(String, Vec<&'static str>)> {
    let mut parts = line.split(';');
    let name = parts.next()?.split('=').next()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let attrs: Vec<String> = parts.map(|a| a.trim().to_ascii_lowercase()).collect();
    let has = |a: &str| {
        attrs
            .iter()
            .any(|x| x == a || x.starts_with(&format!("{a}=")))
    };
    let mut missing = Vec::new();
    if !has("secure") {
        missing.push("Secure");
    }
    if !has("httponly") {
        missing.push("HttpOnly");
    }
    if !has("samesite") {
        missing.push("SameSite");
    }
    (!missing.is_empty()).then_some((name, missing))
}

pub fn check_api(facts: &ApiFacts) -> (Vec<Finding>, Vec<Skipped>) {
    let mut out = Vec::new();
    let mut skipped = facts.skipped.clone();

    // TLS per origin HTTPS. Fakta yang tidak bisa diuji menjadi lewatan.
    for t in &facts.tls {
        let skip = |check: &str, why: &str| Skipped {
            check: check.into(),
            target: t.origin.clone(),
            reason: t.note.clone().unwrap_or_else(|| why.to_string()),
        };
        match t.legacy_accepted {
            Some(true) => out.push(api_finding(
                "API-TLS-001",
                Severity::Medium,
                t.origin.clone(),
                "the server answered a TLS 1.0 ClientHello with a TLS 1.0/1.1 ServerHello".into(),
            )),
            Some(false) => {}
            None => skipped.push(skip("API-TLS-001", "TLS 1.0/1.1 could not be tested")),
        }
        if let Some(err) = &t.cert_error {
            out.push(api_finding(
                "API-TLS-002",
                Severity::High,
                t.origin.clone(),
                err.clone(),
            ));
        }
        match t.expires_in_days {
            Some(d) if (0..30).contains(&d) => out.push(api_finding(
                "API-TLS-003",
                Severity::Low,
                t.origin.clone(),
                format!("the certificate expires in {d} day(s)"),
            )),
            Some(_) => {}
            None if t.cert_error.is_none() => skipped.push(skip(
                "API-TLS-003",
                "the certificate expiry could not be read",
            )),
            None => {}
        }
    }

    // Per origin: kumpulkan respons yang terjawab.
    let mut origins: Vec<String> = Vec::new();
    for r in &facts.requests {
        if let Some(o) = r.origin()
            && !origins.contains(&o)
        {
            origins.push(o);
        }
    }
    for origin in &origins {
        let reqs: Vec<&RequestFact> = facts
            .requests
            .iter()
            .filter(|r| r.origin().as_deref() == Some(origin))
            .collect();
        let responses: Vec<&ResponseFacts> = reqs
            .iter()
            .flat_map(|r| r.responses())
            .filter(|r| r.answered())
            .collect();
        if origin.starts_with("http://") && !super::db_facts::is_local_host(host_of(origin)) {
            out.push(api_finding(
                "API-TRN-001",
                Severity::High,
                origin.clone(),
                format!("{} saved request(s) use plain HTTP to {origin}", reqs.len()),
            ));
        }
        if responses.is_empty() {
            continue;
        }
        if origin.starts_with("https://")
            && responses
                .iter()
                .all(|r| r.header("strict-transport-security").is_none())
        {
            out.push(api_finding(
                "API-HDR-001",
                Severity::Low,
                origin.clone(),
                "no Strict-Transport-Security header on HTTPS responses".into(),
            ));
        }
        if responses.iter().all(|r| {
            r.header("x-content-type-options")
                .is_none_or(|v| !v.eq_ignore_ascii_case("nosniff"))
        }) {
            out.push(api_finding(
                "API-HDR-002",
                Severity::Low,
                origin.clone(),
                "no X-Content-Type-Options: nosniff header".into(),
            ));
        }
        let versioned: BTreeSet<String> = responses
            .iter()
            .flat_map(|r| {
                ["server", "x-powered-by"]
                    .into_iter()
                    .filter_map(|h| r.header(h).map(|v| (h, v)))
            })
            .filter(|(_, v)| v.chars().any(|c| c.is_ascii_digit()))
            .map(|(h, v)| format!("{h}: {}", v.chars().take(80).collect::<String>()))
            .collect();
        if !versioned.is_empty() {
            out.push(api_finding(
                "API-HDR-003",
                Severity::Low,
                origin.clone(),
                versioned.into_iter().collect::<Vec<_>>().join("; "),
            ));
        }
        // Header khusus halaman HTML: hanya respons `text/html` yang dihitung.
        let html: Vec<&&ResponseFacts> = responses
            .iter()
            .filter(|r| {
                r.header("content-type")
                    .is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("text/html"))
            })
            .collect();
        if !html.is_empty() {
            let n = html.len();
            if html
                .iter()
                .all(|r| r.header("content-security-policy").is_none())
            {
                out.push(api_finding(
                    "API-HDR-004",
                    Severity::Low,
                    origin.clone(),
                    format!("no Content-Security-Policy header on {n} HTML response(s)"),
                ));
            }
            let framable = html.iter().all(|r| {
                let xfo = r
                    .header("x-frame-options")
                    .map(|v| v.trim().to_ascii_uppercase());
                let xfo_ok = matches!(xfo.as_deref(), Some("DENY") | Some("SAMEORIGIN"));
                let csp_ok = r
                    .header("content-security-policy")
                    .is_some_and(|v| v.to_ascii_lowercase().contains("frame-ancestors"));
                !xfo_ok && !csp_ok
            });
            if framable {
                out.push(api_finding(
                    "API-HDR-005",
                    Severity::Low,
                    origin.clone(),
                    "no X-Frame-Options (DENY/SAMEORIGIN) and no CSP frame-ancestors on HTML responses".into(),
                ));
            }
            if html.iter().all(|r| r.header("referrer-policy").is_none()) {
                out.push(api_finding(
                    "API-HDR-006",
                    Severity::Info,
                    origin.clone(),
                    format!("no Referrer-Policy header on {n} HTML response(s)"),
                ));
            }
        }
        let cors_cred = responses.iter().any(|r| {
            let acao = r.header("access-control-allow-origin").unwrap_or("");
            (acao == "*" || acao.eq_ignore_ascii_case(ORIGIN_PROBE))
                && r.header("access-control-allow-credentials")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        });
        let reflected = responses.iter().any(|r| {
            r.header("access-control-allow-origin")
                .is_some_and(|v| v.eq_ignore_ascii_case(ORIGIN_PROBE))
        });
        if cors_cred {
            out.push(api_finding(
                "API-CRS-001",
                Severity::High,
                origin.clone(),
                format!("a request with Origin {ORIGIN_PROBE} was allowed with credentials"),
            ));
        } else if reflected {
            out.push(api_finding(
                "API-CRS-002",
                Severity::Low,
                origin.clone(),
                format!("Access-Control-Allow-Origin echoed {ORIGIN_PROBE}"),
            ));
        }
        let mut cookies: Vec<(String, Vec<&'static str>)> = Vec::new();
        for r in &responses {
            for (k, v) in &r.headers {
                if k != "set-cookie" {
                    continue;
                }
                for line in v.split('\n') {
                    if let Some((name, missing)) = cookie_missing(line)
                        && !cookies.iter().any(|(n, _)| n == &name)
                    {
                        cookies.push((name, missing));
                    }
                }
            }
        }
        for (name, missing) in cookies {
            out.push(api_finding(
                "API-CKE-001",
                Severity::Medium,
                format!("{origin} / cookie {name}"),
                format!("{name}: missing {}", missing.join(", ")),
            ));
        }
    }

    // Per request.
    for r in &facts.requests {
        let target = r.target();
        if let (Some(with), Some(without)) = (&r.with_auth, &r.without_auth)
            && with.ok()
            && without.ok()
            && !with.json_keys.is_empty()
            && with.json_keys == without.json_keys
        {
            out.push(api_finding(
                "API-AUT-001",
                Severity::High,
                target.clone(),
                format!(
                    "status {} with credentials and {} without, same response fields ({})",
                    with.status,
                    without.status,
                    list_some(&with.json_keys, 10)
                ),
            ));
        }
        let writes = matches!(r.method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE");
        if writes && r.auth == "none" {
            out.push(api_finding(
                "API-AUT-002",
                Severity::Medium,
                target.clone(),
                format!(
                    "{} request saved with no authentication; not sent",
                    r.method
                ),
            ));
        }
        if let Some(sig) = r.responses().find_map(|x| x.error_signature.clone()) {
            out.push(api_finding(
                "API-ERR-001",
                Severity::Medium,
                target.clone(),
                format!("the response contains a {sig}"),
            ));
        }
        let exposed: BTreeSet<String> = r
            .responses()
            .filter(|x| x.ok())
            .flat_map(|x| x.json_keys.iter())
            .filter(|k| SENSITIVE_KEYS.iter().any(|s| k.eq_ignore_ascii_case(s)))
            .cloned()
            .collect();
        if !exposed.is_empty() {
            out.push(api_finding(
                "API-EXP-001",
                Severity::Medium,
                target.clone(),
                format!(
                    "response field(s): {}",
                    exposed.into_iter().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        if r.literal_secret {
            out.push(api_finding(
                "API-GOV-002",
                Severity::Low,
                target.clone(),
                "a token or password is written directly in the saved request".into(),
            ));
        }
    }

    // Inventaris: route di kode tanpa request yang cocok.
    if !facts.routes.is_empty() {
        let known: Vec<(String, String)> = facts
            .requests
            .iter()
            .map(|r| (r.method.clone(), path_shape(&r.path)))
            .collect();
        let missing: Vec<String> = facts
            .routes
            .iter()
            .filter(|(m, p, _)| {
                let shape = path_shape(p);
                !known
                    .iter()
                    .any(|(km, kp)| *kp == shape && (m == "ANY" || km.eq_ignore_ascii_case(m)))
            })
            .map(|(m, p, src)| format!("{m} {p} ({src})"))
            .collect();
        if !missing.is_empty() {
            out.push(api_finding(
                "API-GOV-001",
                Severity::Info,
                "API inventory".into(),
                format!(
                    "{} route(s) in the code have no saved request: {}",
                    missing.len(),
                    list_some(&missing, 20)
                ),
            ));
        }
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::{HttpAuthType, HttpMethod};
    use crate::security_audit::model::fingerprint;
    use std::cell::RefCell;

    #[test]
    fn project_requests_resolve_inherited_auth() {
        let ws = HttpWorkspace {
            id: "ws".into(),
            requests: vec![SavedRequest {
                workspace_id: "ws".into(),
                auth_type: HttpAuthType::InheritParent,
                ..Default::default()
            }],
            auth: Some(crate::http_collection::ParentAuth {
                auth_type: HttpAuthType::BasicAuth,
                basic_user: "u".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let project = crate::project::Project {
            http_workspace_id: Some("ws".into()),
            ..Default::default()
        };
        let reqs = project_requests(&project, &[ws]);
        assert_eq!(reqs[0].auth_type, HttpAuthType::BasicAuth);
        assert_eq!(reqs[0].basic_user, "u");
    }

    fn req(id: &str, method: HttpMethod, url: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            name: id.into(),
            method,
            url: url.into(),
            ..Default::default()
        }
    }

    fn resp(status: u16, headers: &[(&str, &str)], body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status,
            status_text: String::new(),
            body: body.into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            time_ms: 1,
            size_bytes: body.len(),
            error: None,
            ..Default::default()
        }
    }

    const JSON: (&str, &str) = ("content-type", "application/json");

    /// `send` palsu: mencatat spec yang diterima dan menjawab dengan `answer`.
    struct Fake<F: Fn(&RequestSpec) -> HttpClientResponse> {
        seen: RefCell<Vec<RequestSpec>>,
        answer: F,
    }

    impl<F: Fn(&RequestSpec) -> HttpClientResponse> Fake<F> {
        fn new(answer: F) -> Self {
            Self {
                seen: RefCell::new(Vec::new()),
                answer,
            }
        }
        fn send(&self, spec: RequestSpec) -> HttpClientResponse {
            let r = (self.answer)(&spec);
            self.seen.borrow_mut().push(spec);
            r
        }
        fn urls(&self) -> Vec<String> {
            self.seen.borrow().iter().map(|s| s.url.clone()).collect()
        }
    }

    fn has_auth(spec: &RequestSpec) -> bool {
        !matches!(spec.auth_type, HttpAuthType::NoAuth)
            || spec
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
    }

    fn collect_with(
        requests: &[SavedRequest],
        routes: &[(String, String, String)],
        answer: impl Fn(&RequestSpec) -> HttpClientResponse,
    ) -> (ApiFacts, Vec<String>) {
        let fake = Fake::new(answer);
        let cancel = AtomicBool::new(false);
        let facts = collect(
            requests,
            &HashMap::new(),
            routes,
            &|s| fake.send(s),
            &cancel,
        );
        let urls = fake.urls();
        (facts, urls)
    }

    fn ids(f: &[Finding]) -> Vec<&str> {
        f.iter().map(|x| x.check.as_str()).collect()
    }

    #[test]
    fn only_safe_resolved_requests_are_sent() {
        let mut a = req("a", HttpMethod::GET, "https://api.test/a");
        a.auth_type = HttpAuthType::BearerToken;
        a.bearer_token = "{{token}}".into();
        let mut vars = HashMap::new();
        vars.insert("token".to_string(), "tok-1".to_string());
        let requests = vec![
            a,
            req("b", HttpMethod::POST, "https://api.test/b"),
            req("c", HttpMethod::DELETE, "https://api.test/c"),
            req("d", HttpMethod::GET, "{{base}}/d"),
            req("e", HttpMethod::HEAD, "https://api.test/e"),
        ];
        let fake = Fake::new(|_| resp(200, &[], ""));
        let cancel = AtomicBool::new(false);
        let facts = collect(&requests, &vars, &[], &|s| fake.send(s), &cancel);
        let mut urls = fake.urls();
        urls.sort();
        assert_eq!(
            urls,
            [
                "https://api.test/a",
                "https://api.test/a",
                "https://api.test/e"
            ]
        );
        assert_eq!(facts.requests.len(), 5);
        assert!(
            facts
                .skipped
                .iter()
                .any(|s| s.reason == "variable {{base}} has no value"),
            "{:?}",
            facts.skipped
        );
        let b = facts.requests.iter().find(|r| r.request_id == "b").unwrap();
        assert!(b.with_auth.is_none() && b.without_auth.is_none());
        let a = facts.requests.iter().find(|r| r.request_id == "a").unwrap();
        assert!(a.with_auth.is_some() && a.without_auth.is_some());
        assert!(!a.literal_secret);
        // Tidak ada nilai token di fakta.
        assert!(!serde_json::to_string(&facts).unwrap().contains("tok-1"));
    }

    #[test]
    fn strip_auth_removes_every_credential() {
        let mut r = req("a", HttpMethod::GET, "https://api.test/a");
        r.auth_type = HttpAuthType::BearerToken;
        r.bearer_token = "tok".into();
        r.basic_pass = "pw".into();
        r.api_key_value = "k".into();
        r.headers = vec![
            ("Authorization".into(), "Bearer x".into(), true),
            ("Cookie".into(), "sid=1".into(), true),
            ("X-Api-Key".into(), "k".into(), true),
            ("X-Custom-Key".into(), "k".into(), true),
            ("Accept".into(), "application/json".into(), true),
        ];
        let spec = strip_auth(RequestSpec::from_saved(&r), "X-Custom-Key");
        assert!(matches!(spec.auth_type, HttpAuthType::NoAuth));
        assert!(
            spec.bearer_token.is_empty()
                && spec.basic_pass.is_empty()
                && spec.api_key_value.is_empty()
        );
        let names: Vec<&str> = spec.headers.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["Accept"]);
    }

    #[test]
    fn response_facts_keep_names_not_values() {
        let r = resp(
            200,
            &[JSON, ("Set-Cookie", "sid=abc123; Path=/; HttpOnly")],
            r#"{"id":1,"user":{"email":"a@b.c","password":"hunter2"}}"#,
        );
        let f = response_facts(&r);
        assert_eq!(f.json_keys, ["email", "id", "password", "user"]);
        assert_eq!(f.status, 200);
        let json = serde_json::to_string(&f).unwrap();
        for secret in ["hunter2", "a@b.c", "abc123"] {
            assert!(!json.contains(secret), "{secret} in {json}");
        }
        assert!(f.headers.iter().any(|(k, _)| k == "set-cookie"));
    }

    #[test]
    fn works_without_auth_is_high() {
        let mut r = req("o", HttpMethod::GET, "https://api.test/orders");
        r.auth_type = HttpAuthType::BearerToken;
        r.bearer_token = "{{t}}".into();
        // Tanpa nilai {{t}} request tidak dikirim; pakai token literal di header.
        r.auth_type = HttpAuthType::NoAuth;
        r.headers = vec![("Authorization".into(), "Bearer {{t}}".into(), true)];
        let mut vars = HashMap::new();
        vars.insert("t".to_string(), "x".to_string());
        let run = |status: u16, body: &'static str| {
            let fake = Fake::new(move |s: &RequestSpec| {
                if has_auth(s) {
                    resp(200, &[JSON], r#"{"id":1,"total":2}"#)
                } else {
                    resp(status, &[JSON], body)
                }
            });
            let cancel = AtomicBool::new(false);
            let facts = collect(&[r.clone()], &vars, &[], &|s| fake.send(s), &cancel);
            check_api(&facts).0
        };
        let f = run(200, r#"{"id":5,"total":9}"#);
        let aut = f
            .iter()
            .find(|x| x.check == "API-AUT-001")
            .expect("API-AUT-001");
        assert_eq!(aut.severity, Severity::High);
        assert_eq!(aut.target, "GET /orders");
        assert!(!ids(&run(401, r#"{"error":"no"}"#)).contains(&"API-AUT-001"));
        assert!(!ids(&run(200, r#"{"error":"login"}"#)).contains(&"API-AUT-001"));
    }

    #[test]
    fn redirect_without_auth_is_not_a_finding() {
        let mut r = req("o", HttpMethod::GET, "https://api.test/orders");
        r.headers = vec![("Authorization".into(), "Bearer abc".into(), true)];
        let (facts, _) = collect_with(&[r], &[], |s| {
            if has_auth(s) {
                resp(200, &[JSON], r#"{"id":1}"#)
            } else {
                resp(302, &[("location", "/login")], "")
            }
        });
        assert!(!ids(&check_api(&facts).0).contains(&"API-AUT-001"));
    }

    #[test]
    fn cors_and_cookie_and_header_checks() {
        let reqs = vec![
            req("1", HttpMethod::GET, "https://api.test/a"),
            req("2", HttpMethod::GET, "https://api.test/b"),
            req("3", HttpMethod::GET, "https://api.test/c"),
        ];
        let (facts, _) = collect_with(&reqs, &[], |_| {
            resp(
                200,
                &[
                    ("access-control-allow-origin", ORIGIN_PROBE),
                    ("access-control-allow-credentials", "true"),
                    ("set-cookie", "sid=abc; HttpOnly; Path=/"),
                    ("server", "nginx/1.18.0"),
                ],
                "",
            )
        });
        let f = check_api(&facts).0;
        assert_eq!(ids(&f).iter().filter(|i| **i == "API-CRS-001").count(), 1);
        assert_eq!(ids(&f).iter().filter(|i| **i == "API-HDR-001").count(), 1);
        assert!(ids(&f).contains(&"API-HDR-002"));
        assert!(ids(&f).contains(&"API-HDR-003"));
        let ck = f.iter().find(|x| x.check == "API-CKE-001").expect("cookie");
        assert_eq!(ck.evidence, "sid: missing Secure, SameSite");
        assert!(!ck.evidence.contains("abc"));

        let (facts, _) = collect_with(&reqs[..1], &[], |_| {
            resp(
                200,
                &[
                    ("access-control-allow-origin", ORIGIN_PROBE),
                    ("strict-transport-security", "max-age=63072000"),
                    ("x-content-type-options", "nosniff"),
                    ("server", "nginx"),
                ],
                "",
            )
        });
        let f = check_api(&facts).0;
        assert_eq!(ids(&f), ["API-CRS-002"]);
    }

    #[test]
    fn html_headers_checked_only_for_html() {
        let reqs = vec![req("1", HttpMethod::GET, "https://api.test/a")];
        let html_ids = |f: &[Finding]| -> Vec<String> {
            ids(f)
                .into_iter()
                .filter(|i| ["API-HDR-004", "API-HDR-005", "API-HDR-006"].contains(i))
                .map(str::to_string)
                .collect()
        };
        let (facts, _) = collect_with(&reqs, &[], |_| resp(200, &[JSON], "{}"));
        assert!(html_ids(&check_api(&facts).0).is_empty());

        let (facts, _) = collect_with(&reqs, &[], |_| {
            resp(200, &[("content-type", "text/html; charset=utf-8")], "<p>")
        });
        assert_eq!(
            html_ids(&check_api(&facts).0),
            ["API-HDR-004", "API-HDR-005", "API-HDR-006"]
        );

        let (facts, _) = collect_with(&reqs, &[], |_| {
            resp(
                200,
                &[
                    ("content-type", "text/html"),
                    ("content-security-policy", "frame-ancestors 'self'"),
                ],
                "<p>",
            )
        });
        assert_eq!(html_ids(&check_api(&facts).0), ["API-HDR-006"]);
    }

    #[test]
    fn tls_findings_from_facts() {
        use super::super::tls::TlsFacts;
        let facts = ApiFacts {
            tls: vec![
                TlsFacts {
                    origin: "https://old.test".into(),
                    legacy_accepted: Some(true),
                    expires_in_days: Some(12),
                    ..Default::default()
                },
                TlsFacts {
                    origin: "https://bad.test".into(),
                    legacy_accepted: Some(false),
                    cert_error: Some("the certificate is for another host name".into()),
                    ..Default::default()
                },
                TlsFacts {
                    origin: "https://ok.test".into(),
                    legacy_accepted: Some(false),
                    expires_in_days: Some(200),
                    ..Default::default()
                },
                TlsFacts {
                    origin: "https://down.test".into(),
                    note: Some("TLS 1.0/1.1 could not be tested (connect: refused)".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (f, skipped) = check_api(&facts);
        let got: Vec<(&str, &str)> = f
            .iter()
            .map(|x| (x.check.as_str(), x.target.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("API-TLS-001", "https://old.test"),
                ("API-TLS-003", "https://old.test"),
                ("API-TLS-002", "https://bad.test"),
            ]
        );
        assert!(
            f.iter()
                .find(|x| x.check == "API-TLS-002")
                .unwrap()
                .severity
                == Severity::High
        );
        let s: Vec<(&str, &str)> = skipped
            .iter()
            .map(|x| (x.check.as_str(), x.target.as_str()))
            .collect();
        assert_eq!(
            s,
            [
                ("API-TLS-001", "https://down.test"),
                ("API-TLS-003", "https://down.test"),
            ]
        );
    }

    #[test]
    fn plain_http_to_a_remote_host() {
        let reqs = vec![
            req("1", HttpMethod::POST, "http://api.example.com/a"),
            req("2", HttpMethod::POST, "http://localhost:8080/a"),
        ];
        let (facts, _) = collect_with(&reqs, &[], |_| resp(200, &[], ""));
        let f = check_api(&facts).0;
        let t: Vec<&str> = f
            .iter()
            .filter(|x| x.check == "API-TRN-001")
            .map(|x| x.target.as_str())
            .collect();
        assert_eq!(t, ["http://api.example.com"]);
    }

    #[test]
    fn error_and_exposure_checks() {
        let (facts, _) = collect_with(
            &[req("1", HttpMethod::GET, "https://api.test/a")],
            &[],
            |_| {
                resp(
                    500,
                    &[],
                    "Traceback (most recent call last):\n  File \"app.py\"",
                )
            },
        );
        let r = &facts.requests[0];
        assert_eq!(
            r.with_auth.as_ref().unwrap().error_signature.as_deref(),
            Some("stack trace")
        );
        assert!(ids(&check_api(&facts).0).contains(&"API-ERR-001"));
        let f = response_facts(&resp(
            500,
            &[],
            "You have an error in your SQL syntax near 'x'",
        ));
        assert_eq!(f.error_signature.as_deref(), Some("sql error"));

        let (facts, _) = collect_with(
            &[req("1", HttpMethod::GET, "https://api.test/u")],
            &[],
            |_| resp(200, &[JSON], r#"{"id":1,"password_hash":"x"}"#),
        );
        assert!(ids(&check_api(&facts).0).contains(&"API-EXP-001"));
        let (facts, _) = collect_with(
            &[req("1", HttpMethod::GET, "https://api.test/u")],
            &[],
            |_| resp(200, &[JSON], r#"{"id":1,"password_reset_url":"x"}"#),
        );
        assert!(!ids(&check_api(&facts).0).contains(&"API-EXP-001"));
    }

    #[test]
    fn inventory_check() {
        let routes: Vec<(String, String, String)> = [
            ("GET", "/users/:id"),
            ("POST", "/users"),
            ("GET", "/admin/export"),
        ]
        .iter()
        .map(|(m, p)| (m.to_string(), p.to_string(), "src/r.js:1".to_string()))
        .collect();
        let reqs = vec![
            req("1", HttpMethod::GET, "https://api.test/users/42"),
            req("2", HttpMethod::POST, "https://api.test/users"),
        ];
        let (facts, _) = collect_with(&reqs, &routes, |_| resp(200, &[], ""));
        let f = check_api(&facts).0;
        let inv: Vec<&Finding> = f.iter().filter(|x| x.check == "API-GOV-001").collect();
        assert_eq!(inv.len(), 1);
        assert!(inv[0].evidence.contains("GET /admin/export"));
        assert!(!inv[0].evidence.contains("/users"));
    }

    #[test]
    fn static_checks_need_no_network() {
        let pay = req("p", HttpMethod::POST, "https://api.test/pay");
        let mut lit = req("l", HttpMethod::POST, "https://api.test/x");
        lit.auth_type = HttpAuthType::BearerToken;
        lit.bearer_token = "eyJhbGciOiJIUzI1NiJ9.abc.def".into();
        let mut var = req("v", HttpMethod::POST, "https://api.test/y");
        var.auth_type = HttpAuthType::BearerToken;
        var.bearer_token = "{{token}}".into();
        let (facts, urls) = collect_with(&[pay, lit, var], &[], |_| resp(200, &[], ""));
        assert!(urls.is_empty());
        let f = check_api(&facts).0;
        let aut2: Vec<&str> = f
            .iter()
            .filter(|x| x.check == "API-AUT-002")
            .map(|x| x.target.as_str())
            .collect();
        assert_eq!(aut2, ["POST /pay"]);
        let gov2: Vec<&str> = f
            .iter()
            .filter(|x| x.check == "API-GOV-002")
            .map(|x| x.target.as_str())
            .collect();
        assert_eq!(gov2, ["POST /x"]);
        assert!(!serde_json::to_string(&f).unwrap().contains("eyJhbGciOi"));
    }

    #[test]
    fn probe_cap() {
        let reqs: Vec<SavedRequest> = (0..250)
            .map(|i| {
                req(
                    &i.to_string(),
                    HttpMethod::GET,
                    &format!("https://api.test/r{i}"),
                )
            })
            .collect();
        let (facts, urls) = collect_with(&reqs, &[], |_| resp(200, &[], ""));
        let distinct: std::collections::HashSet<&String> = urls.iter().collect();
        assert!(distinct.len() <= MAX_PROBES);
        assert_eq!(facts.requests.len(), 250);
        assert_eq!(
            facts
                .skipped
                .iter()
                .filter(|s| s.reason.contains("50"))
                .count(),
            1
        );
    }

    #[test]
    fn cancel_stops_sending() {
        let reqs: Vec<SavedRequest> = (0..5)
            .map(|i| {
                req(
                    &i.to_string(),
                    HttpMethod::GET,
                    &format!("https://api.test/r{i}"),
                )
            })
            .collect();
        let fake = Fake::new(|_| resp(200, &[], ""));
        let cancel = AtomicBool::new(true);
        let _ = collect(&reqs, &HashMap::new(), &[], &|s| fake.send(s), &cancel);
        assert!(fake.urls().is_empty());
    }

    #[test]
    fn every_api_finding_uses_a_registered_check() {
        let mut seen = std::collections::HashSet::new();
        for c in API_CHECKS {
            assert!(seen.insert(c.id), "duplicate {}", c.id);
        }
        assert_eq!(API_CHECKS.len(), 19);
        let (facts, _) = collect_with(
            &[req("1", HttpMethod::GET, "http://api.example.com/u")],
            &[],
            |_| {
                resp(
                    500,
                    &[("server", "Apache/2.4"), JSON],
                    "Traceback (most recent call last)",
                )
            },
        );
        for x in check_api(&facts).0 {
            assert!(API_CHECKS.iter().any(|c| c.id == x.check), "{}", x.check);
            assert_eq!(x.scope, Scope::Api);
            assert_eq!(x.fingerprint, fingerprint(&x.check, &x.target));
        }
    }
}
