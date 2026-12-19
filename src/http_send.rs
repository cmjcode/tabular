//! Kirim request HTTP tanpa UI. Dipakai HTTP client (tab request) dan runner
//! integration test, supaya keduanya mengirim request dengan cara yang sama.

use crate::http_collection::SavedRequest;
use crate::models::structs::{
    HttpAuthType, HttpBodyType, HttpClientResponse, HttpClientState, HttpMethod,
};

/// Data satu request, sudah terlepas dari state UI.
#[derive(Debug, Clone, Default)]
pub struct RequestSpec {
    pub url: String,
    pub method: HttpMethod,
    pub body_type: HttpBodyType,
    pub body_text: String,
    /// Body GraphQL bila `body_type == GraphQL` dan query terisi; `None` =
    /// `body_text` dikirim apa adanya.
    pub graphql: Option<crate::graphql::GraphqlBody>,
    /// Field form yang aktif dan bernama.
    pub form_data: Vec<(String, String)>,
    /// File body "Binary".
    pub body_file: Option<std::path::PathBuf>,
    /// Bagian file multipart yang aktif dan bernama: (nama field, path).
    pub form_files: Vec<(String, std::path::PathBuf)>,
    /// Query param yang aktif dan bernama.
    pub params: Vec<(String, String)>,
    /// Header yang aktif dan bernama.
    pub headers: Vec<(String, String)>,
    pub auth_type: HttpAuthType,
    pub bearer_token: String,
    pub basic_user: String,
    pub basic_pass: String,
    pub api_key_name: String,
    pub api_key_value: String,
    pub api_key_in_header: bool,
    /// Konfigurasi jenis auth lain (X-Internal-Token, OAuth, AWS, ...).
    pub auth: crate::http_auth::HttpAuthExtra,
}

/// URL WebSocket: http→ws, https→wss; ws/wss dibiarkan. URL tanpa skema
/// diberi `ws://`.
pub(crate) fn normalize_ws_url(url: &str) -> String {
    let t = url.trim();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("https://") {
        format!("wss://{}", &t["https://".len()..])
    } else if lower.starts_with("http://") {
        format!("ws://{}", &t["http://".len()..])
    } else if !t.is_empty() && !lower.contains("://") {
        format!("ws://{t}")
    } else {
        t.to_string()
    }
}

/// Body GraphQL yang dikirim: hanya untuk body GraphQL dengan query terisi
/// (termasuk request lama yang query-nya masih di `body_text`).
fn graphql_for(
    body_type: &HttpBodyType,
    graphql: &crate::graphql::GraphqlBody,
    body_text: &str,
) -> Option<crate::graphql::GraphqlBody> {
    if *body_type != HttpBodyType::GraphQL {
        return None;
    }
    let g = crate::graphql::GraphqlBody::effective(graphql, body_text);
    (!g.query.trim().is_empty()).then_some(g)
}

fn enabled(rows: &[(String, String, bool)]) -> Vec<(String, String)> {
    rows.iter()
        .filter(|(k, _, en)| *en && !k.is_empty())
        .map(|(k, v, _)| (k.clone(), v.clone()))
        .collect()
}

fn enabled_files(rows: &[(String, std::path::PathBuf, bool)]) -> Vec<(String, std::path::PathBuf)> {
    rows.iter()
        .filter(|(k, _, on)| *on && !k.trim().is_empty())
        .map(|(k, p, _)| (k.clone(), p.clone()))
        .collect()
}

/// Buka file upload untuk dikirim sebagai stream; pesan error menyebut path.
fn open_upload(path: &std::path::Path) -> Result<(reqwest::Body, u64), String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("Cannot read upload file {}: {e}", path.display()))?;
    let len = file
        .metadata()
        .map_err(|e| format!("Cannot read upload file {}: {e}", path.display()))?
        .len();
    Ok((reqwest::Body::from(tokio::fs::File::from_std(file)), len))
}

/// (workspace_id, folder_id) tempat request tab ini berada sekarang: lewat id
/// request di `workspaces` (mengikuti pemindahan), lalu lingkup saat dibuka,
/// lalu id simpan tab. `None` = request belum ada di collection mana pun.
pub fn state_auth_scope(
    state: &HttpClientState,
    workspaces: &[crate::http_collection::HttpWorkspace],
) -> Option<(String, Option<String>)> {
    if let Some(req) = state
        .saved_request_id
        .as_deref()
        .and_then(|id| crate::http_collection::find_request(workspaces, id))
    {
        return Some((req.workspace_id.clone(), req.folder_id.clone()));
    }
    if let Some(scope) = &state.inherit_scope {
        return Some(scope.clone());
    }
    state
        .saved_workspace_id
        .clone()
        .map(|ws| (ws, state.saved_folder_id.clone()))
}

/// Auth induk (beserta nama sumbernya) untuk request tab ini di `workspaces`.
pub fn state_parent_auth<'a>(
    state: &HttpClientState,
    workspaces: &'a [crate::http_collection::HttpWorkspace],
) -> Option<(String, &'a crate::http_collection::ParentAuth)> {
    let (ws_id, folder_id) = state_auth_scope(state, workspaces)?;
    let ws = workspaces.iter().find(|w| w.id == ws_id)?;
    crate::http_collection::resolve_parent_auth_source(ws, folder_id.as_deref())
}

/// Hitung ulang auth induk tab dari collection terkini milik aplikasi.
/// Dipanggil tiap frame oleh tab request; hanya menyalin bila request
/// memilih "Inherit from Parent".
pub fn refresh_live_parent_auth(
    state: &mut HttpClientState,
    collections: &[crate::http_collection::HttpWorkspace],
) {
    let live = if state.auth_type == HttpAuthType::InheritParent {
        state_parent_auth(state, collections).map(|(src, a)| (src, a.clone()))
    } else {
        None
    };
    state.live_parent_auth = Some(live);
}

impl RequestSpec {
    /// Spec dari tab request. "Inherit from Parent" diselesaikan dengan
    /// folder/collection tempat request ini tersimpan.
    pub fn from_state(state: &HttpClientState) -> Self {
        let raw = Self::from_state_raw(state);
        match &state.live_parent_auth {
            Some(live) => raw.with_parent_auth(live.as_ref().map(|(_, a)| a)),
            // Belum dihitung dari collection aplikasi (headless/tes): pakai
            // salinan collection di state.
            None => {
                raw.with_parent_auth(state_parent_auth(state, &state.workspaces).map(|(_, a)| a))
            }
        }
    }

    /// Terapkan auth induk bila spec memilih "Inherit from Parent"; tanpa
    /// induk menjadi `NoAuth`. Auth milik spec sendiri tidak diubah.
    pub fn with_parent_auth(mut self, parent: Option<&crate::http_collection::ParentAuth>) -> Self {
        if self.auth_type != HttpAuthType::InheritParent {
            return self;
        }
        match parent {
            Some(p) => {
                self.auth_type = p.auth_type.clone();
                self.bearer_token = p.bearer_token.clone();
                self.basic_user = p.basic_user.clone();
                self.basic_pass = p.basic_pass.clone();
                self.api_key_name = p.api_key_name.clone();
                self.api_key_value = p.api_key_value.clone();
                self.api_key_in_header = p.api_key_in_header;
                self.auth = p.auth.clone();
            }
            None => self.auth_type = HttpAuthType::NoAuth,
        }
        self
    }

    fn from_state_raw(state: &HttpClientState) -> Self {
        Self {
            url: state.url.clone(),
            method: state.method.clone(),
            body_type: state.body_type.clone(),
            body_text: state.body_text.clone(),
            graphql: graphql_for(&state.body_type, &state.graphql, &state.body_text),
            form_data: enabled(&state.form_data),
            body_file: state.body_file.clone(),
            form_files: enabled_files(&state.form_files),
            params: enabled(&state.params),
            headers: enabled(&state.headers),
            auth_type: state.auth_type.clone(),
            bearer_token: state.bearer_token.clone(),
            basic_user: state.basic_user.clone(),
            basic_pass: state.basic_pass.clone(),
            api_key_name: state.api_key_name.clone(),
            api_key_value: state.api_key_value.clone(),
            api_key_in_header: state.api_key_in_header,
            auth: state.auth.clone(),
        }
    }

    pub fn from_saved(req: &SavedRequest) -> Self {
        Self {
            url: req.url.clone(),
            method: req.method.clone(),
            body_type: req.body_type.clone(),
            body_text: req.body_text.clone(),
            graphql: graphql_for(&req.body_type, &req.graphql, &req.body_text),
            form_data: enabled(&req.form_data),
            body_file: req.body_file.clone(),
            form_files: enabled_files(&req.form_files),
            params: enabled(&req.params),
            headers: enabled(&req.headers),
            auth_type: req.auth_type.clone(),
            bearer_token: req.bearer_token.clone(),
            basic_user: req.basic_user.clone(),
            basic_pass: req.basic_pass.clone(),
            api_key_name: req.api_key_name.clone(),
            api_key_value: req.api_key_value.clone(),
            api_key_in_header: req.api_key_in_header,
            auth: req.auth.clone(),
        }
    }

    /// Ganti `{{KEY}}` yang dikenal di semua bagian request dengan nilai dari
    /// environment project. Placeholder yang tidak dikenal dibiarkan.
    pub fn with_vars(mut self, vars: &std::collections::HashMap<String, String>) -> Self {
        // Tanpa early return untuk `vars` kosong: variabel dinamis tetap harus
        // diisi. `substitute` sendiri langsung kembali bila teks tanpa `{{`.
        let sub = |s: &str| crate::http_tests::substitute(s, vars);
        let rows = |r: &[(String, String)]| -> Vec<(String, String)> {
            r.iter().map(|(k, v)| (sub(k), sub(v))).collect()
        };
        self.url = sub(&self.url);
        self.body_text = sub(&self.body_text);
        // Substitusi sebelum cek JSON variables (cek ada di `build_request`).
        if let Some(g) = self.graphql.as_mut() {
            g.map_text(sub);
        }
        self.form_data = rows(&self.form_data);
        self.params = rows(&self.params);
        self.headers = rows(&self.headers);
        self.bearer_token = sub(&self.bearer_token);
        self.basic_user = sub(&self.basic_user);
        self.basic_pass = sub(&self.basic_pass);
        self.api_key_name = sub(&self.api_key_name);
        self.api_key_value = sub(&self.api_key_value);
        self.auth.map_text(sub);
        self
    }

    /// Terapkan host dari API environment aktif ke `self.url` bila ada.
    pub fn with_env_host(mut self, host: Option<&str>) -> Self {
        if let Some(h) = host
            && !h.trim().is_empty()
        {
            self.url = crate::http_env::apply_host_to_url(&self.url, h);
        }
        self
    }

    /// URL lengkap dengan query param (dan API key bila dikirim lewat query).
    pub fn full_url(&self) -> String {
        let mut full_url = self.url.clone();
        let mut push = |q: String| {
            full_url.push(if full_url.contains('?') { '&' } else { '?' });
            full_url.push_str(&q);
        };
        if !self.params.is_empty() {
            push(
                self.params
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        if matches!(self.auth_type, HttpAuthType::ApiKey) && !self.api_key_in_header {
            push(format!("{}={}", self.api_key_name, self.api_key_value));
        }
        full_url
    }
}

fn failed(error: String, time_ms: u128) -> HttpClientResponse {
    HttpClientResponse {
        status: 0,
        status_text: String::new(),
        body: String::new(),
        headers: Vec::new(),
        time_ms,
        size_bytes: 0,
        error: Some(error),
        ..Default::default()
    }
}

/// Batas byte body respons yang dibaca; sisanya dibuang dan respons ditandai
/// `truncated`.
pub const MAX_BODY_BYTES: usize = 50 * 1024 * 1024;

/// Body biner (lihat [`keep_raw_bytes`]) hanya disalin sebagai teks sampai
/// batas ini; byte lengkapnya ada di `body_bytes`.
pub const TEXT_PREVIEW_BYTES: usize = 64 * 1024;

/// Baca body per potong sampai `cap` byte. Mengembalikan `(byte, terpotong)`;
/// `terpotong` true bila server masih mengirim data setelah batas tercapai.
/// Memori tidak tumbuh melewati `cap` karena potongan sisanya tidak disimpan.
pub(crate) async fn read_body(
    mut resp: reqwest::Response,
    cap: usize,
) -> Result<(Vec<u8>, bool), reqwest::Error> {
    // Kapasitas awal dari Content-Length (dibatasi cap) agar Vec tidak
    // tumbuh berlipat untuk body besar.
    let hint = resp.content_length().unwrap_or(0).min(cap as u64) as usize;
    let mut out: Vec<u8> = Vec::with_capacity(hint);
    while let Some(chunk) = resp.chunk().await? {
        let room = cap - out.len();
        if chunk.len() > room {
            out.extend_from_slice(&chunk[..room]);
            return Ok((out, true));
        }
        out.extend_from_slice(&chunk);
        if out.len() == cap {
            // Tepat di batas: cek apakah masih ada data.
            let more = resp.chunk().await?;
            return Ok((out, more.is_some_and(|c| !c.is_empty())));
        }
    }
    Ok((out, false))
}

/// Simpan salinan byte mentah bila body bukan teks: gambar, PDF,
/// octet-stream, atau byte yang bukan UTF-8 valid.
pub(crate) fn keep_raw_bytes(content_type: &str, bytes: &[u8]) -> bool {
    let ct = content_type.trim().to_ascii_lowercase();
    ct.starts_with("image/")
        || ct.starts_with("application/pdf")
        || ct.starts_with("application/octet-stream")
        || std::str::from_utf8(bytes).is_err()
}

/// Susun `reqwest::Request` dari spec: method, URL, header, body, dan header
/// auth statis, ditambah `extra_headers` (mis. hasil handshake). Bisa dipanggil
/// berulang untuk auth yang butuh lebih dari satu kali kirim.
pub(crate) fn build_request(
    client: &reqwest::Client,
    spec: &RequestSpec,
    extra_headers: &[(String, String)],
) -> Result<reqwest::Request, String> {
    let full_url = spec.full_url();
    let mut req_builder = match spec.method {
        HttpMethod::GET => client.get(&full_url),
        HttpMethod::POST => client.post(&full_url),
        HttpMethod::PUT => client.put(&full_url),
        HttpMethod::DELETE => client.delete(&full_url),
        HttpMethod::PATCH => client.patch(&full_url),
        HttpMethod::HEAD => client.head(&full_url),
        HttpMethod::OPTIONS => client.request(reqwest::Method::OPTIONS, &full_url),
    };

    for (k, v) in &spec.headers {
        req_builder = req_builder.header(k.as_str(), v.as_str());
    }
    for (k, v) in crate::http_auth::static_headers(spec)? {
        req_builder = req_builder.header(k.as_str(), v.as_str());
    }
    for (k, v) in extra_headers {
        req_builder = req_builder.header(k.as_str(), v.as_str());
    }

    req_builder = match &spec.body_type {
        HttpBodyType::Json => req_builder
            .header("Content-Type", "application/json")
            .body(spec.body_text.clone()),
        HttpBodyType::GraphQL => {
            // Variables tidak valid menghentikan kirim sebelum ada koneksi.
            let body = match &spec.graphql {
                Some(g) => g.to_json_body()?,
                None => spec.body_text.clone(),
            };
            req_builder
                .header("Content-Type", "application/json")
                .body(body)
        }
        HttpBodyType::Xml => req_builder
            .header("Content-Type", "application/xml")
            .body(spec.body_text.clone()),
        HttpBodyType::OtherText => req_builder.body(spec.body_text.clone()),
        HttpBodyType::UrlEncoded => req_builder.form(&spec.form_data),
        HttpBodyType::MultiPart => {
            let mut form = reqwest::multipart::Form::new();
            for (k, v) in spec.form_data.iter().cloned() {
                form = form.text(k, v);
            }
            for (k, path) in &spec.form_files {
                let (body, len) = open_upload(path)?;
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_string());
                let part = reqwest::multipart::Part::stream_with_length(body, len)
                    .file_name(file_name)
                    .mime_str("application/octet-stream")
                    .map_err(|e| e.to_string())?;
                form = form.part(k.clone(), part);
            }
            req_builder.multipart(form)
        }
        HttpBodyType::BinaryFile => {
            let path = spec
                .body_file
                .as_deref()
                .ok_or("Choose a file to send as the binary body")?;
            let (body, len) = open_upload(path)?;
            let has_type = spec
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
            if !has_type {
                req_builder = req_builder.header("Content-Type", "application/octet-stream");
            }
            req_builder
                .header("Content-Length", len.to_string())
                .body(body)
        }
        HttpBodyType::NoBody => req_builder,
    };
    req_builder.build().map_err(|e| e.to_string())
}

/// Kirim satu request dengan klien milik pemanggil (mis. Security Audit).
/// Tidak pernah panic; kegagalan jaringan menjadi `HttpClientResponse::error`.
pub async fn send(client: &reqwest::Client, spec: RequestSpec) -> HttpClientResponse {
    send_inner(
        client,
        spec,
        &crate::http_client_config::ClientSettings::default(),
        None,
    )
    .await
}

async fn send_inner(
    client: &reqwest::Client,
    spec: RequestSpec,
    settings: &crate::http_client_config::ClientSettings,
    probe: Option<&crate::http_timing::TimingProbe>,
) -> HttpClientResponse {
    let start = std::time::Instant::now();
    match crate::http_auth::execute(client, &spec, settings).await {
        Ok(crate::http_auth::Executed {
            response,
            oauth_update,
        }) => {
            let headers_at = std::time::Instant::now();
            let status = response.status().as_u16();
            let status_text = response
                .status()
                .canonical_reason()
                .unwrap_or("")
                .to_string();
            let headers: Vec<(String, String)> = response
                .headers()
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("<binary>").to_string()))
                .collect();
            let content_type = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let (bytes, truncated) = match read_body(response, MAX_BODY_BYTES).await {
                Ok(r) => r,
                Err(e) => {
                    let msg = if e.is_timeout() {
                        crate::http_client_config::describe_send_error(&e, settings)
                    } else {
                        format!("Reading the response body failed: {e}")
                    };
                    return failed(msg, start.elapsed().as_millis());
                }
            };
            let timing = probe.map(|p| {
                crate::http_timing::finish(p, start, headers_at, std::time::Instant::now())
            });
            let size_bytes = bytes.len();
            // Body biner: byte dipindah (tanpa salin) ke Arc, teksnya hanya
            // cuplikan. Body teks: UTF-8 valid, jadi String dibuat tanpa salin.
            let (body, body_bytes) = if keep_raw_bytes(&content_type, &bytes) {
                let preview = String::from_utf8_lossy(&bytes[..size_bytes.min(TEXT_PREVIEW_BYTES)])
                    .into_owned();
                (preview, Some(std::sync::Arc::new(bytes)))
            } else {
                let text = String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                (text, None)
            };
            HttpClientResponse {
                status,
                status_text,
                size_bytes,
                body,
                headers,
                time_ms: start.elapsed().as_millis(),
                error: None,
                body_bytes,
                truncated,
                timing,
                json: None,
                history_entry: None,
                oauth_update,
            }
        }
        Err(e) => failed(e, start.elapsed().as_millis()),
    }
}

/// Klien HTTP standar Tabular (sertifikat tetap diverifikasi).
pub fn default_client() -> reqwest::Client {
    reqwest::Client::builder()
        .danger_accept_invalid_certs(false)
        .build()
        .unwrap_or_default()
}

/// Konteks satu kirim: pengaturan klien dan jar cookie (opsional).
#[derive(Clone, Default)]
pub struct SendContext {
    pub settings: std::sync::Arc<crate::http_client_config::ClientSettings>,
    pub jar: Option<std::sync::Arc<crate::http_cookies::CollectionJar>>,
}

impl SendContext {
    /// Pengaturan dari `http_client.json`, tanpa jar (dipakai suite, CLI).
    pub fn from_disk() -> Self {
        Self {
            settings: std::sync::Arc::new(crate::http_client_config::ClientSettings::load()),
            jar: None,
        }
    }
}

/// Kirim lewat klien yang dibangun dari `ctx` untuk URL ini. Galat
/// pengaturan (proxy, sertifikat) menggagalkan kirim sebelum ada koneksi.
pub async fn send_with(ctx: &SendContext, spec: RequestSpec) -> HttpClientResponse {
    let mut builder = match ctx.settings.builder_for(&spec.full_url()) {
        Ok(b) => b,
        Err(e) => return failed(e, 0),
    };
    if let Some(jar) = &ctx.jar {
        builder = builder.cookie_provider(jar.clone());
    }
    let probe = crate::http_timing::TimingProbe::default();
    builder = builder
        .dns_resolver(probe.resolver())
        .connector_layer(probe.layer());
    let client = match builder.build() {
        Ok(c) => c,
        Err(e) => return failed(format!("Could not build the HTTP client: {e}"), 0),
    };
    send_inner(&client, spec, &ctx.settings, Some(&probe)).await
}

/// [`send_with`] dari thread biasa, di runtime bersama proses.
pub fn send_blocking_with(ctx: &SendContext, spec: RequestSpec) -> HttpClientResponse {
    let ctx = ctx.clone();
    crate::runtime::block_on(async move { send_with(&ctx, spec).await })
        .unwrap_or_else(|| failed("Could not start HTTP runtime".to_string(), 0))
}

/// Satu klien reqwest yang dipakai bersama banyak request ke URL yang sama
/// (langkah load): koneksi dipakai ulang, pengaturan dan keychain dibaca
/// sekali. Tanpa probe timing karena probe hanya berlaku per klien.
#[derive(Clone)]
pub struct SharedClient {
    client: reqwest::Client,
    settings: std::sync::Arc<crate::http_client_config::ClientSettings>,
}

impl SharedClient {
    /// Bangun klien dari `ctx` untuk `url` (proxy, TLS per host, jar).
    pub fn build(ctx: &SendContext, url: &str) -> Result<Self, String> {
        let mut builder = ctx.settings.builder_for(url)?;
        if let Some(jar) = &ctx.jar {
            builder = builder.cookie_provider(jar.clone());
        }
        let client = builder
            .build()
            .map_err(|e| format!("Could not build the HTTP client: {e}"))?;
        Ok(Self {
            client,
            settings: ctx.settings.clone(),
        })
    }

    /// Kirim satu request lewat klien bersama dari thread biasa.
    pub fn send_blocking(&self, spec: RequestSpec) -> HttpClientResponse {
        crate::runtime::block_on(send_inner(&self.client, spec, &self.settings, None))
            .unwrap_or_else(|| failed("Could not start HTTP runtime".to_string(), 0))
    }
}

/// Kirim satu request dari thread biasa dengan pengaturan dari disk dan
/// tanpa jar cookie (suite memakai ekstrak `cookie:` sendiri).
pub fn send_blocking(spec: RequestSpec) -> HttpClientResponse {
    send_blocking_with(&SendContext::from_disk(), spec)
}

/// Keadaan jaringan HTTP milik aplikasi: pengaturan klien aktif dan semua
/// jar cookie sesi ini.
#[derive(Clone, Default)]
pub struct HttpNet {
    pub settings: std::sync::Arc<crate::http_client_config::ClientSettings>,
    pub jars: std::sync::Arc<crate::http_cookies::CookieJars>,
}

impl HttpNet {
    /// Kunci jar dan konteks kirim untuk request di koleksi `workspace_id`.
    pub fn context_for(&self, workspace_id: Option<&str>) -> (String, SendContext) {
        let key = crate::http_cookies::jar_key(workspace_id);
        let ctx = SendContext {
            settings: self.settings.clone(),
            jar: Some(self.jars.jar(&key)),
        };
        (key, ctx)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn with_vars_expands_dynamic_without_env() {
        let state = HttpClientState {
            url: "http://h/{{$timestamp}}".into(),
            ..Default::default()
        };
        let spec = RequestSpec::from_state(&state).with_vars(&Default::default());
        assert!(!spec.url.contains("{{"), "{}", spec.url);
        assert!(
            spec.url
                .trim_start_matches("http://h/")
                .parse::<i64>()
                .is_ok()
        );
    }

    #[test]
    fn with_vars_substitutes_all_parts() {
        let state = HttpClientState {
            url: "{{BASE_URL}}/users".into(),
            headers: vec![("Authorization".into(), "Bearer {{TOKEN}}".into(), true)],
            ..Default::default()
        };
        let vars: std::collections::HashMap<String, String> = [
            ("BASE_URL".to_string(), "https://api.dev".to_string()),
            ("TOKEN".to_string(), "t0k".to_string()),
        ]
        .into();
        let spec = RequestSpec::from_state(&state).with_vars(&vars);
        assert_eq!(spec.url, "https://api.dev/users");
        assert_eq!(spec.headers[0].1, "Bearer t0k");
        let untouched = RequestSpec::from_state(&state).with_vars(&Default::default());
        assert_eq!(untouched.url, "{{BASE_URL}}/users");
    }

    use super::*;

    fn spec(auth_type: HttpAuthType) -> RequestSpec {
        RequestSpec {
            url: "http://h/x".into(),
            auth_type,
            ..Default::default()
        }
    }

    #[test]
    fn inherit_spec_takes_parent_auth_and_falls_back_to_no_auth() {
        let parent = crate::http_collection::ParentAuth {
            auth_type: HttpAuthType::BearerToken,
            bearer_token: "T".into(),
            ..Default::default()
        };
        let inherited = spec(HttpAuthType::InheritParent).with_parent_auth(Some(&parent));
        let headers = crate::http_auth::static_headers(&inherited).unwrap();
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer T")
        );

        let none = spec(HttpAuthType::InheritParent).with_parent_auth(None);
        assert_eq!(none.auth_type, HttpAuthType::NoAuth);

        let own = spec(HttpAuthType::BasicAuth).with_parent_auth(Some(&parent));
        assert_eq!(own.auth_type, HttpAuthType::BasicAuth);
    }

    /// ws(auth Bearer "W") > fa(Basic u) > request r (Inherit); fb tanpa auth.
    fn live_collection() -> crate::http_collection::HttpWorkspace {
        use crate::http_collection::{HttpFolder, HttpWorkspace, ParentAuth};
        let req = SavedRequest {
            id: "r".into(),
            workspace_id: "ws".into(),
            folder_id: Some("fa".into()),
            url: "http://h".into(),
            auth_type: HttpAuthType::InheritParent,
            ..Default::default()
        };
        HttpWorkspace {
            id: "ws".into(),
            name: "WS".into(),
            auth: Some(ParentAuth {
                auth_type: HttpAuthType::BearerToken,
                bearer_token: "W".into(),
                ..Default::default()
            }),
            folders: vec![
                HttpFolder {
                    id: "fa".into(),
                    name: "A".into(),
                    auth: Some(ParentAuth {
                        auth_type: HttpAuthType::BasicAuth,
                        basic_user: "u".into(),
                        ..Default::default()
                    }),
                    requests: vec![req],
                    ..Default::default()
                },
                HttpFolder {
                    id: "fb".into(),
                    name: "B".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn opening_from_collection_then_send_uses_live_parent_auth() {
        let ws = live_collection();
        let req = ws.folders[0].requests[0].clone();
        let mut state = HttpClientState::default();
        crate::http_collection::apply_saved_request(&req, &mut state);
        assert!(state.workspaces.is_empty());
        refresh_live_parent_auth(&mut state, std::slice::from_ref(&ws));
        let spec = RequestSpec::from_state(&state);
        assert_eq!(spec.auth_type, HttpAuthType::BasicAuth);
        assert_eq!(spec.basic_user, "u");
    }

    #[test]
    fn moved_request_follows_its_current_folder() {
        let mut ws = live_collection();
        let req = ws.folders[0].requests.remove(0);
        let mut state = HttpClientState::default();
        crate::http_collection::apply_saved_request(&req, &mut state);
        state.saved_request_id = Some("r".into());
        // Dipindah ke folder B (tanpa auth): mewarisi collection.
        let mut moved = req.clone();
        moved.folder_id = Some("fb".into());
        ws.folders[1].requests.push(moved);
        refresh_live_parent_auth(&mut state, std::slice::from_ref(&ws));
        assert_eq!(RequestSpec::from_state(&state).bearer_token, "W");
    }

    #[test]
    fn step_tab_without_saved_ids_still_inherits() {
        let ws = live_collection();
        let mut state = HttpClientState::default();
        crate::http_collection::apply_saved_request(&ws.folders[0].requests[0], &mut state);
        state.saved_request_id = None;
        state.saved_workspace_id = None;
        state.saved_folder_id = None;
        refresh_live_parent_auth(&mut state, std::slice::from_ref(&ws));
        assert_eq!(
            RequestSpec::from_state(&state).auth_type,
            HttpAuthType::BasicAuth
        );
    }

    #[test]
    fn live_collection_wins_over_stale_tab_copy() {
        let ws = live_collection();
        let mut state = HttpClientState::default();
        crate::http_collection::apply_saved_request(&ws.folders[0].requests[0], &mut state);
        state.workspaces = vec![ws];
        // Auth folder dan collection dihapus di sidebar.
        let mut live = live_collection();
        live.auth = None;
        live.folders[0].auth = None;
        refresh_live_parent_auth(&mut state, std::slice::from_ref(&live));
        assert_eq!(
            RequestSpec::from_state(&state).auth_type,
            HttpAuthType::NoAuth
        );
    }

    #[test]
    fn inherit_from_state_uses_saved_folder_of_the_tab() {
        let ws = crate::http_collection::HttpWorkspace {
            id: "ws".into(),
            auth: Some(crate::http_collection::ParentAuth {
                auth_type: HttpAuthType::ApiKey,
                api_key_name: "X-Key".into(),
                api_key_value: "k".into(),
                api_key_in_header: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let state = HttpClientState {
            url: "http://h".into(),
            auth_type: HttpAuthType::InheritParent,
            saved_workspace_id: Some("ws".into()),
            workspaces: vec![ws],
            ..Default::default()
        };
        let spec = RequestSpec::from_state(&state);
        assert_eq!(spec.auth_type, HttpAuthType::ApiKey);
        assert_eq!(spec.api_key_value, "k");
    }

    #[test]
    fn full_url_appends_params_and_query_api_key() {
        let spec = RequestSpec {
            url: "http://h/x?a=1".into(),
            params: vec![("b".into(), "2".into())],
            auth_type: HttpAuthType::ApiKey,
            api_key_name: "key".into(),
            api_key_value: "v".into(),
            api_key_in_header: false,
            ..Default::default()
        };
        assert_eq!(spec.full_url(), "http://h/x?a=1&b=2&key=v");
    }

    #[test]
    fn from_saved_keeps_only_enabled_rows() {
        let req = SavedRequest {
            url: "http://h".into(),
            headers: vec![
                ("A".into(), "1".into(), true),
                ("B".into(), "2".into(), false),
                (String::new(), "x".into(), true),
            ],
            ..Default::default()
        };
        assert_eq!(
            RequestSpec::from_saved(&req).headers,
            vec![("A".into(), "1".into())]
        );
    }

    /// Server satu-koneksi yang mengembalikan (header, body) request pertama.
    /// Body dibaca lewat Content-Length atau chunked.
    fn capture_one() -> (String, std::sync::mpsc::Receiver<(String, Vec<u8>)>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/up", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let lower = head.to_ascii_lowercase();
            let mut body = Vec::new();
            if let Some(len) = lower
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
            {
                body.resize(len, 0);
                reader.read_exact(&mut body).unwrap();
            } else if lower.contains("transfer-encoding: chunked") {
                loop {
                    let mut size = String::new();
                    reader.read_line(&mut size).unwrap();
                    let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
                    let mut chunk = vec![0u8; n + 2];
                    reader.read_exact(&mut chunk).unwrap();
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
            }
            let _ = writer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            let _ = tx.send((head, body));
        });
        (url, rx)
    }

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(crate::http_collection::unique_id("tabular-upload"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn header_values<'a>(head: &'a str, name: &str) -> Vec<&'a str> {
        head.lines()
            .filter_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case(name).then(|| v.trim())
            })
            .collect()
    }

    const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    #[test]
    fn normalize_ws_url_maps_schemes() {
        assert_eq!(normalize_ws_url("http://h:8080/ws"), "ws://h:8080/ws");
        assert_eq!(normalize_ws_url("HTTPS://h/ws?a=1"), "wss://h/ws?a=1");
        assert_eq!(normalize_ws_url("ws://h/ws"), "ws://h/ws");
        assert_eq!(normalize_ws_url("wss://h/ws"), "wss://h/ws");
        assert_eq!(
            normalize_ws_url(" localhost:9000/s "),
            "ws://localhost:9000/s"
        );
        assert_eq!(normalize_ws_url(""), "");
    }

    #[test]
    fn invalid_variables_fail_before_sending() {
        let (url, rx) = capture_one();
        let resp = send_test(RequestSpec {
            url,
            method: HttpMethod::POST,
            body_type: HttpBodyType::GraphQL,
            graphql: Some(crate::graphql::GraphqlBody {
                query: "{ a }".into(),
                variables: "{ not json".into(),
                ..Default::default()
            }),
            ..Default::default()
        });
        let err = resp.error.expect("must fail");
        assert!(
            err.contains("GraphQL variables are not valid JSON: "),
            "{err}"
        );
        // Tidak ada koneksi yang dibuat.
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(300))
                .is_err()
        );
    }

    #[test]
    fn vars_substituted_before_json_check() {
        let (url, rx) = capture_one();
        let mut state = HttpClientState {
            url,
            method: HttpMethod::POST,
            body_type: HttpBodyType::GraphQL,
            ..Default::default()
        };
        state.graphql.query = "query($id: Int) { user(id: $id) { name } }".into();
        state.graphql.variables = r#"{"id": {{id}}}"#.into();
        let vars = std::collections::HashMap::from([("id".to_string(), "5".to_string())]);
        let resp = send_test(RequestSpec::from_state(&state).with_vars(&vars));
        assert_eq!(resp.error, None);
        let (head, body) = rx.recv_timeout(WAIT).unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(sent["variables"], serde_json::json!({"id": 5}));
        assert!(sent["query"].as_str().unwrap().contains("user(id: $id)"));
        assert_eq!(
            header_values(&head, "content-type"),
            vec!["application/json"]
        );
    }

    #[test]
    fn legacy_graphql_body_text_sends_once_wrapped() {
        let (url, rx) = capture_one();
        let req = SavedRequest {
            url,
            method: HttpMethod::POST,
            body_type: HttpBodyType::GraphQL,
            body_text: r#"{"query":"{ a }","variables":{"x":1}}"#.into(),
            ..Default::default()
        };
        let resp = send_test(RequestSpec::from_saved(&req));
        assert_eq!(resp.error, None);
        let (_, body) = rx.recv_timeout(WAIT).unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(sent["query"], "{ a }");
        assert_eq!(sent["variables"]["x"], 1);
    }

    #[test]
    fn binary_body_sends_file_bytes_with_content_length() {
        let (url, rx) = capture_one();
        let resp = send_test(RequestSpec {
            url,
            method: HttpMethod::POST,
            body_type: HttpBodyType::BinaryFile,
            body_file: Some(temp_file("blob.bin", &[0x00, 0xFF, 0x10])),
            ..Default::default()
        });
        assert_eq!(resp.error, None);
        let (head, body) = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(body, vec![0x00, 0xFF, 0x10]);
        assert_eq!(header_values(&head, "content-length"), vec!["3"]);
        assert_eq!(
            header_values(&head, "content-type"),
            vec!["application/octet-stream"]
        );
    }

    #[test]
    fn binary_body_keeps_user_content_type() {
        let (url, rx) = capture_one();
        let resp = send_test(RequestSpec {
            url,
            method: HttpMethod::PUT,
            body_type: HttpBodyType::BinaryFile,
            body_file: Some(temp_file("a.png", b"png")),
            headers: vec![("Content-Type".into(), "image/png".into())],
            ..Default::default()
        });
        assert_eq!(resp.error, None);
        let (head, _) = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(header_values(&head, "content-type"), vec!["image/png"]);
    }

    #[test]
    fn multipart_sends_text_and_file_parts() {
        let (url, rx) = capture_one();
        let resp = send_test(RequestSpec {
            url,
            method: HttpMethod::POST,
            body_type: HttpBodyType::MultiPart,
            form_data: vec![("name".into(), "a".into())],
            form_files: vec![("doc".into(), temp_file("hello.txt", b"hi"))],
            ..Default::default()
        });
        assert_eq!(resp.error, None);
        let (_, body) = rx.recv_timeout(WAIT).unwrap();
        let body = String::from_utf8_lossy(&body);
        assert!(
            body.contains(r#"name="doc"; filename="hello.txt""#),
            "{body}"
        );
        assert!(body.contains("\r\n\r\nhi\r\n"), "{body}");
        assert!(body.contains(r#"name="name""#), "{body}");
        assert!(body.contains("\r\n\r\na\r\n"), "{body}");
    }

    #[test]
    fn missing_upload_file_fails_before_sending() {
        let (url, rx) = capture_one();
        let missing = std::env::temp_dir().join("tabular-no-such-dir/x.bin");
        let resp = send_test(RequestSpec {
            url,
            method: HttpMethod::POST,
            body_type: HttpBodyType::BinaryFile,
            body_file: Some(missing.clone()),
            ..Default::default()
        });
        let err = resp.error.expect("must fail");
        assert!(err.contains(&missing.display().to_string()), "{err}");
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(300))
                .is_err()
        );

        let no_file = send_test(RequestSpec {
            url: "http://127.0.0.1:9/".into(),
            method: HttpMethod::POST,
            body_type: HttpBodyType::BinaryFile,
            ..Default::default()
        });
        assert!(no_file.error.unwrap().contains("Choose a file"));
    }

    #[test]
    fn send_blocking_reports_connection_errors() {
        // Port 9 (discard) di localhost hampir pasti menolak koneksi.
        let resp = send_test(RequestSpec {
            url: "http://127.0.0.1:9/".into(),
            ..Default::default()
        });
        assert_eq!(resp.status, 0);
        assert!(resp.error.is_some());
    }

    /// Server satu-koneksi: baca header request, balas `response` apa adanya,
    /// lalu tutup. Mengembalikan URL dasar `http://127.0.0.1:<port>/`.
    pub(crate) fn serve_raw(response: Vec<u8>) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let _ = writer.write_all(&response);
        });
        url
    }

    fn http_ok(content_type: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn body_over_cap_is_truncated() {
        let url = serve_raw(http_ok("text/plain", &[b'a'; 100]));
        let (bytes, truncated) = crate::runtime::block_on(async move {
            let resp = reqwest::Client::new().get(&url).send().await.unwrap();
            read_body(resp, 10).await.unwrap()
        })
        .unwrap();
        assert_eq!(bytes.len(), 10);
        assert!(truncated);
    }

    #[test]
    fn body_exactly_at_cap_is_not_truncated() {
        let url = serve_raw(http_ok("text/plain", &[b'a'; 10]));
        let (bytes, truncated) = crate::runtime::block_on(async move {
            let resp = reqwest::Client::new().get(&url).send().await.unwrap();
            read_body(resp, 10).await.unwrap()
        })
        .unwrap();
        assert_eq!(bytes.len(), 10);
        assert!(!truncated);
    }

    #[test]
    fn binary_body_keeps_raw_bytes() {
        let png = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        let url = serve_raw(http_ok("image/png", &png));
        let resp = send_test(RequestSpec {
            url,
            ..Default::default()
        });
        assert_eq!(resp.error, None);
        assert_eq!(resp.body_bytes.as_deref().map(|b| b.len()), Some(8));
        assert_eq!(resp.size_bytes, 8);
        assert!(!resp.truncated);
    }

    #[test]
    fn text_body_has_no_raw_copy() {
        let url = serve_raw(http_ok("application/json", br#"{"a":1}"#));
        let resp = send_test(RequestSpec {
            url,
            ..Default::default()
        });
        assert_eq!(resp.body, r#"{"a":1}"#);
        assert!(resp.body_bytes.is_none());
    }

    /// Server yang melayani satu koneksi per elemen `responses` berurutan;
    /// header tiap request dikirim ke channel.
    fn serve_seq(responses: Vec<Vec<u8>>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for response in responses {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let _ = tx.send(head);
                let _ = writer.write_all(&response);
            }
        });
        (url, rx)
    }

    fn set_cookie_then_ok() -> Vec<Vec<u8>> {
        vec![
            b"HTTP/1.1 200 OK\r\nSet-Cookie: sid=abc; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            http_ok("text/plain", b"ok"),
        ]
    }

    #[test]
    fn send_with_jar_replays_cookie() {
        let (url, rx) = serve_seq(set_cookie_then_ok());
        let ctx = SendContext {
            jar: Some(std::sync::Arc::new(
                crate::http_cookies::CollectionJar::new(),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let resp = send_blocking_with(
                &ctx,
                RequestSpec {
                    url: url.clone(),
                    ..Default::default()
                },
            );
            assert_eq!(resp.error, None);
        }
        let _first = rx.recv_timeout(WAIT).unwrap();
        let second = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(header_values(&second, "cookie"), vec!["sid=abc"]);
    }

    #[test]
    fn send_without_jar_sends_no_cookie() {
        let (url, rx) = serve_seq(set_cookie_then_ok());
        let ctx = SendContext::default();
        for _ in 0..2 {
            send_blocking_with(
                &ctx,
                RequestSpec {
                    url: url.clone(),
                    ..Default::default()
                },
            );
        }
        let _first = rx.recv_timeout(WAIT).unwrap();
        let second = rx.recv_timeout(WAIT).unwrap();
        assert!(header_values(&second, "cookie").is_empty(), "{second}");
    }

    #[test]
    fn builder_error_fails_before_sending() {
        let (url, rx) = serve_seq(vec![http_ok("text/plain", b"ok")]);
        let mut settings = crate::http_client_config::ClientSettings::default();
        settings.proxy.enabled = true;
        settings.proxy.url = "::not a url::".into();
        let ctx = SendContext {
            settings: std::sync::Arc::new(settings),
            jar: None,
        };
        let resp = send_blocking_with(
            &ctx,
            RequestSpec {
                url,
                ..Default::default()
            },
        );
        assert!(resp.error.unwrap().contains("Invalid proxy URL"));
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(300))
                .is_err()
        );
    }

    /// Kirim tanpa membaca `http_client.json` milik pengembang.
    fn send_test(spec: RequestSpec) -> HttpClientResponse {
        send_blocking_with(&SendContext::default(), spec)
    }

    #[test]
    fn body_read_timeout_names_the_setting() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let _ = writer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nonly-ten!!");
            let _ = writer.flush();
            std::thread::sleep(std::time::Duration::from_secs(3));
        });
        let ctx = SendContext {
            settings: std::sync::Arc::new(crate::http_client_config::ClientSettings {
                timeout_secs: 1,
                ..Default::default()
            }),
            jar: None,
        };
        let resp = send_blocking_with(
            &ctx,
            RequestSpec {
                url,
                ..Default::default()
            },
        );
        let err = resp.error.expect("timeout error");
        assert!(err.contains("timed out after 1 s"), "{err}");
    }

    #[test]
    fn binary_body_keeps_bytes_without_full_text_copy() {
        let body = vec![0xFFu8; 200_000];
        let url = serve_raw(http_ok("application/octet-stream", &body));
        let resp = send_test(RequestSpec {
            url,
            ..Default::default()
        });
        assert_eq!(resp.error, None);
        let raw = resp.body_bytes.expect("raw bytes");
        assert_eq!(raw.len(), 200_000);
        assert!(raw.iter().all(|b| *b == 0xFF));
        assert_eq!(resp.size_bytes, 200_000);
        assert!(
            resp.body.len() <= 3 * TEXT_PREVIEW_BYTES,
            "text copy is {} bytes",
            resp.body.len()
        );
    }

    #[test]
    fn keep_raw_bytes_rules() {
        assert!(keep_raw_bytes("image/png", b"x"));
        assert!(keep_raw_bytes("Application/PDF", b"x"));
        assert!(keep_raw_bytes("application/octet-stream", b"x"));
        assert!(keep_raw_bytes("text/plain", &[0xff, 0xfe]));
        assert!(!keep_raw_bytes("text/html; charset=utf-8", b"<p>"));
    }
}
