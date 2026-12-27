//! Usulan business flow dari repository: prompt untuk AI dan parser balasannya.
//!
//! Headless. Juga memuat pengecekan server/login dan job latar belakang
//! pembacaan repository. Penerapan hasil ada di tahap UI.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use serde_json::Value;

use crate::agent::harness::ProgressStatus;
use crate::ai_assistant::ChatBackend;
use crate::models::structs::HttpClientResponse;
use crate::repo_scan::{RepoJobEvent, RepoScanError};

use crate::business_flows::{
    BusinessFlow, BusinessFlowSet, FlowLogin, FlowRequest, FlowServer, norm_title,
};
use crate::http_test_quick::{LOGIN_STEP_ID, QuickDepth, QuickSetup, catalogs_for_flows};
use crate::http_tests::{FolderCatalog, HttpTestStep, HttpTestSuite, catalog_text};
use crate::repo_scan::PromptMode;

/// Jumlah alur maksimum yang diterima dari balasan AI.
pub const MAX_FLOWS: usize = 8;
/// Jumlah langkah maksimum per alur.
pub const MAX_STEPS_PER_FLOW: usize = 12;

const MAX_SUMMARY: usize = 300;
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 200;
const MAX_NOTES: usize = 5;

const PLAN_FORMAT: &str = r#"{"summary":"Purchasing app","servers":[{"folder_id":"f1","base_url":"http://localhost:8080","evidence":".env.example PORT=8080"}],
 "login":{"request_id":"r_login","user_hint":"admin@example.com","evidence":"database/seeders/UserSeeder.php"},
 "flows":[{"title":"Create and remove a vendor","why":"Vendors are needed before orders",
           "steps":[{"request_id":"r_vendor_create","purpose":"create a vendor"},{"request_id":"r_vendor_get","purpose":"read it back"},{"request_id":"r_vendor_delete","purpose":"remove it"}]}],
 "notes":["Needs a seeded admin"]}"#;

/// Prompt sistem dan user untuk meminta usulan alur bisnis.
pub fn build_plan_prompts(
    catalogs: &[FolderCatalog],
    mode: PromptMode,
    hints: &str,
) -> (String, String) {
    let mut system = String::from(
        "You read a code repository and describe its business flows so a junior developer \
         can understand and test them.\n",
    );
    match mode {
        PromptMode::ReadRepo => {
            system.push_str("Read the repository in the current directory yourself.\n")
        }
        PromptMode::Snippets => system.push_str("You cannot read files; use the excerpts below.\n"),
    }
    system.push_str(
        "Use only request ids from the catalog.\n\
         A flow is a user journey across several requests, ordered create, read, update, \
         delete; give each step a one-line purpose in plain English.\n\
         Find the server base URL in config files (.env.example, docker-compose, framework \
         config) and cite the file.\n\
         Find the sign-in request and a test username from seeders or fixtures. Never include \
         passwords, tokens or secrets.\n\
         Reply with ONLY one JSON object, no prose and no markdown fence, shaped like this \
         example:\n",
    );
    system.push_str(PLAN_FORMAT);
    system.push('\n');

    let mut user = format!("Endpoint catalog:\n{}", catalog_text(catalogs));
    if mode == PromptMode::Snippets && !hints.trim().is_empty() {
        user.push_str("\nRepository excerpts:\n");
        user.push_str(&crate::repo_endpoints::redact_code_secrets(hints));
    }
    (system, user)
}

fn re_secret_value() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        // Kunci mirip secret, lalu seluruh sisa nilai sampai akhir baris, `,` atau `;`
        // (menutup `Hash::make('x')`, `Bearer abc`, `base64:...`).
        regex::Regex::new(
            r#"(?i)((?:password|passwd|secret|token|api[_-]?key|pwd|key|credential|auth|private|access|dsn|database_url)\w*["']?\s*(?:=>|[:=]|\bis\b)\s*)[^\n,;]+"#,
        )
        .expect("regex secret valid")
    })
}

fn re_url_userinfo() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/@:]+:[^\s/@]+@"#)
            .expect("regex userinfo valid")
    })
}

/// Samarkan nilai secret di teks bebas dari AI atau file repository: userinfo URL,
/// nilai berkutip lewat `redact_code_secrets`, nilai tanpa kutip lewat regex.
fn scrub(s: &str) -> String {
    let u = re_url_userinfo().replace_all(s, format!("${{1}}{}@", crate::http_ai::REDACTED));
    let a = crate::repo_endpoints::redact_code_secrets(&u);
    re_secret_value()
        .replace_all(&a, format!("${{1}}{}", crate::http_ai::REDACTED))
        .into_owned()
}

fn re_secret_value_strict() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        // Hanya kunci yang jelas secret (boleh berawalan `DB_` dsb.), pemisah `:`,
        // `=`, `=>` atau ` is `; nilainya satu kata atau panggilan `Hash::make('x')`.
        regex::Regex::new(
            r#"(?i)(\b\w*?(?:password|passwd|pwd|secret|token|api[_-]?key|credential)\w*["']?(?:\s*(?:=>|[:=])\s*|\s+is\s+))(?:[\w\\]+(?:::\w+)*\s*\([^)\n]*\)|[^\s,;]+)"#,
        )
        .expect("regex secret strict valid")
    })
}

/// Penyamaran untuk teks bebas balasan AI (ringkasan, judul, alasan, catatan)
/// yang dibaca junior dan dibagikan ke rekan: lebih ketat dari [`scrub`] agar
/// "Authentication: ..." atau "Primary key: id" tidak ikut tersamar.
fn scrub_text(s: &str) -> String {
    let u = re_url_userinfo().replace_all(s, format!("${{1}}{}@", crate::http_ai::REDACTED));
    let a = crate::repo_endpoints::redact_code_secrets(&u);
    re_secret_value_strict()
        .replace_all(&a, format!("${{1}}{}", crate::http_ai::REDACTED))
        .into_owned()
}

/// Samarkan lalu potong per karakter (tanpa elipsis) agar panjang pasti <= `max`.
fn clip(s: &str, max: usize) -> String {
    scrub_text(s.trim()).chars().take(max).collect()
}

fn str_field(v: &Value, key: &str, max: usize) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .map(|s| clip(s, max))
        .unwrap_or_default()
}

/// Teks bebas (bukti, petunjuk user) yang menyebut secret dikosongkan seluruhnya.
fn safe_text(v: &Value, key: &str, max: usize) -> String {
    let s = str_field(v, key, max);
    let low = s.to_lowercase();
    const WORDS: [&str; 7] = [
        "password", "passwd", "secret", "token", "api_key", "apikey", "pwd",
    ];
    if WORDS.iter().any(|w| low.contains(w)) {
        String::new()
    } else {
        s
    }
}

/// Origin http(s) valid tanpa garis miring akhir; selain itu `None`.
fn clean_base_url(raw: &str) -> Option<String> {
    let t = raw.trim().trim_end_matches('/');
    let rest = t
        .strip_prefix("http://")
        .or_else(|| t.strip_prefix("https://"))?;
    if rest.is_empty()
        || rest.starts_with('/')
        || t.contains(['?', '#'])
        || rest.split('/').next().is_some_and(|a| a.contains('@'))
        || rest.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(t.to_string())
}

fn find_request<'a>(
    id: &str,
    catalogs: &'a [FolderCatalog],
) -> Option<&'a crate::http_collection::SavedRequest> {
    catalogs
        .iter()
        .flat_map(|c| c.requests.iter())
        .find(|r| r.id == id)
}

/// Parse balasan AI menjadi `BusinessFlowSet`. Hanya id request dari katalog
/// yang dipertahankan; method dan path diambil dari katalog, bukan dari AI.
pub fn parse_plan_reply(
    reply: &str,
    catalogs: &[FolderCatalog],
    project_id: &str,
) -> Result<BusinessFlowSet, String> {
    let json = crate::http_ai::extract_json(reply)?;
    let root: Value =
        serde_json::from_str(&json).map_err(|e| format!("The AI reply is not valid JSON: {e}"))?;
    if !root.is_object() {
        return Err("The AI reply is not a JSON object".into());
    }

    let mut set = BusinessFlowSet {
        project_id: project_id.to_string(),
        summary: str_field(&root, "summary", MAX_SUMMARY),
        ..Default::default()
    };

    if let Some(servers) = root.get("servers").and_then(Value::as_array) {
        for s in servers {
            let folder_id = str_field(s, "folder_id", MAX_TEXT);
            if !catalogs.iter().any(|c| c.folder_id == folder_id) {
                continue;
            }
            if set.servers.len() >= MAX_FLOWS
                || set.servers.iter().any(|x| x.folder_id == folder_id)
            {
                continue;
            }
            let Some(base_url) = s
                .get("base_url")
                .and_then(Value::as_str)
                .and_then(clean_base_url)
            else {
                continue;
            };
            set.servers.push(FlowServer {
                folder_id,
                base_url,
                evidence: safe_text(s, "evidence", MAX_TEXT),
            });
        }
    }

    if let Some(login) = root.get("login").filter(|l| l.is_object()) {
        let request_id = str_field(login, "request_id", MAX_TEXT);
        if find_request(&request_id, catalogs).is_some() {
            set.login = Some(FlowLogin {
                request_id,
                user_hint: safe_text(login, "user_hint", MAX_TEXT),
                evidence: safe_text(login, "evidence", MAX_TEXT),
            });
        }
    }

    if let Some(flows) = root.get("flows").and_then(Value::as_array) {
        for f in flows {
            if set.flows.len() >= MAX_FLOWS {
                break;
            }
            let title = str_field(f, "title", MAX_TITLE);
            let mut steps: Vec<FlowRequest> = Vec::new();
            for st in f
                .get("steps")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                if steps.len() >= MAX_STEPS_PER_FLOW {
                    break;
                }
                let id = str_field(st, "request_id", MAX_TEXT);
                let Some(req) = find_request(&id, catalogs) else {
                    continue;
                };
                if steps.iter().any(|x| x.request_id == id) {
                    continue;
                }
                steps.push(FlowRequest {
                    request_id: id,
                    method: req.method.label().to_string(),
                    path: crate::http_test_quick::request_path(req),
                    purpose: str_field(st, "purpose", MAX_TEXT),
                });
            }
            if title.is_empty() || steps.is_empty() {
                continue;
            }
            set.flows.push(BusinessFlow {
                id: String::new(),
                title,
                why: str_field(f, "why", MAX_TEXT),
                steps,
            });
        }
    }

    if set.flows.is_empty() {
        return Err("The AI reply did not match any flow to the saved requests".into());
    }

    if let Some(notes) = root.get("notes").and_then(Value::as_array) {
        set.notes = notes
            .iter()
            .filter_map(Value::as_str)
            .map(|n| clip(n, MAX_TEXT))
            .filter(|n| !n.is_empty())
            .take(MAX_NOTES)
            .collect();
    }

    set.assign_ids();
    Ok(set)
}

// ─── Pengecekan server dan login ─────────────────────────────────────────────

/// Hasil pengecekan satu server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerCheck {
    Reachable(u16),
    Unreachable(String),
    NotChecked(String),
}

/// Hasil pengecekan sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginCheck {
    /// Lokasi token, atau "no token".
    SignedIn(String),
    Failed(String),
    NotChecked(String),
}

/// K13: asal base URL yang dipakai run (lihat [`run_base_url`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlSource {
    Environment,
    Suite,
    Repository,
    SavedRequests,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRow {
    pub folder_id: String,
    pub base_var: String,
    pub url: String,
    pub source: UrlSource,
    pub check: ServerCheck,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Precheck {
    pub servers: Vec<ServerRow>,
    pub login: LoginCheck,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoPlan {
    pub set: BusinessFlowSet,
    pub precheck: Precheck,
}

fn non_empty(v: &str) -> bool {
    !v.trim().is_empty()
}

/// `name` punya nilai tidak kosong di env atau suite (K13: hanya itu yang "dikenal").
pub fn var_known(
    name: &str,
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
) -> bool {
    env_vars.get(name).is_some_and(|v| non_empty(v))
        || suite_vars
            .iter()
            .any(|(k, v)| k.trim() == name && non_empty(v))
}

/// Base URL usulan AI yang akan ditambahkan ke suite: hanya untuk nama yang
/// belum dikenal (env dan suite kosong/tidak ada). Dipakai `apply_plan` dan
/// pengecekan agar yang dicek sama dengan yang dijalankan.
pub fn proposed_set_vars(
    set: &BusinessFlowSet,
    catalogs: &[FolderCatalog],
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for server in &set.servers {
        let Some(cat) = catalogs.iter().find(|c| c.folder_id == server.folder_id) else {
            continue;
        };
        let known = var_known(&cat.base_var, env_vars, suite_vars)
            || out.iter().any(|(k, _)| *k == cat.base_var);
        if !known && non_empty(&server.base_url) {
            out.push((cat.base_var.clone(), server.base_url.clone()));
        }
    }
    out
}

/// Variabel awal run persis seperti runner: variabel suite ditambah `set_vars`
/// yang akan ditulis, digabung dengan env lewat `initial_vars_with`.
pub fn run_vars(
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
    set_vars: &[(String, String)],
) -> HashMap<String, String> {
    let suite = HttpTestSuite {
        variables: suite_vars.iter().chain(set_vars).cloned().collect(),
        ..Default::default()
    };
    crate::http_tests::initial_vars_with(&suite, env_vars)
}

/// Base URL satu katalog yang benar-benar dipakai run (K13), dibaca dari
/// [`run_vars`]. Asal: suite bila nilai suite yang menang, env bila env,
/// usulan AI bila dari `set_vars`; tanpa nilai, `catalog.base_url` (yang
/// ditambahkan Quick test ke suite sebelum run).
pub fn run_base_url(
    catalog: &FolderCatalog,
    run_vars: &HashMap<String, String>,
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
) -> (String, UrlSource) {
    let name = catalog.base_var.as_str();
    match run_vars.get(name).filter(|v| non_empty(v)) {
        Some(v) => {
            let source = if suite_vars
                .iter()
                .any(|(k, v)| k.trim() == name && non_empty(v))
            {
                UrlSource::Suite
            } else if env_vars.get(name).is_some_and(|v| non_empty(v)) {
                UrlSource::Environment
            } else {
                UrlSource::Repository
            };
            (v.trim().to_string(), source)
        }
        None => (catalog.base_url.clone(), UrlSource::SavedRequests),
    }
}

/// Baris server satu katalog tanpa pengecekan jaringan.
fn server_row(
    c: &FolderCatalog,
    run_vars: &HashMap<String, String>,
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
    check: impl FnOnce(&str) -> ServerCheck,
) -> ServerRow {
    let (url, source) = run_base_url(c, run_vars, env_vars, suite_vars);
    let check = check(&url);
    ServerRow {
        folder_id: c.folder_id.clone(),
        base_var: c.base_var.clone(),
        url,
        source,
        check,
    }
}

/// Baris server semua katalog tanpa jaringan (mode Production / skip).
fn unchecked_rows(
    set: &BusinessFlowSet,
    catalogs: &[FolderCatalog],
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
    why: &str,
) -> Vec<ServerRow> {
    let set_vars = proposed_set_vars(set, catalogs, env_vars, suite_vars);
    let vars = run_vars(env_vars, suite_vars, &set_vars);
    catalogs
        .iter()
        .map(|c| {
            server_row(c, &vars, env_vars, suite_vars, |_| {
                ServerCheck::NotChecked(why.into())
            })
        })
        .collect()
}

/// Cek server (GET tanpa auth) dan sign-in. `send` dipisah agar bisa dites.
pub fn precheck(
    set: &BusinessFlowSet,
    catalogs: &[FolderCatalog],
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
    send: &dyn Fn(crate::http_send::RequestSpec) -> HttpClientResponse,
) -> Precheck {
    precheck_with_cancel(
        set,
        catalogs,
        env_vars,
        suite_vars,
        send,
        &AtomicBool::new(false),
    )
    .unwrap_or_else(|| Precheck {
        servers: Vec::new(),
        login: LoginCheck::NotChecked("cancelled".into()),
    })
}

/// Seperti [`precheck`], tetapi berhenti (`None`) begitu `cancel` menyala.
pub fn precheck_with_cancel(
    set: &BusinessFlowSet,
    catalogs: &[FolderCatalog],
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
    send: &dyn Fn(crate::http_send::RequestSpec) -> HttpClientResponse,
    cancel: &AtomicBool,
) -> Option<Precheck> {
    // Variabel run yang sama dengan runner: URL dan kredensial yang dicek
    // adalah yang dipakai saat dijalankan.
    let set_vars = proposed_set_vars(set, catalogs, env_vars, suite_vars);
    let mut vars = run_vars(env_vars, suite_vars, &set_vars);
    let mut servers = Vec::new();
    for c in catalogs {
        if cancel.load(Ordering::SeqCst) {
            return None;
        }
        servers.push(server_row(c, &vars, env_vars, suite_vars, |url| {
            if url.trim().is_empty() {
                return ServerCheck::NotChecked("no server address".into());
            }
            let saved = crate::http_collection::SavedRequest {
                method: crate::models::structs::HttpMethod::GET,
                url: url.to_string(),
                ..Default::default()
            };
            let resp = send(crate::http_send::RequestSpec::from_saved(&saved));
            match resp.error {
                Some(e) => ServerCheck::Unreachable(scrub(&e)),
                None => ServerCheck::Reachable(resp.status),
            }
        }));
    }

    // Base URL tanpa nilai: Quick test menambahkan `catalog.base_url` ke suite.
    for (c, row) in catalogs.iter().zip(&servers) {
        vars.insert(c.base_var.clone(), row.url.clone());
    }
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    Some(Precheck {
        servers,
        login: login_check(set, catalogs, &vars, send),
    })
}

fn login_check(
    set: &BusinessFlowSet,
    catalogs: &[FolderCatalog],
    vars: &HashMap<String, String>,
    send: &dyn Fn(crate::http_send::RequestSpec) -> HttpClientResponse,
) -> LoginCheck {
    use crate::http_test_quick as q;
    let Some(l) = &set.login else {
        return LoginCheck::NotChecked("no sign-in request found".into());
    };
    let saved = |k: &str| vars.get(k).is_some_and(|v| !v.trim().is_empty());
    if !(saved(q::LOGIN_USER_VAR) && saved(q::LOGIN_PASSWORD_VAR)) {
        return LoginCheck::NotChecked("no saved password".into());
    }
    let Some((cat, req)) = q::find_request(catalogs, &l.request_id) else {
        return LoginCheck::NotChecked("no sign-in request found".into());
    };
    let cand = q::candidate_for(cat, req);
    let step = q::login_step(cat, req, &cand, None);
    match q::probe_login(&step, vars, send) {
        Ok(p) => LoginCheck::SignedIn(p.token_target.unwrap_or_else(|| "no token".into())),
        Err(e) => LoginCheck::Failed(scrub(&e)),
    }
}

// ─── Petunjuk dari repository ────────────────────────────────────────────────

const HINT_TOTAL_BYTES: usize = 50_000;
const HINT_FILE_BYTES: usize = 4_000;
const HINT_MAX_SEED_FILES: usize = 5;
const HINT_MAX_DEPTH: usize = 3;

fn read_head(path: &Path, max: usize) -> Option<String> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(max as u64)
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Potong string di batas karakter, maksimal `max` byte.
fn cut_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn push_hint(out: &mut String, title: &str, body: &str) {
    if out.len() >= HINT_TOTAL_BYTES {
        return;
    }
    // `scrub` juga menyamarkan nilai tanpa kutip (`DB_PASSWORD=x` di file env).
    let body = scrub(body);
    let chunk = format!("### {title}\n{body}\n\n");
    let room = HINT_TOTAL_BYTES - out.len();
    out.push_str(cut_bytes(&chunk, room));
}

/// Kumpulkan petunjuk untuk AI yang tidak bisa membaca repository: README,
/// contoh env, compose, seed/fixture, dan daftar route. Tanpa `.env` asli,
/// semua lewat `redact_code_secrets`, maksimal 50 000 byte.
pub fn collect_hints(root: &Path, cancel: &AtomicBool) -> String {
    let mut out = String::new();
    let mut seeds = 0usize;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if cancel.load(Ordering::SeqCst) || out.len() >= HINT_TOTAL_BYTES {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        let mut subdirs = Vec::new();
        for e in entries {
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let low = name.to_lowercase();
            if ft.is_dir() {
                if depth < HINT_MAX_DEPTH && !crate::repo_scan::SKIP_DIRS.contains(&name.as_str()) {
                    subdirs.push((e.path(), depth + 1));
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let env_example = matches!(low.as_str(), ".env.example" | ".env.sample" | ".env.dist");
            let wanted = env_example
                || (depth == 0
                    && (low.starts_with("readme")
                        || (low.starts_with("docker-compose")
                            && (low.ends_with(".yml") || low.ends_with(".yaml")))));
            let is_seed = !wanted
                && seeds < HINT_MAX_SEED_FILES
                && (low.contains("seed") || low.contains("fixture"));
            if !wanted && !is_seed {
                continue;
            }
            if is_seed {
                let ext = low.rsplit_once('.').map_or("", |(_, e)| e);
                const EXTS: [&str; 14] = [
                    "php", "js", "ts", "py", "rb", "go", "rs", "java", "kt", "cs", "json", "yml",
                    "yaml", "sql",
                ];
                if !EXTS.contains(&ext) {
                    continue;
                }
                // Dump SQL besar bukan petunjuk, dan bisa memuat data nyata.
                if ext == "sql"
                    && e.metadata()
                        .map_or(true, |m| m.len() > HINT_FILE_BYTES as u64)
                {
                    continue;
                }
                seeds += 1;
            }
            if let Some(body) = read_head(&e.path(), HINT_FILE_BYTES) {
                let path = e.path();
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                push_hint(&mut out, &rel, &body);
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }
    if !cancel.load(Ordering::SeqCst)
        && out.len() < HINT_TOTAL_BYTES
        && let Ok(scan) = crate::repo_endpoints::scan_routes(root, cancel)
        && !scan.hits.is_empty()
    {
        let lines: Vec<String> = scan
            .hits
            .iter()
            .map(|h| format!("{} {}  {}:{}", h.method, h.path, h.file, h.line))
            .collect();
        push_hint(&mut out, "Routes", &lines.join("\n"));
    }
    out
}

// ─── Job latar belakang ──────────────────────────────────────────────────────

pub struct RepoPlanInput {
    pub project_id: String,
    pub repo_path: Option<String>,
    pub repo_url: Option<String>,
    pub catalogs: Vec<FolderCatalog>,
    /// Variabel environment project (nama ke nilai); password login ikut di sini
    /// bila tersimpan di keychain.
    pub env_vars: HashMap<String, String>,
    /// `suite.variables` apa adanya (dipisah dari env supaya asal URL bisa dilaporkan, K13).
    pub suite_vars: Vec<(String, String)>,
    pub backend: ChatBackend,
    pub backend_label: String,
    pub cache_root: PathBuf,
    /// `true` = lewati pengecekan jaringan (Production atau tes).
    pub skip_checks: bool,
}

pub type RepoPlanEvent = RepoJobEvent<RepoPlan>;

pub struct RepoPlanHandle {
    pub rx: mpsc::Receiver<RepoPlanEvent>,
    cancel: Arc<AtomicBool>,
}

impl RepoPlanHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// Jalankan pembacaan repository di thread terpisah.
pub fn spawn_repo_plan(input: RepoPlanInput) -> RepoPlanHandle {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::spawn(move || {
        let result = run_repo_plan(&input, &tx, &flag).map_err(|e| match e {
            RepoScanError::Cancelled => "Cancelled".to_string(),
            other => {
                let msg = crate::repo_scan::redact(&other.to_string());
                log::warn!("[QUICK_REPO] plan failed: {msg}");
                msg
            }
        });
        let _ = tx.send(RepoPlanEvent::Finished(result));
    });
    RepoPlanHandle { rx, cancel }
}

fn run_repo_plan(
    input: &RepoPlanInput,
    tx: &mpsc::Sender<RepoPlanEvent>,
    cancel: &AtomicBool,
) -> Result<RepoPlan, RepoScanError> {
    use crate::repo_scan::{self, PromptMode, step};
    let prep = "Preparing the repository";
    let _ = tx.send(step(1, prep, None, ProgressStatus::Active));
    let source = repo_scan::choose_source(input.repo_path.as_deref(), input.repo_url.as_deref())?;
    let resolved = match repo_scan::resolve_repo(&source, &input.cache_root, cancel) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(step(1, prep, Some(e.to_string()), ProgressStatus::Error));
            return Err(e);
        }
    };
    let _ = tx.send(step(1, prep, None, ProgressStatus::Done));

    let (mode, workspace) =
        repo_scan::ai_workspace(&input.backend, &resolved, &input.cache_root, tx, cancel, 2)?;
    let hints = if mode == PromptMode::Snippets {
        let label = "Reading config and routes";
        let _ = tx.send(step(3, label, None, ProgressStatus::Active));
        let h = collect_hints(&resolved.root, cancel);
        let _ = tx.send(step(3, label, None, ProgressStatus::Done));
        h
    } else {
        String::new()
    };
    if cancel.load(Ordering::SeqCst) {
        return Err(RepoScanError::Cancelled);
    }

    let (system, user) = build_plan_prompts(&input.catalogs, mode, &hints);
    let ask = format!("Asking {} about the app's flows", input.backend_label);
    let _ = tx.send(step(4, ask.clone(), None, ProgressStatus::Active));
    let reply = repo_scan::ask_ai(&input.backend, system, user, workspace, tx, cancel);
    let mut set = match reply.and_then(|text| {
        parse_plan_reply(&text, &input.catalogs, &input.project_id).map_err(RepoScanError::Parse)
    }) {
        Ok(s) => s,
        Err(e) => {
            if !matches!(e, RepoScanError::Cancelled) {
                let _ = tx.send(step(4, ask, Some(e.to_string()), ProgressStatus::Error));
            }
            return Err(e);
        }
    };
    let _ = tx.send(step(
        4,
        ask,
        Some(format!("{} flow(s) proposed", set.flows.len())),
        ProgressStatus::Done,
    ));
    if cancel.load(Ordering::SeqCst) {
        return Err(RepoScanError::Cancelled);
    }
    set.repo_key = repo_scan::repo_key_for(input.repo_url.as_deref(), input.repo_path.as_deref());
    set.generated_at = chrono::Utc::now().to_rfc3339();
    set.backend = input.backend_label.clone();
    set.partial = mode == PromptMode::Snippets;

    let precheck = if input.skip_checks {
        Precheck {
            servers: unchecked_rows(
                &set,
                &input.catalogs,
                &input.env_vars,
                &input.suite_vars,
                "skipped",
            ),
            login: LoginCheck::NotChecked("skipped".into()),
        }
    } else {
        let label = "Checking the server and sign-in";
        let _ = tx.send(step(5, label, None, ProgressStatus::Active));
        let Some(p) = precheck_with_cancel(
            &set,
            &input.catalogs,
            &input.env_vars,
            &input.suite_vars,
            &crate::http_send::send_blocking,
            cancel,
        ) else {
            return Err(RepoScanError::Cancelled);
        };
        let _ = tx.send(step(5, label, None, ProgressStatus::Done));
        p
    };
    if cancel.load(Ordering::SeqCst) {
        return Err(RepoScanError::Cancelled);
    }
    Ok(RepoPlan { set, precheck })
}

// ─── Menerapkan usulan ───────────────────────────────────────────────────────

/// Yang ditambahkan `apply_plan` di luar `QuickSetup`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanApplied {
    /// Variabel suite yang DITAMBAHKAN (K13: hanya bila env dan suite belum punya
    /// nilai tidak kosong untuk nama itu). Tidak pernah mengganti nilai yang ada.
    pub set_vars: Vec<(String, String)>,
    pub user_hint: Option<String>,
}

/// Isi `setup` dari usulan: login, folder (katalog tempat langkah alur terpilih
/// ter-resolve), area kosong, depth Flows, `flow_ids` = alur dengan `selected[i]`.
pub fn apply_plan(
    plan: &RepoPlan,
    selected: &[bool],
    catalogs: &[FolderCatalog],
    env_vars: &HashMap<String, String>,
    suite_vars: &[(String, String)],
    setup: &mut QuickSetup,
) -> PlanApplied {
    let set = &plan.set;
    let chosen: Vec<&BusinessFlow> = set
        .flows
        .iter()
        .enumerate()
        .filter(|(i, _)| selected.get(*i).copied().unwrap_or(false))
        .map(|(_, f)| f)
        .collect();

    let mut applied = PlanApplied::default();
    if let Some(login) = &set.login {
        // Id login dicari persis di katalog lokal; bila tak ada, pilihan lama tetap.
        if catalogs
            .iter()
            .any(|c| c.requests.iter().any(|r| r.id == login.request_id))
        {
            setup.login_request_id = Some(login.request_id.clone());
            setup.login_by_ai = false;
        }
        let hint = login.user_hint.trim();
        if !hint.is_empty() {
            applied.user_hint = Some(hint.to_string());
        }
    }

    // Folder: katalog yang masih punya request alur terpilih (tanpa login).
    setup.folders = catalogs_for_flows(catalogs, &chosen, None)
        .into_iter()
        .filter(|_| !chosen.is_empty())
        .map(|c| c.folder_id)
        .collect();
    setup.areas.clear();
    setup.depth = QuickDepth::Flows;
    setup.flow_ids = chosen.iter().map(|f| f.id.clone()).collect();

    applied.set_vars = proposed_set_vars(set, catalogs, env_vars, suite_vars);
    applied
}

/// K12: hapus langkah lama yang `group`-nya sama (menurut [`norm_title`]) dengan
/// salah satu judul alur, beserta langkah yang `cleanup_for`-nya menunjuk id
/// langkah terhapus (seperti `cleanup_target`). `s_login` tidak disentuh.
pub fn remove_flow_steps(suite: &mut HttpTestSuite, titles: &[&str]) -> usize {
    let wanted: HashSet<String> = titles.iter().map(|t| norm_title(t)).collect();
    let before = suite.steps.len();
    let mut removed_ids: HashSet<String> = HashSet::new();
    suite.steps.retain(|s| {
        let hit = s.id != LOGIN_STEP_ID && wanted.contains(&norm_title(&s.group));
        if hit && !s.id.is_empty() {
            removed_ids.insert(s.id.clone());
        }
        !hit
    });
    suite.steps.retain(|s| {
        s.id == LOGIN_STEP_ID
            || !s
                .cleanup_for
                .as_deref()
                .is_some_and(|t| removed_ids.contains(t))
    });
    before - suite.steps.len()
}

/// Samakan `group` langkah hasil generate dengan judul alur terpilih: group
/// yang cocok menurut [`norm_title`] ditulis ulang persis seperti judulnya.
pub fn canonicalize_flow_groups(steps: &mut [HttpTestStep], titles: &[&str]) {
    for s in steps {
        let g = norm_title(&s.group);
        if let Some(t) = titles.iter().find(|t| norm_title(t) == g) {
            s.group = (*t).to_string();
        }
    }
}

/// Buang `flow_ids` yang tidak ada di `set`.
pub fn prune_flow_ids(setup: &mut QuickSetup, set: &BusinessFlowSet) {
    setup.flow_ids.retain(|id| set.flow(id).is_some());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::SavedRequest;
    use crate::models::structs::HttpMethod;

    fn req(id: &str, method: HttpMethod, route: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            method,
            route: Some(route.into()),
            ..Default::default()
        }
    }

    fn catalog() -> FolderCatalog {
        FolderCatalog {
            folder_id: "f1".into(),
            folder_name: "Shop API".into(),
            base_var: "base_url_shop_api".into(),
            base_url: "http://staging.example.com".into(),
            requests: vec![
                req("r_login", HttpMethod::POST, "/auth/login"),
                req("r_vendor_create", HttpMethod::POST, "/vendors"),
                req("r_vendor_get", HttpMethod::GET, "/vendors/:id"),
                req("r_vendor_delete", HttpMethod::DELETE, "/vendors/:id"),
            ],
        }
    }

    const FULL: &str = r#"{"summary":"Purchasing app","servers":[{"folder_id":"f1","base_url":"http://localhost:8080","evidence":".env.example PORT=8080"}],
 "login":{"request_id":"r_login","user_hint":"admin@example.com","evidence":"database/seeders/UserSeeder.php"},
 "flows":[{"title":"Create and remove a vendor","why":"Vendors are needed before orders",
           "steps":[{"request_id":"r_vendor_create","purpose":"create a vendor"},{"request_id":"r_vendor_get","purpose":"read it back"},{"request_id":"r_vendor_delete","purpose":"remove it"}]}],
 "notes":["Needs a seeded admin"]}"#;

    #[test]
    fn parse_reads_full_plan() {
        let set = parse_plan_reply(FULL, &[catalog()], "p1").unwrap();
        assert_eq!(set.project_id, "p1");
        assert_eq!(set.summary, "Purchasing app");
        assert_eq!(set.servers[0].base_url, "http://localhost:8080");
        let login = set.login.as_ref().unwrap();
        assert_eq!(login.request_id, "r_login");
        assert_eq!(login.user_hint, "admin@example.com");
        assert_eq!(set.flows[0].id, "bf_1");
        assert_eq!(set.flows[0].steps.len(), 3);
        assert_eq!(set.flows[0].steps[0].method, "POST");
        assert_eq!(set.flows[0].steps[0].path, "/vendors");
        assert_eq!(set.notes, vec!["Needs a seeded admin".to_string()]);
    }

    #[test]
    fn parse_drops_unknown_ids() {
        let reply = r#"{"servers":[{"folder_id":"fx","base_url":"http://a.b"}],
          "login":{"request_id":"r_ghost"},
          "flows":[{"title":"T","steps":[{"request_id":"r_ghost"},{"request_id":"r_vendor_get"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        assert!(set.servers.is_empty());
        assert!(set.login.is_none());
        assert_eq!(set.flows[0].steps.len(), 1);
        assert_eq!(set.flows[0].steps[0].request_id, "r_vendor_get");
    }

    #[test]
    fn parse_errors_when_no_flow_left() {
        let reply = r#"{"flows":[{"title":"T","steps":[{"request_id":"r_ghost"}]}]}"#;
        let err = parse_plan_reply(reply, &[catalog()], "p").unwrap_err();
        assert!(err.contains("did not match any flow"), "{err}");
    }

    #[test]
    fn parse_accepts_fenced_reply() {
        let reply = format!("Here is the plan:\n```json\n{FULL}\n```\nDone.");
        assert!(parse_plan_reply(&reply, &[catalog()], "p").is_ok());
    }

    #[test]
    fn parse_rejects_prose_only() {
        assert!(parse_plan_reply("I could not find anything.", &[catalog()], "p").is_err());
    }

    #[test]
    fn parse_rejects_non_http_base_url() {
        for bad in [
            "file:///etc",
            "localhost:8080",
            "http://u:p@host",
            "http://h/?token=abc",
            "http://h/#frag",
        ] {
            let reply = format!(
                r#"{{"servers":[{{"folder_id":"f1","base_url":"{bad}"}}],
                "flows":[{{"title":"T","steps":[{{"request_id":"r_login"}}]}}]}}"#
            );
            let set = parse_plan_reply(&reply, &[catalog()], "p").unwrap();
            assert!(set.servers.is_empty(), "{bad}");
        }
        let reply = r#"{"servers":[{"folder_id":"f1","base_url":"https://x.io:9000/"}],
            "flows":[{"title":"T","steps":[{"request_id":"r_login"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        assert_eq!(set.servers[0].base_url, "https://x.io:9000");
    }

    #[test]
    fn parse_ignores_secrets() {
        let reply = r#"{"login":{"request_id":"r_login","user_hint":"admin","password":"secret123","token":"tok999","evidence":"DB_PASSWORD=hunter2"},
          "servers":[{"folder_id":"f1","base_url":"http://a.b","evidence":"DB_PASSWORD=hunter2"}],
          "flows":[{"title":"T","steps":[{"request_id":"r_login"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        let dbg = format!("{set:?}");
        for s in ["secret123", "hunter2", "tok999"] {
            assert!(!dbg.contains(s), "{s}");
        }
        assert_eq!(set.login.unwrap().user_hint, "admin");
    }

    #[test]
    fn parse_redacts_secrets_in_free_text() {
        let reply = r#"{"summary":"DB_PASSWORD=hunter2 here","notes":["Admin password is admin123"],
          "flows":[{"title":"T password: admin123","why":"uses DB_PASSWORD=hunter2",
            "steps":[{"request_id":"r_login","purpose":"send password: admin123"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        let dbg = format!("{set:?}");
        for s in ["hunter2", "admin123"] {
            assert!(!dbg.contains(s), "{s}: {dbg}");
        }
    }

    #[test]
    fn parse_caps_counts_and_lengths() {
        let long = "x".repeat(500);
        let flows: Vec<String> = (0..12)
            .map(|i| {
                let steps: Vec<String> = (0..20)
                    .map(|_| r#"{"request_id":"r_login"}"#.to_string())
                    .collect();
                format!(r#"{{"title":"{long}{i}","steps":[{}]}}"#, steps.join(","))
            })
            .collect();
        let reply = format!(r#"{{"flows":[{}]}}"#, flows.join(","));
        let set = parse_plan_reply(&reply, &[catalog()], "p").unwrap();
        assert_eq!(set.flows.len(), MAX_FLOWS);
        assert_eq!(set.flows[0].title.chars().count(), 120);

        // 20 step berbeda dibatasi 12.
        let mut cat = catalog();
        cat.requests = (0..20)
            .map(|i| req(&format!("r{i}"), HttpMethod::GET, "/x"))
            .collect();
        let steps: Vec<String> = (0..20)
            .map(|i| format!(r#"{{"request_id":"r{i}"}}"#))
            .collect();
        let reply = format!(
            r#"{{"flows":[{{"title":"T","steps":[{}]}}]}}"#,
            steps.join(",")
        );
        let set = parse_plan_reply(&reply, &[cat], "p").unwrap();
        assert_eq!(set.flows[0].steps.len(), MAX_STEPS_PER_FLOW);
    }

    #[test]
    fn parse_dedups_steps_in_flow() {
        let reply = r#"{"flows":[{"title":"T","steps":[{"request_id":"r_login"},{"request_id":"r_vendor_get"},{"request_id":"r_login"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        let ids: Vec<&str> = set.flows[0]
            .steps
            .iter()
            .map(|s| s.request_id.as_str())
            .collect();
        assert_eq!(ids, ["r_login", "r_vendor_get"]);
    }

    #[test]
    fn prompt_lists_catalog_and_rules() {
        let (sys, user) = build_plan_prompts(&[catalog()], PromptMode::ReadRepo, "");
        assert!(user.contains("id=r_vendor_create"));
        assert!(sys.contains("Never include passwords"));
        assert!(!sys.contains("one group per flow"));
    }

    fn resp(status: u16, body: &str, error: Option<&str>) -> HttpClientResponse {
        HttpClientResponse {
            status,
            status_text: String::new(),
            body: body.into(),
            headers: Vec::new(),
            time_ms: 1,
            size_bytes: body.len(),
            error: error.map(str::to_string),
            ..Default::default()
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tabular-plan-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn collect_hints_reads_config_and_routes() {
        let d = scratch("hints");
        std::fs::write(d.join("README.md"), "# Shop\nRun it.").unwrap();
        std::fs::write(d.join(".env.example"), "PORT=8080\nDB_PASSWORD=hunter2\n").unwrap();
        std::fs::create_dir_all(d.join("routes")).unwrap();
        std::fs::write(
            d.join("routes/api.php"),
            "<?php\nRoute::get('/vendors', [VendorController::class, 'index']);\n",
        )
        .unwrap();
        let h = collect_hints(&d, &AtomicBool::new(false));
        assert!(h.contains("PORT=8080"), "{h}");
        assert!(h.contains("/vendors"), "{h}");
        assert!(!h.contains("hunter2"), "{h}");
        assert!(h.len() <= 50_000);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn base_env(v: &str) -> HashMap<String, String> {
        [("base_url_shop_api".to_string(), v.to_string())].into()
    }

    fn run_url(
        env: &HashMap<String, String>,
        suite: &[(String, String)],
        set_vars: &[(String, String)],
    ) -> (String, UrlSource) {
        let vars = run_vars(env, suite, set_vars);
        run_base_url(&catalog(), &vars, env, suite)
    }

    #[test]
    fn run_base_url_follows_runner() {
        let suite = vec![("base_url_shop_api".to_string(), "http://suite".to_string())];
        let ai = vec![("base_url_shop_api".to_string(), "http://ai".to_string())];
        let none = HashMap::new();
        // Seperti `initial_vars_with`: nilai suite tidak kosong menimpa env.
        assert_eq!(
            run_url(&base_env("http://env"), &suite, &[]),
            ("http://suite".into(), UrlSource::Suite)
        );
        assert_eq!(
            run_url(&base_env("http://env"), &[], &[]),
            ("http://env".into(), UrlSource::Environment)
        );
        // Suite kosong tidak menimpa env.
        let empty = vec![("base_url_shop_api".to_string(), String::new())];
        assert_eq!(
            run_url(&base_env("http://env"), &empty, &[]),
            ("http://env".into(), UrlSource::Environment)
        );
        assert_eq!(
            run_url(&none, &[], &ai),
            ("http://ai".into(), UrlSource::Repository)
        );
        assert_eq!(
            run_url(&none, &[], &[]),
            (
                "http://staging.example.com".into(),
                UrlSource::SavedRequests
            )
        );
    }

    #[test]
    fn precheck_env_and_suite_checks_suite_url() {
        let suite = vec![(
            "base_url_shop_api".to_string(),
            "http://suite:2".to_string(),
        )];
        let p = precheck(
            &plan_set(),
            &[catalog()],
            &base_env("http://env:1"),
            &suite,
            &|_| resp(200, "", None),
        );
        assert_eq!(p.servers[0].url, "http://suite:2");
        assert_eq!(p.servers[0].source, UrlSource::Suite);
    }

    #[test]
    fn precheck_and_apply_treat_empty_env_as_unknown() {
        let env = base_env("");
        let p = precheck(&plan_set(), &[catalog()], &env, &[], &|_| {
            resp(200, "", None)
        });
        assert_eq!(p.servers[0].url, "http://localhost:8080");
        assert_eq!(p.servers[0].source, UrlSource::Repository);
        let mut setup = QuickSetup::default();
        let out = apply(
            &plan(true),
            &[true],
            &[("base_url_shop_api", "")],
            &[],
            &mut setup,
        );
        assert_eq!(
            out.set_vars,
            [(
                "base_url_shop_api".to_string(),
                "http://localhost:8080".to_string()
            )]
        );
    }

    #[test]
    fn precheck_empty_suite_password_keeps_env_password() {
        let mut env = HashMap::new();
        env.insert("login_user".to_string(), "admin@example.com".to_string());
        env.insert("login_password".to_string(), "Sup3rSecret".to_string());
        let suite = vec![("login_password".to_string(), String::new())];
        let bodies = std::cell::RefCell::new(Vec::new());
        let p = precheck(&plan_set(), &[catalog()], &env, &suite, &|spec| {
            bodies.borrow_mut().push(format!("{spec:?}"));
            resp(200, r#"{"token":"abcdefghijkl"}"#, None)
        });
        assert_eq!(p.login, LoginCheck::SignedIn("json:$.token".into()));
        assert!(
            bodies.borrow().iter().any(|b| b.contains("Sup3rSecret")),
            "login must use the env password"
        );
    }

    fn plan_set() -> BusinessFlowSet {
        parse_plan_reply(FULL, &[catalog()], "p1").unwrap()
    }

    #[test]
    fn precheck_reports_unreachable() {
        let p = precheck(&plan_set(), &[catalog()], &HashMap::new(), &[], &|_| {
            resp(0, "", Some("connection refused"))
        });
        match &p.servers[0].check {
            ServerCheck::Unreachable(m) => assert!(m.contains("connection refused")),
            other => panic!("{other:?}"),
        }
        assert_eq!(p.login, LoginCheck::NotChecked("no saved password".into()));
    }

    #[test]
    fn precheck_uses_env_base_url() {
        let env: HashMap<String, String> = [(
            "base_url_shop_api".to_string(),
            "http://10.0.0.5:9000".to_string(),
        )]
        .into();
        let p = precheck(&plan_set(), &[catalog()], &env, &[], &|_| {
            resp(404, "", None)
        });
        assert_eq!(p.servers[0].url, "http://10.0.0.5:9000");
        assert_eq!(p.servers[0].source, UrlSource::Environment);
        assert_eq!(p.servers[0].check, ServerCheck::Reachable(404));
    }

    #[test]
    fn precheck_signs_in_with_saved_password() {
        let mut vars = HashMap::new();
        vars.insert("login_user".to_string(), "admin@example.com".to_string());
        vars.insert("login_password".to_string(), "Sup3rSecret".to_string());
        let p = precheck(&plan_set(), &[catalog()], &vars, &[], &|_| {
            resp(200, r#"{"token":"abcdefghijkl"}"#, None)
        });
        assert_eq!(p.login, LoginCheck::SignedIn("json:$.token".into()));
    }

    #[test]
    fn spawn_reports_missing_repo() {
        let backend = ChatBackend {
            target: crate::config::ChatTarget::Api,
            backend: crate::config::AiBackend::Api,
            provider: crate::config::AiProvider::OpenAI,
            api_key: String::new(),
            model: String::new(),
            base_url: String::new(),
            cli: Default::default(),
            mcp_available: false,
            notes_enabled: false,
            notes_writable: false,
        };
        let h = spawn_repo_plan(RepoPlanInput {
            project_id: "p1".into(),
            repo_path: Some("/nonexistent/xyz".into()),
            repo_url: None,
            catalogs: vec![catalog()],
            env_vars: HashMap::new(),
            suite_vars: Vec::new(),
            backend,
            backend_label: "api".into(),
            cache_root: std::env::temp_dir(),
            skip_checks: true,
        });
        loop {
            match h.rx.recv_timeout(std::time::Duration::from_secs(20)) {
                Ok(RepoPlanEvent::Finished(r)) => {
                    let e = r.expect_err("must fail");
                    assert!(
                        e.contains("/nonexistent/xyz") || e.to_lowercase().contains("not found"),
                        "{e}"
                    );
                    break;
                }
                Ok(_) => {}
                Err(e) => panic!("no result: {e}"),
            }
        }
    }

    fn login_url_capture(
        env: HashMap<String, String>,
        suite: Vec<(String, String)>,
        set: &BusinessFlowSet,
    ) -> (Precheck, Vec<String>) {
        let mut vars = env;
        vars.insert("login_user".into(), "a@b.c".into());
        vars.insert("login_password".into(), "Sup3rSecret".into());
        let urls = std::cell::RefCell::new(Vec::new());
        // Request login perlu URL nyata agar origin-nya diganti `{{base_var}}`.
        let mut cat = catalog();
        cat.requests[0].url = "http://staging.example.com/auth/login".into();
        let p = precheck(set, &[cat], &vars, &suite, &|spec| {
            urls.borrow_mut().push(spec.full_url());
            resp(200, r#"{"token":"abcdefghijkl"}"#, None)
        });
        (p, urls.into_inner())
    }

    #[test]
    fn precheck_login_uses_proposal_url() {
        // Hanya usulan AI (http://localhost:8080) yang menyuplai URL.
        let (p, urls) = login_url_capture(HashMap::new(), Vec::new(), &plan_set());
        assert_eq!(p.login, LoginCheck::SignedIn("json:$.token".into()));
        assert!(urls.len() >= 2);
        assert!(
            urls.iter().all(|u| u.starts_with("http://localhost:8080")),
            "{urls:?}"
        );
    }

    #[test]
    fn precheck_login_uses_suite_over_env_url() {
        let env: HashMap<String, String> =
            [("base_url_shop_api".to_string(), "http://env:1".to_string())].into();
        let suite = vec![(
            "base_url_shop_api".to_string(),
            "http://suite:2".to_string(),
        )];
        let (p, urls) = login_url_capture(env, suite, &plan_set());
        assert_eq!(p.login, LoginCheck::SignedIn("json:$.token".into()));
        assert!(
            urls.iter().all(|u| u.starts_with("http://suite:2")),
            "{urls:?}"
        );
    }

    #[test]
    fn precheck_stops_when_cancelled() {
        let cancel = AtomicBool::new(true);
        let r = precheck_with_cancel(
            &plan_set(),
            &[catalog()],
            &HashMap::new(),
            &[],
            &|_| resp(200, "", None),
            &cancel,
        );
        assert!(r.is_none());
    }

    #[test]
    fn scrub_redacts_common_env_and_seeder_secrets() {
        let text = "APP_KEY=base64:abcDEF123\nDATABASE_URL=postgres://user:pass@host/db\n\
                    AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE\nSTRIPE_KEY=sk_live_9999\n\
                    'password' => Hash::make('secret123'),\n\
                    'password' => bcrypt('x'),\nGET /vendors/:id\nPORT=8080";
        let out = scrub(text);
        for leak in [
            "base64:abc",
            "user:pass",
            "sk_live_",
            "secret123",
            "AKIAIOSFODNN7EXAMPLE",
            "bcrypt('x')",
        ] {
            assert!(!out.contains(leak), "{leak} leaked: {out}");
        }
        assert_eq!(scrub("GET /vendors/:id"), "GET /vendors/:id");
        assert_eq!(scrub("PORT=8080"), "PORT=8080");
    }

    // ─── apply_plan ──────────────────────────────────────────────────────────

    use crate::http_tests::StepPhase;

    fn plan(login: bool) -> RepoPlan {
        let mut set = parse_plan_reply(FULL, &[catalog()], "p1").unwrap();
        if !login {
            set.login = None;
        }
        RepoPlan {
            set,
            precheck: Precheck {
                servers: vec![],
                login: LoginCheck::NotChecked("x".into()),
            },
        }
    }

    fn apply(
        plan: &RepoPlan,
        sel: &[bool],
        env: &[(&str, &str)],
        suite: &[(&str, &str)],
        setup: &mut QuickSetup,
    ) -> PlanApplied {
        let env: HashMap<String, String> = env
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        let suite: Vec<(String, String)> = suite
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        apply_plan(plan, sel, &[catalog()], &env, &suite, setup)
    }

    #[test]
    fn apply_fills_setup_from_plan() {
        let mut setup = QuickSetup {
            login_by_ai: true,
            areas: vec!["f1/x".into()],
            ..Default::default()
        };
        let out = apply(&plan(true), &[true], &[], &[], &mut setup);
        assert_eq!(setup.login_request_id.as_deref(), Some("r_login"));
        assert!(!setup.login_by_ai);
        assert_eq!(setup.depth, QuickDepth::Flows);
        assert_eq!(setup.folders, ["f1"]);
        assert!(setup.areas.is_empty());
        assert_eq!(setup.flow_ids, ["bf_1"]);
        assert_eq!(
            out.set_vars,
            [(
                "base_url_shop_api".to_string(),
                "http://localhost:8080".to_string()
            )]
        );
        assert_eq!(out.user_hint.as_deref(), Some("admin@example.com"));
    }

    #[test]
    fn apply_keeps_env_base_url() {
        let mut setup = QuickSetup::default();
        let out = apply(
            &plan(true),
            &[true],
            &[("base_url_shop_api", "http://env")],
            &[],
            &mut setup,
        );
        assert!(out.set_vars.is_empty());
    }

    #[test]
    fn apply_keeps_suite_base_url() {
        let mut setup = QuickSetup::default();
        let out = apply(
            &plan(true),
            &[true],
            &[],
            &[("base_url_shop_api", "http://mine")],
            &mut setup,
        );
        assert!(out.set_vars.is_empty());
    }

    #[test]
    fn apply_unselected_flow_not_in_ids() {
        let mut setup = QuickSetup::default();
        apply(&plan(true), &[false], &[], &[], &mut setup);
        assert!(setup.flow_ids.is_empty());
    }

    #[test]
    fn apply_without_login_keeps_choice() {
        let mut setup = QuickSetup {
            login_request_id: Some("mine".into()),
            login_by_ai: true,
            ..Default::default()
        };
        let out = apply(&plan(false), &[true], &[], &[], &mut setup);
        assert_eq!(setup.login_request_id.as_deref(), Some("mine"));
        assert!(setup.login_by_ai);
        assert!(out.user_hint.is_none());
    }

    #[test]
    fn apply_keeps_focus() {
        let mut setup = QuickSetup {
            focus: "orders".into(),
            ..Default::default()
        };
        apply(&plan(true), &[true], &[], &[], &mut setup);
        assert_eq!(setup.focus, "orders");
    }

    fn st(id: &str, name: &str, group: &str, cleanup_for: Option<&str>) -> HttpTestStep {
        HttpTestStep {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            cleanup_for: cleanup_for.map(str::to_string),
            phase: if cleanup_for.is_some() {
                StepPhase::Cleanup
            } else {
                StepPhase::Test
            },
            ..Default::default()
        }
    }

    #[test]
    fn remove_flow_steps_drops_group_and_its_cleanup() {
        let mut suite = HttpTestSuite {
            steps: vec![
                st("s_login", "Sign in", "", None),
                st("s2", "Create vendor", "create AND remove  a vendor ", None),
                st("s3", "Delete vendor", "", Some("s2")),
                // `cleanup_for` selalu id langkah; nama tidak dicocokkan.
                st("s4", "Delete by name", "", Some("Create vendor")),
                st("s5", "List PO", "Other", None),
            ],
            ..Default::default()
        };
        assert_eq!(
            remove_flow_steps(&mut suite, &["Create and remove a vendor"]),
            2
        );
        let ids: Vec<&str> = suite.steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["s_login", "s4", "s5"]);
    }

    #[test]
    fn canonicalize_flow_groups_rewrites_to_exact_title() {
        let mut steps = vec![
            st("a", "Create", " create AND remove a vendor ", None),
            st("b", "Other", "Something else", None),
            st("c", "Get", "Create and remove a vendor", None),
        ];
        canonicalize_flow_groups(&mut steps, &["Create and remove a vendor"]);
        assert_eq!(steps[0].group, "Create and remove a vendor");
        assert_eq!(steps[1].group, "Something else");
        assert_eq!(steps[2].group, "Create and remove a vendor");
    }

    #[test]
    fn scrub_text_keeps_plain_flow_text() {
        for s in [
            "Authentication: user signs in with email",
            "Primary key: id",
            "Access is required before orders",
            "Get API key list",
            "The token endpoint returns a JWT",
        ] {
            assert_eq!(scrub_text(s), s);
        }
    }

    #[test]
    fn scrub_text_redacts_secret_values() {
        for (s, leak) in [
            ("password: hunter2", "hunter2"),
            ("DB_PASSWORD=hunter2", "hunter2"),
            ("'password' => Hash::make('secret123')", "secret123"),
            ("'password' => bcrypt('x1y2')", "x1y2"),
            ("api_key=abc123def", "abc123def"),
            ("see postgres://user:pass@host/db", "user:pass"),
            ("Admin password is admin123", "admin123"),
        ] {
            let out = scrub_text(s);
            assert!(!out.contains(leak), "{s} -> {out}");
            assert!(out.contains(crate::http_ai::REDACTED), "{s} -> {out}");
        }
    }

    #[test]
    fn prune_flow_ids_drops_missing() {
        let set = plan(true).set;
        let mut setup = QuickSetup {
            flow_ids: vec!["bf_1".into(), "bf_9".into()],
            ..Default::default()
        };
        prune_flow_ids(&mut setup, &set);
        assert_eq!(setup.flow_ids, ["bf_1"]);
    }
}
