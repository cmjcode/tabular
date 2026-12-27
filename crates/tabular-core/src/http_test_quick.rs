//! Quick test: bahan headless untuk form "Quick test" di tab Integration
//! Testing.
//!
//! - [`QuickSetup`]: isian form yang disimpan di suite agar bisa dijalankan
//!   ulang tanpa mengisi lagi.
//! - Deteksi request login dari katalog ([`detect_login_requests`]) dan
//!   langkah Setup "Sign in" yang deterministik ([`login_step`]), sehingga AI
//!   tidak perlu menebak cara login dan password tidak pernah masuk prompt.
//! - Lokasi token di respons login ([`find_token_target`]).
//! - Area endpoint per folder untuk checklist ([`endpoint_areas`],
//!   [`filter_catalogs`]).
//! - Langkah "Quick check" tanpa AI ([`smoke_steps`]).
//!
//! UI ada di `window_egui::integration_test_quick`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::business_flows::{BusinessFlow, norm_title, resolve_step};
use crate::http_collection::SavedRequest;
use crate::http_tests::{
    AssertOp, Assertion, Extract, FolderCatalog, HttpTestStep, StepOutcome, StepPhase, TestRun,
    is_sensitive_var, read_target,
};
use crate::models::structs::{HttpAuthType, HttpBodyType, HttpClientResponse, HttpMethod};

/// Id tetap langkah login yang dibuat Quick test.
pub const LOGIN_STEP_ID: &str = "s_login";
/// Variabel akun login. `login_password` dianggap rahasia oleh
/// [`is_sensitive_var`] dan tidak diisi otomatis oleh `fill_test_credentials`.
pub const LOGIN_USER_VAR: &str = "login_user";
pub const LOGIN_PASSWORD_VAR: &str = "login_password";
/// Variabel token yang dipakai langkah lain (`Bearer {{token}}`).
pub const TOKEN_VAR: &str = "token";

// ─── Model ──────────────────────────────────────────────────────────────────

/// Kedalaman Quick test.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuickDepth {
    /// Endpoint baca saja, tanpa AI.
    Smoke,
    /// Alur lengkap dirancang AI.
    #[default]
    Flows,
}

/// Isian terakhir form Quick test.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuickSetup {
    /// Id request login di katalog; `None` = tanpa login atau AI yang mencari.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_request_id: Option<String>,
    /// `true` = AI mencari cara login sendiri (perilaku lama).
    #[serde(default)]
    pub login_by_ai: bool,
    /// Folder API yang dicentang (id). Kosong = semua.
    #[serde(default)]
    pub folders: Vec<String>,
    /// Area endpoint yang dicentang, `folder_id/area`. Folder tanpa entri di
    /// sini = semua areanya.
    #[serde(default)]
    pub areas: Vec<String>,
    #[serde(default)]
    pub depth: QuickDepth,
    #[serde(default)]
    pub focus: String,
    /// Alur bisnis terpilih (`BusinessFlow::id`); kosong = tanpa alur.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow_ids: Vec<String>,
}

// ─── Deteksi login ──────────────────────────────────────────────────────────

/// Kandidat request login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCandidate {
    pub request_id: String,
    pub folder_id: String,
    /// Mis. `POST /auth/login · Login`.
    pub label: String,
    pub user_key: Option<String>,
    pub pass_key: Option<String>,
    pub score: u8,
}

const PASS_KEYS: [&str; 5] = ["password", "pass", "pwd", "passwd", "kata_sandi"];
const USER_KEYS: [&str; 8] = [
    "username",
    "user",
    "email",
    "login",
    "phone",
    "user_name",
    "userid",
    "nik",
];
const LOGIN_PATH_WORDS: [&str; 6] = ["login", "signin", "sign-in", "auth", "token", "session"];
const NOT_LOGIN_WORDS: [&str; 7] = [
    "logout", "signout", "refresh", "register", "signup", "forgot", "reset",
];
const MIN_LOGIN_SCORE: u8 = 5;

/// Path request: template route bila ada, selain itu dari URL.
pub fn request_path(req: &SavedRequest) -> String {
    req.route
        .clone()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| crate::http_collection::extract_endpoint_url(&req.url))
}

/// Kunci field body (JSON, termasuk yang memuat `{{var}}`, atau form).
fn body_keys(req: &SavedRequest) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&req.body_text) {
        keys.extend(map.keys().cloned());
    } else if !req.body_text.trim().is_empty() {
        // Body contoh sering berisi `{{var}}` tanpa kutip sehingga bukan JSON sah.
        if let Ok(re) = regex::Regex::new(r#""([A-Za-z_][A-Za-z0-9_\-]*)"\s*:"#) {
            keys.extend(re.captures_iter(&req.body_text).map(|c| c[1].to_string()));
        }
    }
    keys.extend(
        req.form_data
            .iter()
            .filter(|(k, _, on)| *on && !k.trim().is_empty())
            .map(|(k, _, _)| k.trim().to_string()),
    );
    keys.dedup();
    keys
}

fn find_key(keys: &[String], wanted: &[&str]) -> Option<String> {
    // Cocok persis dulu, baru yang memuat kata (mis. `user_email`).
    wanted
        .iter()
        .find_map(|w| keys.iter().find(|k| k.eq_ignore_ascii_case(w)))
        .or_else(|| {
            wanted.iter().find_map(|w| {
                keys.iter()
                    .find(|k| k.to_ascii_lowercase().contains(&w.to_ascii_lowercase()))
            })
        })
        .cloned()
}

fn login_score(req: &SavedRequest) -> (u8, Option<String>, Option<String>) {
    let path = request_path(req).to_ascii_lowercase();
    // Logout/refresh/register bukan login.
    if NOT_LOGIN_WORDS.iter().any(|w| path.contains(w)) {
        return (0, None, None);
    }
    let mut score = 0u8;
    if req.method == HttpMethod::POST {
        score += 2;
    }
    let name = req.name.to_ascii_lowercase();
    if LOGIN_PATH_WORDS
        .iter()
        .any(|w| path.contains(w) || name.contains(w))
    {
        score += 3;
    }
    let keys = body_keys(req);
    let pass_key = find_key(&keys, &PASS_KEYS);
    let user_key = find_key(&keys, &USER_KEYS);
    if pass_key.is_some() {
        score += 3;
    }
    if user_key.is_some() {
        score += 1;
    }
    (score, user_key, pass_key)
}

/// `true` bila request terlihat seperti login.
pub fn is_login_request(req: &SavedRequest) -> bool {
    login_score(req).0 >= MIN_LOGIN_SCORE
}

fn candidate_label(req: &SavedRequest) -> String {
    format!(
        "{} {} · {}",
        req.method.label(),
        request_path(req),
        req.display_name()
    )
}

/// Request yang kemungkinan besar adalah login, skor tertinggi lebih dulu.
pub fn detect_login_requests(catalogs: &[FolderCatalog]) -> Vec<LoginCandidate> {
    let mut out: Vec<LoginCandidate> = Vec::new();
    for c in catalogs {
        for r in &c.requests {
            let (score, user_key, pass_key) = login_score(r);
            if score < MIN_LOGIN_SCORE {
                continue;
            }
            out.push(LoginCandidate {
                request_id: r.id.clone(),
                folder_id: c.folder_id.clone(),
                label: candidate_label(r),
                user_key,
                pass_key,
                score,
            });
        }
    }
    // Stabil: urutan katalog dipertahankan untuk skor yang sama.
    out.sort_by_key(|c| std::cmp::Reverse(c.score));
    out
}

/// Kandidat untuk request tertentu (skor berapa pun), dipakai saat user
/// memilih request yang tidak terdeteksi otomatis.
pub fn candidate_for(catalog: &FolderCatalog, req: &SavedRequest) -> LoginCandidate {
    let (score, user_key, pass_key) = login_score(req);
    LoginCandidate {
        request_id: req.id.clone(),
        folder_id: catalog.folder_id.clone(),
        label: candidate_label(req),
        user_key,
        pass_key,
        score,
    }
}

/// Cari request katalog beserta foldernya.
pub fn find_request<'a>(
    catalogs: &'a [FolderCatalog],
    request_id: &str,
) -> Option<(&'a FolderCatalog, &'a SavedRequest)> {
    catalogs.iter().find_map(|c| {
        c.requests
            .iter()
            .find(|r| r.id == request_id)
            .map(|r| (c, r))
    })
}

/// URL request dengan origin katalog diganti `{{base_var}}`.
pub fn rebase_url(url: &str, catalog: &FolderCatalog) -> String {
    let base = catalog.base_url.trim_end_matches('/');
    if !base.is_empty()
        && let Some(rest) = url.trim().strip_prefix(base)
        && (rest.is_empty() || rest.starts_with(['/', '?', '#']))
    {
        return format!("{{{{{}}}}}{rest}", catalog.base_var);
    }
    url.trim().to_string()
}

/// Ganti nilai `key` di body JSON (atau teks mirip JSON) dengan `value`.
fn set_body_field(body: &str, key: &str, value: &str) -> String {
    if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(body) {
        map.insert(key.to_string(), Value::String(value.to_string()));
        return serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_else(|_| body.into());
    }
    let pattern = format!(
        r#"("{}"\s*:\s*)("(?:[^"\\]|\\.)*"|[^,}}\n]*)"#,
        regex::escape(key)
    );
    match regex::Regex::new(&pattern) {
        Ok(re) => re
            .replacen(body, 1, |c: &regex::Captures| {
                format!("{}\"{}\"", &c[1], value)
            })
            .into_owned(),
        Err(_) => body.to_string(),
    }
}

/// Langkah Setup "Sign in" untuk `req`: nilai user/password di body diganti
/// `{{login_user}}` / `{{login_password}}`, token diambil ke `{{token}}`.
pub fn login_step(
    catalog: &FolderCatalog,
    req: &SavedRequest,
    candidate: &LoginCandidate,
    token_target: Option<&str>,
) -> HttpTestStep {
    let mut request = req.clone();
    request.url = rebase_url(&req.url, catalog);
    // Login tidak membawa token lama.
    if matches!(
        request.auth_type,
        HttpAuthType::BearerToken | HttpAuthType::JwtBearer | HttpAuthType::InheritParent
    ) {
        request.auth_type = HttpAuthType::NoAuth;
        request.bearer_token.clear();
    }
    let user = format!("{{{{{LOGIN_USER_VAR}}}}}");
    let pass = format!("{{{{{LOGIN_PASSWORD_VAR}}}}}");
    let form = request
        .form_data
        .iter()
        .any(|(k, _, on)| *on && !k.trim().is_empty());
    if form && request.body_text.trim().is_empty() {
        for (k, v, _) in request.form_data.iter_mut() {
            if candidate.user_key.as_deref() == Some(k.as_str()) {
                *v = user.clone();
            } else if candidate.pass_key.as_deref() == Some(k.as_str()) {
                *v = pass.clone();
            }
        }
    } else {
        let mut body = request.body_text.clone();
        if body.trim().is_empty() {
            body = "{}".into();
            request.body_type = HttpBodyType::Json;
        }
        let is_json = serde_json::from_str::<Value>(&body).is_ok();
        match &candidate.user_key {
            Some(k) => body = set_body_field(&body, k, &user),
            None if is_json => body = set_body_field(&body, "username", &user),
            None => {}
        }
        match &candidate.pass_key {
            Some(k) => body = set_body_field(&body, k, &pass),
            None if is_json => body = set_body_field(&body, "password", &pass),
            None => {}
        }
        request.body_text = body;
    }
    let extract = token_target
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| {
            vec![Extract {
                var: TOKEN_VAR.into(),
                from: t.to_string(),
            }]
        })
        .unwrap_or_default();
    HttpTestStep {
        id: LOGIN_STEP_ID.into(),
        name: "Sign in".into(),
        phase: StepPhase::Setup,
        notes: "Created by Quick test. Signs in with {{login_user}}.".into(),
        request,
        extract,
        assertions: vec![Assertion {
            target: "status".into(),
            op: AssertOp::LessThan,
            value: "300".into(),
        }],
        enabled: true,
        request_id: Some(req.id.clone()),
        ..Default::default()
    }
}

const TOKEN_KEYS: [&str; 7] = [
    "access_token",
    "accessToken",
    "token",
    "jwt",
    "id_token",
    "idToken",
    "auth_token",
];
const TOKEN_HEADERS: [&str; 4] = ["x-auth-token", "x-access-token", "access-token", "token"];

fn json_token_path(v: &Value, path: &str, depth: usize) -> Option<String> {
    let Value::Object(map) = v else {
        return None;
    };
    for k in TOKEN_KEYS {
        if let Some((key, Value::String(s))) = map.get_key_value(k)
            && s.len() >= 8
        {
            return Some(format!("{path}.{key}"));
        }
    }
    if depth == 0 {
        return None;
    }
    map.iter().find_map(|(k, child)| {
        // Kunci dengan titik atau kurung tidak bisa ditulis sebagai path.
        if k.contains(['.', '[', ']']) {
            return None;
        }
        json_token_path(child, &format!("{path}.{k}"), depth - 1)
    })
}

/// Lokasi token di respons login: `json:$.…`, `header:<nama>` atau
/// `cookie:<nama>`. Target yang dikembalikan selalu terbaca dari `resp`.
pub fn find_token_target(resp: &HttpClientResponse) -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(json) = serde_json::from_str::<Value>(&resp.body)
        && let Some(p) = json_token_path(&json, "$", 3)
    {
        candidates.push(format!("json:{p}"));
    }
    for (k, _) in &resp.headers {
        if TOKEN_HEADERS.iter().any(|h| k.eq_ignore_ascii_case(h)) {
            candidates.push(format!("header:{k}"));
        }
    }
    for (k, v) in &resp.headers {
        if !k.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let name = v.split(['=', ';']).next().unwrap_or("").trim();
        let lower = name.to_ascii_lowercase();
        if !name.is_empty() && (is_sensitive_var(name) || lower.contains("auth") || lower == "jwt")
        {
            candidates.push(format!("cookie:{name}"));
        }
    }
    candidates
        .into_iter()
        .find(|t| read_target(resp, t).is_some_and(|v| !v.trim().is_empty()))
}

/// Hasil percobaan login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginProbe {
    pub status: u16,
    /// Lokasi token di respons, `None` bila tidak ditemukan.
    pub token_target: Option<String>,
}

impl LoginProbe {
    /// Kalimat untuk form.
    pub fn message(&self) -> String {
        match &self.token_target {
            Some(t) => format!("Signed in (HTTP {}). Token found at {t}.", self.status),
            None => format!(
                "Signed in (HTTP {}), but no token was found in the answer. Steps rely on the session cookie.",
                self.status
            ),
        }
    }
}

/// Kirim langkah login dengan `vars` lewat `send` dan cari lokasi token.
/// Gagal bila variabel belum terisi, server tidak menjawab, atau status
/// bukan 2xx. Pesan error tidak memuat password (body disamarkan).
pub fn probe_login(
    step: &HttpTestStep,
    vars: &std::collections::HashMap<String, String>,
    send: &dyn Fn(crate::http_send::RequestSpec) -> HttpClientResponse,
) -> Result<LoginProbe, String> {
    let req = crate::http_tests::resolve_request(&step.request, vars);
    let mut missing = crate::http_tests::unresolved_vars(&req.url);
    missing.extend(crate::http_tests::unresolved_vars(&req.body_text));
    for (_, v, on) in &req.form_data {
        if *on {
            missing.extend(crate::http_tests::unresolved_vars(v));
        }
    }
    missing.dedup();
    if !missing.is_empty() {
        let names: Vec<String> = missing.iter().map(|m| format!("{{{{{m}}}}}")).collect();
        return Err(format!("Missing value for {}", names.join(", ")));
    }
    let resp = send(crate::http_send::RequestSpec::from_saved(&req));
    if let Some(e) = &resp.error {
        return Err(format!("No answer from the server: {e}"));
    }
    if !(200..300).contains(&resp.status) {
        let body = crate::http_tests::redact_body(&resp.body);
        return Err(format!(
            "The server answered HTTP {}: {}",
            resp.status,
            crate::repo_scan::truncate_chars(body.trim(), 240)
        ));
    }
    Ok(LoginProbe {
        status: resp.status,
        token_target: find_token_target(&resp),
    })
}

// ─── Area endpoint ──────────────────────────────────────────────────────────

/// Sekelompok endpoint satu folder, mis. semua `/api/v1/purchase-orders/…`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointArea {
    /// `folder_id/area`.
    pub key: String,
    pub name: String,
    pub request_ids: Vec<String>,
}

fn is_param_segment(seg: &str) -> bool {
    seg.starts_with(':')
        || seg.starts_with('{')
        || seg.contains("{{")
        || seg.starts_with('<')
        || (!seg.is_empty() && seg.chars().all(|c| c.is_ascii_digit()))
}

fn is_version_segment(seg: &str) -> bool {
    let s = seg.to_ascii_lowercase();
    s == "api"
        || s == "rest"
        || (s.len() > 1 && s.starts_with('v') && s[1..].chars().all(|c| c.is_ascii_digit()))
}

/// Nama area request: segmen path pertama yang bermakna.
pub fn area_of(req: &SavedRequest) -> String {
    request_path(req)
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .find(|s| !is_param_segment(s) && !is_version_segment(s))
        .map(str::to_string)
        .unwrap_or_else(|| "(root)".to_string())
}

/// Kelompokkan request satu folder menurut area, urutan kemunculan pertama.
pub fn endpoint_areas(catalog: &FolderCatalog) -> Vec<EndpointArea> {
    let mut out: Vec<EndpointArea> = Vec::new();
    for r in &catalog.requests {
        let name = area_of(r);
        match out.iter_mut().find(|a| a.name == name) {
            Some(a) => a.request_ids.push(r.id.clone()),
            None => out.push(EndpointArea {
                key: format!("{}/{name}", catalog.folder_id),
                name,
                request_ids: vec![r.id.clone()],
            }),
        }
    }
    out
}

/// Saring katalog menurut centang form. `folders` kosong = semua folder;
/// folder tanpa entri di `areas` = semua areanya.
pub fn filter_catalogs(
    catalogs: &[FolderCatalog],
    folders: &[String],
    areas: &[String],
) -> Vec<FolderCatalog> {
    catalogs
        .iter()
        .filter(|c| folders.is_empty() || folders.contains(&c.folder_id))
        .filter_map(|c| {
            let prefix = format!("{}/", c.folder_id);
            let picked: Vec<&str> = areas
                .iter()
                .filter_map(|a| a.strip_prefix(&prefix))
                .collect();
            if picked.is_empty() {
                return Some(c.clone());
            }
            let mut c = c.clone();
            c.requests.retain(|r| picked.contains(&area_of(r).as_str()));
            (!c.requests.is_empty()).then_some(c)
        })
        .collect()
}

/// Variabel base URL katalog (`base_url_x = origin`).
pub fn base_vars(catalogs: &[FolderCatalog]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for c in catalogs {
        if !c.base_url.is_empty() && !out.iter().any(|(k, _)| *k == c.base_var) {
            out.push((c.base_var.clone(), c.base_url.clone()));
        }
    }
    out
}

// ─── Quick check tanpa AI ───────────────────────────────────────────────────

/// Langkah "Quick check": satu langkah Test per request GET tanpa parameter
/// path, yang harus menjawab di bawah 400. Tidak membuat data, jadi tidak
/// butuh cleanup.
pub fn smoke_steps(catalogs: &[FolderCatalog], with_login: bool) -> Vec<HttpTestStep> {
    let mut out = Vec::new();
    for c in catalogs {
        for r in &c.requests {
            if r.method != HttpMethod::GET || is_login_request(r) {
                continue;
            }
            let path = request_path(r);
            let url = rebase_url(&r.url, c);
            // Variabel selain base URL di depan (mis. `{{id}}`) belum punya nilai.
            let extra_vars = url.matches("{{").count() > usize::from(url.starts_with("{{"));
            if path.split('/').any(is_param_segment) || extra_vars {
                continue;
            }
            let mut request = r.clone();
            request.url = url;
            if with_login
                && matches!(
                    request.auth_type,
                    HttpAuthType::NoAuth
                        | HttpAuthType::InheritParent
                        | HttpAuthType::BearerToken
                        | HttpAuthType::JwtBearer
                )
            {
                request.auth_type = HttpAuthType::BearerToken;
                request.bearer_token = format!("{{{{{TOKEN_VAR}}}}}");
            }
            out.push(HttpTestStep {
                name: format!("Open {}", r.display_name()),
                phase: StepPhase::Test,
                group: area_of(r),
                notes: format!("Quick check: GET {path} answers without an error."),
                request,
                assertions: vec![Assertion {
                    target: "status".into(),
                    op: AssertOp::LessThan,
                    value: "400".into(),
                }],
                enabled: true,
                request_id: Some(r.id.clone()),
                ..Default::default()
            });
        }
    }
    out
}

/// Kalimat tetap untuk AI saat langkah login sudah ada.
pub fn login_instructions() -> String {
    format!(
        "A sign-in step with id `{LOGIN_STEP_ID}` already exists and provides `{{{{{TOKEN_VAR}}}}}`. \
         Do not add another login step. Use auth `bearer` with `{{{{{TOKEN_VAR}}}}}` on protected \
         endpoints. The account is `{{{{{LOGIN_USER_VAR}}}}}`; never write its password."
    )
}

// ─── Alur bisnis terpilih ───────────────────────────────────────────────────

/// Katalog yang hanya berisi request milik alur terpilih ditambah request login.
/// Langkah di-resolve dengan `resolve_step` (K15); yang tidak ter-resolve
/// dilewati. Tanpa alur, semua katalog dikembalikan apa adanya.
pub fn catalogs_for_flows(
    all: &[FolderCatalog],
    flows: &[&BusinessFlow],
    login_request_id: Option<&str>,
) -> Vec<FolderCatalog> {
    if flows.is_empty() {
        return all.to_vec();
    }
    // Pasangan (folder_id, request id lokal) yang dipertahankan.
    let mut keep: Vec<(String, String)> = Vec::new();
    for flow in flows {
        for step in &flow.steps {
            if let Some((cat, req)) = resolve_step(step, all) {
                keep.push((cat.folder_id.clone(), req.id.clone()));
            }
        }
    }
    if let Some(login) = login_request_id.filter(|l| !l.is_empty()) {
        for cat in all {
            if cat.requests.iter().any(|r| r.id == login) {
                keep.push((cat.folder_id.clone(), login.to_string()));
            }
        }
    }
    all.iter()
        .filter_map(|c| {
            let mut c = c.clone();
            c.requests
                .retain(|r| keep.iter().any(|(f, id)| *f == c.folder_id && *id == r.id));
            (!c.requests.is_empty()).then_some(c)
        })
        .collect()
}

/// Instruksi untuk generator: satu group per alur, bernama persis judul alur.
/// Id yang ditulis adalah id request lokal; langkah tak ter-resolve dilewati.
pub fn flows_instructions(flows: &[&BusinessFlow], catalogs: &[FolderCatalog]) -> String {
    let mut out = String::from(
        "Test these user flows. Make one group per flow, named exactly as the flow title:\n",
    );
    for (i, flow) in flows.iter().enumerate() {
        let parts: Vec<String> = flow
            .steps
            .iter()
            .filter_map(|s| {
                let (_, req) = resolve_step(s, catalogs)?;
                let purpose = if !s.purpose.trim().is_empty() {
                    s.purpose.trim()
                } else if !req.name.trim().is_empty() {
                    req.name.trim()
                } else {
                    req.id.as_str()
                };
                Some(format!("{purpose} ({})", req.id))
            })
            .collect();
        out.push_str(&format!(
            "{}. {} — {}\n",
            i + 1,
            flow.title,
            parts.join(", ")
        ));
    }
    out
}

/// Tambahkan variabel `add` ke variabel suite hanya bila namanya belum dikenal
/// (K13: env atau suite belum punya nilai tidak kosong). Entri suite yang kosong
/// diisi; nilai yang ada tidak pernah diganti.
pub fn add_missing_vars(
    suite_vars: &mut Vec<(String, String)>,
    env_vars: &HashMap<String, String>,
    add: impl IntoIterator<Item = (String, String)>,
) {
    for (k, v) in add {
        if env_vars.get(&k).is_some_and(|x| !x.trim().is_empty())
            || suite_vars
                .iter()
                .any(|(x, y)| x.trim() == k && !y.trim().is_empty())
        {
            continue;
        }
        match suite_vars.iter_mut().find(|(x, _)| x.trim() == k) {
            Some(slot) => slot.1 = v,
            None => suite_vars.push((k, v)),
        }
    }
}

/// Hasil satu alur setelah run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowOutcome {
    Passed,
    /// Nama langkah pertama yang gagal.
    FailedAt(String),
    NotRun,
}

/// Per alur: hasil dari `run.results` yang `group`-nya sama dengan judul alur
/// menurut [`norm_title`]; tanpa hasil, atau semuanya Skipped, berarti `NotRun`.
/// Hasil Error/Failed/Blocked pertama menentukan `FailedAt`.
pub fn flow_outcomes(flows: &[&BusinessFlow], run: &TestRun) -> Vec<(String, FlowOutcome)> {
    flows
        .iter()
        .map(|flow| {
            let title = norm_title(&flow.title);
            let mut any = false;
            let mut failed: Option<String> = None;
            for r in run.results.iter().filter(|r| norm_title(&r.group) == title) {
                match r.outcome() {
                    StepOutcome::Skipped => continue,
                    StepOutcome::Error | StepOutcome::Failed | StepOutcome::Blocked => {
                        failed = Some(r.name.clone());
                        break;
                    }
                    StepOutcome::Passed => any = true,
                }
            }
            let outcome = match failed {
                Some(name) => FlowOutcome::FailedAt(name),
                None if any => FlowOutcome::Passed,
                None => FlowOutcome::NotRun,
            };
            (flow.id.clone(), outcome)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(id: &str, method: HttpMethod, url: &str, body: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            name: id.into(),
            method,
            url: url.into(),
            body_text: body.into(),
            body_type: if body.is_empty() {
                HttpBodyType::NoBody
            } else {
                HttpBodyType::Json
            },
            ..Default::default()
        }
    }

    fn catalog(requests: Vec<SavedRequest>) -> FolderCatalog {
        FolderCatalog {
            folder_id: "f1".into(),
            folder_name: "Shop".into(),
            base_var: "base_url_shop".into(),
            base_url: "http://localhost:3000".into(),
            requests,
        }
    }

    #[test]
    fn detects_login_and_ignores_other_posts() {
        let c = catalog(vec![
            req(
                "create",
                HttpMethod::POST,
                "http://localhost:3000/api/users",
                r#"{"name":"a","email":"b"}"#,
            ),
            req(
                "login",
                HttpMethod::POST,
                "http://localhost:3000/api/auth/login",
                r#"{"email":"a@b.c","password":"x"}"#,
            ),
            req(
                "logout",
                HttpMethod::POST,
                "http://localhost:3000/api/auth/logout",
                r#"{"password":"x"}"#,
            ),
        ]);
        let found = detect_login_requests(std::slice::from_ref(&c));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].request_id, "login");
        assert_eq!(found[0].user_key.as_deref(), Some("email"));
        assert_eq!(found[0].pass_key.as_deref(), Some("password"));
        assert!(is_login_request(&c.requests[1]));
        assert!(!is_login_request(&c.requests[0]));
    }

    #[test]
    fn detects_login_keys_in_body_with_template_values() {
        let r = req(
            "l",
            HttpMethod::POST,
            "http://h/signin",
            r#"{"username": {{user}}, "kata_sandi": {{pw}}}"#,
        );
        assert!(is_login_request(&r));
    }

    #[test]
    fn login_step_replaces_credentials_and_rebases_url() {
        let c = catalog(vec![req(
            "login",
            HttpMethod::POST,
            "http://localhost:3000/api/auth/login",
            r#"{"email":"real@x.com","password":"secret","remember":true}"#,
        )]);
        let cand = detect_login_requests(std::slice::from_ref(&c)).remove(0);
        let step = login_step(&c, &c.requests[0], &cand, Some("json:$.data.token"));
        assert_eq!(step.id, LOGIN_STEP_ID);
        assert_eq!(step.phase, StepPhase::Setup);
        assert_eq!(step.request.url, "{{base_url_shop}}/api/auth/login");
        let body: Value = serde_json::from_str(&step.request.body_text).expect("json");
        assert_eq!(body["email"], "{{login_user}}");
        assert_eq!(body["password"], "{{login_password}}");
        assert_eq!(body["remember"], true);
        assert!(!step.request.body_text.contains("secret"));
        assert_eq!(step.extract[0].var, "token");
        assert_eq!(step.extract[0].from, "json:$.data.token");
    }

    #[test]
    fn login_step_handles_non_json_template_body() {
        let c = catalog(vec![req(
            "login",
            HttpMethod::POST,
            "http://localhost:3000/login",
            r#"{"username": {{u}}, "password": "old"}"#,
        )]);
        let cand = candidate_for(&c, &c.requests[0]);
        let step = login_step(&c, &c.requests[0], &cand, None);
        assert!(
            step.request
                .body_text
                .contains(r#""username": "{{login_user}}""#)
        );
        assert!(
            step.request
                .body_text
                .contains(r#""password": "{{login_password}}""#)
        );
        assert!(step.extract.is_empty());
    }

    #[test]
    fn finds_token_in_json_header_or_cookie() {
        let mut resp = HttpClientResponse {
            status: 200,
            status_text: "OK".into(),
            body: r#"{"data":{"user":{"id":1},"access_token":"abcdefghijk"}}"#.into(),
            headers: vec![],
            time_ms: 1,
            size_bytes: 0,
            error: None,
            ..Default::default()
        };
        assert_eq!(
            find_token_target(&resp).as_deref(),
            Some("json:$.data.access_token")
        );
        resp.body = r#"{"ok":true}"#.into();
        resp.headers = vec![(
            "Set-Cookie".into(),
            "session_id=abc123; Path=/; HttpOnly".into(),
        )];
        assert_eq!(
            find_token_target(&resp).as_deref(),
            Some("cookie:session_id")
        );
        resp.headers = vec![("X-Auth-Token".into(), "tok-123456".into())];
        assert_eq!(
            find_token_target(&resp).as_deref(),
            Some("header:X-Auth-Token")
        );
        resp.headers.clear();
        assert_eq!(find_token_target(&resp), None);
    }

    fn response(status: u16, body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status,
            status_text: String::new(),
            body: body.into(),
            headers: vec![],
            time_ms: 1,
            size_bytes: body.len(),
            error: None,
            ..Default::default()
        }
    }

    #[test]
    fn probe_login_reports_token_and_hides_password() {
        let c = catalog(vec![req(
            "login",
            HttpMethod::POST,
            "http://localhost:3000/login",
            r#"{"email":"a","password":"b"}"#,
        )]);
        let cand = candidate_for(&c, &c.requests[0]);
        let step = login_step(&c, &c.requests[0], &cand, None);
        let mut vars = std::collections::HashMap::new();
        vars.insert("base_url_shop".to_string(), "http://h".to_string());
        vars.insert(LOGIN_USER_VAR.to_string(), "qa@x".to_string());
        let err = probe_login(&step, &vars, &|_| response(200, "{}")).unwrap_err();
        assert!(err.contains("{{login_password}}"));

        vars.insert(LOGIN_PASSWORD_VAR.to_string(), "Sup3rSecret".to_string());
        let sent = std::cell::RefCell::new(String::new());
        let ok = probe_login(&step, &vars, &|spec| {
            *sent.borrow_mut() = spec.full_url();
            response(200, r#"{"token":"abcdefghijkl"}"#)
        })
        .expect("signed in");
        assert_eq!(sent.borrow().as_str(), "http://h/login");
        assert_eq!(ok.token_target.as_deref(), Some("json:$.token"));

        let err = probe_login(&step, &vars, &|_| {
            response(401, r#"{"error":"bad","password":"Sup3rSecret"}"#)
        })
        .unwrap_err();
        assert!(err.contains("HTTP 401"));
        assert!(!err.contains("Sup3rSecret"));
    }

    #[test]
    fn groups_endpoints_by_area() {
        let c = catalog(vec![
            req("a", HttpMethod::GET, "http://h/api/v1/orders", ""),
            req("b", HttpMethod::GET, "http://h/api/v1/orders/{id}", ""),
            req("c", HttpMethod::GET, "http://h/api/v1/vendors", ""),
            req("d", HttpMethod::GET, "http://h/", ""),
        ]);
        let areas = endpoint_areas(&c);
        let names: Vec<&str> = areas.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["orders", "vendors", "(root)"]);
        assert_eq!(areas[0].request_ids, ["a", "b"]);
        assert_eq!(areas[0].key, "f1/orders");
    }

    #[test]
    fn filters_catalogs_by_folder_and_area() {
        let c = catalog(vec![
            req("a", HttpMethod::GET, "http://h/orders", ""),
            req("b", HttpMethod::GET, "http://h/vendors", ""),
        ]);
        let mut other = c.clone();
        other.folder_id = "f2".into();
        let all = vec![c, other];
        assert_eq!(filter_catalogs(&all, &[], &[]).len(), 2);
        let only_f1 = filter_catalogs(&all, &["f1".into()], &[]);
        assert_eq!(only_f1.len(), 1);
        let orders = filter_catalogs(&all, &[], &["f1/orders".into()]);
        assert_eq!(orders[0].requests.len(), 1);
        assert_eq!(orders[0].requests[0].id, "a");
        // Folder lain tanpa pilihan area tetap utuh.
        assert_eq!(orders[1].requests.len(), 2);
    }

    #[test]
    fn smoke_steps_skip_writes_params_and_login() {
        let c = catalog(vec![
            req("list", HttpMethod::GET, "http://localhost:3000/orders", ""),
            req(
                "one",
                HttpMethod::GET,
                "http://localhost:3000/orders/{id}",
                "",
            ),
            req(
                "byvar",
                HttpMethod::GET,
                "http://localhost:3000/o/{{oid}}",
                "",
            ),
            req(
                "make",
                HttpMethod::POST,
                "http://localhost:3000/orders",
                "{}",
            ),
        ]);
        let steps = smoke_steps(std::slice::from_ref(&c), true);
        assert_eq!(steps.len(), 1);
        let s = &steps[0];
        assert_eq!(s.request.url, "{{base_url_shop}}/orders");
        assert_eq!(s.request.auth_type, HttpAuthType::BearerToken);
        assert_eq!(s.request.bearer_token, "{{token}}");
        assert_eq!(s.group, "orders");
        assert_eq!(s.assertions[0].op, AssertOp::LessThan);
        let no_login = smoke_steps(std::slice::from_ref(&c), false);
        assert_eq!(no_login[0].request.auth_type, HttpAuthType::NoAuth);
    }

    #[test]
    fn rebase_keeps_foreign_hosts() {
        let c = catalog(vec![]);
        assert_eq!(
            rebase_url("http://localhost:3000?x=1", &c),
            "{{base_url_shop}}?x=1"
        );
        assert_eq!(
            rebase_url("http://localhost:30001/a", &c),
            "http://localhost:30001/a"
        );
    }

    // ─── Alur bisnis ────────────────────────────────────────────────────────

    use crate::business_flows::FlowRequest;
    use crate::http_tests::StepResult;

    fn flow(id: &str, title: &str, steps: Vec<FlowRequest>) -> BusinessFlow {
        BusinessFlow {
            id: id.into(),
            title: title.into(),
            why: String::new(),
            steps,
        }
    }

    fn fstep(id: &str, method: &str, path: &str, purpose: &str) -> FlowRequest {
        FlowRequest {
            request_id: id.into(),
            method: method.into(),
            path: path.into(),
            purpose: purpose.into(),
        }
    }

    fn vendor_flow() -> BusinessFlow {
        flow(
            "bf_1",
            "Create and remove a vendor",
            vec![fstep(
                "r_vendor_create",
                "POST",
                "/vendors",
                "create a vendor",
            )],
        )
    }

    fn flow_catalog() -> FolderCatalog {
        let mut c = catalog(vec![
            req("r_login", HttpMethod::POST, "http://x/auth/login", ""),
            req("r_vendor_create", HttpMethod::POST, "http://x/vendors", ""),
            req("r_other", HttpMethod::GET, "http://x/other", ""),
        ]);
        for r in &mut c.requests {
            r.route = Some(r.url.trim_start_matches("http://x").to_string());
        }
        c
    }

    #[test]
    fn old_setup_json_without_flow_ids_loads() {
        let s: QuickSetup = serde_json::from_str(r#"{"folders":["f1"],"depth":"flows"}"#).unwrap();
        assert!(s.flow_ids.is_empty());
        let out = serde_json::to_string(&s).unwrap();
        assert!(!out.contains("flow_ids"));
    }

    #[test]
    fn catalogs_for_flows_keeps_flow_requests_and_login() {
        let f = vendor_flow();
        let out = catalogs_for_flows(&[flow_catalog()], &[&f], Some("r_login"));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].folder_id, "f1");
        let ids: Vec<&str> = out[0].requests.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["r_login", "r_vendor_create"]);
    }

    #[test]
    fn catalogs_for_flows_empty_returns_all() {
        let all = [flow_catalog()];
        let out = catalogs_for_flows(&all, &[], Some("r_login"));
        assert_eq!(out[0].requests.len(), 3);
    }

    fn local_catalog() -> FolderCatalog {
        let mut r = req("srv_9", HttpMethod::POST, "http://x/vendors", "");
        r.route = Some("/vendors".into());
        catalog(vec![r])
    }

    #[test]
    fn flows_instructions_names_groups_by_title() {
        let f = vendor_flow();
        let text = flows_instructions(&[&f], &[flow_catalog()]);
        assert!(text.contains("named exactly as the flow title"), "{text}");
        assert!(
            text.contains("1. Create and remove a vendor — create a vendor (r_vendor_create)"),
            "{text}"
        );
    }

    #[test]
    fn flows_instructions_uses_local_ids() {
        let f = flow(
            "bf_1",
            "Vendors",
            vec![fstep("author_1", "POST", "/vendors", "create a vendor")],
        );
        let text = flows_instructions(&[&f], &[local_catalog()]);
        assert!(text.contains("(srv_9)"), "{text}");
        assert!(!text.contains("author_1"), "{text}");
    }

    #[test]
    fn catalogs_for_flows_resolves_by_route() {
        let f = flow(
            "bf_1",
            "Vendors",
            vec![fstep("author_1", "POST", "/vendors", "create a vendor")],
        );
        let out = catalogs_for_flows(&[local_catalog()], &[&f], None);
        assert_eq!(out[0].requests[0].id, "srv_9");
    }

    fn result(name: &str, group: &str, failed: bool) -> StepResult {
        StepResult {
            name: name.into(),
            group: group.into(),
            error: failed.then(|| "boom".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn flow_outcomes_maps_groups() {
        let f1 = vendor_flow();
        let f2 = flow("bf_2", "Other flow", vec![]);
        let run = TestRun {
            results: vec![
                result("Create vendor", "Create and remove a vendor", false),
                result("Delete vendor", "Create and remove a vendor", true),
            ],
            ..Default::default()
        };
        assert_eq!(
            flow_outcomes(&[&f1, &f2], &run),
            vec![
                (
                    "bf_1".to_string(),
                    FlowOutcome::FailedAt("Delete vendor".into())
                ),
                ("bf_2".to_string(), FlowOutcome::NotRun),
            ]
        );
        let ok = TestRun {
            results: vec![result("Create vendor", "Create and remove a vendor", false)],
            ..Default::default()
        };
        assert_eq!(flow_outcomes(&[&f1], &ok)[0].1, FlowOutcome::Passed);
    }

    #[test]
    fn add_missing_vars_fills_only_unknown() {
        let env: HashMap<String, String> = [
            ("a".to_string(), "env".to_string()),
            ("b".to_string(), String::new()),
        ]
        .into();
        let mut suite = vec![
            ("c".to_string(), "mine".to_string()),
            ("d".to_string(), String::new()),
        ];
        add_missing_vars(
            &mut suite,
            &env,
            ["a", "b", "c", "d", "e"].map(|k| (k.to_string(), format!("new_{k}"))),
        );
        assert_eq!(
            suite,
            [
                ("c".to_string(), "mine".to_string()),
                ("d".to_string(), "new_d".to_string()),
                ("b".to_string(), "new_b".to_string()),
                ("e".to_string(), "new_e".to_string()),
            ]
        );
    }

    #[test]
    fn flow_outcomes_matches_normalized_group() {
        let f1 = vendor_flow();
        let run = TestRun {
            results: vec![result("Create vendor", "create AND remove a vendor ", true)],
            ..Default::default()
        };
        assert_eq!(
            flow_outcomes(&[&f1], &run)[0].1,
            FlowOutcome::FailedAt("Create vendor".into())
        );
    }

    #[test]
    fn flow_outcomes_all_skipped_is_not_run() {
        let f1 = vendor_flow();
        let mut r = result("Create vendor", "Create and remove a vendor", false);
        r.skipped = true;
        let run = TestRun {
            results: vec![r],
            ..Default::default()
        };
        assert_eq!(flow_outcomes(&[&f1], &run)[0].1, FlowOutcome::NotRun);
    }
}
