//! http_collection.rs — Saved Request collections for Tabular HTTP client.
//!
//! Provides:
//!   - Data model: `HttpWorkspace`, `HttpFolder`, `SavedRequest`, `YaakEnvironment`
//!   - Persistence: save/load collections to/from `{app_data}/http_collections/`
//!   - Yaak importer: read Yaak's SQLite database and populate the model

use serde::{Deserialize, Serialize};

use crate::models::structs::{HttpAuthType, HttpBodyType, HttpClientState, HttpMethod};

pub use crate::flexurio_import::{
    FlexurioImportResult, build_entity_sample_body, detect_flexurio_base_url,
    detect_flexurio_config, import_flexurio_into_folder, import_from_flexurio,
    is_flexurio_routes_file,
};

// ─── Core Data Model ─────────────────────────────────────────────────────────

/// A single saved HTTP request (mirrors HttpClientState, minus runtime fields).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SavedRequest {
    pub id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub method: HttpMethod,
    /// HTTP, WebSocket, atau SSE; tidak ditulis untuk HTTP (file lama tetap).
    #[serde(
        default,
        skip_serializing_if = "crate::models::structs::RequestKind::is_http"
    )]
    pub kind: crate::models::structs::RequestKind,
    #[serde(default)]
    pub params: Vec<(String, String, bool)>,
    #[serde(default)]
    pub headers: Vec<(String, String, bool)>,
    #[serde(default)]
    pub body_type: HttpBodyType,
    #[serde(default)]
    pub body_text: String,
    #[serde(default)]
    pub form_data: Vec<(String, String, bool)>,
    /// File body "Binary" (path lokal di komputer ini).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_file: Option<std::path::PathBuf>,
    /// Bagian file multipart: (nama field, path lokal, aktif).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub form_files: Vec<(String, std::path::PathBuf, bool)>,
    /// Body GraphQL; tidak ditulis bila kosong supaya file lama tidak berubah.
    #[serde(default, skip_serializing_if = "crate::graphql::GraphqlBody::is_empty")]
    pub graphql: crate::graphql::GraphqlBody,
    #[serde(default)]
    pub auth_type: HttpAuthType,
    #[serde(default)]
    pub bearer_token: String,
    #[serde(default)]
    pub basic_user: String,
    #[serde(default)]
    pub basic_pass: String,
    #[serde(default)]
    pub api_key_name: String,
    #[serde(default)]
    pub api_key_value: String,
    #[serde(default)]
    pub api_key_in_header: bool,
    /// Konfigurasi jenis auth lain (X-Internal-Token, Digest, OAuth, AWS, NTLM).
    #[serde(default, skip_serializing_if = "is_default_auth")]
    pub auth: crate::http_auth::HttpAuthExtra,
    #[serde(default)]
    pub description: String,
    /// Tabel database yang dibaca/ditulis endpoint ini (hasil generate dari
    /// repository). Dipakai untuk menautkan endpoint ke tabel di diagram.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tables: Vec<String>,
    /// Lokasi definisi route di repository (`path/file:line`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Template path route (`/users/{id}`) bila request di-generate dari
    /// repository; `url` bisa berisi contoh nilai parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// Script deklaratif (before send, simpan dari respons, checks).
    #[serde(
        default,
        skip_serializing_if = "crate::http_script::RequestScript::is_empty"
    )]
    pub script: crate::http_script::RequestScript,
    /// Contoh respons tersimpan (dipakai mock server). Kosong untuk request
    /// lama; tidak ditulis bila kosong supaya checksum sync tidak berubah.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<SavedExample>,
}

/// Satu contoh respons dari sebuah request collection.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct SavedExample {
    /// Id unik (`unique_id("ex")`).
    pub id: String,
    /// Nama bebas, mis. "200 OK" atau "404 not found".
    pub name: String,
    pub status: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
    /// Contoh yang dipakai bila request mock tidak memilih contoh tertentu.
    #[serde(default)]
    pub is_default: bool,
    /// Waktu disimpan (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_at: Option<String>,
}

/// Header respons yang tidak boleh ikut tersimpan di contoh: cookie, kredensial,
/// dan nama yang terlihat rahasia (`X-Api-Key` dll.).
fn is_secret_response_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "set-cookie" | "cookie" | "authorization" | "proxy-authorization"
    ) {
        return true;
    }
    // `-` dinormalkan ke `_` supaya `X-Api-Key` cocok dengan pola `API_KEY`.
    crate::repo_setup::env_files::is_secret_key(&lower.replace('-', "_"))
}

/// Buat contoh dari respons yang sedang tampil; header rahasia dibuang.
pub fn example_from_response(
    name: &str,
    status: u16,
    headers: &[(String, String)],
    body: &str,
) -> SavedExample {
    SavedExample {
        id: unique_id("ex"),
        name: name.trim().to_string(),
        status,
        headers: headers
            .iter()
            .filter(|(k, _)| !is_secret_response_header(k))
            .cloned()
            .collect(),
        body: body.to_string(),
        is_default: false,
        saved_at: Some(chrono::Utc::now().to_rfc3339()),
    }
}

/// Contoh default sebuah request: yang ditandai default, selain itu yang pertama.
pub fn default_example(req: &SavedRequest) -> Option<&SavedExample> {
    req.examples
        .iter()
        .find(|e| e.is_default)
        .or_else(|| req.examples.first())
}

/// Tambahkan contoh ke request `req_id` di workspace `ws_id`. Bila
/// `make_default` (atau ini contoh pertama), contoh ini menjadi satu-satunya default.
pub(crate) fn add_example(
    workspaces: &mut [HttpWorkspace],
    ws_id: &str,
    req_id: &str,
    mut ex: SavedExample,
    make_default: bool,
) -> Result<(), String> {
    fn in_folders<'a>(folders: &'a mut [HttpFolder], id: &str) -> Option<&'a mut SavedRequest> {
        for f in folders.iter_mut() {
            if let Some(r) = f.requests.iter_mut().find(|r| r.id == id) {
                return Some(r);
            }
            if let Some(r) = in_folders(&mut f.children, id) {
                return Some(r);
            }
        }
        None
    }
    let ws = workspaces
        .iter_mut()
        .find(|w| w.id == ws_id)
        .ok_or_else(|| "Request not found".to_string())?;
    let req = match ws.requests.iter_mut().position(|r| r.id == req_id) {
        Some(i) => &mut ws.requests[i],
        None => {
            in_folders(&mut ws.folders, req_id).ok_or_else(|| "Request not found".to_string())?
        }
    };
    let make_default = make_default || req.examples.is_empty();
    if make_default {
        for e in req.examples.iter_mut() {
            e.is_default = false;
        }
    }
    ex.is_default = make_default;
    req.examples.push(ex);
    Ok(())
}

fn is_default_auth(a: &crate::http_auth::HttpAuthExtra) -> bool {
    *a == crate::http_auth::HttpAuthExtra::default()
}

/// Extracts the endpoint path from a URL (e.g. "https://api.example.com/v1/users?a=1" -> "/v1/users").
/// Strips protocol, domain/port, query string, and hash fragment.
pub fn extract_endpoint_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return "Untitled Request".to_string();
    }

    // 1. Strip query parameters and fragment
    let url_no_query = trimmed.split('?').next().unwrap_or(trimmed);
    let url_clean = url_no_query.split('#').next().unwrap_or(url_no_query);

    // 2. Check and strip scheme (http://, https://, ws://, wss://, etc.)
    let has_scheme = url_clean.contains("://");
    let after_scheme = if let Some(idx) = url_clean.find("://") {
        &url_clean[idx + 3..]
    } else {
        url_clean
    };

    // 3. Strip leading template variables if present (e.g. {{base_url}}/v1/users)
    let (after_var, stripped_var) = if after_scheme.starts_with("{{") {
        if let Some(end_var) = after_scheme.find("}}") {
            (&after_scheme[end_var + 2..], true)
        } else {
            (after_scheme, false)
        }
    } else {
        (after_scheme, false)
    };

    let target = after_var.trim();

    if target.is_empty() {
        return "/".to_string();
    }

    // If target already starts with '/', return it
    if target.starts_with('/') {
        return target.to_string();
    }

    // If scheme was present or template variable stripped, find first '/'
    if has_scheme || stripped_var {
        if let Some(slash_idx) = target.find('/') {
            return target[slash_idx..].to_string();
        } else {
            return "/".to_string();
        }
    }

    // If no scheme and no template variable:
    if let Some(slash_idx) = target.find('/') {
        let first_seg = &target[..slash_idx];
        if first_seg.contains('.') || first_seg.contains(':') || first_seg == "localhost" {
            return target[slash_idx..].to_string();
        } else {
            return format!("/{}", target);
        }
    }

    // No slash at all
    if target.contains('.') || target.contains(':') || target == "localhost" {
        "/".to_string()
    } else {
        format!("/{}", target)
    }
}

impl SavedRequest {
    /// Returns the display name for the request.
    /// If `name` is non-empty, returns `name`.
    /// Otherwise, extracts the endpoint URL path from `url`.
    pub fn display_name(&self) -> String {
        let trimmed_name = self.name.trim();
        if !trimmed_name.is_empty() {
            trimmed_name.to_string()
        } else {
            extract_endpoint_url(&self.url)
        }
    }
}

/// A sub-folder that groups requests inside a workspace.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct HttpFolder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    /// Requests directly inside this folder (not in sub-folders).
    #[serde(default)]
    pub requests: Vec<SavedRequest>,
    /// Child sub-folders (populated after full tree resolution).
    #[serde(default)]
    pub children: Vec<HttpFolder>,
    /// URL repository git berisi kode API folder ini. Menjadi kunci tautan ke
    /// group diagram dengan URL yang sama (lihat [`crate::repo_links`]).
    /// Folder project lokal disimpan personal di `diagram_repo_paths`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    /// Auth yang diwarisi request dan sub-folder yang memilih "Inherit from
    /// Parent". `None` = folder ini tidak mengatur auth (lanjut ke induknya).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ParentAuth>,
}

impl HttpFolder {
    /// URL git bersama yang tidak kosong.
    pub fn shared_repo_url(&self) -> Option<&str> {
        self.repo_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Folder project personal folder ini di komputer ini.
    pub fn local_repo_path(&self) -> Option<String> {
        crate::diagram_repo_paths::http_folder_repo_path(&self.id)
    }

    /// Folder punya URL git atau folder project.
    pub fn has_repository(&self) -> bool {
        self.shared_repo_url().is_some() || self.local_repo_path().is_some()
    }

    /// Kunci repository (URL git ternormalisasi) untuk tautan ke diagram.
    pub fn repo_key(&self) -> Option<String> {
        crate::repo_scan::repo_key_for(self.shared_repo_url(), self.local_repo_path().as_deref())
    }

    /// Semua request di folder ini dan sub-foldernya.
    pub fn all_requests(&self) -> Vec<&SavedRequest> {
        let mut out: Vec<&SavedRequest> = self.requests.iter().collect();
        for child in &self.children {
            out.extend(child.all_requests());
        }
        out
    }
}

/// Cari folder `folder_id` di pohon `folders`.
pub fn find_folder<'a>(folders: &'a [HttpFolder], folder_id: &str) -> Option<&'a HttpFolder> {
    folders.iter().find_map(|f| {
        if f.id == folder_id {
            Some(f)
        } else {
            find_folder(&f.children, folder_id)
        }
    })
}

/// Versi mutable dari [`find_folder`].
pub fn find_folder_mut<'a>(
    folders: &'a mut [HttpFolder],
    folder_id: &str,
) -> Option<&'a mut HttpFolder> {
    for f in folders.iter_mut() {
        if f.id == folder_id {
            return Some(f);
        }
        if let Some(found) = find_folder_mut(&mut f.children, folder_id) {
            return Some(found);
        }
    }
    None
}

/// Folder `folder_id` beserta workspace pemiliknya.
pub fn find_workspace_folder<'a>(
    workspaces: &'a [HttpWorkspace],
    folder_id: &str,
) -> Option<(&'a HttpWorkspace, &'a HttpFolder)> {
    workspaces
        .iter()
        .find_map(|ws| find_folder(&ws.folders, folder_id).map(|f| (ws, f)))
}

/// Rantai `(folder_id, folder_name)` dari folder `folder_id` (terdalam) sampai
/// folder tingkat atas di dalam `folders`. Kosong bila tidak ditemukan.
pub fn folder_chain(folders: &[HttpFolder], folder_id: &str) -> Vec<(String, String)> {
    fn walk(folders: &[HttpFolder], target: &str, out: &mut Vec<(String, String)>) -> bool {
        for f in folders {
            if f.id == target {
                out.push((f.id.clone(), f.name.clone()));
                return true;
            }
            if walk(&f.children, target, out) {
                out.push((f.id.clone(), f.name.clone()));
                return true;
            }
        }
        false
    }
    let mut out = Vec::new();
    walk(folders, folder_id, &mut out);
    out
}

/// Semua folder (termasuk sub-folder) di semua workspace, beserta workspace-nya.
pub fn all_folders(workspaces: &[HttpWorkspace]) -> Vec<(&HttpWorkspace, &HttpFolder)> {
    fn walk<'a>(
        ws: &'a HttpWorkspace,
        folders: &'a [HttpFolder],
        out: &mut Vec<(&'a HttpWorkspace, &'a HttpFolder)>,
    ) {
        for f in folders {
            out.push((ws, f));
            walk(ws, &f.children, out);
        }
    }
    let mut out = Vec::new();
    for ws in workspaces {
        walk(ws, &ws.folders, &mut out);
    }
    out
}

/// Cari request `request_id` di semua workspace.
pub fn find_request<'a>(
    workspaces: &'a [HttpWorkspace],
    request_id: &str,
) -> Option<&'a SavedRequest> {
    fn in_folders<'a>(folders: &'a [HttpFolder], id: &str) -> Option<&'a SavedRequest> {
        folders.iter().find_map(|f| {
            f.requests
                .iter()
                .find(|r| r.id == id)
                .or_else(|| in_folders(&f.children, id))
        })
    }
    workspaces.iter().find_map(|ws| {
        ws.requests
            .iter()
            .find(|r| r.id == request_id)
            .or_else(|| in_folders(&ws.folders, request_id))
    })
}

/// A workspace (project) containing folders and top-level requests.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct HttpWorkspace {
    pub id: String,
    pub name: String,
    /// Requests not inside any folder.
    #[serde(default)]
    pub requests: Vec<SavedRequest>,
    /// Top-level folders (may be nested).
    #[serde(default)]
    pub folders: Vec<HttpFolder>,
    /// Environment variables for this workspace.
    #[serde(default)]
    pub environments: Vec<YaakEnvironment>,
    /// Auth tingkat collection; induk terakhir untuk "Inherit from Parent".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ParentAuth>,
    /// Spec OpenAPI asal collection ini (untuk "Re-sync from OpenAPI").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openapi_source: Option<OpenApiSource>,
}

/// Asal spec OpenAPI sebuah collection hasil import.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenApiSource {
    /// Path file atau URL spec.
    pub location: String,
    /// SHA-256 (hex) teks spec saat terakhir di-import/sinkron.
    pub spec_hash: String,
    /// Waktu sinkron terakhir (detik Unix).
    pub synced_at: i64,
}

/// Konfigurasi auth milik folder atau collection, diwarisi request yang
/// memilih [`HttpAuthType::InheritParent`]. Field-nya sama dengan auth pada
/// [`SavedRequest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ParentAuth {
    #[serde(default)]
    pub auth_type: HttpAuthType,
    #[serde(default)]
    pub bearer_token: String,
    #[serde(default)]
    pub basic_user: String,
    #[serde(default)]
    pub basic_pass: String,
    #[serde(default)]
    pub api_key_name: String,
    #[serde(default)]
    pub api_key_value: String,
    #[serde(default)]
    pub api_key_in_header: bool,
    #[serde(default, skip_serializing_if = "is_default_auth")]
    pub auth: crate::http_auth::HttpAuthExtra,
}

impl ParentAuth {
    /// Auth ini menentukan hasil pewarisan (bukan "lanjut ke induk").
    fn decides(&self) -> bool {
        self.auth_type != HttpAuthType::InheritParent
    }

    /// Salin auth ini ke request.
    pub fn apply_to(&self, req: &mut SavedRequest) {
        req.auth_type = self.auth_type.clone();
        req.bearer_token = self.bearer_token.clone();
        req.basic_user = self.basic_user.clone();
        req.basic_pass = self.basic_pass.clone();
        req.api_key_name = self.api_key_name.clone();
        req.api_key_value = self.api_key_value.clone();
        req.api_key_in_header = self.api_key_in_header;
        req.auth = self.auth.clone();
    }
}

/// Auth yang diwarisi dari folder `folder_id` (atau collection bila `None`)
/// beserta nama sumbernya. Naik dari folder terdalam ke collection; induk
/// tanpa auth atau yang juga "Inherit" dilewati, induk dengan "No Auth"
/// menghentikan pencarian. `None` = tidak ada auth yang diwarisi.
pub fn resolve_parent_auth_source<'a>(
    ws: &'a HttpWorkspace,
    folder_id: Option<&str>,
) -> Option<(String, &'a ParentAuth)> {
    let decided = |name: &str, auth: &'a ParentAuth| {
        (auth.auth_type != HttpAuthType::NoAuth).then(|| (name.to_string(), auth))
    };
    if let Some(fid) = folder_id {
        let chain = folder_chain(&ws.folders, fid);
        if chain.is_empty() {
            // Folder sudah tidak ada: jangan menebak auth dari collection.
            return None;
        }
        for (id, name) in chain {
            if let Some(auth) = find_folder(&ws.folders, &id).and_then(|f| f.auth.as_ref())
                && auth.decides()
            {
                return decided(&name, auth);
            }
        }
    }
    match ws.auth.as_ref() {
        Some(auth) if auth.decides() => decided(&ws.name, auth),
        _ => None,
    }
}

/// Lokasi auth yang diwarisi (aturan sama dengan [`resolve_parent_auth_source`]):
/// `Some(Some(folder_id))` = folder, `Some(None)` = collection, `None` = tidak ada.
pub fn resolve_parent_auth_location(
    ws: &HttpWorkspace,
    folder_id: Option<&str>,
) -> Option<Option<String>> {
    let decided = |auth: &ParentAuth, at: Option<String>| {
        (auth.auth_type != HttpAuthType::NoAuth).then_some(at)
    };
    if let Some(fid) = folder_id {
        let chain = folder_chain(&ws.folders, fid);
        if chain.is_empty() {
            return None;
        }
        for (id, _) in chain {
            if let Some(auth) = find_folder(&ws.folders, &id).and_then(|f| f.auth.as_ref())
                && auth.decides()
            {
                return decided(auth, Some(id));
            }
        }
    }
    match ws.auth.as_ref() {
        Some(auth) if auth.decides() => decided(auth, None),
        _ => None,
    }
}

/// Auth milik folder `folder_id` sendiri (atau collection bila `None`), tanpa
/// menelusuri induk.
pub fn parent_auth_of<'a>(
    ws: &'a HttpWorkspace,
    folder_id: Option<&str>,
) -> Option<&'a ParentAuth> {
    match folder_id {
        Some(fid) => find_folder(&ws.folders, fid).and_then(|f| f.auth.as_ref()),
        None => ws.auth.as_ref(),
    }
}

/// Ganti auth folder `folder_id` (atau collection bila `None`). Mengembalikan
/// `false` bila workspace atau folder tidak ditemukan. Tidak menyimpan ke disk.
pub fn set_parent_auth(
    workspaces: &mut [HttpWorkspace],
    ws_id: &str,
    folder_id: Option<&str>,
    auth: Option<ParentAuth>,
) -> bool {
    let Some(ws) = workspaces.iter_mut().find(|w| w.id == ws_id) else {
        return false;
    };
    match folder_id {
        Some(fid) => match find_folder_mut(&mut ws.folders, fid) {
            Some(f) => {
                f.auth = auth;
                true
            }
            None => false,
        },
        None => {
            ws.auth = auth;
            true
        }
    }
}

/// Draft dialog "Edit Auth…" untuk folder atau collection.
#[derive(Clone, Debug)]
pub struct ParentAuthEdit {
    pub ws_id: String,
    pub folder_id: Option<String>,
    /// Nama folder/collection untuk judul dialog.
    pub name: String,
    pub draft: ParentAuth,
}

/// Seperti [`resolve_parent_auth_source`] tanpa nama sumber.
pub fn resolve_parent_auth<'a>(
    ws: &'a HttpWorkspace,
    folder_id: Option<&str>,
) -> Option<&'a ParentAuth> {
    resolve_parent_auth_source(ws, folder_id).map(|(_, auth)| auth)
}

/// Salinan `req` dengan auth induk sudah diterapkan bila request memilih
/// "Inherit from Parent"; tanpa induk ber-auth menjadi `NoAuth`.
pub fn with_inherited_auth(req: &SavedRequest, workspaces: &[HttpWorkspace]) -> SavedRequest {
    let mut out = req.clone();
    if req.auth_type != HttpAuthType::InheritParent {
        return out;
    }
    let parent = workspaces
        .iter()
        .find(|w| w.id == req.workspace_id)
        .and_then(|ws| resolve_parent_auth(ws, req.folder_id.as_deref()));
    match parent {
        Some(auth) => auth.apply_to(&mut out),
        None => out.auth_type = HttpAuthType::NoAuth,
    }
    out
}

/// An environment (set of key-value variables) from Yaak.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct YaakEnvironment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub variables: Vec<(String, String)>, // (name, value)
}

// ─── UI State ────────────────────────────────────────────────────────────────

/// UI state for the collection panel (sidebar in the HTTP client).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct CollectionPanelState {
    /// Whether the sidebar is visible.
    pub visible: bool,
    /// ID of the currently expanded workspace.
    pub active_workspace_id: Option<String>,
    /// Set of folder IDs that are expanded in the tree.
    pub expanded_folders: std::collections::HashSet<String>,
    /// Filter text for request search.
    pub search_text: String,
    /// Active environment per workspace: workspace_id → environment_id.
    pub active_env: std::collections::HashMap<String, String>,
}

// ─── Persistence ─────────────────────────────────────────────────────────────

fn collections_dir() -> std::path::PathBuf {
    crate::directory::get_app_data_dir().join("http_collections")
}

/// Persist a list of workspaces to disk.
/// Each workspace is stored as `{app_data}/http_collections/{workspace_id}.json`.
/// Mengembalikan error pertama yang terjadi (semua workspace tetap dicoba ditulis).
pub fn save_workspaces(workspaces: &[HttpWorkspace]) -> Result<(), String> {
    let dir = collections_dir();
    let mut first_error = None;
    for ws in workspaces {
        let path = dir.join(format!("{}.json", ws.id));
        // Token OAuth 2.0 (hasil sign-in/refresh) disimpan di secret store,
        // file collection hanya memuat sentinel.
        let mut ws = ws.clone();
        // Secret yang sudah ada menurut file lama: hanya itu yang perlu
        // dihapus bila tokennya kini kosong (bukan satu delete per auth).
        let had_secret = stored_oauth_secret_names(&path);
        protect_oauth_tokens(
            &mut ws,
            &|name: &str| had_secret.contains(name),
            &mut crate::secrets::store_or_keep,
        );
        let ws = &ws;
        let result = serde_json::to_string_pretty(ws)
            .map_err(|e| e.to_string())
            .and_then(|json| {
                crate::directory::write_file_atomically(&path, json.as_bytes())
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            log::error!(
                "Failed to save HTTP workspace '{}' to {}: {}",
                ws.name,
                path.display(),
                e
            );
            first_error.get_or_insert(format!("Could not save collection '{}': {}", ws.name, e));
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Nama secret token OAuth 2.0 milik collection, folder (`f:<id>`) atau
/// request (`r:<id>`).
fn oauth_secret_name(ws_id: &str, scope: &str, field: &str) -> String {
    format!("httpcol:{ws_id}:{scope}:{field}")
}

/// Field token OAuth 2.0 yang tidak boleh tertulis di file collection:
/// refresh token selalu, access token bila didapat lewat sign-in browser.
fn oauth_token_fields(a: &mut crate::http_auth::HttpAuthExtra) -> Vec<(&'static str, &mut String)> {
    let code = a.oauth2_grant == crate::http_auth::OAuth2Grant::AuthorizationCode;
    let mut out = vec![("oauth2_refresh_token", &mut a.oauth2_refresh_token)];
    if code {
        out.push(("oauth2_access_token", &mut a.oauth2_access_token));
    }
    out
}

/// Kosongkan token OAuth 2.0 milik perangkat ini (lihat [`oauth_token_fields`]),
/// mis. sebelum request dikirim ke sync.
pub(crate) fn strip_oauth_tokens(a: &mut crate::http_auth::HttpAuthExtra) {
    for (_, value) in oauth_token_fields(a) {
        value.clear();
    }
}

/// Nama secret token OAuth yang tercatat sebagai sentinel di file collection
/// `path` (versi tersimpan sebelumnya). File tidak ada/rusak = himpunan kosong.
fn stored_oauth_secret_names(path: &std::path::Path) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return out;
    };
    let Ok(mut old) = serde_json::from_str::<HttpWorkspace>(&text) else {
        return out;
    };
    let ws_id = old.id.clone();
    for_each_auth(&mut old, &mut |scope, a| {
        for (field, value) in oauth_token_fields(a) {
            if value.as_str() == crate::secrets::SECRET_SENTINEL {
                out.insert(oauth_secret_name(&ws_id, scope, field));
            }
        }
    });
    out
}

/// Kunjungi setiap auth di workspace beserta lingkup secret-nya.
fn for_each_auth(
    ws: &mut HttpWorkspace,
    f: &mut dyn FnMut(&str, &mut crate::http_auth::HttpAuthExtra),
) {
    fn requests(
        reqs: &mut [SavedRequest],
        f: &mut dyn FnMut(&str, &mut crate::http_auth::HttpAuthExtra),
    ) {
        for r in reqs {
            f(&format!("r:{}", r.id), &mut r.auth);
        }
    }
    fn folders(
        list: &mut [HttpFolder],
        f: &mut dyn FnMut(&str, &mut crate::http_auth::HttpAuthExtra),
    ) {
        for folder in list {
            if let Some(a) = folder.auth.as_mut() {
                f(&format!("f:{}", folder.id), &mut a.auth);
            }
            requests(&mut folder.requests, f);
            folders(&mut folder.children, f);
        }
    }
    if let Some(a) = ws.auth.as_mut() {
        f("-", &mut a.auth);
    }
    requests(&mut ws.requests, f);
    folders(&mut ws.folders, f);
}

/// Ganti token OAuth 2.0 dengan hasil `store(nama, nilai)` (sentinel bila
/// tersimpan di secret store). Secret store hanya disentuh bila token terisi
/// atau `had_secret(nama)` (secret lama perlu dihapus); auth tanpa token,
/// mis. semua auth non-OAuth, tidak memicu akses keychain sama sekali.
pub(crate) fn protect_oauth_tokens(
    ws: &mut HttpWorkspace,
    had_secret: &dyn Fn(&str) -> bool,
    store: &mut dyn FnMut(&str, &str) -> String,
) {
    let ws_id = ws.id.clone();
    for_each_auth(ws, &mut |scope, a| {
        for (field, value) in oauth_token_fields(a) {
            let name = oauth_secret_name(&ws_id, scope, field);
            if !value.is_empty() || had_secret(&name) {
                *value = store(&name, value);
            }
        }
    });
}

/// Token terbaru untuk auth yang memegang refresh token `refresh`, mengikuti
/// rantai rotasi `(refresh token lama, token baru)`. `None` bila tidak ada.
pub(crate) fn latest_oauth_rotation<'a>(
    rotations: &'a [(String, crate::http_auth::OAuthUpdate)],
    refresh: &str,
) -> Option<&'a crate::http_auth::OAuthUpdate> {
    let mut key = refresh.trim();
    let mut found = None;
    // Paling banyak sepanjang daftar: rantai melingkar tidak membuat macet.
    for _ in 0..rotations.len() {
        if key.is_empty() {
            break;
        }
        let Some((_, u)) = rotations.iter().rev().find(|(old, _)| old.trim() == key) else {
            break;
        };
        found = Some(u);
        if u.refresh_token.trim() == key {
            break;
        }
        key = u.refresh_token.trim();
    }
    found
}

/// Tulis token hasil rotasi ke setiap auth (request, folder, collection)
/// yang masih memegang refresh token lama. Mengembalikan indeks workspace
/// yang berubah.
pub fn rotate_oauth_tokens(
    workspaces: &mut [HttpWorkspace],
    rotations: &[(String, crate::http_auth::OAuthUpdate)],
) -> Vec<usize> {
    let mut changed = Vec::new();
    if rotations.is_empty() {
        return changed;
    }
    for (i, ws) in workspaces.iter_mut().enumerate() {
        let mut hit = false;
        for_each_auth(ws, &mut |_, a| {
            if let Some(u) = latest_oauth_rotation(rotations, &a.oauth2_refresh_token) {
                a.oauth2_access_token = u.access_token.clone();
                a.oauth2_refresh_token = u.refresh_token.clone();
                a.oauth2_expires_at = u.expires_at;
                hit = true;
            }
        });
        if hit {
            changed.push(i);
        }
    }
    changed
}

/// Simpan token hasil rotasi ke file collection sumber auth-nya (headless:
/// CLI, MCP, runner). Hanya workspace yang berubah yang ditulis ulang.
pub fn persist_oauth_rotations(
    rotations: &[(String, crate::http_auth::OAuthUpdate)],
) -> Result<(), String> {
    if rotations.is_empty() {
        return Ok(());
    }
    let mut workspaces = load_workspaces();
    let changed = rotate_oauth_tokens(&mut workspaces, rotations);
    if changed.is_empty() {
        return Ok(());
    }
    let list: Vec<HttpWorkspace> = changed.iter().map(|&i| workspaces[i].clone()).collect();
    save_workspaces(&list)
}

/// Kebalikan [`protect_oauth_tokens`]: sentinel diganti nilai asli.
pub(crate) fn restore_oauth_tokens(ws: &mut HttpWorkspace, resolve: &dyn Fn(&str, &str) -> String) {
    let ws_id = ws.id.clone();
    for_each_auth(ws, &mut |scope, a| {
        for (field, value) in oauth_token_fields(a) {
            if !value.is_empty() {
                *value = resolve(&oauth_secret_name(&ws_id, scope, field), value);
            }
        }
    });
}

/// Load all persisted workspaces from disk.
pub fn load_workspaces() -> Vec<HttpWorkspace> {
    let dir = collections_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let contents = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                log::warn!(
                    "Skipping unreadable HTTP workspace {}: {}",
                    path.display(),
                    e
                );
                continue;
            }
        };
        match serde_json::from_str::<HttpWorkspace>(&contents) {
            Ok(mut ws) => {
                restore_oauth_tokens(&mut ws, &crate::secrets::resolve_readonly);
                result.push(ws)
            }
            Err(e) => {
                // File tidak dihapus agar bisa dipulihkan manual.
                log::warn!("Skipping corrupt HTTP workspace {}: {}", path.display(), e);
            }
        }
    }
    // Sort alphabetically by name for stable ordering.
    result.sort_by(|a, b| a.name.cmp(&b.name));
    result
}

/// Delete a workspace JSON file from disk.
pub fn delete_workspace(workspace_id: &str) {
    let path = collections_dir().join(format!("{}.json", workspace_id));
    let _ = std::fs::remove_file(path);
}

static ID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn unique_id(prefix: &str) -> String {
    let count = ID_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!(
        "{}_{}_{}",
        prefix,
        chrono::Utc::now().timestamp_millis(),
        count
    )
}

/// Create a new workspace/collection, persist it, and return the new workspace.
pub fn create_workspace(workspaces: &mut Vec<HttpWorkspace>, ws_name: &str) -> HttpWorkspace {
    let ws_id = unique_id("ws");
    let new_ws = HttpWorkspace {
        openapi_source: None,
        auth: None,
        id: ws_id,
        name: ws_name.trim().to_string(),
        requests: Vec::new(),
        folders: Vec::new(),
        environments: Vec::new(),
    };
    workspaces.push(new_ws.clone());
    // Error sudah dicatat ke log di dalam save_workspaces.
    let _ = save_workspaces(workspaces);
    new_ws
}

/// Add a new folder or subfolder inside a workspace.
pub fn create_folder_in_workspace(
    workspaces: &mut [HttpWorkspace],
    ws_id: &str,
    parent_folder_id: Option<&str>,
    folder_name: &str,
) -> Option<HttpFolder> {
    let new_id = unique_id("fld");
    let new_folder = HttpFolder {
        auth: None,
        id: new_id,
        name: folder_name.trim().to_string(),
        parent_folder_id: parent_folder_id.map(|s| s.to_string()),
        requests: Vec::new(),
        children: Vec::new(),
        repo_url: None,
    };

    let ws = workspaces.iter_mut().find(|w| w.id == ws_id)?;

    if let Some(p_id) = parent_folder_id {
        fn insert_into_folder(
            folders: &mut [HttpFolder],
            target_id: &str,
            folder_to_insert: HttpFolder,
        ) -> bool {
            for f in folders.iter_mut() {
                if f.id == target_id {
                    f.children.push(folder_to_insert);
                    return true;
                }
                if insert_into_folder(&mut f.children, target_id, folder_to_insert.clone()) {
                    return true;
                }
            }
            false
        }
        if !insert_into_folder(&mut ws.folders, p_id, new_folder.clone()) {
            return None;
        }
    } else {
        ws.folders.push(new_folder.clone());
    }

    // Error sudah dicatat ke log di dalam save_workspaces.

    let _ = save_workspaces(workspaces);
    Some(new_folder)
}

/// Rename an existing workspace.
pub fn rename_workspace_in_workspaces(
    workspaces: &mut [HttpWorkspace],
    ws_id: &str,
    new_name: &str,
) -> bool {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(ws) = workspaces.iter_mut().find(|w| w.id == ws_id) {
        ws.name = trimmed.to_string();
        // Error sudah dicatat ke log di dalam save_workspaces.
        let _ = save_workspaces(workspaces);
        true
    } else {
        false
    }
}

/// Rename an existing folder inside a workspace.
pub fn rename_folder_in_workspaces(
    workspaces: &mut [HttpWorkspace],
    ws_id: &str,
    folder_id: &str,
    new_name: &str,
) -> bool {
    let Some(ws) = workspaces.iter_mut().find(|w| w.id == ws_id) else {
        return false;
    };

    fn rename_in_tree(folders: &mut [HttpFolder], folder_id: &str, new_name: &str) -> bool {
        for f in folders.iter_mut() {
            if f.id == folder_id {
                f.name = new_name.trim().to_string();
                return true;
            }
            if rename_in_tree(&mut f.children, folder_id, new_name) {
                return true;
            }
        }
        false
    }

    if rename_in_tree(&mut ws.folders, folder_id, new_name) {
        // Error sudah dicatat ke log di dalam save_workspaces.
        let _ = save_workspaces(workspaces);
        true
    } else {
        false
    }
}

/// Move a saved request to a new parent folder or workspace root.
pub fn move_request(
    workspaces: &mut [HttpWorkspace],
    req_id: &str,
    target_ws_id: &str,
    target_folder_id: Option<&str>,
) -> bool {
    let mut found_req = None;

    fn extract_from_folders(folders: &mut [HttpFolder], req_id: &str) -> Option<SavedRequest> {
        for f in folders.iter_mut() {
            if let Some(pos) = f.requests.iter().position(|r| r.id == req_id) {
                return Some(f.requests.remove(pos));
            }
            if let Some(r) = extract_from_folders(&mut f.children, req_id) {
                return Some(r);
            }
        }
        None
    }

    for ws in workspaces.iter_mut() {
        if let Some(pos) = ws.requests.iter().position(|r| r.id == req_id) {
            found_req = Some(ws.requests.remove(pos));
            break;
        }
        if let Some(r) = extract_from_folders(&mut ws.folders, req_id) {
            found_req = Some(r);
            break;
        }
    }

    let Some(mut req) = found_req else {
        return false;
    };

    req.workspace_id = target_ws_id.to_string();
    req.folder_id = target_folder_id.map(|s| s.to_string());

    let Some(target_ws) = workspaces.iter_mut().find(|w| w.id == target_ws_id) else {
        return false;
    };

    if let Some(tf_id) = target_folder_id {
        fn insert_into_folder(
            folders: &mut [HttpFolder],
            target_id: &str,
            req: SavedRequest,
        ) -> bool {
            for f in folders.iter_mut() {
                if f.id == target_id {
                    f.requests.push(req);
                    return true;
                }
                if insert_into_folder(&mut f.children, target_id, req.clone()) {
                    return true;
                }
            }
            false
        }
        if !insert_into_folder(&mut target_ws.folders, tf_id, req) {
            return false;
        }
    } else {
        target_ws.requests.push(req);
    }

    // Error sudah dicatat ke log di dalam save_workspaces.

    let _ = save_workspaces(workspaces);
    true
}

/// Move an HTTP folder to another folder (as a subfolder) or to the workspace root.
/// Returns false if target parent folder is invalid (e.g. self or a descendant of folder_id).
pub fn move_folder(
    workspaces: &mut [HttpWorkspace],
    folder_id: &str,
    target_ws_id: &str,
    target_parent_folder_id: Option<&str>,
) -> bool {
    // Prevent moving into itself
    if target_parent_folder_id == Some(folder_id) {
        return false;
    }

    // Check if target_parent_folder_id is a descendant of folder_id
    fn is_descendant(folders: &[HttpFolder], root_id: &str, target_id: &str) -> bool {
        for f in folders {
            if f.id == root_id {
                return contains_folder(&f.children, target_id);
            }
            if is_descendant(&f.children, root_id, target_id) {
                return true;
            }
        }
        false
    }

    fn contains_folder(folders: &[HttpFolder], target_id: &str) -> bool {
        for f in folders {
            if f.id == target_id || contains_folder(&f.children, target_id) {
                return true;
            }
        }
        false
    }

    if let Some(t_parent_id) = target_parent_folder_id {
        for ws in workspaces.iter() {
            if is_descendant(&ws.folders, folder_id, t_parent_id) {
                return false;
            }
        }
    }

    // Extract folder from its current location
    let mut found_folder = None;

    fn extract_folder(folders: &mut Vec<HttpFolder>, folder_id: &str) -> Option<HttpFolder> {
        if let Some(pos) = folders.iter().position(|f| f.id == folder_id) {
            return Some(folders.remove(pos));
        }
        for f in folders.iter_mut() {
            if let Some(extracted) = extract_folder(&mut f.children, folder_id) {
                return Some(extracted);
            }
        }
        None
    }

    for ws in workspaces.iter_mut() {
        if let Some(extracted) = extract_folder(&mut ws.folders, folder_id) {
            found_folder = Some(extracted);
            break;
        }
    }

    let Some(mut folder) = found_folder else {
        return false;
    };

    folder.parent_folder_id = target_parent_folder_id.map(|s| s.to_string());

    fn update_ws_id_recursive(folder: &mut HttpFolder, new_ws_id: &str) {
        for req in &mut folder.requests {
            req.workspace_id = new_ws_id.to_string();
        }
        for child in &mut folder.children {
            update_ws_id_recursive(child, new_ws_id);
        }
    }
    update_ws_id_recursive(&mut folder, target_ws_id);

    let Some(target_ws) = workspaces.iter_mut().find(|w| w.id == target_ws_id) else {
        return false;
    };

    if let Some(tf_id) = target_parent_folder_id {
        fn insert_folder_into_parent(
            folders: &mut [HttpFolder],
            target_id: &str,
            folder: HttpFolder,
        ) -> bool {
            for f in folders.iter_mut() {
                if f.id == target_id {
                    f.children.push(folder);
                    return true;
                }
                if insert_folder_into_parent(&mut f.children, target_id, folder.clone()) {
                    return true;
                }
            }
            false
        }
        if !insert_folder_into_parent(&mut target_ws.folders, tf_id, folder) {
            return false;
        }
    } else {
        target_ws.folders.push(folder);
    }

    // Error sudah dicatat ke log di dalam save_workspaces.

    let _ = save_workspaces(workspaces);
    true
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Load a `SavedRequest` into an `HttpClientState`, preserving runtime fields.
pub fn apply_saved_request(saved: &SavedRequest, state: &mut HttpClientState) {
    state.url = saved.url.clone();
    state.method = saved.method.clone();
    state.kind = saved.kind;
    // Request lain dibuka di tab ini: koneksi stream lama ditutup (drop).
    state.stream = Default::default();
    state.params = saved.params.clone();
    state.headers = saved.headers.clone();
    state.body_type = saved.body_type.clone();
    state.body_text = saved.body_text.clone();
    state.form_data = saved.form_data.clone();
    state.body_file = saved.body_file.clone();
    state.form_files = saved.form_files.clone();
    // Request GraphQL lama menyimpan body di `body_text`; `body_text` dibiarkan
    // supaya versi lama tetap bisa membacanya.
    state.graphql = if saved.body_type == HttpBodyType::GraphQL {
        crate::graphql::GraphqlBody::effective(&saved.graphql, &saved.body_text)
    } else {
        saved.graphql.clone()
    };
    state.inherit_scope = (!saved.workspace_id.trim().is_empty())
        .then(|| (saved.workspace_id.clone(), saved.folder_id.clone()));
    state.live_parent_auth = None;
    state.auth_type = saved.auth_type.clone();
    state.bearer_token = saved.bearer_token.clone();
    state.basic_user = saved.basic_user.clone();
    state.basic_pass = saved.basic_pass.clone();
    state.api_key_name = saved.api_key_name.clone();
    state.api_key_value = saved.api_key_value.clone();
    state.api_key_in_header = saved.api_key_in_header;
    state.auth = saved.auth.clone();
    state.script = saved.script.clone();

    // Track original saved request metadata for direct updates
    state.saved_request_id = Some(saved.id.clone());
    state.saved_workspace_id = Some(saved.workspace_id.clone());
    state.saved_folder_id = saved.folder_id.clone();
    state.save_dialog_name = saved.name.clone();

    // Clear previous response
    state.response_status = None;
    state.response_status_text.clear();
    state.response_body.clear();
    state.response_headers.clear();
    state.response_time_ms = None;
    state.response_size_bytes = None;
    state.response_error = None;
    state.is_loading = false;
    state.response_receiver = None;
    // Riwayat milik request ini dimuat ulang dari disk pada frame berikutnya.
    state.history = None;
    state.history_pending = None;
    state.history_loading = false;
    state.viewing_history = None;
    state.history_checked.clear();
    state.response_json = None;
    state.preview = Default::default();
}

/// Snapshot the current `HttpClientState` into a new `SavedRequest`.
pub fn snapshot_from_state(state: &HttpClientState, name: &str) -> SavedRequest {
    let mut req = SavedRequest {
        id: format!("sr_{}", chrono::Utc::now().timestamp_millis()),
        workspace_id: "local".to_string(),
        name: name.to_string(),
        ..Default::default()
    };
    update_request_from_state(&mut req, state);
    req
}

/// Salin isi request dari tab ke `req` (URL, method, baris, body, file, auth).
/// Identitas dan metadata `req` (id, workspace, folder, nama, deskripsi,
/// tabel, sumber, route) tidak diubah. Satu-satunya tempat pemetaan ini,
/// supaya field baru tidak terlewat di salah satu jalur simpan.
pub fn update_request_from_state(req: &mut SavedRequest, state: &HttpClientState) {
    req.url = state.url.clone();
    req.method = state.method.clone();
    req.kind = state.kind;
    req.params = state.params.clone();
    req.headers = state.headers.clone();
    req.body_type = state.body_type.clone();
    req.body_text = state.body_text.clone();
    req.form_data = state.form_data.clone();
    req.body_file = state.body_file.clone();
    req.form_files = state.form_files.clone();
    req.graphql = state.graphql.clone();
    req.auth_type = state.auth_type.clone();
    req.bearer_token = state.bearer_token.clone();
    req.basic_user = state.basic_user.clone();
    req.basic_pass = state.basic_pass.clone();
    req.api_key_name = state.api_key_name.clone();
    req.api_key_value = state.api_key_value.clone();
    req.api_key_in_header = state.api_key_in_header;
    req.auth = state.auth.clone();
    req.script = state.script.clone();
}

// ─── Yaak Import ─────────────────────────────────────────────────────────────

/// Result returned from a Yaak import attempt.
pub struct YaakImportResult {
    pub workspaces: Vec<HttpWorkspace>,
    pub total_requests: usize,
    pub warnings: Vec<String>,
}

/// Import all workspaces and requests from a Yaak SQLite database file.
///
/// Uses a blocking SQLite connection (via `rusqlite`-style raw reads through
/// `libsqlite3-sys`). Wraps `sqlite_import_inner` which does the actual work.
pub fn import_from_yaak(db_path: &std::path::Path) -> Result<YaakImportResult, String> {
    // Dibuka read-only agar tidak bentrok dengan Yaak yang sedang berjalan.
    import_yaak_sqlite(db_path)
}

// ─── SQLite helpers (no async needed; runs on calling thread) ─────────────────

/// Pembaca SQLite read-only untuk database Yaak, lewat sqlx yang sudah dipakai
/// seluruh aplikasi. Menggantikan pembungkus FFI `libsqlite3-sys` mentah
/// (13 blok `unsafe`, `Stmt` tanpa ikatan lifetime ke koneksinya, dan handle
/// yang tidak ditutup saat open gagal).
mod sqlite_raw {
    use sqlx::{Row, TypeInfo, ValueRef};
    use std::os::raw::c_int;
    use std::path::Path;

    pub struct Conn(sqlx::SqlitePool);

    /// Satu baris hasil, semua kolom sudah diubah ke teks seperti
    /// `sqlite3_column_text` (angka menjadi teks, NULL menjadi kosong).
    pub struct Stmt(Vec<Option<String>>);

    impl Conn {
        pub fn open_readonly(path: &Path) -> Result<Self, String> {
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(path)
                .read_only(true)
                .create_if_missing(false);
            let pool = crate::runtime::block_on(
                sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(1)
                    .connect_with(options),
            )
            .ok_or("the background runtime is not available")?
            .map_err(|e| format!("Cannot open Yaak DB: {e}"))?;
            Ok(Conn(pool))
        }

        /// Jalankan query dan panggil `row_fn` untuk setiap baris beserta
        /// jumlah kolomnya.
        pub fn query<F>(&self, sql: &str, mut row_fn: F) -> Result<(), String>
        where
            F: FnMut(&Stmt, c_int),
        {
            let rows = crate::runtime::block_on(
                sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).fetch_all(&self.0),
            )
            .ok_or("the background runtime is not available")?
            .map_err(|e| format!("query failed: {e}"))?;
            for row in rows {
                let values: Vec<Option<String>> = (0..row.columns().len())
                    .map(|i| cell_text(&row, i))
                    .collect();
                let ncols = values.len() as c_int;
                row_fn(&Stmt(values), ncols);
            }
            Ok(())
        }
    }

    fn cell_text(row: &sqlx::sqlite::SqliteRow, idx: usize) -> Option<String> {
        let raw = row.try_get_raw(idx).ok()?;
        if raw.is_null() {
            return None;
        }
        match raw.type_info().name() {
            "INTEGER" => row.try_get::<i64, _>(idx).ok().map(|v| v.to_string()),
            "REAL" => row.try_get::<f64, _>(idx).ok().map(|v| v.to_string()),
            "BLOB" => row
                .try_get::<Vec<u8>, _>(idx)
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned()),
            _ => row.try_get::<String, _>(idx).ok(),
        }
    }

    impl Stmt {
        pub fn col_text(&self, idx: c_int) -> String {
            self.col_text_opt(idx).unwrap_or_default()
        }

        pub fn col_text_opt(&self, idx: c_int) -> Option<String> {
            usize::try_from(idx)
                .ok()
                .and_then(|i| self.0.get(i).cloned().flatten())
                .filter(|t| !t.is_empty())
        }
    }

    impl Drop for Conn {
        fn drop(&mut self) {
            // Tutup pool di latar; drop tidak boleh memblokir.
            let pool = self.0.clone();
            crate::runtime::spawn(async move { pool.close().await });
        }
    }
}

// ─── Yaak-specific parsing ───────────────────────────────────────────────────

fn import_yaak_sqlite(db_path: &std::path::Path) -> Result<YaakImportResult, String> {
    use sqlite_raw::Conn;
    use std::collections::HashMap;

    let conn = Conn::open_readonly(db_path)?;
    let mut warnings: Vec<String> = Vec::new();

    // ── 1. Workspaces ───────────────────────────────────────────────────────
    let mut workspaces: Vec<HttpWorkspace> = Vec::new();
    conn.query(
        "SELECT id, name FROM workspaces WHERE deleted_at IS NULL ORDER BY name",
        |row, _| {
            workspaces.push(HttpWorkspace {
                openapi_source: None,
                auth: None,
                id: row.col_text(0),
                name: row.col_text(1),
                requests: Vec::new(),
                folders: Vec::new(),
                environments: Vec::new(),
            });
        },
    )?;

    // ── 2. Environments ──────────────────────────────────────────────────────
    let mut env_map: HashMap<String, Vec<YaakEnvironment>> = HashMap::new();
    conn.query(
        "SELECT id, workspace_id, name, variables FROM environments WHERE deleted_at IS NULL",
        |row, _| {
            let ws_id = row.col_text(1);
            let vars_json = row.col_text(3);
            let variables = parse_yaak_kv_json(&vars_json)
                .into_iter()
                .map(|(k, v, _)| (k, v))
                .collect();
            env_map.entry(ws_id).or_default().push(YaakEnvironment {
                id: row.col_text(0),
                name: row.col_text(2),
                variables,
            });
        },
    )?;

    // ── 3. Folders ───────────────────────────────────────────────────────────
    // folder_id = parent folder id (nullable), workspace_id = workspace
    let mut flat_folders: HashMap<String, HttpFolder> = HashMap::new();
    // (folder_id → workspace_id) for tree building
    let mut folder_ws: HashMap<String, String> = HashMap::new();
    // (folder_id → parent_folder_id)
    let mut folder_parent: HashMap<String, Option<String>> = HashMap::new();

    conn.query(
        "SELECT id, workspace_id, folder_id, name FROM folders \
         WHERE deleted_at IS NULL ORDER BY sort_priority ASC",
        |row, _| {
            let id = row.col_text(0);
            let ws_id = row.col_text(1);
            let parent_folder_id = row.col_text_opt(2);
            let name = row.col_text(3);
            folder_ws.insert(id.clone(), ws_id);
            folder_parent.insert(id.clone(), parent_folder_id.clone());
            flat_folders.insert(
                id.clone(),
                HttpFolder {
                    auth: None,
                    id,
                    name,
                    parent_folder_id,
                    requests: Vec::new(),
                    children: Vec::new(),
                    repo_url: None,
                },
            );
        },
    )?;

    // ── 4. HTTP Requests ─────────────────────────────────────────────────────
    let mut total_requests = 0usize;
    // (workspace_id → (folder_id_opt → Vec<SavedRequest>))
    let mut req_map: HashMap<String, Vec<SavedRequest>> = HashMap::new(); // workspace_id → all requests

    conn.query(
        "SELECT id, workspace_id, name, url, method, body_type, body, \
                headers, url_parameters, authentication_type, authentication, \
                folder_id, description \
         FROM http_requests \
         WHERE deleted_at IS NULL \
         ORDER BY sort_priority ASC",
        |row, _| {
            let req = parse_yaak_request(row, &mut warnings);
            req_map
                .entry(req.workspace_id.clone())
                .or_default()
                .push(req);
            total_requests += 1;
        },
    )?;

    // ── 5. Assemble tree ─────────────────────────────────────────────────────
    for ws in &mut workspaces {
        // Attach environments
        if let Some(envs) = env_map.remove(&ws.id) {
            ws.environments = envs;
        }

        // Split requests: folder vs top-level
        let ws_requests = req_map.remove(&ws.id).unwrap_or_default();
        for req in ws_requests {
            if let Some(ref fid) = req.folder_id {
                if let Some(folder) = flat_folders.get_mut(fid) {
                    folder.requests.push(req);
                } else {
                    // Folder not found — promote to top-level
                    warnings.push(format!(
                        "Request '{}' references unknown folder '{}'; promoted to top-level",
                        req.name, fid
                    ));
                    ws.requests.push(req);
                }
            } else {
                ws.requests.push(req);
            }
        }

        // Build folder tree: collect root folders for this workspace
        let root_folder_ids: Vec<String> = folder_parent
            .iter()
            .filter(|(fid, parent)| {
                folder_ws.get(*fid).map(|w| w == &ws.id).unwrap_or(false) && parent.is_none()
            })
            .map(|(fid, _)| fid.clone())
            .collect();

        for root_id in &root_folder_ids {
            if let Some(folder) = flat_folders.remove(root_id) {
                let built = build_folder_tree(folder, &mut flat_folders, &folder_parent, &ws.id);
                ws.folders.push(built);
            }
        }
    }

    Ok(YaakImportResult {
        workspaces,
        total_requests,
        warnings,
    })
}

/// Recursively build a folder tree by draining `flat_folders`.
fn build_folder_tree(
    mut folder: HttpFolder,
    flat_folders: &mut std::collections::HashMap<String, HttpFolder>,
    folder_parent: &std::collections::HashMap<String, Option<String>>,
    _workspace_id: &str,
) -> HttpFolder {
    // Find child folders
    let child_ids: Vec<String> = folder_parent
        .iter()
        .filter(|(_, p)| p.as_deref() == Some(&folder.id))
        .map(|(id, _)| id.clone())
        .filter(|id| flat_folders.contains_key(id.as_str()))
        .collect();

    for child_id in child_ids {
        if let Some(child) = flat_folders.remove(&child_id) {
            let built = build_folder_tree(child, flat_folders, folder_parent, _workspace_id);
            folder.children.push(built);
        }
    }
    folder
}

/// Parse one row from `http_requests` into a `SavedRequest`.
fn parse_yaak_request(row: &sqlite_raw::Stmt, _warnings: &mut Vec<String>) -> SavedRequest {
    let id = row.col_text(0);
    let workspace_id = row.col_text(1);
    let name = row.col_text(2);
    let url = row.col_text(3);
    let method_str = row.col_text(4);
    let body_type_str = row.col_text(5);
    let body_json = row.col_text(6);
    let headers_json = row.col_text(7);
    let params_json = row.col_text(8);
    let auth_type_str = row.col_text(9);
    let auth_json = row.col_text(10);
    let folder_id = row.col_text_opt(11);
    let description = row.col_text(12);

    let method = parse_method(&method_str);
    let (body_type, body_text, form_data) = parse_body(&body_type_str, &body_json);
    let params = parse_yaak_kv_json(&params_json);
    let headers = parse_yaak_kv_json(&headers_json);
    let (
        auth_type,
        bearer_token,
        basic_user,
        basic_pass,
        api_key_name,
        api_key_value,
        api_key_in_header,
    ) = parse_auth(&auth_type_str, &auth_json);

    SavedRequest {
        body_file: None,
        form_files: Vec::new(),
        graphql: Default::default(),
        kind: Default::default(),
        id,
        workspace_id,
        folder_id,
        name,
        url,
        method,
        params,
        headers,
        body_type,
        body_text,
        form_data,
        auth_type,
        bearer_token,
        basic_user,
        basic_pass,
        api_key_name,
        api_key_value,
        api_key_in_header,
        auth: Default::default(),
        description,
        tables: Vec::new(),
        source: None,
        route: None,
        script: Default::default(),
        examples: Vec::new(),
    }
}

// ─── Field parsers ───────────────────────────────────────────────────────────

fn parse_method(s: &str) -> HttpMethod {
    match s.to_ascii_uppercase().as_str() {
        "POST" => HttpMethod::POST,
        "PUT" => HttpMethod::PUT,
        "DELETE" => HttpMethod::DELETE,
        "PATCH" => HttpMethod::PATCH,
        "HEAD" => HttpMethod::HEAD,
        "OPTIONS" => HttpMethod::OPTIONS,
        _ => HttpMethod::GET,
    }
}

/// Parse Yaak `body_type` + `body` JSON into (HttpBodyType, body_text, form_data).
fn parse_body(
    body_type_str: &str,
    body_json: &str,
) -> (HttpBodyType, String, Vec<(String, String, bool)>) {
    let body_type = match body_type_str {
        "application/json" => HttpBodyType::Json,
        "application/xml" | "text/xml" => HttpBodyType::Xml,
        "application/graphql" | "graphql" => HttpBodyType::GraphQL,
        "text/plain" => HttpBodyType::OtherText,
        "application/x-www-form-urlencoded" | "url_encoded" => HttpBodyType::UrlEncoded,
        "multipart/form-data" => HttpBodyType::MultiPart,
        "binary" => HttpBodyType::BinaryFile,
        "" => HttpBodyType::NoBody,
        _ => HttpBodyType::NoBody,
    };

    match body_type {
        HttpBodyType::Json
        | HttpBodyType::Xml
        | HttpBodyType::GraphQL
        | HttpBodyType::OtherText => {
            // Yaak stores text body as: {"text": "..."} or raw string
            let text = extract_json_text_field(body_json);
            (body_type, text, default_form_data())
        }
        HttpBodyType::UrlEncoded | HttpBodyType::MultiPart => {
            // Yaak stores form as: {"form": [{name, value, enabled, id}]}
            let form = parse_yaak_form_json(body_json);
            (body_type, String::new(), form)
        }
        _ => (body_type, String::new(), default_form_data()),
    }
}

fn default_form_data() -> Vec<(String, String, bool)> {
    vec![("".to_string(), "".to_string(), true)]
}

/// Extract `text` field from Yaak body JSON: `{"text": "..."}` or raw string.
fn extract_json_text_field(json: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(json) {
        if let Some(s) = val.get("text").and_then(|v| v.as_str()) {
            return s.to_string();
        }
        // If it's not an object with "text", try to return the raw string
        if let Some(s) = val.as_str() {
            return s.to_string();
        }
    }
    String::new()
}

/// Parse Yaak form body: `{"form": [{name, value, enabled, id}]}`.
fn parse_yaak_form_json(json: &str) -> Vec<(String, String, bool)> {
    let val: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let arr = val
        .get("form")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut result: Vec<(String, String, bool)> = arr
        .iter()
        .map(|item| {
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let value = item
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let enabled = item
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            (name, value, enabled)
        })
        .collect();

    // Always keep one trailing empty row
    result.push(("".to_string(), "".to_string(), true));
    result
}

/// Parse Yaak KV JSON arrays: `[{name, value, enabled, id}]`.
/// Used for both headers and url_parameters.
fn parse_yaak_kv_json(json: &str) -> Vec<(String, String, bool)> {
    let arr: Vec<serde_json::Value> = serde_json::from_str(json).unwrap_or_default();
    let mut result: Vec<(String, String, bool)> = arr
        .iter()
        .map(|item| {
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let value = item
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let enabled = item
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            (name, value, enabled)
        })
        .collect();

    // Always keep at least one blank row
    result.push(("".to_string(), "".to_string(), true));
    result
}

/// Parse Yaak authentication fields.
fn parse_auth(
    auth_type_str: &str,
    auth_json: &str,
) -> (HttpAuthType, String, String, String, String, String, bool) {
    let val: serde_json::Value = serde_json::from_str(auth_json).unwrap_or_default();

    let auth_type = match auth_type_str {
        "bearer" => HttpAuthType::BearerToken,
        "basic" => HttpAuthType::BasicAuth,
        "apiKey" | "api_key" => HttpAuthType::ApiKey,
        _ => HttpAuthType::NoAuth,
    };

    let bearer_token = val
        .get("token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let basic_user = val
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let basic_pass = val
        .get("password")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let api_key_name = val
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let api_key_value = val
        .get("value")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let api_key_in_header = val
        .get("addTo")
        .and_then(|v| v.as_str())
        .map(|s| s != "query_params")
        .unwrap_or(true);

    (
        auth_type,
        bearer_token,
        basic_user,
        basic_pass,
        api_key_name,
        api_key_value,
        api_key_in_header,
    )
}

// ─── Postman Import ──────────────────────────────────────────────────────────

/// Result returned from a Postman import attempt.
#[derive(Debug, Clone)]
pub struct PostmanImportResult {
    pub workspaces: Vec<HttpWorkspace>,
    pub total_requests: usize,
    pub warnings: Vec<String>,
}

/// Import workspaces/collections and requests from a Postman JSON file (Collection or Environment).
pub fn import_from_postman(file_path: &std::path::Path) -> Result<PostmanImportResult, String> {
    let json_str = std::fs::read_to_string(file_path)
        .map_err(|e| format!("Failed to read Postman file: {}", e))?;
    import_postman_json(&json_str)
}

/// Parse Postman Collection v2.0/v2.1 or Postman Environment JSON string.
pub fn import_postman_json(json_str: &str) -> Result<PostmanImportResult, String> {
    let val: serde_json::Value =
        serde_json::from_str(json_str).map_err(|e| format!("Invalid JSON format: {}", e))?;

    let mut warnings = Vec::new();

    // Check if it's a Postman Collection (has `info` or `item` or `_postman_id`)
    if val.get("info").is_some() || val.get("item").is_some() {
        return parse_postman_collection(&val, &mut warnings);
    }

    // Check if it's a Postman Environment (has `name` and `values` array)
    if val.get("values").and_then(|v| v.as_array()).is_some() {
        return parse_postman_environment(&val, &mut warnings);
    }

    Err("JSON structure is not recognized as a Postman Collection or Environment".to_string())
}

fn parse_postman_collection(
    val: &serde_json::Value,
    warnings: &mut Vec<String>,
) -> Result<PostmanImportResult, String> {
    let info = val.get("info");
    let name = info
        .and_then(|i| i.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("Imported Postman Collection")
        .to_string();

    let ws_id = format!("pm_ws_{}", chrono::Utc::now().timestamp_millis());

    // Parse collection variables if present
    let mut environments = Vec::new();
    if let Some(vars) = val.get("variable").and_then(|v| v.as_array()) {
        let mut key_values = Vec::new();
        for v in vars {
            let k = v.get("key").and_then(|x| x.as_str()).unwrap_or("");
            let val_str = v.get("value").and_then(|x| x.as_str()).unwrap_or("");
            if !k.is_empty() {
                key_values.push((k.to_string(), val_str.to_string()));
            }
        }
        if !key_values.is_empty() {
            environments.push(YaakEnvironment {
                id: format!("pm_env_{}", chrono::Utc::now().timestamp_millis()),
                name: format!("{} Variables", name),
                variables: key_values,
            });
        }
    }

    let items = val
        .get("item")
        .and_then(|i| i.as_array())
        .cloned()
        .unwrap_or_default();

    let mut requests = Vec::new();
    let mut folders = Vec::new();
    let mut total_requests = 0usize;

    for item in items {
        parse_postman_item(
            &item,
            &ws_id,
            None,
            &mut requests,
            &mut folders,
            &mut total_requests,
            warnings,
        );
    }

    let workspace = HttpWorkspace {
        openapi_source: None,
        auth: parse_postman_parent_auth(val.get("auth")),
        id: ws_id,
        name,
        requests,
        folders,
        environments,
    };

    Ok(PostmanImportResult {
        workspaces: vec![workspace],
        total_requests,
        warnings: warnings.clone(),
    })
}

fn parse_postman_item(
    item: &serde_json::Value,
    ws_id: &str,
    parent_folder_id: Option<String>,
    parent_requests: &mut Vec<SavedRequest>,
    parent_folders: &mut Vec<HttpFolder>,
    total_requests: &mut usize,
    warnings: &mut Vec<String>,
) {
    let name = item
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("Untitled")
        .to_string();

    if let Some(sub_items) = item.get("item").and_then(|i| i.as_array()) {
        // It's a folder
        let folder_id = format!("pm_fld_{}_{}", total_requests, rand_id());
        let mut child_requests = Vec::new();
        let mut child_folders = Vec::new();

        for child in sub_items {
            parse_postman_item(
                child,
                ws_id,
                Some(folder_id.clone()),
                &mut child_requests,
                &mut child_folders,
                total_requests,
                warnings,
            );
        }

        parent_folders.push(HttpFolder {
            auth: parse_postman_parent_auth(item.get("auth")),
            id: folder_id,
            name,
            parent_folder_id,
            requests: child_requests,
            children: child_folders,
            repo_url: None,
        });
    } else if let Some(req_val) = item.get("request") {
        // It's a request
        let req_id = format!("pm_req_{}_{}", total_requests, rand_id());
        let saved_req =
            parse_postman_request(req_id, ws_id, parent_folder_id, name, req_val, warnings);
        parent_requests.push(saved_req);
        *total_requests += 1;
    }
}

fn rand_id() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn parse_postman_request(
    id: String,
    workspace_id: &str,
    folder_id: Option<String>,
    name: String,
    req_val: &serde_json::Value,
    _warnings: &mut Vec<String>,
) -> SavedRequest {
    if let Some(url_str) = req_val.as_str() {
        return SavedRequest {
            body_file: None,
            form_files: Vec::new(),
            graphql: Default::default(),
            kind: Default::default(),
            id,
            workspace_id: workspace_id.to_string(),
            folder_id,
            name,
            url: url_str.to_string(),
            method: HttpMethod::GET,
            params: vec![("".to_string(), "".to_string(), true)],
            headers: vec![("".to_string(), "".to_string(), true)],
            body_type: HttpBodyType::NoBody,
            body_text: String::new(),
            form_data: default_form_data(),
            // Postman: request tanpa `auth` mewarisi auth folder/collection.
            auth_type: HttpAuthType::InheritParent,
            bearer_token: String::new(),
            basic_user: String::new(),
            basic_pass: String::new(),
            api_key_name: String::new(),
            api_key_value: String::new(),
            api_key_in_header: true,
            auth: Default::default(),
            description: String::new(),
            tables: Vec::new(),
            source: None,
            route: None,
            script: Default::default(),
            examples: Vec::new(),
        };
    }

    let method_str = req_val
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or("GET");
    let method = parse_method(method_str);

    let (url, params) = parse_postman_url(req_val.get("url"));
    let headers = parse_postman_headers(req_val.get("header"));
    let (body_type, body_text, form_data) = parse_postman_body(req_val.get("body"));
    let (
        mut auth_type,
        bearer_token,
        mut basic_user,
        mut basic_pass,
        api_key_name,
        api_key_value,
        api_key_in_header,
    ) = parse_postman_auth(req_val.get("auth"));
    let mut auth = crate::http_auth::HttpAuthExtra::default();
    if auth_type == HttpAuthType::NoAuth {
        if let Some(extra) = parse_postman_auth_extra(req_val.get("auth")) {
            auth_type = extra.auth_type;
            auth = extra.auth;
            if !extra.user.is_empty() || !extra.pass.is_empty() {
                basic_user = extra.user;
                basic_pass = extra.pass;
            }
        }
    }
    // Postman: tanpa `auth` (atau `type: inherit`) berarti mewarisi parent;
    // hanya `type: noauth` yang benar-benar tanpa auth.
    if postman_auth_inherits(req_val.get("auth")) {
        auth_type = HttpAuthType::InheritParent;
    }

    let description = req_val
        .get("description")
        .and_then(|d| {
            if let Some(s) = d.as_str() {
                Some(s.to_string())
            } else {
                d.get("content")
                    .and_then(|c| c.as_str())
                    .map(|s| s.to_string())
            }
        })
        .unwrap_or_default();

    SavedRequest {
        body_file: postman_body_file(req_val.get("body")),
        form_files: postman_form_files(req_val.get("body")),
        graphql: postman_graphql(req_val.get("body")),
        kind: Default::default(),
        id,
        workspace_id: workspace_id.to_string(),
        folder_id,
        name,
        url,
        method,
        params,
        headers,
        body_type,
        body_text,
        form_data,
        auth_type,
        bearer_token,
        basic_user,
        basic_pass,
        api_key_name,
        api_key_value,
        api_key_in_header,
        auth,
        description,
        tables: Vec::new(),
        source: None,
        route: None,
        script: Default::default(),
        examples: Vec::new(),
    }
}

fn parse_postman_url(url_val: Option<&serde_json::Value>) -> (String, Vec<(String, String, bool)>) {
    let Some(val) = url_val else {
        return (String::new(), vec![("".to_string(), "".to_string(), true)]);
    };

    let mut params = Vec::new();

    if let Some(s) = val.as_str() {
        return (s.to_string(), vec![("".to_string(), "".to_string(), true)]);
    }

    let mut url_raw = val
        .get("raw")
        .and_then(|r| r.as_str())
        .unwrap_or("")
        .to_string();

    if let Some(query_arr) = val.get("query").and_then(|q| q.as_array()) {
        // Query sudah ada di `raw` dan di `query`; simpan sekali (sebagai
        // params) agar tidak terkirim dua kali.
        if !query_arr.is_empty() {
            if let Some(pos) = url_raw.find('?') {
                url_raw.truncate(pos);
            }
        }
        for q in query_arr {
            let key = q
                .get("key")
                .and_then(|k| k.as_str())
                .unwrap_or("")
                .to_string();
            let value = q
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let enabled = q
                .get("disabled")
                .and_then(|d| d.as_bool())
                .map(|disabled| !disabled)
                .unwrap_or(true);
            if !key.is_empty() || !value.is_empty() {
                params.push((key, value, enabled));
            }
        }
    }

    params.push(("".to_string(), "".to_string(), true));

    (url_raw, params)
}

fn parse_postman_headers(header_val: Option<&serde_json::Value>) -> Vec<(String, String, bool)> {
    let mut headers = Vec::new();
    if let Some(arr) = header_val.and_then(|h| h.as_array()) {
        for item in arr {
            let key = item
                .get("key")
                .and_then(|k| k.as_str())
                .unwrap_or("")
                .to_string();
            let value = item
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let enabled = item
                .get("disabled")
                .and_then(|d| d.as_bool())
                .map(|disabled| !disabled)
                .unwrap_or(true);
            if !key.is_empty() || !value.is_empty() {
                headers.push((key, value, enabled));
            }
        }
    }
    headers.push(("".to_string(), "".to_string(), true));
    headers
}

fn parse_postman_body(
    body_val: Option<&serde_json::Value>,
) -> (HttpBodyType, String, Vec<(String, String, bool)>) {
    let Some(val) = body_val else {
        return (HttpBodyType::NoBody, String::new(), default_form_data());
    };

    let mode = val.get("mode").and_then(|m| m.as_str()).unwrap_or("");
    match mode {
        "raw" => {
            let raw_text = val
                .get("raw")
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .to_string();
            let lang = val
                .get("options")
                .and_then(|o| o.get("raw"))
                .and_then(|r| r.get("language"))
                .and_then(|l| l.as_str())
                .unwrap_or("");
            let body_type = match lang {
                "json" => HttpBodyType::Json,
                "xml" => HttpBodyType::Xml,
                "html" | "text" => HttpBodyType::OtherText,
                _ => {
                    let trimmed = raw_text.trim();
                    if trimmed.starts_with('{') || trimmed.starts_with('[') {
                        HttpBodyType::Json
                    } else if trimmed.starts_with('<') {
                        HttpBodyType::Xml
                    } else {
                        HttpBodyType::OtherText
                    }
                }
            };
            (body_type, raw_text, default_form_data())
        }
        "urlencoded" => {
            let mut form = Vec::new();
            if let Some(arr) = val.get("urlencoded").and_then(|u| u.as_array()) {
                for item in arr {
                    let k = item
                        .get("key")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let v = item
                        .get("value")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let enabled = item
                        .get("disabled")
                        .and_then(|d| d.as_bool())
                        .map(|disabled| !disabled)
                        .unwrap_or(true);
                    form.push((k, v, enabled));
                }
            }
            form.push(("".to_string(), "".to_string(), true));
            (HttpBodyType::UrlEncoded, String::new(), form)
        }
        "formdata" => {
            let mut form = Vec::new();
            if let Some(arr) = val.get("formdata").and_then(|f| f.as_array()) {
                for item in arr {
                    if item.get("type").and_then(|t| t.as_str()) == Some("file") {
                        continue;
                    }
                    let k = item
                        .get("key")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let v = item
                        .get("value")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let enabled = item
                        .get("disabled")
                        .and_then(|d| d.as_bool())
                        .map(|disabled| !disabled)
                        .unwrap_or(true);
                    form.push((k, v, enabled));
                }
            }
            form.push(("".to_string(), "".to_string(), true));
            (HttpBodyType::MultiPart, String::new(), form)
        }
        "graphql" => {
            let query = val
                .get("graphql")
                .and_then(|g| g.get("query"))
                .and_then(|q| q.as_str())
                .unwrap_or("")
                .to_string();
            (HttpBodyType::GraphQL, query, default_form_data())
        }
        "file" => (HttpBodyType::BinaryFile, String::new(), default_form_data()),
        _ => (HttpBodyType::NoBody, String::new(), default_form_data()),
    }
}

/// Body GraphQL Postman (`mode: graphql`): query dan variables. Variables
/// Postman berupa string JSON; bentuk objek juga diterima.
fn postman_graphql(body: Option<&serde_json::Value>) -> crate::graphql::GraphqlBody {
    let Some(body) = body else {
        return Default::default();
    };
    if body.get("mode").and_then(|m| m.as_str()) != Some("graphql") {
        return Default::default();
    }
    let Some(g) = body.get("graphql") else {
        return Default::default();
    };
    let query = g
        .get("query")
        .and_then(|q| q.as_str())
        .unwrap_or("")
        .to_string();
    let variables = match g.get("variables") {
        Some(serde_json::Value::String(s)) => s.clone(),
        None | Some(serde_json::Value::Null) => String::new(),
        Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
    };
    crate::graphql::GraphqlBody {
        query,
        variables,
        operation_name: String::new(),
    }
}

/// `src` file Postman: string atau array (ambil yang pertama).
fn postman_src(v: Option<&serde_json::Value>) -> Option<String> {
    let v = v?;
    let s = v.as_str().or_else(|| {
        v.as_array()
            .and_then(|a| a.first())
            .and_then(|x| x.as_str())
    })?;
    (!s.is_empty()).then(|| s.to_string())
}

/// Baris file dari body `formdata` (`type: file`).
fn postman_form_files(body: Option<&serde_json::Value>) -> Vec<(String, std::path::PathBuf, bool)> {
    let Some(arr) = body
        .filter(|b| b.get("mode").and_then(|m| m.as_str()) == Some("formdata"))
        .and_then(|b| b.get("formdata"))
        .and_then(|f| f.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter(|i| i.get("type").and_then(|t| t.as_str()) == Some("file"))
        .map(|i| {
            let key = i
                .get("key")
                .and_then(|k| k.as_str())
                .unwrap_or("")
                .to_string();
            let src = postman_src(i.get("src")).unwrap_or_default();
            let on = !i.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false);
            (key, std::path::PathBuf::from(src), on)
        })
        .collect()
}

/// File body `mode: file`.
fn postman_body_file(body: Option<&serde_json::Value>) -> Option<std::path::PathBuf> {
    let b = body.filter(|b| b.get("mode").and_then(|m| m.as_str()) == Some("file"))?;
    postman_src(b.get("file").and_then(|f| f.get("src"))).map(std::path::PathBuf::from)
}

/// `true` bila auth Postman berarti "warisi parent" (tidak ada / `inherit`).
fn postman_auth_inherits(auth: Option<&serde_json::Value>) -> bool {
    match auth {
        None | Some(serde_json::Value::Null) => true,
        Some(a) => a.get("type").and_then(|t| t.as_str()) == Some("inherit"),
    }
}

/// Auth collection/folder Postman → [`ParentAuth`]; `None` bila mewarisi.
pub(crate) fn parse_postman_parent_auth(auth: Option<&serde_json::Value>) -> Option<ParentAuth> {
    if postman_auth_inherits(auth) {
        return None;
    }
    let (
        mut auth_type,
        bearer_token,
        mut basic_user,
        mut basic_pass,
        api_key_name,
        api_key_value,
        api_key_in_header,
    ) = parse_postman_auth(auth);
    let mut extra_auth = crate::http_auth::HttpAuthExtra::default();
    if auth_type == HttpAuthType::NoAuth {
        if let Some(extra) = parse_postman_auth_extra(auth) {
            auth_type = extra.auth_type;
            extra_auth = extra.auth;
            if !extra.user.is_empty() || !extra.pass.is_empty() {
                basic_user = extra.user;
                basic_pass = extra.pass;
            }
        }
    }
    Some(ParentAuth {
        auth_type,
        bearer_token,
        basic_user,
        basic_pass,
        api_key_name,
        api_key_value,
        api_key_in_header,
        auth: extra_auth,
    })
}

fn parse_postman_auth(
    auth_val: Option<&serde_json::Value>,
) -> (HttpAuthType, String, String, String, String, String, bool) {
    let Some(val) = auth_val else {
        return (
            HttpAuthType::NoAuth,
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            true,
        );
    };

    let auth_type_str = val.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match auth_type_str {
        "bearer" => {
            let mut token = String::new();
            if let Some(arr) = val.get("bearer").and_then(|b| b.as_array()) {
                for item in arr {
                    if item.get("key").and_then(|k| k.as_str()) == Some("token") {
                        token = item
                            .get("value")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                    }
                }
            }
            (
                HttpAuthType::BearerToken,
                token,
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                true,
            )
        }
        "basic" => {
            let mut user = String::new();
            let mut pass = String::new();
            if let Some(arr) = val.get("basic").and_then(|b| b.as_array()) {
                for item in arr {
                    let k = item.get("key").and_then(|x| x.as_str());
                    let v = item
                        .get("value")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    if k == Some("username") {
                        user = v;
                    } else if k == Some("password") {
                        pass = v;
                    }
                }
            }
            (
                HttpAuthType::BasicAuth,
                String::new(),
                user,
                pass,
                String::new(),
                String::new(),
                true,
            )
        }
        "apikey" => {
            let mut key_name = String::new();
            let mut key_val = String::new();
            let mut in_header = true;
            if let Some(arr) = val.get("apikey").and_then(|a| a.as_array()) {
                for item in arr {
                    let k = item.get("key").and_then(|x| x.as_str());
                    let v = item
                        .get("value")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    if k == Some("key") {
                        key_name = v;
                    } else if k == Some("value") {
                        key_val = v;
                    } else if k == Some("in") {
                        in_header = v != "query";
                    }
                }
            }
            (
                HttpAuthType::ApiKey,
                String::new(),
                String::new(),
                String::new(),
                key_name,
                key_val,
                in_header,
            )
        }
        _ => (
            HttpAuthType::NoAuth,
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            true,
        ),
    }
}

/// Jenis auth Postman di luar bearer/basic/apikey.
struct PostmanAuthExtra {
    auth_type: HttpAuthType,
    auth: crate::http_auth::HttpAuthExtra,
    user: String,
    pass: String,
}

fn parse_postman_auth_extra(auth_val: Option<&serde_json::Value>) -> Option<PostmanAuthExtra> {
    use crate::http_auth::{HttpAuthExtra, JwtAlgorithm, OAuth1Method, OAuth2Grant};
    let val = auth_val?;
    let kind = val.get("type").and_then(|t| t.as_str())?;
    // Postman menyimpan tiap jenis sebagai array {key, value}.
    let fields: std::collections::HashMap<String, serde_json::Value> = val
        .get(kind)
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|it| {
                    Some((
                        it.get("key")?.as_str()?.to_string(),
                        it.get("value").cloned().unwrap_or_default(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let get = |k: &str| -> String {
        match fields.get(k) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        }
    };
    let flag =
        |k: &str| matches!(fields.get(k), Some(serde_json::Value::Bool(true))) || get(k) == "true";
    let mut out = PostmanAuthExtra {
        auth_type: HttpAuthType::NoAuth,
        auth: HttpAuthExtra::default(),
        user: get("username"),
        pass: get("password"),
    };
    let a = &mut out.auth;
    match kind {
        "digest" => out.auth_type = HttpAuthType::DigestAuth,
        "ntlm" => {
            out.auth_type = HttpAuthType::NtlmAuth;
            a.ntlm_domain = get("domain");
            a.ntlm_workstation = get("workstation");
        }
        "jwt" => {
            out.auth_type = HttpAuthType::JwtBearer;
            a.jwt_algorithm =
                JwtAlgorithm::from_label(&get("algorithm")).unwrap_or(JwtAlgorithm::HS256);
            // Postman menyimpan kunci RS*/ES* di `privateKey`.
            a.jwt_secret = if a.jwt_algorithm.is_asymmetric() && !get("privateKey").is_empty() {
                get("privateKey")
            } else {
                get("secret")
            };
            a.jwt_secret_base64 = flag("isSecretBase64Encoded");
            a.jwt_payload = get("payload");
            a.jwt_prefix = get("headerPrefix");
        }
        "oauth1" => {
            out.auth_type = HttpAuthType::OAuth1;
            a.oauth1_consumer_key = get("consumerKey");
            a.oauth1_consumer_secret = get("consumerSecret");
            a.oauth1_token = get("token");
            a.oauth1_token_secret = get("tokenSecret");
            a.oauth1_realm = get("realm");
            a.oauth1_method = match get("signatureMethod").as_str() {
                "HMAC-SHA256" => OAuth1Method::HmacSha256,
                "PLAINTEXT" => OAuth1Method::Plaintext,
                _ => OAuth1Method::HmacSha1,
            };
        }
        "oauth2" => {
            out.auth_type = HttpAuthType::OAuth2;
            a.oauth2_access_token = get("accessToken");
            a.oauth2_prefix = get("headerPrefix");
            a.oauth2_token_url = get("accessTokenUrl");
            a.oauth2_client_id = get("clientId");
            a.oauth2_client_secret = get("clientSecret");
            a.oauth2_scope = get("scope");
            a.oauth2_username = std::mem::take(&mut out.user);
            a.oauth2_password = std::mem::take(&mut out.pass);
            a.oauth2_client_auth_in_body = get("client_authentication") == "body";
            let grant_type = get("grant_type");
            a.oauth2_grant = match grant_type.as_str() {
                "client_credentials" => OAuth2Grant::ClientCredentials,
                "password_credentials" | "password" => OAuth2Grant::Password,
                "authorization_code" | "authorization_code_with_pkce" => {
                    OAuth2Grant::AuthorizationCode
                }
                _ => OAuth2Grant::Manual,
            };
            a.oauth2_auth_url = get("authUrl");
            a.oauth2_callback_url = get("redirect_uri");
            a.oauth2_refresh_token = get("refreshToken");
            // Postman: "authorization_code" tanpa PKCE, "_with_pkce" dengan PKCE.
            a.oauth2_disable_pkce = grant_type == "authorization_code";
        }
        "awsv4" => {
            out.auth_type = HttpAuthType::AwsSignature;
            a.aws_access_key = get("accessKey");
            a.aws_secret_key = get("secretKey");
            a.aws_region = get("region");
            a.aws_service = get("service");
            a.aws_session_token = get("sessionToken");
        }
        _ => return None,
    }
    Some(out)
}

#[allow(clippy::ptr_arg)]
fn parse_postman_environment(
    val: &serde_json::Value,
    warnings: &mut Vec<String>,
) -> Result<PostmanImportResult, String> {
    let name = val
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("Imported Postman Environment")
        .to_string();

    let mut variables = Vec::new();
    if let Some(arr) = val.get("values").and_then(|v| v.as_array()) {
        for item in arr {
            let key = item.get("key").and_then(|k| k.as_str()).unwrap_or("");
            let value = item.get("value").and_then(|v| v.as_str()).unwrap_or("");
            let enabled = item
                .get("enabled")
                .and_then(|e| e.as_bool())
                .unwrap_or(true);
            if enabled && !key.is_empty() {
                variables.push((key.to_string(), value.to_string()));
            }
        }
    }

    let ws_id = format!("pm_env_ws_{}", chrono::Utc::now().timestamp_millis());
    let env = YaakEnvironment {
        id: format!("pm_env_{}", chrono::Utc::now().timestamp_millis()),
        name: name.clone(),
        variables,
    };

    let workspace = HttpWorkspace {
        openapi_source: None,
        auth: None,
        id: ws_id,
        name: format!("{} (Environment)", name),
        requests: Vec::new(),
        folders: Vec::new(),
        environments: vec![env],
    };

    Ok(PostmanImportResult {
        workspaces: vec![workspace],
        total_requests: 0,
        warnings: warnings.clone(),
    })
}

/// Apakah key header/param terlihat membawa secret (token, password, cookie...).
pub fn is_sensitive_key(key: &str) -> bool {
    const EXACT: &[&str] = &[
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
        "key",
        "auth",
        "pin",
        "otp",
    ];
    const PARTS: &[&str] = &[
        "token",
        "secret",
        "password",
        "passwd",
        "pwd",
        "api-key",
        "apikey",
        "api_key",
        "session",
        "jwt",
        "bearer",
        "signature",
        "private_key",
        "private-key",
        "privatekey",
    ];
    let k = key.trim().to_ascii_lowercase();
    EXACT.contains(&k.as_str()) || PARTS.iter().any(|p| k.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_script() -> crate::http_script::RequestScript {
        crate::http_script::RequestScript {
            before: vec![crate::http_script::SetVar {
                var: "id".into(),
                value: "{{$uuid}}".into(),
                enabled: true,
            }],
            extract: vec![crate::http_tests::Extract {
                var: "tok".into(),
                from: "json:$.token".into(),
            }],
            assertions: vec![crate::http_tests::Assertion {
                target: "status".into(),
                op: crate::http_tests::AssertOp::Equals,
                value: "200".into(),
            }],
            unsupported: None,
        }
    }

    #[test]
    fn old_saved_request_json_parses_with_empty_script() {
        let r: SavedRequest =
            serde_json::from_str(r#"{"id":"r1","workspace_id":"w","url":"http://x"}"#).unwrap();
        assert!(r.script.is_empty());
    }

    #[test]
    fn empty_script_is_not_serialized() {
        let json = serde_json::to_string(&SavedRequest::default()).unwrap();
        assert!(!json.contains("\"script\""), "{json}");
        let with = SavedRequest {
            script: sample_script(),
            ..Default::default()
        };
        let back: SavedRequest =
            serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.script, sample_script());
    }

    #[test]
    fn apply_and_update_copy_script() {
        let saved = SavedRequest {
            id: "r1".into(),
            workspace_id: "w".into(),
            script: sample_script(),
            ..Default::default()
        };
        let mut state = HttpClientState::default();
        apply_saved_request(&saved, &mut state);
        assert_eq!(state.script, sample_script());
        let mut out = SavedRequest::default();
        update_request_from_state(&mut out, &state);
        assert_eq!(out.script, sample_script());
    }

    fn folder(id: &str, parent: Option<&str>, auth: Option<ParentAuth>) -> HttpFolder {
        HttpFolder {
            id: id.into(),
            name: format!("Folder {id}"),
            parent_folder_id: parent.map(Into::into),
            auth,
            ..Default::default()
        }
    }

    fn bearer(token: &str) -> ParentAuth {
        ParentAuth {
            auth_type: HttpAuthType::BearerToken,
            bearer_token: token.into(),
            ..Default::default()
        }
    }

    /// ws(auth=Bearer "W") > a(auth=None) > b(auth=Basic u/p) > c(auth=None)
    fn sample_workspace_with_auth() -> HttpWorkspace {
        let mut c = folder("c", Some("b"), None);
        c.requests.push(SavedRequest {
            id: "r".into(),
            workspace_id: "ws".into(),
            folder_id: Some("c".into()),
            auth_type: HttpAuthType::InheritParent,
            ..Default::default()
        });
        let mut b = folder(
            "b",
            Some("a"),
            Some(ParentAuth {
                auth_type: HttpAuthType::BasicAuth,
                basic_user: "u".into(),
                basic_pass: "p".into(),
                ..Default::default()
            }),
        );
        b.children.push(c);
        let mut a = folder("a", None, None);
        a.children.push(b);
        HttpWorkspace {
            id: "ws".into(),
            name: "WS".into(),
            folders: vec![a],
            auth: Some(bearer("W")),
            ..Default::default()
        }
    }

    fn set_folder_auth(ws: &mut HttpWorkspace, id: &str, auth: ParentAuth) {
        find_folder_mut(&mut ws.folders, id).unwrap().auth = Some(auth);
    }

    #[test]
    fn inherit_walks_to_nearest_ancestor_with_auth() {
        let ws = sample_workspace_with_auth();
        assert_eq!(
            resolve_parent_auth(&ws, Some("c")).unwrap().auth_type,
            HttpAuthType::BasicAuth
        );
        assert_eq!(resolve_parent_auth(&ws, Some("b")).unwrap().basic_user, "u");
        assert_eq!(
            resolve_parent_auth(&ws, Some("a")).unwrap().bearer_token,
            "W"
        );
        assert_eq!(resolve_parent_auth(&ws, None).unwrap().bearer_token, "W");
        let (source, _) = resolve_parent_auth_source(&ws, Some("c")).unwrap();
        assert_eq!(source, "Folder b");
    }

    #[test]
    fn inherit_skips_parents_that_inherit_themselves() {
        let mut ws = sample_workspace_with_auth();
        set_folder_auth(
            &mut ws,
            "b",
            ParentAuth {
                auth_type: HttpAuthType::InheritParent,
                ..Default::default()
            },
        );
        assert_eq!(
            resolve_parent_auth(&ws, Some("c")).unwrap().bearer_token,
            "W"
        );
    }

    #[test]
    fn inherit_stops_at_explicit_no_auth_and_survives_missing_chain() {
        let mut ws = sample_workspace_with_auth();
        set_folder_auth(
            &mut ws,
            "b",
            ParentAuth {
                auth_type: HttpAuthType::NoAuth,
                ..Default::default()
            },
        );
        assert!(resolve_parent_auth(&ws, Some("c")).is_none());
        ws.auth = None;
        assert!(resolve_parent_auth(&ws, Some("a")).is_none());
        assert!(resolve_parent_auth(&ws, Some("does-not-exist")).is_none());
    }

    #[test]
    fn inherited_request_materializes_parent_auth() {
        let ws = sample_workspace_with_auth();
        let req = ws.folders[0].children[0].children[0].requests[0].clone();
        let out = with_inherited_auth(&req, std::slice::from_ref(&ws));
        assert_eq!(out.auth_type, HttpAuthType::BasicAuth);
        assert_eq!(out.basic_pass, "p");

        let orphan = SavedRequest {
            workspace_id: "unknown".into(),
            auth_type: HttpAuthType::InheritParent,
            ..Default::default()
        };
        assert_eq!(
            with_inherited_auth(&orphan, std::slice::from_ref(&ws)).auth_type,
            HttpAuthType::NoAuth
        );

        let own = SavedRequest {
            workspace_id: "ws".into(),
            auth_type: HttpAuthType::ApiKey,
            ..Default::default()
        };
        assert_eq!(
            with_inherited_auth(&own, std::slice::from_ref(&ws)).auth_type,
            HttpAuthType::ApiKey
        );
    }

    #[test]
    fn upload_files_survive_save_and_load_into_a_tab() {
        let state = HttpClientState {
            body_type: HttpBodyType::BinaryFile,
            body_file: Some("/tmp/a.bin".into()),
            form_files: vec![("doc".into(), "/tmp/b.txt".into(), true)],
            ..Default::default()
        };
        let saved = snapshot_from_state(&state, "r");
        assert_eq!(saved.body_file, state.body_file);
        assert_eq!(saved.form_files, state.form_files);
        let json = serde_json::to_string(&saved).unwrap();
        let back: SavedRequest = serde_json::from_str(&json).unwrap();
        let mut tab = HttpClientState::default();
        apply_saved_request(&back, &mut tab);
        assert_eq!(tab.body_file, state.body_file);
        assert_eq!(tab.form_files, state.form_files);
    }

    #[test]
    fn updating_a_saved_request_keeps_identity_and_takes_every_field() {
        let mut req = SavedRequest {
            id: "keep".into(),
            workspace_id: "ws".into(),
            folder_id: Some("f".into()),
            name: "Old".into(),
            description: "d".into(),
            ..Default::default()
        };
        let state = HttpClientState {
            url: "http://new".into(),
            body_type: HttpBodyType::BinaryFile,
            body_file: Some("/tmp/x.bin".into()),
            form_files: vec![("doc".into(), "/tmp/y".into(), true)],
            ..Default::default()
        };
        update_request_from_state(&mut req, &state);
        assert_eq!(req.url, "http://new");
        assert_eq!(req.body_file, state.body_file);
        assert_eq!(req.form_files, state.form_files);
        assert_eq!(
            (req.id.as_str(), req.name.as_str(), req.description.as_str()),
            ("keep", "Old", "d")
        );
        assert_eq!(req.folder_id.as_deref(), Some("f"));
    }

    #[test]
    fn set_parent_auth_targets_folder_or_collection() {
        let mut wss = vec![sample_workspace_with_auth()];
        assert!(set_parent_auth(
            &mut wss,
            "ws",
            Some("a"),
            Some(bearer("A"))
        ));
        assert_eq!(
            resolve_parent_auth(&wss[0], Some("a"))
                .unwrap()
                .bearer_token,
            "A"
        );
        assert!(set_parent_auth(&mut wss, "ws", None, None));
        assert!(wss[0].auth.is_none());
        assert!(!set_parent_auth(&mut wss, "ws", Some("missing"), None));
        assert!(!set_parent_auth(&mut wss, "other", None, None));
        assert_eq!(
            parent_auth_of(&wss[0], Some("b")).map(|a| a.basic_user.as_str()),
            Some("u")
        );
    }

    #[test]
    fn old_folder_and_workspace_json_without_auth_still_parse() {
        let f: HttpFolder = serde_json::from_str(r#"{"id":"f","name":"x"}"#).unwrap();
        assert!(f.auth.is_none());
        let w: HttpWorkspace = serde_json::from_str(r#"{"id":"w","name":"x"}"#).unwrap();
        assert!(w.auth.is_none());
        let json = serde_json::to_string(&HttpFolder::default()).unwrap();
        assert!(!json.contains("\"auth\""));
    }

    #[test]
    fn imports_workspaces_folders_and_requests_from_a_yaak_database() {
        let dir = std::env::temp_dir().join(format!("tabular_yaak_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db.sqlite");
        let _ = std::fs::remove_file(&path);
        let setup = async {
            let opts = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true);
            let pool = sqlx::SqlitePool::connect_with(opts).await.unwrap();
            for sql in [
                "CREATE TABLE workspaces (id TEXT, name TEXT, deleted_at TEXT)",
                "CREATE TABLE environments (id TEXT, workspace_id TEXT, name TEXT, variables TEXT, deleted_at TEXT)",
                "CREATE TABLE folders (id TEXT, workspace_id TEXT, folder_id TEXT, name TEXT, sort_priority INTEGER, deleted_at TEXT)",
                "CREATE TABLE http_requests (id TEXT, workspace_id TEXT, name TEXT, url TEXT, method TEXT, body_type TEXT, body TEXT, headers TEXT, url_parameters TEXT, authentication_type TEXT, authentication TEXT, folder_id TEXT, description TEXT, sort_priority INTEGER, deleted_at TEXT)",
                "INSERT INTO workspaces VALUES ('wk_1', 'Shop API', NULL), ('wk_gone', 'Deleted', '2026-01-01')",
                "INSERT INTO environments VALUES ('ev_1', 'wk_1', 'Dev', '[]', NULL)",
                "INSERT INTO folders VALUES ('fl_1', 'wk_1', NULL, 'Orders', 1, NULL)",
                "INSERT INTO http_requests VALUES ('rq_1', 'wk_1', 'List orders', 'https://api.example.com/orders', 'GET', NULL, '{}', '[]', '[]', NULL, '{}', 'fl_1', NULL, 2, NULL)",
            ] {
                sqlx::query(sql).execute(&pool).await.unwrap();
            }
            pool.close().await;
        };
        crate::runtime::block_on(setup).unwrap();

        let result = import_yaak_sqlite(&path).expect("import");
        assert_eq!(result.total_requests, 1);
        assert_eq!(result.workspaces.len(), 1, "deleted workspaces are skipped");
        let ws = &result.workspaces[0];
        assert_eq!(ws.name, "Shop API");
        let all_requests: Vec<&SavedRequest> = ws
            .folders
            .iter()
            .flat_map(|f| f.requests.iter())
            .chain(ws.requests.iter())
            .collect();
        assert_eq!(all_requests.len(), 1);
        assert_eq!(all_requests[0].url, "https://api.example.com/orders");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_import_postman_collection_v21() {
        let json = r#"{
            "info": {
                "_postman_id": "12345",
                "name": "Test Postman Collection",
                "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
            },
            "item": [
                {
                    "name": "User Folder",
                    "item": [
                        {
                            "name": "Get Users",
                            "request": {
                                "method": "GET",
                                "header": [
                                    { "key": "Accept", "value": "application/json" }
                                ],
                                "url": {
                                    "raw": "https://api.example.com/users?page=1",
                                    "query": [
                                        { "key": "page", "value": "1" }
                                    ]
                                }
                            }
                        }
                    ]
                },
                {
                    "name": "Create User",
                    "request": {
                        "method": "POST",
                        "header": [
                            { "key": "Content-Type", "value": "application/json" }
                        ],
                        "body": {
                            "mode": "raw",
                            "raw": "{\"name\": \"John\"}",
                            "options": { "raw": { "language": "json" } }
                        },
                        "url": "https://api.example.com/users",
                        "auth": {
                            "type": "bearer",
                            "bearer": [
                                { "key": "token", "value": "secret-jwt-token" }
                            ]
                        }
                    }
                }
            ]
        }"#;

        let res = import_postman_json(json).expect("Failed to parse Postman collection");
        assert_eq!(res.workspaces.len(), 1);
        let ws = &res.workspaces[0];
        assert_eq!(ws.name, "Test Postman Collection");
        assert_eq!(res.total_requests, 2);
        assert_eq!(ws.requests.len(), 1);
        assert_eq!(ws.folders.len(), 1);

        let create_req = &ws.requests[0];
        assert_eq!(create_req.name, "Create User");
        assert_eq!(create_req.method, HttpMethod::POST);
        assert_eq!(create_req.body_type, HttpBodyType::Json);
        assert_eq!(create_req.body_text, "{\"name\": \"John\"}");
        assert_eq!(create_req.auth_type, HttpAuthType::BearerToken);
        assert_eq!(create_req.bearer_token, "secret-jwt-token");

        let folder = &ws.folders[0];
        assert_eq!(folder.name, "User Folder");
        assert_eq!(folder.requests.len(), 1);
        let get_req = &folder.requests[0];
        assert_eq!(get_req.name, "Get Users");
        assert_eq!(get_req.method, HttpMethod::GET);
        // Query ada di `raw` dan di `query`: disimpan sekali, sebagai params.
        assert_eq!(get_req.url, "https://api.example.com/users");
        assert!(
            get_req
                .params
                .iter()
                .any(|(k, v, on)| k == "page" && v == "1" && *on)
        );
        assert_eq!(get_req.auth_type, HttpAuthType::InheritParent);
    }

    #[test]
    fn postman_extra_auth_types_are_imported() {
        let auth = serde_json::json!({
            "type": "awsv4",
            "awsv4": [
                { "key": "accessKey", "value": "AK" },
                { "key": "secretKey", "value": "SK" },
                { "key": "region", "value": "ap-southeast-1" },
                { "key": "service", "value": "execute-api" }
            ]
        });
        let e = parse_postman_auth_extra(Some(&auth)).unwrap();
        assert_eq!(e.auth_type, HttpAuthType::AwsSignature);
        assert_eq!(e.auth.aws_region, "ap-southeast-1");
        let ntlm = serde_json::json!({
            "type": "ntlm",
            "ntlm": [
                { "key": "username", "value": "u" },
                { "key": "password", "value": "p" },
                { "key": "domain", "value": "CORP" }
            ]
        });
        let e = parse_postman_auth_extra(Some(&ntlm)).unwrap();
        assert_eq!(
            (e.user.as_str(), e.auth.ntlm_domain.as_str()),
            ("u", "CORP")
        );
        assert!(parse_postman_auth_extra(Some(&serde_json::json!({"type": "noauth"}))).is_none());
    }

    #[test]
    fn oauth_tokens_never_reach_collection_files() {
        use crate::http_auth::OAuth2Grant;
        let auth = |grant| ParentAuth {
            auth_type: HttpAuthType::OAuth2,
            auth: crate::http_auth::HttpAuthExtra {
                oauth2_grant: grant,
                oauth2_access_token: "ACCESS".into(),
                oauth2_refresh_token: "REFRESH".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut ws = HttpWorkspace {
            id: "ws1".into(),
            auth: Some(auth(OAuth2Grant::AuthorizationCode)),
            folders: vec![HttpFolder {
                id: "f1".into(),
                auth: Some(auth(OAuth2Grant::ClientCredentials)),
                ..Default::default()
            }],
            ..Default::default()
        };
        let original = ws.clone();
        let mut vault = std::collections::HashMap::new();
        protect_oauth_tokens(&mut ws, &|_| false, &mut |name: &str, value: &str| {
            vault.insert(name.to_string(), value.to_string());
            crate::secrets::SECRET_SENTINEL.to_string()
        });
        let json = serde_json::to_string(&ws).unwrap();
        assert!(!json.contains("REFRESH"), "{json}");
        // Access token sign-in (authorization code) ikut dilindungi; token
        // manual/client credentials tetap seperti sebelumnya.
        assert_eq!(json.matches("ACCESS").count(), 1, "{json}");
        assert!(vault.contains_key("httpcol:ws1:-:oauth2_access_token"));
        assert!(vault.contains_key("httpcol:ws1:f:f1:oauth2_refresh_token"));
        restore_oauth_tokens(&mut ws, &|name: &str, stored: &str| {
            if stored == crate::secrets::SECRET_SENTINEL {
                vault.get(name).cloned().unwrap_or_default()
            } else {
                stored.to_string()
            }
        });
        assert_eq!(
            serde_json::to_value(&ws).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
    }

    #[test]
    fn save_touches_secret_store_only_for_oauth_tokens() {
        use crate::http_auth::{HttpAuthExtra, OAuth2Grant};
        let bearer = |i: usize| SavedRequest {
            id: format!("b{i}"),
            auth_type: HttpAuthType::BearerToken,
            bearer_token: "tok".into(),
            ..Default::default()
        };
        let oauth = |id: &str, refresh: &str| SavedRequest {
            id: id.into(),
            auth_type: HttpAuthType::OAuth2,
            auth: HttpAuthExtra {
                oauth2_grant: OAuth2Grant::AuthorizationCode,
                oauth2_refresh_token: refresh.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut requests: Vec<SavedRequest> = (0..200).map(bearer).collect();
        requests.push(oauth("signed_in", "REFRESH"));
        requests.push(oauth("signed_out", ""));
        let mut ws = HttpWorkspace {
            id: "ws1".into(),
            requests,
            folders: vec![HttpFolder {
                id: "f1".into(),
                requests: (200..300).map(bearer).collect(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut calls = Vec::new();
        let had = |name: &str| name == "httpcol:ws1:r:signed_out:oauth2_refresh_token";
        protect_oauth_tokens(&mut ws, &had, &mut |name: &str, value: &str| {
            calls.push((name.to_string(), value.to_string()));
            if value.is_empty() {
                String::new()
            } else {
                crate::secrets::SECRET_SENTINEL.to_string()
            }
        });
        // Satu simpan token + satu hapus secret lama; 300 auth Bearer tidak
        // menyentuh secret store.
        assert_eq!(
            calls,
            vec![
                (
                    "httpcol:ws1:r:signed_in:oauth2_refresh_token".to_string(),
                    "REFRESH".to_string()
                ),
                (
                    "httpcol:ws1:r:signed_out:oauth2_refresh_token".to_string(),
                    String::new()
                ),
            ]
        );
    }

    #[test]
    fn rotated_oauth_tokens_follow_the_chain_to_every_auth() {
        use crate::http_auth::{HttpAuthExtra, OAuthUpdate};
        let up = |access: &str, refresh: &str| OAuthUpdate {
            access_token: access.into(),
            refresh_token: refresh.into(),
            expires_at: 42,
        };
        let rotations = vec![
            ("R1".to_string(), up("A2", "R2")),
            ("R2".to_string(), up("A3", "R3")),
        ];
        assert_eq!(
            latest_oauth_rotation(&rotations, "R1").map(|u| u.access_token.as_str()),
            Some("A3")
        );
        assert!(latest_oauth_rotation(&rotations, "").is_none());
        assert!(latest_oauth_rotation(&rotations, "OTHER").is_none());
        // Rantai melingkar tidak membuat macet.
        let ring = vec![
            ("X".to_string(), up("a", "Y")),
            ("Y".to_string(), up("b", "X")),
        ];
        assert!(latest_oauth_rotation(&ring, "X").is_some());

        let auth = |refresh: &str| HttpAuthExtra {
            oauth2_refresh_token: refresh.into(),
            ..Default::default()
        };
        let mut workspaces = vec![
            HttpWorkspace {
                id: "ws1".into(),
                auth: Some(ParentAuth {
                    auth_type: HttpAuthType::OAuth2,
                    auth: auth("R1"),
                    ..Default::default()
                }),
                ..Default::default()
            },
            HttpWorkspace {
                id: "ws2".into(),
                requests: vec![SavedRequest {
                    id: "r".into(),
                    auth: auth("UNRELATED"),
                    ..Default::default()
                }],
                ..Default::default()
            },
        ];
        assert_eq!(rotate_oauth_tokens(&mut workspaces, &rotations), vec![0]);
        let a = &workspaces[0].auth.as_ref().unwrap().auth;
        assert_eq!(
            (
                a.oauth2_access_token.as_str(),
                a.oauth2_refresh_token.as_str(),
                a.oauth2_expires_at
            ),
            ("A3", "R3", 42)
        );
        assert_eq!(
            workspaces[1].requests[0].auth.oauth2_refresh_token,
            "UNRELATED"
        );
    }

    #[test]
    fn stored_secret_names_come_from_previous_file() {
        use crate::http_auth::{HttpAuthExtra, OAuth2Grant};
        let dir = std::env::temp_dir().join(format!("tabular_oauth_names_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ws1.json");
        let _ = std::fs::remove_file(&path);
        assert!(stored_oauth_secret_names(&path).is_empty());
        let ws = HttpWorkspace {
            id: "ws1".into(),
            requests: vec![SavedRequest {
                id: "r1".into(),
                auth_type: HttpAuthType::OAuth2,
                auth: HttpAuthExtra {
                    oauth2_grant: OAuth2Grant::AuthorizationCode,
                    oauth2_refresh_token: crate::secrets::SECRET_SENTINEL.into(),
                    oauth2_access_token: "plain".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        std::fs::write(&path, serde_json::to_string(&ws).unwrap()).unwrap();
        let names = stored_oauth_secret_names(&path);
        assert_eq!(names.len(), 1);
        assert!(names.contains("httpcol:ws1:r:r1:oauth2_refresh_token"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn postman_authorization_code_imports() {
        use crate::http_auth::OAuth2Grant;
        let auth = serde_json::json!({
            "type": "oauth2",
            "oauth2": [
                { "key": "grant_type", "value": "authorization_code_with_pkce" },
                { "key": "authUrl", "value": "https://auth.test/authorize" },
                { "key": "accessTokenUrl", "value": "https://auth.test/token" },
                { "key": "redirect_uri", "value": "http://127.0.0.1:9000/cb" },
                { "key": "refreshToken", "value": "R1" },
                { "key": "clientId", "value": "cid" }
            ]
        });
        let e = parse_postman_auth_extra(Some(&auth)).unwrap();
        assert_eq!(e.auth_type, HttpAuthType::OAuth2);
        assert_eq!(e.auth.oauth2_grant, OAuth2Grant::AuthorizationCode);
        assert_eq!(e.auth.oauth2_auth_url, "https://auth.test/authorize");
        assert_eq!(e.auth.oauth2_token_url, "https://auth.test/token");
        assert_eq!(e.auth.oauth2_callback_url, "http://127.0.0.1:9000/cb");
        assert_eq!(e.auth.oauth2_refresh_token, "R1");
        assert!(!e.auth.oauth2_disable_pkce);
        let plain = serde_json::json!({
            "type": "oauth2",
            "oauth2": [{ "key": "grant_type", "value": "authorization_code" }]
        });
        let e = parse_postman_auth_extra(Some(&plain)).unwrap();
        assert_eq!(e.auth.oauth2_grant, OAuth2Grant::AuthorizationCode);
        assert!(e.auth.oauth2_disable_pkce);
    }

    #[test]
    fn postman_graphql_keeps_variables() {
        let json = r#"{
            "info": { "name": "G", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json" },
            "item": [{
                "name": "user",
                "request": {
                    "method": "POST",
                    "url": "https://api.test/graphql",
                    "body": {
                        "mode": "graphql",
                        "graphql": { "query": "query U($id: ID!) { user(id: $id) { name } }", "variables": "{\"id\": 7}" }
                    }
                }
            }]
        }"#;
        let result = import_postman_json(json).unwrap();
        let ws = &result.workspaces[0];
        let req = ws
            .requests
            .iter()
            .chain(ws.folders.iter().flat_map(|f| f.all_requests()))
            .next()
            .unwrap()
            .clone();
        assert_eq!(req.body_type, HttpBodyType::GraphQL);
        assert!(req.graphql.query.contains("user(id: $id)"));
        let vars: serde_json::Value = serde_json::from_str(&req.graphql.variables).unwrap();
        assert_eq!(vars["id"], 7);
        // Body terkirim sekali bungkus.
        let body: serde_json::Value =
            serde_json::from_str(&req.graphql.to_json_body().unwrap()).unwrap();
        assert_eq!(body["variables"]["id"], 7);
    }

    #[test]
    fn old_request_json_is_http_kind() {
        let req: SavedRequest =
            serde_json::from_str(r#"{"id":"r","workspace_id":"w","url":"http://h/"}"#).unwrap();
        assert_eq!(req.kind, crate::models::structs::RequestKind::Http);
    }

    #[test]
    fn kind_roundtrips_through_apply_update() {
        use crate::models::structs::RequestKind;
        let saved = SavedRequest {
            id: "r".into(),
            workspace_id: "w".into(),
            kind: RequestKind::Sse,
            url: "https://h/events".into(),
            ..Default::default()
        };
        let mut state = HttpClientState::default();
        apply_saved_request(&saved, &mut state);
        assert_eq!(state.kind, RequestKind::Sse);
        state.kind = RequestKind::WebSocket;
        let mut back = saved.clone();
        update_request_from_state(&mut back, &state);
        assert_eq!(back.kind, RequestKind::WebSocket);
        let json = serde_json::to_string(&back).unwrap();
        let again: SavedRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(again.kind, RequestKind::WebSocket);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn apply_saved_request_drops_stream() {
        let (_tx, handle) = crate::http_stream::tests::fake_handle();
        let mut state = HttpClientState::default();
        state.kind = crate::models::structs::RequestKind::WebSocket;
        state.stream.handle = Some(handle);
        state.stream.status = crate::http_stream::StreamStatus::Open;
        apply_saved_request(&SavedRequest::default(), &mut state);
        assert!(state.stream.handle.is_none());
        assert_eq!(state.kind, crate::models::structs::RequestKind::Http);
    }

    #[test]
    fn http_kind_is_not_serialized() {
        let json = serde_json::to_string(&SavedRequest::default()).unwrap();
        assert!(!json.contains("\"kind\""));
    }

    #[test]
    fn graphql_legacy_request_migrates_on_open() {
        let saved = SavedRequest {
            body_type: HttpBodyType::GraphQL,
            body_text: r#"{"query":"{ a }","variables":{"x":1}}"#.into(),
            ..Default::default()
        };
        let mut state = HttpClientState::default();
        apply_saved_request(&saved, &mut state);
        assert_eq!(state.graphql.query, "{ a }");
        // body_text tidak diubah supaya versi lama tetap bisa membaca.
        assert_eq!(state.body_text, saved.body_text);
        // Request kosong tidak menulis field graphql.
        let json = serde_json::to_string(&SavedRequest::default()).unwrap();
        assert!(!json.contains("graphql"));
    }

    #[test]
    fn test_import_postman_environment() {
        let json = r#"{
            "id": "env-123",
            "name": "Staging Environment",
            "values": [
                { "key": "baseUrl", "value": "https://staging.example.com", "enabled": true },
                { "key": "apiKey", "value": "12345", "enabled": true }
            ]
        }"#;

        let res = import_postman_json(json).expect("Failed to parse Postman environment");
        assert_eq!(res.workspaces.len(), 1);
        let ws = &res.workspaces[0];
        assert_eq!(ws.environments.len(), 1);
        let env = &ws.environments[0];
        assert_eq!(env.name, "Staging Environment");
        assert_eq!(env.variables.len(), 2);
        assert_eq!(
            env.variables[0],
            (
                "baseUrl".to_string(),
                "https://staging.example.com".to_string()
            )
        );
    }

    #[test]
    fn test_extract_endpoint_url() {
        assert_eq!(
            extract_endpoint_url("https://api.example.com/v1/users/profile?query=1#ref"),
            "/v1/users/profile"
        );
        assert_eq!(
            extract_endpoint_url("http://localhost:8080/api/v1/orders"),
            "/api/v1/orders"
        );
        assert_eq!(extract_endpoint_url("https://api.example.com"), "/");
        assert_eq!(extract_endpoint_url("https://api.example.com/"), "/");
        assert_eq!(extract_endpoint_url("/v1/auth/login"), "/v1/auth/login");
        assert_eq!(extract_endpoint_url("{{base_url}}/v1/users"), "/v1/users");
        assert_eq!(extract_endpoint_url("{{base_url}}"), "/");
        assert_eq!(extract_endpoint_url(""), "Untitled Request");
        assert_eq!(extract_endpoint_url("   "), "Untitled Request");
    }

    #[test]
    fn test_saved_request_display_name() {
        let req_with_name = SavedRequest {
            name: "GetUserProfile".to_string(),
            url: "https://api.example.com/v1/users/profile".to_string(),
            ..Default::default()
        };
        assert_eq!(req_with_name.display_name(), "GetUserProfile");

        let req_without_name = SavedRequest {
            name: "".to_string(),
            url: "https://api.example.com/v1/users/profile?a=1".to_string(),
            ..Default::default()
        };
        assert_eq!(req_without_name.display_name(), "/v1/users/profile");
    }

    #[test]
    fn test_create_and_rename_folder_and_subfolder() {
        let mut workspaces = vec![HttpWorkspace {
            openapi_source: None,
            auth: None,
            id: "ws-test".to_string(),
            name: "Test Workspace".to_string(),
            requests: vec![],
            folders: vec![],
            environments: vec![],
        }];

        // 1. Create root folder
        let root_folder = create_folder_in_workspace(&mut workspaces, "ws-test", None, "Auth")
            .expect("Failed to create root folder");

        assert_eq!(root_folder.name, "Auth");
        assert_eq!(workspaces[0].folders.len(), 1);
        assert_eq!(workspaces[0].folders[0].name, "Auth");
        let root_folder_id = root_folder.id.clone();

        // 2. Create subfolder inside root folder
        let subfolder =
            create_folder_in_workspace(&mut workspaces, "ws-test", Some(&root_folder_id), "OAuth2")
                .expect("Failed to create subfolder");

        assert_eq!(subfolder.name, "OAuth2");
        assert_eq!(workspaces[0].folders[0].children.len(), 1);
        assert_eq!(workspaces[0].folders[0].children[0].name, "OAuth2");
        let subfolder_id = subfolder.id.clone();

        // 3. Rename subfolder
        let renamed = rename_folder_in_workspaces(
            &mut workspaces,
            "ws-test",
            &subfolder_id,
            "OAuth2 Providers",
        );
        assert!(renamed);
        assert_eq!(
            workspaces[0].folders[0].children[0].name,
            "OAuth2 Providers"
        );

        // 4. Rename root folder
        let renamed_root = rename_folder_in_workspaces(
            &mut workspaces,
            "ws-test",
            &root_folder_id,
            "Authentication & Security",
        );
        assert!(renamed_root);
        assert_eq!(workspaces[0].folders[0].name, "Authentication & Security");
    }

    #[test]
    fn test_rename_workspace() {
        let mut workspaces = vec![HttpWorkspace {
            openapi_source: None,
            auth: None,
            id: "ws-test".to_string(),
            name: "Initial Name".to_string(),
            requests: vec![],
            folders: vec![],
            environments: vec![],
        }];

        let renamed =
            rename_workspace_in_workspaces(&mut workspaces, "ws-test", "Renamed Workspace");
        assert!(renamed);
        assert_eq!(workspaces[0].name, "Renamed Workspace");

        let invalid = rename_workspace_in_workspaces(&mut workspaces, "ws-test", "   ");
        assert!(!invalid);
        assert_eq!(workspaces[0].name, "Renamed Workspace");
    }

    #[test]
    fn test_create_workspace() {
        let mut workspaces = Vec::new();
        let ws = create_workspace(&mut workspaces, "New API Collection");
        assert_eq!(ws.name, "New API Collection");
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].name, "New API Collection");
    }

    #[test]
    fn test_move_request() {
        let mut workspaces = vec![HttpWorkspace {
            openapi_source: None,
            auth: None,
            id: "ws-test".to_string(),
            name: "Test Workspace".to_string(),
            requests: vec![SavedRequest {
                id: "req-1".to_string(),
                workspace_id: "ws-test".to_string(),
                name: "Get Profile".to_string(),
                ..Default::default()
            }],
            folders: vec![HttpFolder {
                auth: None,
                id: "fld-1".to_string(),
                name: "Users".to_string(),
                parent_folder_id: None,
                requests: vec![],
                children: vec![],
                repo_url: None,
            }],
            environments: vec![],
        }];

        // 1. Move request from workspace root to folder
        let moved = move_request(&mut workspaces, "req-1", "ws-test", Some("fld-1"));
        assert!(moved);
        assert_eq!(workspaces[0].requests.len(), 0);
        assert_eq!(workspaces[0].folders[0].requests.len(), 1);
        assert_eq!(workspaces[0].folders[0].requests[0].id, "req-1");
        assert_eq!(
            workspaces[0].folders[0].requests[0].folder_id.as_deref(),
            Some("fld-1")
        );

        // 2. Move request back from folder to workspace root
        let moved_back = move_request(&mut workspaces, "req-1", "ws-test", None);
        assert!(moved_back);
        assert_eq!(workspaces[0].requests.len(), 1);
        assert_eq!(workspaces[0].folders[0].requests.len(), 0);
        assert_eq!(workspaces[0].requests[0].id, "req-1");
        assert_eq!(workspaces[0].requests[0].folder_id, None);
    }

    #[test]
    fn test_move_folder_and_prevent_cycles() {
        let mut workspaces = vec![HttpWorkspace {
            openapi_source: None,
            auth: None,
            id: "ws-test".to_string(),
            name: "Test Workspace".to_string(),
            requests: vec![],
            folders: vec![
                HttpFolder {
                    auth: None,
                    id: "fld-parent".to_string(),
                    name: "Parent Folder".to_string(),
                    parent_folder_id: None,
                    requests: vec![],
                    children: vec![HttpFolder {
                        auth: None,
                        id: "fld-child".to_string(),
                        name: "Child Folder".to_string(),
                        parent_folder_id: Some("fld-parent".to_string()),
                        requests: vec![],
                        children: vec![],
                        repo_url: None,
                    }],
                    repo_url: None,
                },
                HttpFolder {
                    auth: None,
                    id: "fld-sibling".to_string(),
                    name: "Sibling Folder".to_string(),
                    parent_folder_id: None,
                    requests: vec![],
                    children: vec![],
                    repo_url: None,
                },
            ],
            environments: vec![],
        }];

        // 1. Moving folder into itself must fail
        assert!(!move_folder(
            &mut workspaces,
            "fld-parent",
            "ws-test",
            Some("fld-parent")
        ));

        // 2. Moving parent folder into its descendant must fail
        assert!(!move_folder(
            &mut workspaces,
            "fld-parent",
            "ws-test",
            Some("fld-child")
        ));

        // 3. Moving child folder to sibling folder must succeed
        let moved = move_folder(&mut workspaces, "fld-child", "ws-test", Some("fld-sibling"));
        assert!(moved);
        assert_eq!(workspaces[0].folders[0].children.len(), 0);
        assert_eq!(workspaces[0].folders[1].children.len(), 1);
        assert_eq!(workspaces[0].folders[1].children[0].id, "fld-child");

        // 4. Moving child folder to workspace root must succeed
        let moved_root = move_folder(&mut workspaces, "fld-child", "ws-test", None);
        assert!(moved_root);
        assert_eq!(workspaces[0].folders.len(), 3);
        assert_eq!(workspaces[0].folders[2].id, "fld-child");
        assert_eq!(workspaces[0].folders[2].parent_folder_id, None);
    }

    #[test]
    fn test_http_workspace_serde_defaults() {
        // Minimal workspace JSON without folders, environments, requests
        let json = r#"{"id":"ws_minimal","name":"Minimal Collection"}"#;
        let ws: HttpWorkspace =
            serde_json::from_str(json).expect("Should deserialize with defaults");
        assert_eq!(ws.id, "ws_minimal");
        assert_eq!(ws.name, "Minimal Collection");
        assert!(ws.requests.is_empty());
        assert!(ws.folders.is_empty());
        assert!(ws.environments.is_empty());

        // Minimal saved request JSON
        let req_json = r#"{"id":"req_min","workspace_id":"ws_minimal"}"#;
        let req: SavedRequest =
            serde_json::from_str(req_json).expect("Should deserialize with defaults");
        assert_eq!(req.id, "req_min");
        assert_eq!(req.workspace_id, "ws_minimal");
        assert_eq!(req.name, "");
        assert_eq!(req.url, "");
        assert_eq!(req.display_name(), "Untitled Request");
    }

    #[test]
    fn test_create_workspace_and_add_request() {
        let mut workspaces = Vec::new();
        let ws = create_workspace(&mut workspaces, "Test API");
        assert_eq!(workspaces.len(), 1);
        assert_eq!(ws.name, "Test API");
        assert!(ws.id.starts_with("ws_"));

        let req = SavedRequest {
            id: "req-123".to_string(),
            workspace_id: ws.id.clone(),
            folder_id: None,
            name: "Get Users".to_string(),
            url: "https://example.com/api/v1/users".to_string(),
            ..Default::default()
        };

        workspaces[0].requests.push(req.clone());
        assert_eq!(workspaces[0].requests.len(), 1);
        assert_eq!(workspaces[0].requests[0].display_name(), "Get Users");
    }

    fn ex(name: &str, status: u16, is_default: bool) -> SavedExample {
        SavedExample {
            id: format!("ex_{name}"),
            name: name.into(),
            status,
            is_default,
            ..Default::default()
        }
    }

    #[test]
    fn old_collections_load_without_examples() {
        let json = r#"{"id":"r1","workspace_id":"ws","name":"List","url":"{{base_url}}/users","method":"GET"}"#;
        let req: SavedRequest = serde_json::from_str(json).expect("request lama");
        assert!(req.examples.is_empty());
        let out = serde_json::to_string(&req).expect("serialize");
        assert!(!out.contains("examples"), "{out}");
    }

    #[test]
    fn example_from_response_drops_secret_headers() {
        let headers = vec![
            ("Set-Cookie".to_string(), "sid=1".to_string()),
            ("Authorization".to_string(), "Bearer x".to_string()),
            ("X-Api-Key".to_string(), "k".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let e = example_from_response("200 OK", 200, &headers, "{\"a\":1}");
        assert_eq!(
            e.headers,
            vec![("Content-Type".to_string(), "application/json".to_string())]
        );
        assert_eq!(e.status, 200);
        assert_eq!(e.body, "{\"a\":1}");
        assert_eq!(e.name, "200 OK");
        assert!(e.id.starts_with("ex_"));
        assert!(e.saved_at.is_some());
    }

    #[test]
    fn default_example_prefers_flag() {
        let mut req = SavedRequest::default();
        assert!(default_example(&req).is_none());
        req.examples = vec![ex("a", 200, false), ex("b", 404, true)];
        assert_eq!(default_example(&req).map(|e| e.name.as_str()), Some("b"));
        req.examples[1].is_default = false;
        assert_eq!(default_example(&req).map(|e| e.name.as_str()), Some("a"));
    }

    #[test]
    fn update_request_keeps_examples() {
        let mut req = SavedRequest {
            examples: vec![ex("a", 200, true)],
            ..Default::default()
        };
        let state = HttpClientState {
            url: "http://x/y".into(),
            ..Default::default()
        };
        update_request_from_state(&mut req, &state);
        assert_eq!(req.url, "http://x/y");
        assert_eq!(req.examples.len(), 1);
    }

    #[test]
    fn add_example_sets_single_default() {
        let mut ws = vec![HttpWorkspace {
            id: "ws".into(),
            name: "W".into(),
            folders: vec![HttpFolder {
                id: "f".into(),
                name: "F".into(),
                children: vec![HttpFolder {
                    id: "g".into(),
                    name: "G".into(),
                    requests: vec![SavedRequest {
                        id: "r".into(),
                        workspace_id: "ws".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }];
        // Contoh pertama otomatis default.
        add_example(&mut ws, "ws", "r", ex("a", 200, false), false).expect("a");
        add_example(&mut ws, "ws", "r", ex("b", 404, false), false).expect("b");
        let r = &ws[0].folders[0].children[0].requests[0];
        assert!(r.examples[0].is_default && !r.examples[1].is_default);
        add_example(&mut ws, "ws", "r", ex("c", 500, false), true).expect("c");
        let r = &ws[0].folders[0].children[0].requests[0];
        let defaults: Vec<_> = r.examples.iter().filter(|e| e.is_default).collect();
        assert_eq!(defaults.len(), 1);
        assert_eq!(defaults[0].name, "c");
        assert_eq!(
            add_example(&mut ws, "ws", "nope", ex("d", 200, false), false),
            Err("Request not found".to_string())
        );
    }
}
