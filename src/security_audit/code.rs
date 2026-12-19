//! Cek keamanan kode sumber di repository lokal project. Semua berjalan di
//! mesin ini; nilai rahasia yang ditemukan disamarkan sebelum disimpan.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::db_checks::{CheckInfo, list_some};
use super::model::{Category, Finding, FindingSource, Scope, Severity, Skipped, fingerprint};
use crate::http_collection::HttpWorkspace;
use crate::repo_setup::store::RepoSetup;

pub const MAX_REPOS: usize = 5;
/// Per repository, per cek.
pub const MAX_HITS_PER_CHECK: usize = 50;
pub const EXCERPT_CHARS: usize = 160;

#[derive(Debug, Clone, PartialEq)]
pub struct RepoTarget {
    /// Nama folder.
    pub label: String,
    pub root: PathBuf,
}

/// Folder lokal repository milik project: `RepoSetup` ber-`project_id` ini,
/// lalu folder API workspace project. Unik menurut path kanonik, maks
/// [`MAX_REPOS`].
pub fn project_repos(
    project: &crate::project::Project,
    workspaces: &[HttpWorkspace],
    setups: &[RepoSetup],
) -> (Vec<RepoTarget>, Vec<Skipped>) {
    let folders: Vec<String> = workspaces
        .iter()
        .filter(|w| project.http_workspace_id.as_deref() == Some(w.id.as_str()))
        .flat_map(|w| w.folders.iter())
        .filter_map(|f| f.local_repo_path())
        .collect();
    project_repos_from(project, &folders, setups)
}

/// Versi murni [`project_repos`]: `folder_paths` = folder repo lokal milik
/// folder API project.
pub fn project_repos_from(
    project: &crate::project::Project,
    folder_paths: &[String],
    setups: &[RepoSetup],
) -> (Vec<RepoTarget>, Vec<Skipped>) {
    let candidates = setups
        .iter()
        .filter(|s| s.project_id.as_deref() == Some(project.id.as_str()))
        .map(|s| s.path.clone())
        .chain(folder_paths.iter().cloned());
    let mut out: Vec<RepoTarget> = Vec::new();
    let mut skipped = Vec::new();
    for raw in candidates {
        let Ok(root) = crate::repo_scan::expand_home(raw.trim()).canonicalize() else {
            continue;
        };
        if !root.is_dir() || out.iter().any(|t| t.root == root) {
            continue;
        }
        if out.len() >= MAX_REPOS {
            skipped.push(Skipped {
                check: "code".into(),
                target: root.display().to_string(),
                reason: format!("only the first {MAX_REPOS} repositories are scanned"),
            });
            continue;
        }
        let label = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| root.display().to_string());
        out.push(RepoTarget { label, root });
    }
    if out.is_empty()
        && let Some(url) = project
            .repo_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
    {
        skipped.push(Skipped {
            check: "code".into(),
            target: crate::repo_scan::redact(url),
            reason: "the repository is known only by its URL; add a local folder to scan it".into(),
        });
    }
    (out, skipped)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CodeFacts {
    pub repo: String,
    #[serde(skip)]
    pub root: PathBuf,
    /// Path relatif (pemisah "/"), jumlah baris.
    pub files: Vec<(String, u32)>,
    /// None = bukan repo git.
    pub tracked: Option<Vec<String>>,
    /// method, path, file:line
    pub routes: Vec<(String, String, String)>,
    /// HEAD pendek (12 hex), None bila bukan repo git.
    pub commit: Option<String>,
    pub truncated: bool,
    pub skipped: Vec<Skipped>,
    /// Bila Some: hanya file ini (berubah sejak `focus_since`) yang ditinjau AI.
    #[serde(skip)]
    pub focus: Option<Vec<String>>,
    #[serde(skip)]
    pub focus_since: Option<String>,
}

impl CodeFacts {
    /// File ini termasuk yang ditinjau AI (semua file bila tanpa fokus).
    pub fn in_focus(&self, file: &str) -> bool {
        self.focus
            .as_ref()
            .is_none_or(|f| f.iter().any(|x| x == file))
    }
}

/// Path file dari target temuan kode "repo / path:line" atau "repo / path".
pub fn finding_file(target: &str) -> Option<&str> {
    let rest = target.split_once(" / ")?.1;
    let file = rest
        .rsplit_once(':')
        .filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit()))
        .map_or(rest, |(p, _)| p);
    let file = file.split(" # ").next().unwrap_or(file);
    (!file.is_empty()).then_some(file)
}

#[derive(Debug, Clone, PartialEq)]
pub struct CodeHit {
    pub check: &'static str,
    pub file: String,
    pub line: u32,
    pub excerpt: String,
    pub key: String,
    pub in_tests: bool,
    pub raised: bool,
}

// ─── Pola ───────────────────────────────────────────────────────────────────

fn re(p: &str) -> Regex {
    Regex::new(p).expect("pola regex valid")
}

static SECRET_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)\b([a-z0-9_.\-]*?(?:password|passwd|pwd|secret|token|api_key|apikey|access_key|private_key)[a-z0-9_]*)["']?\s*(?:=>|:=|=|:)\s*["'`]([^"'`]{8,})["'`]"#,
    )
});
/// Nilai tanpa tanda kutip untuk nama yang terdengar rahasia (`.env`, YAML,
/// teks AI): `JWT_SECRET=abc`, `password: abc`.
static SECRET_UNQUOTED: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)\b([a-z0-9_.\-]*?(?:password|passwd|pwd|secret|token|api_key|apikey|access_key|private_key)[a-z0-9_]*)\s*(?:=|:)\s*([^\s"'`,;)}\]]{6,})"#,
    )
});
static TOKEN_SHAPES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        ("aws_access_key", re(r"AKIA[0-9A-Z]{16}")),
        (
            "private_key_block",
            re(r"-----BEGIN (?:RSA |EC |DSA |OPENSSH )?PRIVATE KEY-----"),
        ),
        ("github_token", re(r"ghp_[A-Za-z0-9]{36}")),
        ("github_fine_grained", re(r"github_pat_[A-Za-z0-9_]{60,}")),
        ("github_app", re(r"gh[ousr]_[A-Za-z0-9]{36}")),
        ("gitlab_token", re(r"glpat-[A-Za-z0-9_\-]{20}")),
        ("slack_token", re(r"xox[baprs]-[A-Za-z0-9-]{10,}")),
        ("stripe_live_key", re(r"sk_live_[A-Za-z0-9]{16,}")),
        ("stripe_restricted", re(r"rk_live_[A-Za-z0-9]{16,}")),
        ("google_api_key", re(r"AIza[0-9A-Za-z_\-]{35}")),
        // Anthropic sebelum OpenAI: `sk-ant-` juga cocok dengan pola OpenAI.
        ("anthropic_key", re(r"sk-ant-[A-Za-z0-9_\-]{32,}")),
        ("openai_key", re(r"sk-(?:proj-)?[A-Za-z0-9_\-]{32,}")),
        ("npm_token", re(r"npm_[A-Za-z0-9]{36}")),
        (
            "sendgrid_key",
            re(r"SG\.[A-Za-z0-9_\-]{22}\.[A-Za-z0-9_\-]{43}"),
        ),
        ("twilio_key", re(r"\bSK[0-9a-f]{32}\b")),
        ("azure_storage_key", re(r"AccountKey=[A-Za-z0-9+/=]{60,}")),
        (
            "jwt",
            re(r"eyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}"),
        ),
    ]
});
/// String literal kandidat CODE-SEC-004: alfabet base64/base64url, ≥ 32 karakter.
static ENTROPY_LITERAL: LazyLock<Regex> =
    LazyLock::new(|| re(r#"["'`]([A-Za-z0-9+/=_\-]{32,})["'`]"#));
/// Nama variabel tepat di kiri literal (`name = "`, `name: '`).
static ENTROPY_NAME: LazyLock<Regex> =
    LazyLock::new(|| re(r#"([A-Za-z_$][A-Za-z0-9_$.\-]*)["']?\s*(?::=|=|:)\s*$"#));
/// Batas entropi (bit per karakter) untuk CODE-SEC-004.
const ENTROPY_MIN: f64 = 4.5;

/// Entropi Shannon (bit per karakter).
pub fn shannon_entropy(s: &str) -> f64 {
    let mut counts: HashMap<char, usize> = HashMap::new();
    let mut n = 0usize;
    for ch in s.chars() {
        *counts.entry(ch).or_default() += 1;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    let n = n as f64;
    counts
        .values()
        .map(|&c| {
            let p = c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

/// Token ini terlihat acak seperti rahasia: bukan hex/UUID, bukan path,
/// campuran huruf dan angka, entropi tinggi.
fn random_token(tok: &str) -> bool {
    if tok.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return false;
    }
    if tok.starts_with('/') || tok.contains("//") {
        return false;
    }
    if !tok.chars().any(|c| c.is_ascii_digit()) || !tok.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    shannon_entropy(tok) >= ENTROPY_MIN
}

/// Token string-literal ≥ 32 karakter dari alfabet base64/base64url dengan
/// entropi ≥ 4.5, bukan hex murni, bukan UUID, bukan path/URL, dan baris
/// tidak cocok cek rahasia lain. Kunci = nama variabel di kiri `=`/`:` atau
/// "string_literal".
pub(crate) fn entropy_secret(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if ["integrity", "sha256-", "sha512-", "data:image/"]
        .iter()
        .any(|w| lower.contains(w))
        || secret_key(line).is_some()
    {
        return None;
    }
    for c in ENTROPY_LITERAL.captures_iter(line) {
        let (Some(whole), Some(tok)) = (c.get(0), c.get(1)) else {
            continue;
        };
        if !random_token(tok.as_str()) {
            continue;
        }
        let before = &line[..whole.start()];
        let key = ENTROPY_NAME
            .captures(before)
            .and_then(|n| n.get(1))
            .map(|m| {
                m.as_str()
                    .trim_matches(|ch| ch == '.' || ch == '-')
                    .to_lowercase()
            })
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| "string_literal".to_string());
        return Some(key);
    }
    None
}

/// File yang dilewati CODE-SEC-004: lockfile, bundel minified, source map, SVG, tes.
pub(crate) fn skip_entropy(rel: &str) -> bool {
    let name = file_name(rel).to_ascii_lowercase();
    super::deps::is_lockfile(rel)
        || name.ends_with(".min.js")
        || name.ends_with(".map")
        || name.ends_with(".svg")
        || is_test_path(rel)
}
static DB_URL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)\b(?:postgres|postgresql|mysql|mongodb(?:\+srv)?|redis|amqp)://([^:/\s@'"]+):([^@/\s'"]+)@"#,
    )
});
static SQL: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(?:select\s.+\sfrom\b|insert\s+into\b|update\s+\w+\s+set\b|delete\s+from\b)")
});
static VALUE_BUILD: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r#"["']\s*\+\s*[A-Za-z_$]"#,
        r#"|[A-Za-z0-9_)\]]\s*\+\s*["']"#,
        r"|\$\{",
        r#"|\bf"[^"]*\{|\bf'[^']*\{"#,
        r"|%\s*\(",
        r"|\.format\(",
        r"|\bformat!\(",
        r"|fmt\.Sprintf\(",
        r#"|\$""#,
        r"|#\{",
        r#"|"[^"]*\$[A-Za-z_]"#,
        r#"|["']\s*\.\s*\$"#,
    ))
});
static CMD_CALL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\b(?:os\.system|subprocess\.(?:run|call|Popen|check_output)|child_process\.exec(?:Sync)?|execSync|shell_exec|passthru|popen|Runtime\.getRuntime\(\)\.exec|exec\.Command)\s*\(",
    )
});
static CMD_DOLLAR: LazyLock<Regex> = LazyLock::new(|| re(r"\b(?:system|exec|eval)\s*\(\s*\$"));
static DESER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\bpickle\.loads?\(|\byaml\.load\(|\bunserialize\(\s*\$|\bObjectInputStream\(|\bMarshal\.load\(",
    )
});
static WEAK_HASH: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)\bmd5\s*\(|\bsha1\s*\(|hashlib\.(?:md5|sha1)\b|createHash\(\s*['"](?:md5|sha1)['"]|getInstance\(\s*"(?:md5|sha-1|sha1)"|\bmd5::|\bsha1::"#,
    )
});
static PASSWORD_WORD: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)password|passwd|pwd"));
static TLS_OFF: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"\bverify\s*=\s*False\b|rejectUnauthorized\s*:\s*false|InsecureSkipVerify\s*:\s*true|danger_accept_invalid_certs\(\s*true|CURLOPT_SSL_VERIFYPEER\s*,\s*(?:false|0)\b|NODE_TLS_REJECT_UNAUTHORIZED\s*=\s*['"]?0"#,
    )
});
static DJANGO_DEBUG: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*DEBUG\s*=\s*True\b"));
static DEBUG_ON: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)app\.run\(.*debug\s*=\s*true|app\.debug\s*=\s*true|display_errors\s*=\s*(?:on|1)\b")
});
static CORS_ANY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)access-control-allow-origin["']?\s*[,:]\s*["']\*["']|allow_origins\s*=\s*\[\s*["']\*["']|AllowAllOrigins\s*:\s*true|\.allowedOrigins\(\s*"\*"|CorsLayer::permissive\(\)|allow_origin\(\s*Any\s*\)"#,
    )
});
static CORS_CALL: LazyLock<Regex> = LazyLock::new(|| re(r"\bcors\s*\("));
static CORS_ORIGIN: LazyLock<Regex> =
    LazyLock::new(|| re(r#"\borigin\s*:\s*(?:true\b|["']\*["'])"#));
static CORS_CREDS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)credentials\s*:\s*true|allow_credentials\s*=\s*true|AllowCredentials\s*:\s*true|allowCredentials\(\s*true",
    )
});
static JWT_OFF: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)algorithms?["']?\s*[=:]\s*\[?\s*["']none["']|verify_signature["']?\s*:\s*false|jwt\.decode\(.*verify\s*=\s*false|ignoreExpiration\s*:\s*true|insecure_disable_signature_validation|ParseUnverified\("#,
    )
});

/// Nilai contoh, variabel, atau kosong: bukan rahasia sungguhan.
pub fn is_placeholder(value: &str) -> bool {
    let v = value.trim();
    let l = v.to_ascii_lowercase();
    if v.is_empty() || ["{{", "${", "<", "%s"].iter().any(|m| v.contains(m)) || l.starts_with("env")
    {
        return true;
    }
    let mut chars = v.chars();
    let first = chars.next();
    if chars.all(|c| Some(c) == first) {
        return true;
    }
    [
        "changeme",
        "change_me",
        "example",
        "placeholder",
        "your",
        "xxxx",
        "dummy",
    ]
    .iter()
    .any(|w| l.contains(w))
        || ["password", "secret", "test", "testing"].contains(&l.as_str())
}

pub fn is_test_path(rel: &str) -> bool {
    const DIRS: &[&str] = &[
        "test",
        "tests",
        "__tests__",
        "spec",
        "specs",
        "fixtures",
        "testdata",
        "mocks",
        "examples",
        "docs",
    ];
    let lower = rel.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let file = parts.pop().unwrap_or("");
    parts.iter().any(|p| DIRS.contains(p))
        || file.contains(".test.")
        || file.contains(".spec.")
        || file.contains("_test.")
        || file.starts_with("test_")
}

/// Samarkan literal rahasia dan token berbentuk dikenal di satu baris, lalu
/// potong ke [`EXCERPT_CHARS`].
pub fn redact_line(line: &str) -> String {
    let out = redact_secrets(line);
    let trimmed = out.trim();
    if trimmed.chars().count() > EXCERPT_CHARS {
        let cut: String = trimmed.chars().take(EXCERPT_CHARS).collect();
        format!("{cut}…")
    } else {
        trimmed.to_string()
    }
}

/// Samarkan literal rahasia, token berbentuk dikenal dan password di URL
/// database, tanpa memotong teks.
pub(crate) fn redact_secrets(line: &str) -> String {
    let red = crate::http_ai::REDACTED;
    let mut out = SECRET_ASSIGN
        .replace_all(line, |c: &regex::Captures| {
            let whole = c.get(0).map(|m| m.as_str()).unwrap_or("");
            let value = c.get(2).map(|m| m.as_str()).unwrap_or("");
            if value.is_empty() || is_placeholder(value) {
                whole.to_string()
            } else {
                whole.replacen(value, red, 1)
            }
        })
        .into_owned();
    out = SECRET_UNQUOTED
        .replace_all(&out, |c: &regex::Captures| {
            let whole = c.get(0).map(|m| m.as_str()).unwrap_or("");
            let value = c.get(2).map(|m| m.as_str()).unwrap_or("");
            if value.contains(red) || is_placeholder(value) || value.parse::<f64>().is_ok() {
                whole.to_string()
            } else {
                whole.replacen(value, red, 1)
            }
        })
        .into_owned();
    for (_, shape) in TOKEN_SHAPES.iter() {
        out = shape.replace_all(&out, red).into_owned();
    }
    out = ENTROPY_LITERAL
        .replace_all(&out, |c: &regex::Captures| {
            let whole = c.get(0).map(|m| m.as_str()).unwrap_or("");
            let tok = c.get(1).map(|m| m.as_str()).unwrap_or("");
            if random_token(tok) {
                whole.replacen(tok, red, 1)
            } else {
                whole.to_string()
            }
        })
        .into_owned();
    out = DB_URL
        .replace_all(&out, |c: &regex::Captures| {
            let whole = c.get(0).map(|m| m.as_str()).unwrap_or("");
            let pw = c.get(2).map(|m| m.as_str()).unwrap_or("");
            if is_placeholder(pw) {
                whole.to_string()
            } else {
                whole.replacen(&format!(":{pw}@"), &format!(":{red}@"), 1)
            }
        })
        .into_owned();
    crate::repo_endpoints::redact_code_secrets(&out)
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    ["//", "#", "*", "--", "<!--", "/*"]
        .iter()
        .any(|p| t.starts_with(p))
}

fn line_key(redacted: &str) -> String {
    redacted
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Kunci CODE-SEC-001 di satu baris: nama variabel atau jenis token.
pub(crate) fn secret_key(line: &str) -> Option<String> {
    for c in SECRET_ASSIGN.captures_iter(line) {
        let value = c.get(2).map(|m| m.as_str()).unwrap_or("");
        if !is_placeholder(value) {
            let name = c.get(1).map(|m| m.as_str()).unwrap_or("secret");
            return Some(
                name.trim_matches(|ch| ch == '.' || ch == '-')
                    .to_lowercase(),
            );
        }
    }
    for (kind, shape) in TOKEN_SHAPES.iter() {
        if shape.is_match(line) {
            return Some(kind.to_string());
        }
    }
    for c in DB_URL.captures_iter(line) {
        if !is_placeholder(c.get(2).map(|m| m.as_str()).unwrap_or("")) {
            return Some("database_url_password".into());
        }
    }
    None
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Aturan per baris untuk satu file. Murni.
pub fn scan_text(rel: &str, text: &str) -> Vec<CodeHit> {
    let lines: Vec<&str> = text.lines().collect();
    let in_tests = is_test_path(rel);
    let name = file_name(rel).to_ascii_lowercase();
    let django_settings = name.starts_with("settings") && name.ends_with(".py");
    let entropy_on = !skip_entropy(rel);
    let mut out = Vec::new();
    let window = |i: usize, before: usize, after: usize| -> String {
        let start = i.saturating_sub(before);
        let end = (i + after + 1).min(lines.len());
        lines[start..end].join("\n")
    };
    for (i, raw) in lines.iter().enumerate() {
        if raw.len() > crate::repo_scan::MAX_LINE_BYTES {
            continue;
        }
        let mut push = |check: &'static str, key: Option<String>, raised: bool| {
            let excerpt = redact_line(raw);
            let key = key.unwrap_or_else(|| line_key(&excerpt));
            out.push(CodeHit {
                check,
                file: rel.to_string(),
                line: (i + 1) as u32,
                excerpt,
                key,
                in_tests,
                raised,
            });
        };
        if let Some(k) = secret_key(raw) {
            push("CODE-SEC-001", Some(k), false);
        } else if entropy_on && let Some(k) = entropy_secret(raw) {
            push("CODE-SEC-004", Some(k), false);
        }
        if is_comment(raw) {
            continue;
        }
        let builds_value = VALUE_BUILD.is_match(raw);
        if SQL.is_match(raw) && builds_value {
            push("CODE-INJ-001", None, false);
        }
        if (CMD_CALL.is_match(raw) && (builds_value || raw.contains("shell=True")))
            || CMD_DOLLAR.is_match(raw)
        {
            push("CODE-INJ-002", None, false);
        }
        if DESER.is_match(raw) {
            let yaml_safe = raw.contains("yaml.load(")
                && (raw.contains("Loader=") || raw.contains("SafeLoader"));
            let only_yaml = !raw.contains("pickle.")
                && !raw.contains("unserialize(")
                && !raw.contains("ObjectInputStream(")
                && !raw.contains("Marshal.load(");
            if !(yaml_safe && only_yaml) {
                push("CODE-INJ-003", None, false);
            }
        }
        if WEAK_HASH.is_match(raw) && PASSWORD_WORD.is_match(&window(i, 2, 2)) {
            push("CODE-CRY-001", None, false);
        }
        if TLS_OFF.is_match(raw) && !raw.to_ascii_lowercase().contains("jwt") {
            push("CODE-CFG-001", None, false);
        }
        if (django_settings && DJANGO_DEBUG.is_match(raw)) || DEBUG_ON.is_match(raw) {
            push("CODE-CFG-002", None, false);
        }
        let cors_origin = CORS_ORIGIN.is_match(raw)
            && (0..=3).any(|back| i >= back && CORS_CALL.is_match(lines[i - back]));
        if CORS_ANY.is_match(raw) || cors_origin {
            let raised = CORS_CREDS.is_match(&window(i, 5, 5));
            push("CODE-CFG-003", None, raised);
        }
        if JWT_OFF.is_match(raw) {
            push("CODE-AUT-001", None, false);
        }
    }
    out
}

/// Baca repository: file yang layak (git-listed bila ada), pola per baris,
/// route, daftar file ter-track dan commit HEAD.
pub fn scan_repo(target: &RepoTarget, cancel: &AtomicBool) -> (CodeFacts, Vec<CodeHit>) {
    let mut facts = CodeFacts {
        repo: target.label.clone(),
        root: target.root.clone(),
        ..Default::default()
    };
    let mut hits = Vec::new();
    let (files, truncated) = match crate::repo_scan::list_repo_files(&target.root, cancel) {
        Ok(r) => r,
        Err(e) => {
            facts.skipped.push(Skipped {
                check: "code".into(),
                target: target.label.clone(),
                reason: e.to_string(),
            });
            return (facts, hits);
        }
    };
    facts.truncated = truncated;
    if truncated {
        facts.skipped.push(Skipped {
            check: "code".into(),
            target: target.label.clone(),
            reason: format!(
                "only the first {} files were read",
                crate::repo_scan::MAX_FILES
            ),
        });
    }
    let (mut big, mut unreadable, mut long_lines) = (0usize, 0usize, 0usize);
    for path in files {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            unreadable += 1;
            continue;
        };
        if meta.len() > crate::repo_scan::MAX_FILE_BYTES {
            big += 1;
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            unreadable += 1;
            continue;
        };
        long_lines += text
            .lines()
            .filter(|l| l.len() > crate::repo_scan::MAX_LINE_BYTES)
            .count();
        let Ok(rel) = path.strip_prefix(&target.root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        facts.files.push((rel.clone(), text.lines().count() as u32));
        hits.extend(scan_text(&rel, &text));
        if super::iac::is_dockerfile(&rel) {
            hits.extend(super::iac::dockerfile_hits(&rel, &text));
        } else if super::iac::is_compose(&rel) {
            hits.extend(super::iac::compose_hits(&rel, &text));
        }
    }
    facts.files.sort();
    if big + unreadable + long_lines > 0 {
        facts.skipped.push(Skipped {
            check: "code".into(),
            target: target.label.clone(),
            reason: format!(
                "{big} file(s) over 1 MB, {unreadable} unreadable file(s) and {long_lines} line(s) over 2,000 bytes were not read"
            ),
        });
    }
    if let Ok(scan) = crate::repo_endpoints::scan_routes(&target.root, cancel) {
        facts.routes = scan
            .hits
            .iter()
            .map(|h| (h.method.clone(), h.path.clone(), h.source()))
            .collect();
    }
    facts.tracked = crate::repo_scan::tracked_files(&target.root, cancel);
    facts.commit = crate::repo_scan::head_commit(&target.root, cancel);
    (facts, hits)
}

/// Fingerprint temuan kode: tanpa nomor baris, supaya tetap sama saat kode
/// di atasnya bergeser.
pub fn code_fingerprint(
    check: &str,
    repo: &str,
    file: &str,
    key: &str,
    occurrence: usize,
) -> String {
    fingerprint(check, &format!("{repo} / {file} # {key} # {occurrence}"))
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

pub const CODE_CHECKS: &[CheckInfo] = &[
    c(
        "CODE-SEC-001",
        "Secret written in the source code",
        Category::Secrets,
        "OWASP A07:2021 Identification and Authentication Failures; CWE-798",
        "Move the value to an environment variable or a secret manager, rotate it (it is in the git history), and read it at run time.",
    ),
    c(
        "CODE-SEC-002",
        "Secret file committed to the repository",
        Category::Secrets,
        "CWE-540",
        "Remove the file from git (git rm --cached <file>), add it to .gitignore, and rotate every credential it held; it stays in the history until rewritten.",
    ),
    c(
        "CODE-SEC-003",
        "Secret in the git history",
        Category::Secrets,
        "CWE-798; CWE-540",
        "Rotate the credential now; removing it from the current files does not remove it from the history. Rewrite the history (git filter-repo) only after rotating.",
    ),
    c(
        "CODE-SEC-004",
        "High-entropy string that looks like a secret",
        Category::Secrets,
        "CWE-798",
        "If this is a key or token, move it to an environment variable or a secret manager, rotate it (it is in the git history), and read it at run time; if it is not a secret, accept the finding with a reason.",
    ),
    c(
        "CODE-INJ-001",
        "SQL built from values",
        Category::Injection,
        "OWASP A03:2021 Injection; CWE-89",
        "Pass values as bound parameters (?, $1, :name) instead of joining them into the SQL text.",
    ),
    c(
        "CODE-INJ-002",
        "Shell command built from values",
        Category::Injection,
        "OWASP A03:2021 Injection; CWE-78",
        "Call the program with an argument list and no shell (subprocess.run([...]), execFile), and validate the values against an allow list.",
    ),
    c(
        "CODE-INJ-003",
        "Unsafe deserialization",
        Category::Injection,
        "OWASP A08:2021 Software and Data Integrity Failures; CWE-502",
        "Use a safe loader (yaml.safe_load, JSON) for data that can come from outside, never pickle, unserialize or Java serialization.",
    ),
    c(
        "CODE-CRY-001",
        "Weak hash used for passwords",
        Category::Cryptography,
        "OWASP A02:2021 Cryptographic Failures; CWE-916",
        "Hash passwords with bcrypt, scrypt or Argon2 through the framework's password hasher, never MD5 or SHA-1.",
    ),
    c(
        "CODE-CFG-001",
        "TLS certificate verification turned off",
        Category::Configuration,
        "OWASP A02:2021 Cryptographic Failures; CWE-295",
        "Keep certificate verification on; for a private CA, give the CA bundle instead of turning verification off.",
    ),
    c(
        "CODE-CFG-002",
        "Debug mode enabled",
        Category::Configuration,
        "OWASP A05:2021 Security Misconfiguration",
        "Read the debug flag from the environment and make sure it is off in production.",
    ),
    c(
        "CODE-CFG-003",
        "CORS allows any origin",
        Category::Configuration,
        "OWASP A05:2021 Security Misconfiguration; CWE-942",
        "List the trusted origins explicitly; never combine a wildcard or reflected origin with credentials.",
    ),
    c(
        "CODE-AUT-001",
        "Token signature or expiry not verified",
        Category::Authentication,
        "OWASP API2:2023 Broken Authentication; CWE-347",
        "Verify the JWT signature with a fixed algorithm list and keep expiry checks on.",
    ),
    c(
        "CODE-IAC-001",
        "Container runs as root",
        Category::Configuration,
        "CIS Docker Benchmark 4.1; OWASP Docker Security Cheat Sheet rule 2",
        "Create an unprivileged user in the image and switch to it with USER in the final stage.",
    ),
    c(
        "CODE-IAC-002",
        "Remote script piped to a shell",
        Category::Configuration,
        "CIS Docker Benchmark 4.9; OWASP A08:2021 Software and Data Integrity Failures",
        "Download the file, verify its checksum or signature, then run it; use COPY for local files instead of ADD with a URL.",
    ),
    c(
        "CODE-IAC-003",
        "Base image not pinned",
        Category::Configuration,
        "CIS Docker Benchmark 4.2; OWASP Docker Security Cheat Sheet rule 13",
        "Pin the base image to a version tag, or better to a digest (image@sha256:...), and update it on purpose.",
    ),
    c(
        "CODE-IAC-004",
        "Container with host-level privileges",
        Category::Configuration,
        "CIS Docker Benchmark 5.4, 5.9, 5.15; OWASP Docker Security Cheat Sheet rule 3",
        "Remove privileged, host networking and host PID; add only the capabilities the service needs.",
    ),
    c(
        "CODE-IAC-005",
        "Docker socket mounted into a container",
        Category::Configuration,
        "CIS Docker Benchmark 5.31; OWASP Docker Security Cheat Sheet rule 1",
        "Do not mount /var/run/docker.sock; a container with the socket controls the host. Use a restricted socket proxy if it is really needed.",
    ),
    c(
        "CODE-IAC-006",
        "Database port published on all interfaces",
        Category::Configuration,
        "CIS Docker Benchmark 5.13; OWASP A05:2021 Security Misconfiguration",
        "Bind the port to 127.0.0.1 (\"127.0.0.1:5432:5432\") or leave it unpublished and reach the database over the compose network.",
    ),
    c(
        "CODE-DEP-001",
        "Dependency with a known vulnerability",
        Category::Dependencies,
        "OWASP A06:2021 Vulnerable and Outdated Components; CWE-1395",
        "Upgrade to a fixed version (listed in the evidence) or replace the package; if the vulnerable code path is not used, accept the finding with a reason.",
    ),
    c(
        "CODE-GOV-001",
        "Dependency manifest without a lockfile",
        Category::Governance,
        "OWASP A06:2021 Vulnerable and Outdated Components",
        "Commit the lockfile (package-lock.json, composer.lock, Gemfile.lock, go.sum) so builds use reviewed dependency versions.",
    ),
];

fn info(id: &str) -> &'static CheckInfo {
    CODE_CHECKS
        .iter()
        .find(|c| c.id == id)
        .expect("cek terdaftar di CODE_CHECKS")
}

fn base_severity(check: &str, raised: bool) -> Severity {
    match check {
        "CODE-SEC-001" | "CODE-SEC-002" | "CODE-AUT-001" => Severity::High,
        "CODE-CFG-002" => Severity::Low,
        "CODE-CFG-003" if !raised => Severity::Low,
        "CODE-GOV-001" => Severity::Info,
        "CODE-IAC-004" | "CODE-IAC-005" => Severity::High,
        "CODE-IAC-003" | "CODE-IAC-006" => Severity::Low,
        _ => Severity::Medium,
    }
}

fn describe(hit: &CodeHit) -> String {
    let what = match hit.check {
        "CODE-SEC-001" => format!("literal secret in `{}`", hit.key),
        "CODE-SEC-004" => format!("high-entropy string in `{}`", hit.key),
        "CODE-CFG-003" if hit.raised => "wildcard origin together with credentials".to_string(),
        _ => String::new(),
    };
    let mut s = if what.is_empty() {
        hit.excerpt.clone()
    } else {
        format!("{what}: {}", hit.excerpt)
    };
    if hit.in_tests {
        s.push_str(" (test or example code)");
    }
    s
}

pub(crate) fn is_secret_file(rel: &str) -> bool {
    let name = file_name(rel).to_ascii_lowercase();
    if name == ".env" {
        return true;
    }
    if let Some(rest) = name.strip_prefix(".env.") {
        return !["example", "sample", "template", "dist"].contains(&rest);
    }
    if ["id_rsa", "id_dsa", "id_ed25519", "credentials.json"].contains(&name.as_str())
        || (name.starts_with("service-account") && name.ends_with(".json"))
    {
        return true;
    }
    [".pem", ".p12", ".pfx", ".key", ".keystore", ".jks"]
        .iter()
        .any(|e| name.ends_with(e))
}

/// Folder manifest tanpa lockfile pasangannya.
fn manifests_without_lock(tracked: &[String]) -> Vec<String> {
    const PAIRS: &[(&str, &[&str])] = &[
        (
            "package.json",
            &[
                "package-lock.json",
                "yarn.lock",
                "pnpm-lock.yaml",
                "bun.lock",
                "bun.lockb",
            ],
        ),
        ("composer.json", &["composer.lock"]),
        ("Gemfile", &["Gemfile.lock"]),
        ("go.mod", &["go.sum"]),
    ];
    let skip = |rel: &str| {
        rel.split('/')
            .any(|d| crate::repo_scan::SKIP_DIRS.contains(&d))
    };
    let mut out = Vec::new();
    for rel in tracked.iter().filter(|r| !skip(r)) {
        let (dir, name) = match rel.rsplit_once('/') {
            Some((d, n)) => (d, n),
            None => ("", rel.as_str()),
        };
        let Some((_, locks)) = PAIRS.iter().find(|(m, _)| *m == name) else {
            continue;
        };
        let has_lock = locks.iter().any(|l| {
            let want = if dir.is_empty() {
                l.to_string()
            } else {
                format!("{dir}/{l}")
            };
            tracked.contains(&want)
        });
        if !has_lock {
            let shown = if dir.is_empty() { "." } else { dir };
            out.push(format!("{shown} ({name})"));
        }
    }
    out
}

/// Kalimat satu kerentanan untuk bukti CODE-DEP-001.
fn vuln_line(v: &super::osv::Vuln) -> String {
    let cve = v.aliases.iter().find(|a| a.starts_with("CVE-"));
    let id = match cve {
        Some(c) if c != &v.id => format!("{}/{c}", v.id),
        _ => v.id.clone(),
    };
    let summary: String = v.summary.chars().take(120).collect();
    let mut s = format!("{id} ({}): {summary}", v.severity.label());
    if !v.fixed.is_empty() {
        s.push_str(&format!("; fixed in {}", v.fixed.join(", ")));
    }
    s
}

/// CODE-DEP-001: satu temuan per paket rentan, severity = kerentanan
/// tertinggi. Paket yang tidak bisa dicek masuk "Not checked".
/// Temuan CODE-SEC-003 dari hit riwayat git; High, Info di path tes.
pub fn check_history(
    repo: &str,
    hits: &[super::history::HistoryHit],
) -> (Vec<Finding>, Vec<Skipped>) {
    let i = info("CODE-SEC-003");
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for h in hits.iter().take(MAX_HITS_PER_CHECK) {
        let mut evidence = format!(
            "commit {}: literal secret in `{}`: {}",
            h.commit, h.key, h.excerpt
        );
        if h.in_tests {
            evidence.push_str(" (test or example code)");
        }
        out.push(Finding {
            check: i.id.to_string(),
            fingerprint: code_fingerprint(i.id, repo, &h.file, &h.key, 0),
            scope: Scope::Code,
            category: i.category,
            severity: if h.in_tests {
                Severity::Info
            } else {
                Severity::High
            },
            title: i.title.to_string(),
            target: format!("{repo} / {} # {}", h.file, h.commit),
            evidence,
            advice: i.advice.to_string(),
            reference: i.reference.to_string(),
            source: FindingSource::Rule,
            ai: None,
        });
    }
    if hits.len() > MAX_HITS_PER_CHECK {
        skipped.push(Skipped {
            check: i.id.to_string(),
            target: repo.to_string(),
            reason: format!(
                "{} more matches are not listed",
                hits.len() - MAX_HITS_PER_CHECK
            ),
        });
    }
    (out, skipped)
}

pub fn check_dependencies(
    repo: &str,
    pkgs: &[super::deps::Package],
    ans: &super::osv::OsvAnswer,
) -> (Vec<Finding>, Vec<Skipped>) {
    let i = info("CODE-DEP-001");
    let mut by_pkg: std::collections::BTreeMap<usize, Vec<&super::osv::Vuln>> = Default::default();
    for (idx, v) in &ans.found {
        let list = by_pkg.entry(*idx).or_default();
        if !list.iter().any(|x| x.id == v.id) {
            list.push(v);
        }
    }
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let total = by_pkg.len();
    for (idx, mut vulns) in by_pkg {
        let Some(p) = pkgs.get(idx) else { continue };
        if out.len() >= MAX_HITS_PER_CHECK {
            break;
        }
        vulns.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
        let severity = vulns
            .first()
            .map(|v| v.severity)
            .unwrap_or(Severity::Medium);
        let mut evidence: Vec<String> = vulns.iter().take(5).map(|v| vuln_line(v)).collect();
        if vulns.len() > 5 {
            evidence.push(format!("and {} more", vulns.len() - 5));
        }
        let key = format!("{}@{}", p.name, p.version);
        out.push(Finding {
            check: i.id.to_string(),
            fingerprint: code_fingerprint(i.id, repo, &p.lockfile, &key, 0),
            scope: Scope::Code,
            category: i.category,
            severity,
            title: i.title.to_string(),
            target: format!("{repo} / {} # {key}", p.lockfile),
            evidence: format!("{} {key}: {}", p.ecosystem.osv_name(), evidence.join(" | ")),
            advice: i.advice.to_string(),
            reference: i.reference.to_string(),
            source: FindingSource::Rule,
            ai: None,
        });
    }
    if total > MAX_HITS_PER_CHECK {
        skipped.push(Skipped {
            check: i.id.to_string(),
            target: repo.to_string(),
            reason: format!("{} more matches are not listed", total - MAX_HITS_PER_CHECK),
        });
    }
    if !ans.unchecked.is_empty() {
        let note = ans.note.as_deref().unwrap_or("not checked");
        skipped.push(Skipped {
            check: i.id.to_string(),
            target: repo.to_string(),
            reason: format!("{note}: {} packages not checked", ans.unchecked.len()),
        });
    }
    (out, skipped)
}

pub fn check_code(facts: &CodeFacts, hits: &[CodeHit]) -> (Vec<Finding>, Vec<Skipped>) {
    let repo = facts.repo.as_str();
    let mut out = Vec::new();
    let mut skipped = facts.skipped.clone();

    // Temuan per baris, dibatasi per cek.
    let mut sorted: Vec<&CodeHit> = hits.iter().collect();
    sorted.sort_by(|a, b| {
        a.check
            .cmp(b.check)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });
    let mut per_check: HashMap<&str, usize> = HashMap::new();
    let mut occurrences: HashMap<(String, String, String), usize> = HashMap::new();
    for hit in sorted {
        let n = per_check.entry(hit.check).or_default();
        *n += 1;
        let occ_key = (hit.check.to_string(), hit.file.clone(), hit.key.clone());
        let occ = occurrences.entry(occ_key).or_default();
        let occurrence = *occ;
        *occ += 1;
        if *n > MAX_HITS_PER_CHECK {
            continue;
        }
        let i = info(hit.check);
        let severity = if hit.in_tests {
            Severity::Info
        } else {
            base_severity(hit.check, hit.raised)
        };
        let target = format!("{repo} / {}:{}", hit.file, hit.line);
        out.push(Finding {
            check: i.id.to_string(),
            fingerprint: code_fingerprint(i.id, repo, &hit.file, &hit.key, occurrence),
            scope: Scope::Code,
            category: i.category,
            severity,
            title: i.title.to_string(),
            target,
            evidence: describe(hit),
            advice: i.advice.to_string(),
            reference: i.reference.to_string(),
            source: FindingSource::Rule,
            ai: None,
        });
    }
    let mut over: Vec<(&str, usize)> = per_check
        .into_iter()
        .filter(|(_, n)| *n > MAX_HITS_PER_CHECK)
        .collect();
    over.sort();
    for (check, n) in over {
        skipped.push(Skipped {
            check: check.to_string(),
            target: repo.to_string(),
            reason: format!("{} more matches are not listed", n - MAX_HITS_PER_CHECK),
        });
    }

    // Cek berbasis daftar file git.
    match &facts.tracked {
        None => {
            for id in ["CODE-SEC-002", "CODE-GOV-001"] {
                skipped.push(Skipped {
                    check: id.into(),
                    target: repo.to_string(),
                    reason: "not a git repository".into(),
                });
            }
        }
        Some(tracked) => {
            for rel in tracked.iter().filter(|r| is_secret_file(r)) {
                let i = info("CODE-SEC-002");
                let target = format!("{repo} / {rel}");
                out.push(Finding {
                    check: i.id.to_string(),
                    fingerprint: fingerprint(i.id, &target),
                    scope: Scope::Code,
                    category: i.category,
                    severity: Severity::High,
                    title: i.title.to_string(),
                    target,
                    evidence: format!("{rel} is tracked by git (its content was not read)"),
                    advice: i.advice.to_string(),
                    reference: i.reference.to_string(),
                    source: FindingSource::Rule,
                    ai: None,
                });
            }
            let missing = manifests_without_lock(tracked);
            if !missing.is_empty() {
                let i = info("CODE-GOV-001");
                out.push(Finding {
                    check: i.id.to_string(),
                    fingerprint: fingerprint(i.id, repo),
                    scope: Scope::Code,
                    category: i.category,
                    severity: Severity::Info,
                    title: i.title.to_string(),
                    target: repo.to_string(),
                    evidence: format!(
                        "manifest without a lockfile in: {}",
                        list_some(&missing, 20)
                    ),
                    advice: i.advice.to_string(),
                    reference: i.reference.to_string(),
                    source: FindingSource::Rule,
                    ai: None,
                });
            }
        }
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::model::{FindingSource, Scope, Severity, Skipped};
    use std::path::Path;

    fn checks(rel: &str, text: &str) -> Vec<&'static str> {
        scan_text(rel, text).iter().map(|h| h.check).collect()
    }

    fn facts(repo: &str) -> CodeFacts {
        CodeFacts {
            repo: repo.into(),
            tracked: Some(Vec::new()),
            ..Default::default()
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "tabular_code_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn hardcoded_secrets_are_found_and_never_kept() {
        let hits = scan_text(
            "src/config.py",
            "DB_PASSWORD = \"s3cret-Pa55w0rd\"\naws = 'AKIAABCDEFGHIJKLMNOP'\nurl = \"postgres://app:hunter2hunter2@db.internal/shop\"\n",
        );
        assert_eq!(
            hits.iter().filter(|h| h.check == "CODE-SEC-001").count(),
            3,
            "{hits:?}"
        );
        for h in &hits {
            for s in ["s3cret-Pa55w0rd", "AKIAABCDEFGHIJKLMNOP", "hunter2hunter2"] {
                assert!(!h.excerpt.contains(s) && !h.key.contains(s), "{h:?}");
            }
        }
        assert_eq!(hits[0].key, "db_password");
        assert_eq!(hits[0].line, 1);
        assert_eq!(hits[2].line, 3);
    }

    #[test]
    fn placeholders_and_lookups_are_not_secrets() {
        for line in [
            "password = \"changeme\"",
            "api_key = \"{{api_key}}\"",
            "token = os.environ[\"TOKEN\"]",
            "secret = \"${SECRET}\"",
            "password = \"\"",
            "PASSWORD_MIN_LENGTH = 12",
            "token = \"<your token here>\"",
        ] {
            assert!(checks("app/settings.py", line).is_empty(), "{line}");
        }
        assert!(is_placeholder("xxxxxxxx"));
        assert!(!is_placeholder("s3cret-Pa55w0rd"));
    }

    #[test]
    fn injection_checks() {
        assert_eq!(
            checks(
                "a.js",
                "db.query(\"SELECT * FROM users WHERE id = \" + req.params.id)"
            ),
            ["CODE-INJ-001"]
        );
        assert_eq!(
            checks(
                "a.py",
                "cur.execute(f\"DELETE FROM orders WHERE id = {order_id}\")"
            ),
            ["CODE-INJ-001"]
        );
        assert_eq!(
            checks(
                "a.rs",
                "let q = format!(\"UPDATE t SET a = {} WHERE id = {}\", a, id);"
            ),
            ["CODE-INJ-001"]
        );
        assert!(
            checks(
                "a.js",
                "db.query(\"SELECT * FROM users WHERE id = ?\", [id])"
            )
            .is_empty()
        );
        assert!(
            checks(
                "a.py",
                "cur.execute(\"SELECT * FROM users WHERE id = %s\", (uid,))"
            )
            .is_empty()
        );
        assert_eq!(
            checks("a.py", "subprocess.run(f\"convert {name}\", shell=True)"),
            ["CODE-INJ-002"]
        );
        assert!(checks("a.py", "subprocess.run([\"convert\", name])").is_empty());
        assert_eq!(checks("a.py", "data = yaml.load(body)"), ["CODE-INJ-003"]);
        assert!(checks("a.py", "data = yaml.load(body, Loader=yaml.SafeLoader)").is_empty());
    }

    #[test]
    fn config_crypto_and_jwt_checks() {
        assert_eq!(
            checks("a.py", "requests.get(url, verify=False)"),
            ["CODE-CFG-001"]
        );
        assert_eq!(
            checks("a.go", "tls.Config{InsecureSkipVerify: true}"),
            ["CODE-CFG-001"]
        );
        assert_eq!(checks("shop/settings.py", "DEBUG = True"), ["CODE-CFG-002"]);
        assert!(checks("shop/views.py", "DEBUG = True").is_empty());
        assert_eq!(checks("a.php", "$h = md5($password);"), ["CODE-CRY-001"]);
        assert!(checks("a.php", "$etag = md5($body);").is_empty());
        assert_eq!(
            checks(
                "a.py",
                "jwt.decode(t, options={\"verify_signature\": False})"
            ),
            ["CODE-AUT-001"]
        );
    }

    #[test]
    fn cors_wildcard_is_raised_with_credentials() {
        let h = scan_text(
            "a.js",
            "app.use(cors({\n  origin: true,\n  credentials: true,\n}))",
        );
        assert_eq!(h.len(), 1, "{h:?}");
        assert_eq!((h[0].check, h[0].raised), ("CODE-CFG-003", true));
        let h = scan_text(
            "a.js",
            "res.setHeader(\"Access-Control-Allow-Origin\", \"*\")",
        );
        assert_eq!(h.len(), 1);
        assert!(!h[0].raised);
    }

    #[test]
    fn comments_are_skipped_except_for_secrets() {
        assert!(checks("a.py", "# requests.get(url, verify=False)").is_empty());
        assert_eq!(
            checks("a.py", "# password = \"s3cret-Pa55w0rd\""),
            ["CODE-SEC-001"]
        );
    }

    #[test]
    fn test_code_is_info() {
        let line = "db.query(\"SELECT * FROM users WHERE id = \" + id)";
        let t = scan_text("tests/test_api.py", line);
        assert!(t[0].in_tests);
        let s = scan_text("src/api.py", line);
        assert!(!s[0].in_tests);
        let (ft, _) = check_code(&facts("r"), &t);
        assert_eq!(ft[0].severity, Severity::Info);
        assert!(ft[0].evidence.ends_with(" (test or example code)"));
        let (fs, _) = check_code(&facts("r"), &s);
        assert_eq!(fs[0].severity, Severity::Medium);
        for p in [
            "src/__tests__/a.js",
            "a.spec.ts",
            "pkg/x_test.go",
            "test_x.py",
            "docs/a.md",
        ] {
            assert!(is_test_path(p), "{p}");
        }
        assert!(!is_test_path("src/latest/a.py"));
    }

    #[test]
    fn fingerprint_survives_moved_lines() {
        let code = "a\nq = \"SELECT * FROM t WHERE id = \" + id";
        let moved = format!("{}{code}", "\n".repeat(10));
        let (a, _) = check_code(&facts("r"), &scan_text("x.py", code));
        let (b, _) = check_code(&facts("r"), &scan_text("x.py", &moved));
        assert_ne!(a[0].target, b[0].target);
        assert_eq!(a[0].fingerprint, b[0].fingerprint);
        let twice = format!("{code}\n{code}");
        let (c, _) = check_code(&facts("r"), &scan_text("x.py", &twice));
        assert_eq!(c.len(), 2);
        assert_ne!(c[0].fingerprint, c[1].fingerprint);
    }

    #[test]
    fn tracked_secret_files_and_lockfiles() {
        let mut f = facts("shop");
        f.tracked = Some(
            [
                ".env",
                ".env.example",
                "deploy/server.pem",
                "web/package.json",
                "api/package.json",
                "api/package-lock.json",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        );
        let (found, _) = check_code(&f, &[]);
        let sec2: Vec<&str> = found
            .iter()
            .filter(|x| x.check == "CODE-SEC-002")
            .map(|x| x.target.as_str())
            .collect();
        assert_eq!(sec2, ["shop / .env", "shop / deploy/server.pem"]);
        let gov: Vec<&Finding> = found.iter().filter(|x| x.check == "CODE-GOV-001").collect();
        assert_eq!(gov.len(), 1);
        assert!(gov[0].evidence.contains("web") && !gov[0].evidence.contains("api"));
        assert_eq!(gov[0].target, "shop");

        let mut f = facts("shop");
        f.tracked = None;
        let (found, skipped) = check_code(&f, &[]);
        assert!(found.is_empty());
        for id in ["CODE-SEC-002", "CODE-GOV-001"] {
            let s = skipped.iter().find(|s| s.check == id).expect(id);
            assert_eq!(s.reason, "not a git repository");
        }
    }

    #[test]
    fn hit_cap_per_check() {
        let hits: Vec<CodeHit> = (0..70)
            .map(|i| CodeHit {
                check: "CODE-INJ-001",
                file: format!("src/f{i:02}.py"),
                line: 1,
                excerpt: "q".into(),
                key: "q".into(),
                in_tests: false,
                raised: false,
            })
            .collect();
        let (found, skipped) = check_code(&facts("r"), &hits);
        assert_eq!(found.len(), 50);
        assert_eq!(found[0].target, "r / src/f00.py:1");
        assert!(
            skipped
                .iter()
                .any(|s| s.check == "CODE-INJ-001" && s.reason == "20 more matches are not listed"),
            "{skipped:?}"
        );
    }

    #[test]
    fn scan_repo_reads_a_real_folder() {
        let root = tmp("scan");
        let line = "q = \"SELECT * FROM t WHERE id = \" + uid\n";
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("src/a.py"), format!("x = 1\n{line}")).unwrap();
        std::fs::write(root.join("node_modules/x.js"), line).unwrap();
        std::fs::write(root.join("big.min.js"), line).unwrap();
        std::fs::write(root.join("data.txt"), line.repeat(60_000)).unwrap();
        let target = RepoTarget {
            label: "shop".into(),
            root: root.clone(),
        };
        let (f, hits) = scan_repo(&target, &AtomicBool::new(false));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].file, "src/a.py");
        assert_eq!(f.files, vec![("src/a.py".to_string(), 2)]);
        assert_eq!(f.tracked, None);
        assert_eq!(f.commit, None);
        assert_eq!(f.repo, "shop");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_repos_are_unique_and_capped() {
        let a = tmp("repa");
        let b = tmp("repb");
        let project = crate::project::Project {
            id: "p1".into(),
            repo_url: Some("https://user:pw@git.example.com/shop.git".into()),
            ..Default::default()
        };
        let setup = |pid: &str, path: &Path| {
            let mut s = RepoSetup::new("k", &path.to_string_lossy(), "n");
            s.project_id = Some(pid.into());
            s
        };
        let setups = vec![setup("p1", &a), setup("p1", &a), setup("other", &b)];
        let folders = vec![
            b.to_string_lossy().to_string(),
            "/does/not/exist".to_string(),
        ];
        let (targets, skipped) = project_repos_from(&project, &folders, &setups);
        assert_eq!(targets.len(), 2, "{targets:?}");
        assert!(skipped.is_empty());

        let (targets, skipped) = project_repos_from(&project, &[], &[]);
        assert!(targets.is_empty());
        assert_eq!(skipped.len(), 1);
        assert!(!skipped[0].target.contains("pw"), "{}", skipped[0].target);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn every_code_finding_uses_a_registered_check() {
        let mut seen = std::collections::HashSet::new();
        for c in CODE_CHECKS {
            assert!(seen.insert(c.id), "duplicate {}", c.id);
        }
        assert_eq!(CODE_CHECKS.len(), 20);
        let text = "password = \"s3cret-Pa55w0rd\"\nq = \"SELECT * FROM t WHERE a = \" + b\nrequests.get(u, verify=False)\n";
        let mut f = facts("r");
        f.tracked = Some(vec![".env".into(), "package.json".into()]);
        let (found, _) = check_code(&f, &scan_text("src/x.py", text));
        assert_eq!(found.len(), 5, "{found:?}");
        for x in &found {
            assert!(CODE_CHECKS.iter().any(|c| c.id == x.check), "{}", x.check);
            assert_eq!(x.scope, Scope::Code);
            assert_eq!(x.source, FindingSource::Rule);
            assert!(!x.title.is_empty() && !x.advice.is_empty() && !x.reference.is_empty());
        }
        let _: Option<Skipped> = None;
    }

    #[test]
    fn unquoted_secrets_are_redacted() {
        for line in [
            "JWT_SECRET=s3cr3tvalue99",
            "`JWT_SECRET=s3cr3tvalue99`",
            "password: s3cr3tvalue99",
            "export DB_PASSWORD=s3cr3tvalue99",
        ] {
            let out = redact_secrets(line);
            assert!(!out.contains("s3cr3tvalue99"), "{line} -> {out}");
        }
        assert_eq!(
            redact_secrets("password: ${DB_PASS}"),
            "password: ${DB_PASS}"
        );
        assert_eq!(redact_secrets("token_count = 12"), "token_count = 12");
    }

    #[test]
    fn scan_reports_files_and_lines_it_did_not_read() {
        let dir = std::env::temp_dir().join(format!("tabular-sa-skips-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("big.js"), "a".repeat(1_100_000)).unwrap();
        std::fs::write(dir.join("latin1.txt"), [b'c', b'a', 0xe9, b'\n']).unwrap();
        std::fs::write(dir.join("min.js"), format!("{}\nok\n", "x".repeat(3_000))).unwrap();
        std::fs::write(dir.join("ok.py"), "print(1)\n").unwrap();
        let (facts, _) = scan_repo(
            &RepoTarget {
                label: "r".into(),
                root: dir.clone(),
            },
            &AtomicBool::new(false),
        );
        let reasons: Vec<&str> = facts.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert!(
            reasons.iter().any(|r| r.contains("1 file(s) over 1 MB")
                && r.contains("1 unreadable file(s)")
                && r.contains("1 line(s) over 2,000 bytes")),
            "{reasons:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_token_shapes_detected_and_redacted() {
        // Token disusun saat run agar file ini sendiri tidak berisi token utuh.
        let a = |n: usize| "aB3".repeat(n).chars().take(n).collect::<String>();
        let hex = |n: usize| {
            "0a1b2c3d4e5f6789"
                .repeat(4)
                .chars()
                .take(n)
                .collect::<String>()
        };
        let cases = [
            ("github_fine_grained", format!("github_pat_{}", a(70))),
            ("github_app", format!("ghs_{}", a(36))),
            ("gitlab_token", format!("glpat-{}", a(20))),
            ("openai_key", format!("sk-proj-{}", a(40))),
            ("anthropic_key", format!("sk-ant-api03-{}", a(40))),
            ("npm_token", format!("npm_{}", a(36))),
            ("sendgrid_key", format!("SG.{}.{}", a(22), a(43))),
            ("twilio_key", format!("SK{}", hex(32))),
            ("azure_storage_key", format!("AccountKey={}==", a(62))),
            ("jwt", format!("eyJ{}.eyJ{}.{}", a(12), a(20), a(24))),
            ("stripe_restricted", format!("rk_live_{}", a(24))),
        ];
        for (shape, tok) in cases {
            let line = format!("let v = \"{tok}\";");
            let hits = scan_text("src/app.rs", &line);
            let hit = hits
                .iter()
                .find(|h| h.check == "CODE-SEC-001")
                .unwrap_or_else(|| panic!("{shape} not detected"));
            assert_eq!(hit.key, shape);
            let red = redact_line(&line);
            assert!(red.contains(crate::http_ai::REDACTED), "{shape}: {red}");
            assert!(!red.contains(&tok), "{shape}: {red}");
        }
    }

    #[test]
    fn entropy_finds_random_secret() {
        let tok = "q8Zr2Lx9VbN4tWm7Kp1Hs6Df3Gj0Yc5E";
        assert!(shannon_entropy(tok) >= 4.5);
        let hits = scan_text("src/sign.js", &format!("const signing = \"{tok}\";"));
        let hit = hits
            .iter()
            .find(|h| h.check == "CODE-SEC-004")
            .expect("entropy finding");
        assert_eq!(hit.key, "signing");
        assert!(!hit.excerpt.contains(tok), "{}", hit.excerpt);
        assert!(hit.excerpt.contains(crate::http_ai::REDACTED));
        assert!(!hits.iter().any(|h| h.check == "CODE-SEC-001"));
    }

    #[test]
    fn entropy_ignores_hashes_uuids_and_lockfiles() {
        let random = "q8Zr2Lx9VbN4tWm7Kp1Hs6Df3Gj0Yc5E";
        let sha = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        let cases = [
            ("src/a.js", format!("const digest = \"{sha}\";")),
            (
                "src/a.js",
                "const id = \"123e4567-e89b-12d3-a456-426614174000\";".to_string(),
            ),
            (
                "package-lock.json",
                format!("      \"integrity\": \"sha512-{random}{random}==\","),
            ),
            (
                "src/a.css",
                format!("background: url('data:image/png;base64,{random}{random}');"),
            ),
            ("dist/app.min.js", format!("var k=\"{random}\";")),
            ("tests/fixtures.js", format!("const k = \"{random}\";")),
        ];
        for (file, line) in cases {
            let hits = scan_text(file, &line);
            assert!(
                !hits.iter().any(|h| h.check == "CODE-SEC-004"),
                "{file}: {line}"
            );
        }
    }
}
