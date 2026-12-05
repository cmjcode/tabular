//! Environment host untuk URL API (Development, Staging, Production, Local,
//! atau kustom) pada HTTP client.
//!
//! Mendukung tiga tingkat cakupan (scope) dengan urutan prioritas:
//! `Folder / Service → Workspace (Collection) → Global`.
//!
//! Disimpan secara lokal di `{app_data}/http_environments.json` agar host lokal
//! (seperti `http://localhost:8080`) tidak memicu konflik sync tim.
//! Modul ini headless (tidak bergantung pada `window_egui`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::Color32;
use serde::{Deserialize, Serialize};

use crate::connection_env::{self, Environment};
use crate::models::structs::HttpMethod;

const STORE_FILENAME: &str = "http_environments.json";

/// Satu host environment untuk URL API (mis. Development atau Production).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiHostEnv {
    pub id: String,
    pub name: String,
    /// Host / base URL (mis. `http://localhost:8080` atau `https://api.example.com`).
    #[serde(default)]
    pub host: String,
    /// Jenis environment (`development`, `staging`, `production`, `testing`, `local`).
    /// Bila `None`, ditebak dari `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

impl ApiHostEnv {
    /// Buat environment baru dengan ID unik.
    pub fn new(
        name: impl Into<String>,
        host: impl Into<String>,
        kind: Option<Environment>,
    ) -> Self {
        Self {
            id: crate::http_collection::unique_id("env"),
            name: name.into(),
            host: host.into(),
            kind: kind.map(|k| k.key().to_string()),
        }
    }

    /// Jenis environment efektif: eksplisit dari `kind` atau tebakan dari `name`.
    pub fn environment(&self) -> Option<Environment> {
        self.kind
            .as_deref()
            .and_then(Environment::parse)
            .or_else(|| connection_env::detect_from_name(&self.name))
    }

    /// True bila environment ini terdeteksi sebagai Production.
    pub fn is_production(&self) -> bool {
        self.environment() == Some(Environment::Production)
    }

    /// Label singkat untuk badge di URL bar (`DEV`, `PROD`, `STG`, atau singkatan nama).
    pub fn short_badge(&self) -> String {
        if let Some(env) = self.environment() {
            return env.short().to_string();
        }
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            return "ENV".to_string();
        }
        trimmed
            .chars()
            .take(6)
            .collect::<String>()
            .to_ascii_uppercase()
    }

    /// Warna badge konsisten dengan `connection_env::Environment`.
    pub fn color(&self) -> Color32 {
        match self.environment() {
            Some(env) => env.color(),
            None => Color32::from_rgb(0x64, 0x74, 0x8B),
        }
    }

    /// Host yang sudah dinormalisasi (punya skema, tanpa `/` di akhir).
    /// Kosong bila `host` belum diisi.
    pub fn normalized_host(&self) -> String {
        normalize_host(&self.host)
    }
}

/// Environment bawaan saat scope baru dibuka pertama kali.
pub fn default_api_envs() -> Vec<ApiHostEnv> {
    vec![
        ApiHostEnv::new("Development", "", Some(Environment::Development)),
        ApiHostEnv::new("Production", "", Some(Environment::Production)),
    ]
}

/// Tingkat cakupan penyimpanan environment host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EnvScopeKind {
    /// Khusus folder/service tempat request berada.
    Folder,
    /// Khusus workspace/collection.
    Workspace,
    /// Global untuk semua tab HTTP.
    Global,
}

impl EnvScopeKind {
    pub fn label(self) -> &'static str {
        match self {
            EnvScopeKind::Folder => "Folder",
            EnvScopeKind::Workspace => "Workspace",
            EnvScopeKind::Global => "Global",
        }
    }
}

/// Daftar environment dan pilihan aktif untuk satu scope.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvScopeConfig {
    #[serde(default)]
    pub environments: Vec<ApiHostEnv>,
    /// ID environment aktif pada scope ini (`None` = Off / mewarisi scope di atasnya).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_env_id: Option<String>,
}

impl EnvScopeConfig {
    /// Pastikan daftar memiliki preset awal (Development & Production) bila masih kosong.
    pub fn ensure_defaults(&mut self) {
        if self.environments.is_empty() {
            self.environments = default_api_envs();
        }
    }

    /// Environment yang sedang aktif di scope ini, bila ada.
    pub fn active_env(&self) -> Option<&ApiHostEnv> {
        let id = self.active_env_id.as_deref()?;
        self.environments.iter().find(|e| e.id == id)
    }

    /// Tambah environment baru dan kembalikan ID-nya.
    pub fn add_env(&mut self, name: &str, host: &str, kind: Option<Environment>) -> String {
        let env = ApiHostEnv::new(name.trim(), host.trim(), kind);
        let id = env.id.clone();
        self.environments.push(env);
        id
    }

    /// Hapus environment berdasarkan ID; reset `active_env_id` bila sedang aktif.
    pub fn remove_env(&mut self, env_id: &str) {
        self.environments.retain(|e| e.id != env_id);
        if self.active_env_id.as_deref() == Some(env_id) {
            self.active_env_id = None;
        }
    }
}

/// Informasi scope (folder & workspace) dari tab HTTP yang sedang dibuka.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpEnvScopeInfo {
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
    /// Rantai folder dari terdalam (folder langsung request) ke terluar (root folder).
    /// Tiap elemen adalah `(folder_id, folder_name)`.
    pub folder_chain: Vec<(String, String)>,
}

impl HttpEnvScopeInfo {
    /// Folder langsung tempat request disimpan, bila ada.
    pub fn direct_folder(&self) -> Option<(&str, &str)> {
        self.folder_chain
            .first()
            .map(|(id, name)| (id.as_str(), name.as_str()))
    }

    /// Scope yang tersedia untuk tab ini (urut dari paling spesifik ke global).
    pub fn available_scopes(&self) -> Vec<EnvScopeKind> {
        let mut scopes = Vec::with_capacity(3);
        if self.direct_folder().is_some() {
            scopes.push(EnvScopeKind::Folder);
        }
        if self.workspace_id.is_some() {
            scopes.push(EnvScopeKind::Workspace);
        }
        scopes.push(EnvScopeKind::Global);
        scopes
    }

    /// Label singkat untuk satu scope di tab switcher popover.
    pub fn scope_display_name(&self, kind: EnvScopeKind) -> String {
        match kind {
            EnvScopeKind::Folder => self
                .direct_folder()
                .map(|(_, name)| name.to_string())
                .unwrap_or_else(|| "Folder".to_string()),
            EnvScopeKind::Workspace => self
                .workspace_name
                .clone()
                .unwrap_or_else(|| "Workspace".to_string()),
            EnvScopeKind::Global => "Global".to_string(),
        }
    }
}

/// Hasil resolusi environment aktif untuk satu tab HTTP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedApiEnv {
    pub env: ApiHostEnv,
    pub scope: EnvScopeKind,
    /// Nama scope sumber (nama folder, nama workspace, atau `"Global"`).
    pub scope_label: String,
}

impl ResolvedApiEnv {
    pub fn is_production(&self) -> bool {
        self.env.is_production()
    }

    /// Host ternormalisasi yang siap diterapkan ke URL.
    pub fn normalized_host(&self) -> String {
        self.env.normalized_host()
    }
}

/// Penyimpanan seluruh environment host (Global, per-Workspace, per-Folder).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HttpEnvStore {
    #[serde(default)]
    pub global: EnvScopeConfig,
    #[serde(default)]
    pub workspaces: HashMap<String, EnvScopeConfig>,
    #[serde(default)]
    pub folders: HashMap<String, EnvScopeConfig>,
}

impl HttpEnvStore {
    fn store_path() -> PathBuf {
        crate::directory::get_app_data_dir().join(STORE_FILENAME)
    }

    /// Muat dari `{app_data}/http_environments.json`. Bila belum ada atau rusak,
    /// kembalikan store kosong (tidak menghapus file rusak).
    pub fn load() -> Self {
        Self::load_from(&Self::store_path())
    }

    /// Muat dari path tertentu (memudahkan unit test).
    pub fn load_from(path: &Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&contents) {
            Ok(store) => store,
            Err(e) => {
                log::warn!("[HTTP_ENV] Failed to parse {}: {}", path.display(), e);
                Self::default()
            }
        }
    }

    /// Simpan secara atomik ke `{app_data}/http_environments.json`.
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::store_path())
    }

    /// Simpan secara atomik ke path tertentu (memudahkan unit test).
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::directory::write_file_atomically(path, json.as_bytes()).map_err(|e| e.to_string())
    }

    /// Cari environment aktif efektif untuk tab dengan urutan prioritas:
    /// Folder terdalam → Folder induk → Workspace → Global.
    pub fn resolve(&self, scope: &HttpEnvScopeInfo) -> Option<ResolvedApiEnv> {
        for (folder_id, folder_name) in &scope.folder_chain {
            if let Some(cfg) = self.folders.get(folder_id)
                && let Some(env) = cfg.active_env()
            {
                return Some(ResolvedApiEnv {
                    env: env.clone(),
                    scope: EnvScopeKind::Folder,
                    scope_label: folder_name.clone(),
                });
            }
        }
        if let Some(ws_id) = scope.workspace_id.as_deref()
            && let Some(cfg) = self.workspaces.get(ws_id)
            && let Some(env) = cfg.active_env()
        {
            return Some(ResolvedApiEnv {
                env: env.clone(),
                scope: EnvScopeKind::Workspace,
                scope_label: scope
                    .workspace_name
                    .clone()
                    .unwrap_or_else(|| "Workspace".to_string()),
            });
        }
        if let Some(env) = self.global.active_env() {
            return Some(ResolvedApiEnv {
                env: env.clone(),
                scope: EnvScopeKind::Global,
                scope_label: "Global".to_string(),
            });
        }
        None
    }

    /// Ambil konfigurasi read-only untuk scope tertentu.
    pub fn scope_config(
        &self,
        kind: EnvScopeKind,
        info: &HttpEnvScopeInfo,
    ) -> Option<&EnvScopeConfig> {
        match kind {
            EnvScopeKind::Folder => info
                .direct_folder()
                .and_then(|(id, _)| self.folders.get(id)),
            EnvScopeKind::Workspace => info
                .workspace_id
                .as_deref()
                .and_then(|id| self.workspaces.get(id)),
            EnvScopeKind::Global => Some(&self.global),
        }
    }

    /// Ambil konfigurasi mutable untuk scope tertentu (membuat entry baru + preset
    /// bawaan bila belum ada).
    pub fn scope_config_mut(
        &mut self,
        kind: EnvScopeKind,
        info: &HttpEnvScopeInfo,
    ) -> Option<&mut EnvScopeConfig> {
        let cfg = match kind {
            EnvScopeKind::Folder => {
                let (id, _) = info.direct_folder()?;
                self.folders.entry(id.to_string()).or_default()
            }
            EnvScopeKind::Workspace => {
                let id = info.workspace_id.as_deref()?;
                self.workspaces.entry(id.to_string()).or_default()
            }
            EnvScopeKind::Global => &mut self.global,
        };
        cfg.ensure_defaults();
        Some(cfg)
    }

    /// Cek apakah suatu scope punya environment aktif (untuk indikator titik di UI).
    pub fn scope_active_env(
        &self,
        kind: EnvScopeKind,
        info: &HttpEnvScopeInfo,
    ) -> Option<&ApiHostEnv> {
        self.scope_config(kind, info)?.active_env()
    }
}

// ─── Resolusi URL & Helper Murni ─────────────────────────────────────────────

/// True untuk method HTTP yang mengubah state/data di server.
pub fn is_write_method(method: &HttpMethod) -> bool {
    matches!(
        method,
        HttpMethod::POST | HttpMethod::PUT | HttpMethod::PATCH | HttpMethod::DELETE
    )
}

/// Normalisasi host environment: hapus spasi & `/` di akhir, tambahkan skema
/// otomatis bila belum ada (`http://` untuk host lokal, `https://` untuk lainnya).
pub fn normalize_host(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") {
        return trimmed.to_string();
    }
    let host_only = trimmed
        .split('/')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    let is_local = host_only == "localhost"
        || host_only.starts_with("localhost:")
        || host_only == "127.0.0.1"
        || host_only.starts_with("127.0.0.1:")
        || host_only == "0.0.0.0"
        || host_only.starts_with("0.0.0.0:")
        || host_only == "::1"
        || host_only.starts_with("[::1]")
        || host_only.ends_with(".local")
        || host_only.contains(".local:");
    let scheme = if is_local { "http" } else { "https" };
    format!("{scheme}://{trimmed}")
}

/// Gabungkan `base` (tanpa `/` di akhir) dengan `suffix` (path/query/fragment).
fn join_host_and_suffix(base: &str, suffix: &str) -> String {
    if suffix.is_empty() {
        return base.to_string();
    }
    if suffix.starts_with('/') || suffix.starts_with('?') || suffix.starts_with('#') {
        format!("{base}{suffix}")
    } else {
        format!("{base}/{suffix}")
    }
}

/// Terapkan `env_host` ke `raw_url`:
/// - Jika `raw_url` mengandung `{{base_url}}` / `{{host}}` (case-insensitive),
///   ganti placeholder tersebut.
/// - Jika `raw_url` berupa path relatif (`/v1/users` atau `v1/users`), gabungkan
///   di belakang `env_host`.
/// - Jika `raw_url` berupa URL lengkap (`http://localhost:8080/v1/users?a=1`),
///   ganti origin (`scheme://authority`) dengan `env_host` dan pertahankan
///   path, query string, serta fragment.
pub fn apply_host_to_url(raw_url: &str, env_host: &str) -> String {
    let trimmed_url = raw_url.trim();
    if trimmed_url.is_empty() {
        return String::new();
    }
    let base = normalize_host(env_host);
    if base.is_empty() {
        return trimmed_url.to_string();
    }

    // 1. Placeholder eksplisit {{base_url}} / {{host}} (case-insensitive).
    if let Some(replaced) = replace_host_placeholders(trimmed_url, &base) {
        return replaced;
    }

    // 2. Path relatif eksplisit dimulai dengan '/'.
    if trimmed_url.starts_with('/') {
        return join_host_and_suffix(&base, trimmed_url);
    }

    // 3. URL lengkap dengan skema (http://, https://, ws://, dll.).
    if let Some(scheme_idx) = scheme_separator(trimmed_url) {
        let after_scheme = &trimmed_url[scheme_idx + 3..];
        let suffix = match after_scheme.find(['/', '?', '#']) {
            Some(idx) => &after_scheme[idx..],
            None => "",
        };
        return join_host_and_suffix(&base, suffix);
    }

    // 4. URL tanpa skema: cek apakah segmen pertama terlihat seperti host
    //    (mis. `localhost:8080/v1/users` atau `api.example.com/v1/users`).
    let (first_seg, rest) = match trimmed_url.find(['/', '?', '#']) {
        Some(idx) => (&trimmed_url[..idx], &trimmed_url[idx..]),
        None => (trimmed_url, ""),
    };
    if looks_like_authority(first_seg) {
        return join_host_and_suffix(&base, rest);
    }

    // 5. Sisanya dianggap path relatif tanpa '/' di depan (mis. `v1/users`).
    join_host_and_suffix(&base, trimmed_url)
}

/// Ekstrak origin (`scheme://host[:port]`) dari URL untuk tombol "Use current host".
pub fn extract_origin(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with("{{") {
        return None;
    }
    if let Some(scheme_idx) = scheme_separator(trimmed) {
        let scheme = &trimmed[..scheme_idx];
        let after = &trimmed[scheme_idx + 3..];
        let authority = match after.find(['/', '?', '#']) {
            Some(idx) => &after[..idx],
            None => after,
        };
        if authority.is_empty() || authority.contains("{{") {
            return None;
        }
        return Some(format!("{scheme}://{authority}"));
    }
    let first_seg = match trimmed.find(['/', '?', '#']) {
        Some(idx) => &trimmed[..idx],
        None => trimmed,
    };
    if looks_like_authority(first_seg) && !first_seg.contains("{{") {
        return Some(normalize_host(first_seg));
    }
    None
}

/// Posisi `://` bila bagian sebelumnya adalah skema yang sah (huruf diikuti
/// alfanumerik/`+.-`). `://` di dalam query (`/cb?next=https://x`) diabaikan.
fn scheme_separator(url: &str) -> Option<usize> {
    let idx = url.find("://")?;
    let scheme = &url[..idx];
    let mut chars = scheme.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    (first_ok && rest_ok).then_some(idx)
}

/// Ekstensi file umum: `users.json` adalah path relatif, bukan host.
const FILE_EXTENSIONS: &[&str] = &[
    "json", "xml", "csv", "txt", "html", "htm", "php", "js", "css", "yaml", "yml", "pdf", "png",
    "jpg", "jpeg", "gif", "svg", "zip", "gz", "md", "aspx", "jsp", "do",
];

/// Apakah segmen pertama URL tanpa skema berbentuk host (`localhost`,
/// `host:port`, IPv4, atau `nama.tld`). `v1.0` dan `users.json` bukan host.
fn looks_like_authority(seg: &str) -> bool {
    let lower = seg.to_ascii_lowercase();
    if lower.is_empty() || lower.contains("{{") {
        return false;
    }
    let host = match lower.rsplit_once(':') {
        Some((h, port)) => {
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return false;
            }
            // `host:port` dengan port angka selalu dianggap authority.
            return !h.is_empty() && is_host_label_list(h);
        }
        None => lower.as_str(),
    };
    if host == "localhost" {
        return true;
    }
    if !host.contains('.') || !is_host_label_list(host) {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() == 4 && labels.iter().all(|l| l.parse::<u8>().is_ok()) {
        return true; // IPv4
    }
    let tld = labels.last().copied().unwrap_or_default();
    tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && !FILE_EXTENSIONS.contains(&tld)
}

/// Semua label (dipisah `.`) tidak kosong dan hanya berisi alfanumerik/`-`.
fn is_host_label_list(host: &str) -> bool {
    host.split('.')
        .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

fn replace_host_placeholders(url: &str, base: &str) -> Option<String> {
    let mut out = String::with_capacity(url.len() + base.len());
    let mut rest = url;
    let mut matched = false;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        let Some(close) = after_open.find("}}") else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let key = after_open[..close].trim();
        if key.eq_ignore_ascii_case("base_url") || key.eq_ignore_ascii_case("host") {
            matched = true;
            out.push_str(base);
        } else {
            out.push_str(&rest[open..open + 2 + close + 2]);
        }
        rest = &after_open[close + 2..];
    }
    out.push_str(rest);
    if matched { Some(out) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_host_infers_scheme() {
        assert_eq!(normalize_host("localhost:8080/"), "http://localhost:8080");
        assert_eq!(normalize_host("127.0.0.1:3000"), "http://127.0.0.1:3000");
        assert_eq!(normalize_host("api.myapp.com/"), "https://api.myapp.com");
        assert_eq!(
            normalize_host("http://dev.internal:9000/v1/"),
            "http://dev.internal:9000/v1"
        );
        assert_eq!(normalize_host("   "), "");
    }

    #[test]
    fn apply_host_replaces_origin_and_keeps_path_query_fragment() {
        assert_eq!(
            apply_host_to_url(
                "http://localhost:8080/v1/users?limit=10#top",
                "https://api.prod.com"
            ),
            "https://api.prod.com/v1/users?limit=10#top"
        );
        assert_eq!(
            apply_host_to_url("https://dev.example.com", "https://prod.example.com/"),
            "https://prod.example.com"
        );
        assert_eq!(
            apply_host_to_url("http://localhost:3000/orders", "api.prod.com/v2"),
            "https://api.prod.com/v2/orders"
        );
    }

    #[test]
    fn apply_host_handles_relative_paths_and_schemeless_hosts() {
        assert_eq!(
            apply_host_to_url("/v1/users?active=true", "localhost:8080"),
            "http://localhost:8080/v1/users?active=true"
        );
        assert_eq!(
            apply_host_to_url("v1/users", "https://api.prod.com"),
            "https://api.prod.com/v1/users"
        );
        assert_eq!(
            apply_host_to_url("localhost:3000/v1/items", "api.prod.com"),
            "https://api.prod.com/v1/items"
        );
    }

    #[test]
    fn apply_host_keeps_path_when_query_contains_scheme() {
        let h = "https://h.io";
        assert_eq!(
            apply_host_to_url("api.example.com/cb?next=https://a.b/c", h),
            "https://h.io/cb?next=https://a.b/c"
        );
        assert_eq!(
            apply_host_to_url("v1/redir?u=http://x", h),
            "https://h.io/v1/redir?u=http://x"
        );
        assert_eq!(
            apply_host_to_url("localhost:3000/x?u=http://y", h),
            "https://h.io/x?u=http://y"
        );
        assert_eq!(
            apply_host_to_url("http://old:1/p?u=http://y", h),
            "https://h.io/p?u=http://y"
        );
    }

    #[test]
    fn apply_host_treats_dotted_paths_as_relative() {
        let h = "https://h.io";
        assert_eq!(
            apply_host_to_url("v1.0/items", h),
            "https://h.io/v1.0/items"
        );
        assert_eq!(
            apply_host_to_url("users.json", h),
            "https://h.io/users.json"
        );
        assert_eq!(apply_host_to_url("10.0.0.5:8080/x", h), "https://h.io/x");
        assert_eq!(apply_host_to_url("192.168.1.2/x", h), "https://h.io/x");
        assert_eq!(apply_host_to_url("api.example.com", h), "https://h.io");
        assert_eq!(extract_origin("v1.0/items"), None);
    }

    #[test]
    fn apply_host_substitutes_template_placeholders() {
        assert_eq!(
            apply_host_to_url("{{base_url}}/v1/users", "https://api.prod.com/"),
            "https://api.prod.com/v1/users"
        );
        assert_eq!(
            apply_host_to_url("{{HOST}}/health", "localhost:8080"),
            "http://localhost:8080/health"
        );
        // Placeholder lain dibiarkan utuh.
        assert_eq!(
            apply_host_to_url("{{base_url}}/users/{{user_id}}", "api.prod.com"),
            "https://api.prod.com/users/{{user_id}}"
        );
    }

    #[test]
    fn apply_host_empty_inputs() {
        assert_eq!(apply_host_to_url("", "https://api.prod.com"), "");
        assert_eq!(
            apply_host_to_url("http://localhost:8080/users", ""),
            "http://localhost:8080/users"
        );
    }

    #[test]
    fn extract_origin_parses_urls() {
        assert_eq!(
            extract_origin("http://localhost:8080/v1/users?a=1"),
            Some("http://localhost:8080".to_string())
        );
        assert_eq!(
            extract_origin("https://api.myapp.com/orders"),
            Some("https://api.myapp.com".to_string())
        );
        assert_eq!(
            extract_origin("localhost:3000/api"),
            Some("http://localhost:3000".to_string())
        );
        assert_eq!(extract_origin("/v1/users"), None);
        assert_eq!(extract_origin("{{base_url}}/v1/users"), None);
    }

    #[test]
    fn scope_precedence_folder_over_workspace_over_global() {
        let mut store = HttpEnvStore::default();
        let g_id = store.global.add_env(
            "Development",
            "http://global.local",
            Some(Environment::Development),
        );
        store.global.active_env_id = Some(g_id);

        let mut ws_cfg = EnvScopeConfig::default();
        let ws_env_id = ws_cfg.add_env("Staging", "https://stg.ws.com", Some(Environment::Staging));
        ws_cfg.active_env_id = Some(ws_env_id);
        store.workspaces.insert("ws1".into(), ws_cfg);

        let mut parent_cfg = EnvScopeConfig::default();
        let p_env_id = parent_cfg.add_env(
            "Production",
            "https://parent.prod.com",
            Some(Environment::Production),
        );
        parent_cfg.active_env_id = Some(p_env_id);
        store.folders.insert("f_root".into(), parent_cfg);

        let info = HttpEnvScopeInfo {
            workspace_id: Some("ws1".into()),
            workspace_name: Some("Shop".into()),
            folder_chain: vec![
                ("f_child".into(), "Users".into()),
                ("f_root".into(), "Auth Service".into()),
            ],
        };

        // f_child belum punya active env → jatuh ke f_root.
        let resolved = store
            .resolve(&info)
            .expect("should resolve from parent folder");
        assert_eq!(resolved.scope, EnvScopeKind::Folder);
        assert_eq!(resolved.scope_label, "Auth Service");
        assert!(resolved.is_production());

        // Matikan f_root → jatuh ke Workspace.
        store.folders.get_mut("f_root").unwrap().active_env_id = None;
        let resolved = store.resolve(&info).expect("should resolve from workspace");
        assert_eq!(resolved.scope, EnvScopeKind::Workspace);
        assert_eq!(resolved.scope_label, "Shop");
        assert_eq!(resolved.env.host, "https://stg.ws.com");

        // Matikan Workspace → jatuh ke Global.
        store.workspaces.get_mut("ws1").unwrap().active_env_id = None;
        let resolved = store.resolve(&info).expect("should resolve from global");
        assert_eq!(resolved.scope, EnvScopeKind::Global);
        assert_eq!(resolved.env.host, "http://global.local");
    }

    #[test]
    fn store_persistence_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "tabular_http_env_test_{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let path = dir.join(STORE_FILENAME);

        let mut store = HttpEnvStore::default();
        let id = store.global.add_env(
            "Production",
            "https://api.myapp.com",
            Some(Environment::Production),
        );
        store.global.active_env_id = Some(id);

        store.save_to(&path).expect("save should succeed");
        let loaded = HttpEnvStore::load_from(&path);
        assert_eq!(loaded, store);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_method_detection() {
        assert!(!is_write_method(&HttpMethod::GET));
        assert!(!is_write_method(&HttpMethod::HEAD));
        assert!(!is_write_method(&HttpMethod::OPTIONS));
        assert!(is_write_method(&HttpMethod::POST));
        assert!(is_write_method(&HttpMethod::PUT));
        assert!(is_write_method(&HttpMethod::PATCH));
        assert!(is_write_method(&HttpMethod::DELETE));
    }
}
