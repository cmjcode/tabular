//! Import OpenAPI 3 dan Swagger 2 menjadi collection.
//!
//! Satu workspace per spec, satu folder per tag pertama, satu request per
//! operasi. `$ref` hanya yang lokal (`#/...`); kedalaman dan siklus dibatasi
//! supaya spec yang rusak atau sengaja berulang tetap selesai.

use serde_json::{Map, Value, json};

use super::{ImportResult, as_bool, str_at};
use crate::http_auth::OAuth2Grant;
use crate::http_collection::{HttpFolder, HttpWorkspace, ParentAuth, SavedRequest, unique_id};
use crate::models::structs::{HttpAuthType, HttpBodyType, HttpMethod};

/// Batas kedalaman rantai `$ref`.
const MAX_REF_DEPTH: usize = 32;
/// Batas kedalaman contoh body dari schema.
const MAX_SAMPLE_DEPTH: usize = 8;
/// Batas jumlah node per contoh body: schema lebar yang saling merujuk
/// (fan-out) bisa meledak secara eksponensial walau kedalaman dibatasi.
const MAX_SAMPLE_NODES: usize = 5_000;

const METHODS: [(&str, HttpMethod); 7] = [
    ("get", HttpMethod::GET),
    ("post", HttpMethod::POST),
    ("put", HttpMethod::PUT),
    ("delete", HttpMethod::DELETE),
    ("patch", HttpMethod::PATCH),
    ("head", HttpMethod::HEAD),
    ("options", HttpMethod::OPTIONS),
];

/// Versi spec: menentukan cara membaca base URL, body, dan security.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavor {
    OpenApi3,
    Swagger2,
}

/// Import dokumen OpenAPI 3.
pub fn import_openapi3(doc: &Value, source_name: &str) -> Result<ImportResult, String> {
    import_spec(doc, source_name, Flavor::OpenApi3)
}

/// Import dokumen Swagger 2.
pub fn import_swagger2(doc: &Value, source_name: &str) -> Result<ImportResult, String> {
    import_spec(doc, source_name, Flavor::Swagger2)
}

/// Pengumpul peringatan tanpa duplikat.
#[derive(Default)]
struct Warnings(Vec<String>);

impl Warnings {
    fn add(&mut self, w: impl Into<String>) {
        let w = w.into();
        if !self.0.contains(&w) {
            self.0.push(w);
        }
    }
}

fn import_spec(doc: &Value, source_name: &str, flavor: Flavor) -> Result<ImportResult, String> {
    let Some(paths) = doc.get("paths").and_then(Value::as_object) else {
        return Err("The spec has no paths".into());
    };
    let mut warn = Warnings::default();
    let title = str_at(doc, &["info", "title"]).unwrap_or("").trim();
    let name = if title.is_empty() { source_name } else { title };
    let base = match flavor {
        Flavor::OpenApi3 => base_url_v3(doc, &mut warn),
        Flavor::Swagger2 => base_url_v2(doc),
    };
    let schemes = security_schemes(doc, flavor);
    let root_scheme = first_scheme_name(doc.get("security"));
    let root_auth = root_scheme
        .as_deref()
        .and_then(|n| schemes.get(n))
        .map(|s| scheme_to_auth(s, flavor, &mut warn));

    // Urutan folder: `tags` spec, lalu urutan pertama dipakai.
    let mut folder_names: Vec<String> = doc
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut root_requests = Vec::new();
    let mut tagged: Vec<(String, SavedRequest)> = Vec::new();
    let mut total = 0;

    for (path, item) in paths {
        let Some(item) = resolve_ref(doc, item).and_then(Value::as_object) else {
            continue;
        };
        let path_params = item.get("parameters");
        if item.contains_key("trace") {
            warn.add("TRACE operations were not imported");
        }
        for (key, method) in METHODS {
            let Some(op) = item.get(key).and_then(|o| resolve_ref(doc, o)) else {
                continue;
            };
            let req = build_request(
                doc,
                &RequestCtx {
                    base: &base,
                    path,
                    method,
                    op,
                    path_params,
                    flavor,
                    schemes: &schemes,
                    root_scheme: root_scheme.as_deref(),
                },
                &mut warn,
            );
            total += 1;
            match op
                .get("tags")
                .and_then(Value::as_array)
                .and_then(|t| t.first())
                .and_then(Value::as_str)
            {
                Some(tag) => {
                    if !folder_names.iter().any(|f| f == tag) {
                        folder_names.push(tag.to_string());
                    }
                    tagged.push((tag.to_string(), req));
                }
                None => root_requests.push(req),
            }
        }
    }

    let ws_id = unique_id("ws");
    let mut folders = Vec::new();
    for fname in folder_names {
        let requests: Vec<SavedRequest> = tagged
            .iter()
            .filter(|(t, _)| *t == fname)
            .map(|(_, r)| r.clone())
            .collect();
        if requests.is_empty() {
            continue;
        }
        let folder_id = unique_id("folder");
        folders.push(HttpFolder {
            id: folder_id.clone(),
            name: fname,
            requests: requests
                .into_iter()
                .map(|mut r| {
                    r.workspace_id = ws_id.clone();
                    r.folder_id = Some(folder_id.clone());
                    r
                })
                .collect(),
            ..Default::default()
        });
    }
    let requests = root_requests
        .into_iter()
        .map(|mut r| {
            r.workspace_id = ws_id.clone();
            r
        })
        .collect();
    let ws = HttpWorkspace {
        id: ws_id,
        name: name.to_string(),
        requests,
        folders,
        auth: root_auth,
        ..Default::default()
    };
    Ok(ImportResult {
        workspaces: vec![ws],
        total_requests: total,
        warnings: warn.0,
    })
}

/// Data satu operasi untuk [`build_request`].
struct RequestCtx<'a> {
    base: &'a str,
    path: &'a str,
    method: HttpMethod,
    op: &'a Value,
    path_params: Option<&'a Value>,
    flavor: Flavor,
    schemes: &'a Map<String, Value>,
    root_scheme: Option<&'a str>,
}

fn build_request(doc: &Value, c: &RequestCtx<'_>, warn: &mut Warnings) -> SavedRequest {
    let op = c.op;
    let summary = op
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let op_id = op
        .get("operationId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let name = if !summary.is_empty() {
        summary.to_string()
    } else if !op_id.is_empty() {
        op_id.to_string()
    } else {
        format!("{} {}", c.method.label(), c.path)
    };
    let long = op
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let description = format!("{summary}\n\n{long}").trim().to_string();
    let mut req = SavedRequest {
        id: unique_id("req"),
        name,
        url: format!("{}{}", c.base, path_to_tabular(c.path)),
        method: c.method.clone(),
        route: Some(c.path.to_string()),
        description,
        params: Vec::new(),
        headers: Vec::new(),
        form_data: Vec::new(),
        auth_type: HttpAuthType::InheritParent,
        ..Default::default()
    };

    // Parameter path-level dan operation-level; operation menang (name, in).
    let mut params: Vec<&Value> = Vec::new();
    for list in [c.path_params, op.get("parameters")] {
        for p in list.and_then(Value::as_array).into_iter().flatten() {
            let Some(p) = resolve_ref(doc, p) else {
                continue;
            };
            let key = (p.get("name"), p.get("in"));
            params.retain(|q| (q.get("name"), q.get("in")) != key);
            params.push(p);
        }
    }
    let consumes = consumes_of(doc, op);
    let mut form_rows: Vec<(String, String, bool)> = Vec::new();
    let mut file_rows: Vec<(String, std::path::PathBuf, bool)> = Vec::new();
    for p in &params {
        let name = p
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let required = p.get("required").map(as_bool).unwrap_or(false);
        let value = param_example(p);
        match p.get("in").and_then(Value::as_str).unwrap_or("") {
            "query" => req.params.push((name, value, required)),
            "header" => req.headers.push((name, value, required)),
            "cookie" => warn.add("Cookie parameters were not imported (use the cookie jar)"),
            "body" if c.flavor == Flavor::Swagger2 => {
                let schema = p.get("schema").cloned().unwrap_or(Value::Null);
                let ct = consumes
                    .iter()
                    .find(|m| is_json(m))
                    .or(consumes.first())
                    .cloned()
                    .unwrap_or_else(|| "application/json".into());
                let media = json!({ "schema": schema });
                set_body(doc, &mut req, &ct, &media, warn);
            }
            "formData" if c.flavor == Flavor::Swagger2 => {
                if str_at(p, &["type"]) == Some("file") {
                    file_rows.push((name, std::path::PathBuf::new(), false));
                } else {
                    form_rows.push((name, value, true));
                }
            }
            _ => {}
        }
    }
    if c.flavor == Flavor::Swagger2 && (!form_rows.is_empty() || !file_rows.is_empty()) {
        let multipart = !file_rows.is_empty()
            || consumes
                .iter()
                .any(|m| m.starts_with("multipart/form-data"));
        req.body_type = if multipart {
            HttpBodyType::MultiPart
        } else {
            HttpBodyType::UrlEncoded
        };
        req.form_data = form_rows;
        req.form_files = file_rows;
    }
    if c.flavor == Flavor::OpenApi3
        && let Some(content) = op
            .get("requestBody")
            .and_then(|b| resolve_ref(doc, b))
            .and_then(|b| b.get("content"))
            .and_then(Value::as_object)
    {
        let order: [fn(&str) -> bool; 6] = [
            is_json,
            |m| m == "application/x-www-form-urlencoded",
            |m| m.starts_with("multipart/form-data"),
            |m| m == "application/xml" || m == "text/xml",
            |m| m == "application/octet-stream",
            |_| true,
        ];
        if let Some((ct, media)) = order
            .iter()
            .find_map(|pick| content.iter().find(|(k, _)| pick(k)))
        {
            set_body(doc, &mut req, ct, media, warn);
        }
    }
    if req.form_data.is_empty() {
        req.form_data = vec![(String::new(), String::new(), true)];
    }

    // Security operasi: `[]` = tanpa auth; skema lain dari root = auth sendiri.
    if let Some(sec) = op.get("security") {
        match first_scheme_name(Some(sec)) {
            None => req.auth_type = HttpAuthType::NoAuth,
            Some(n) if Some(n.as_str()) != c.root_scheme => {
                if let Some(s) = c.schemes.get(&n) {
                    scheme_to_auth(s, c.flavor, warn).apply_to(&mut req);
                }
            }
            Some(_) => {}
        }
    }
    req
}

fn is_json(m: &str) -> bool {
    let m = m.split(';').next().unwrap_or("").trim();
    m == "application/json" || m.ends_with("+json")
}

/// `consumes` operasi, atau root (Swagger 2).
fn consumes_of(doc: &Value, op: &Value) -> Vec<String> {
    let list = op
        .get("consumes")
        .or_else(|| doc.get("consumes"))
        .and_then(Value::as_array);
    list.map(|l| {
        l.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

/// Nilai contoh parameter: `example`, `default`, schema, atau kosong.
fn param_example(p: &Value) -> String {
    let v = p
        .get("example")
        .or_else(|| p.get("default"))
        .or_else(|| p.pointer("/schema/example"))
        .or_else(|| p.pointer("/schema/default"));
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Isi body request dari satu media type.
fn set_body(doc: &Value, req: &mut SavedRequest, ct: &str, media: &Value, warn: &mut Warnings) {
    let schema = media.get("schema").cloned().unwrap_or(Value::Null);
    if is_json(ct) {
        let sample = media
            .get("example")
            .cloned()
            .or_else(|| {
                media
                    .get("examples")
                    .and_then(Value::as_object)
                    .and_then(|m| m.values().next())
                    .and_then(|e| resolve_ref(doc, e))
                    .and_then(|e| e.get("value"))
                    .cloned()
            })
            .or_else(|| {
                resolve_ref(doc, &schema)
                    .and_then(|s| s.get("example"))
                    .cloned()
            })
            .unwrap_or_else(|| sample_from_schema(doc, &schema, 0, &mut Vec::new()));
        req.body_type = HttpBodyType::Json;
        req.body_text = serde_json::to_string_pretty(&sample).unwrap_or_default();
    } else if ct == "application/x-www-form-urlencoded" || ct.starts_with("multipart/form-data") {
        let multipart = ct.starts_with("multipart/");
        let mut rows = Vec::new();
        let mut files = Vec::new();
        let mut budget = MAX_SAMPLE_NODES;
        for (name, prop) in object_properties(doc, &schema, 0, &mut Vec::new(), &mut budget) {
            let binary = matches!(str_at(&prop, &["format"]), Some("binary") | Some("base64"))
                || str_at(&prop, &["type"]) == Some("file");
            if multipart && binary {
                files.push((name, std::path::PathBuf::new(), false));
            } else {
                let sample = sample_from_schema(doc, &prop, 1, &mut Vec::new());
                let value = match sample {
                    Value::String(s) => s,
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                rows.push((name, value, true));
            }
        }
        req.body_type = if multipart {
            HttpBodyType::MultiPart
        } else {
            HttpBodyType::UrlEncoded
        };
        req.form_data = rows;
        req.form_files = files;
    } else if ct == "application/xml" || ct == "text/xml" {
        req.body_type = HttpBodyType::Xml;
    } else if ct == "application/octet-stream" {
        req.body_type = HttpBodyType::BinaryFile;
    } else {
        req.body_type = HttpBodyType::OtherText;
        if ct.is_empty() {
            warn.add("A request body without a media type was imported as text");
        }
    }
}

/// Properti object dari schema (mengikuti `$ref` dan `allOf`).
fn object_properties(
    root: &Value,
    schema: &Value,
    depth: usize,
    seen: &mut Vec<String>,
    budget: &mut usize,
) -> Vec<(String, Value)> {
    if depth > MAX_SAMPLE_DEPTH || *budget == 0 {
        return Vec::new();
    }
    *budget -= 1;
    let reference = schema
        .get("$ref")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(r) = &reference {
        if seen.contains(r) {
            return Vec::new();
        }
        seen.push(r.clone());
    }
    let mut out = Vec::new();
    if let Some(s) = resolve_ref(root, schema) {
        if let Some(props) = s.get("properties").and_then(Value::as_object) {
            let take = props.len().min(*budget);
            *budget -= take;
            out.extend(props.iter().take(take).map(|(k, v)| (k.clone(), v.clone())));
        }
        for part in s
            .get("allOf")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for (k, v) in object_properties(root, part, depth + 1, seen, budget) {
                if !out.iter().any(|(n, _)| *n == k) {
                    out.push((k, v));
                }
            }
        }
    }
    if reference.is_some() {
        seen.pop();
    }
    out
}

/// Ikuti `$ref` lokal (`#/...`, JSON Pointer `~0`/`~1`). Tanpa `$ref`
/// mengembalikan `v`. Ref eksternal, rantai terlalu panjang, atau siklus
/// menghasilkan `None`.
pub(crate) fn resolve_ref<'a>(root: &'a Value, v: &'a Value) -> Option<&'a Value> {
    let mut cur = v;
    let mut visited: Vec<&str> = Vec::new();
    for _ in 0..MAX_REF_DEPTH {
        let Some(r) = cur.get("$ref").and_then(Value::as_str) else {
            return Some(cur);
        };
        let pointer = r.strip_prefix('#')?;
        if visited.contains(&r) {
            return None;
        }
        visited.push(r);
        let pointer = if pointer.is_empty() { "" } else { pointer };
        // `Value::pointer` sudah menangani `~0`/`~1`.
        cur = root.pointer(pointer)?;
    }
    None
}

/// Contoh nilai dari schema. `$ref` yang sudah ada di `seen`, kedalaman
/// lebih dari 8, atau lebih dari [`MAX_SAMPLE_NODES`] node menghasilkan `null`.
pub(crate) fn sample_from_schema(
    root: &Value,
    schema: &Value,
    depth: usize,
    seen: &mut Vec<String>,
) -> Value {
    let mut budget = MAX_SAMPLE_NODES;
    sample_budgeted(root, schema, depth, seen, &mut budget)
}

fn sample_budgeted(
    root: &Value,
    schema: &Value,
    depth: usize,
    seen: &mut Vec<String>,
    budget: &mut usize,
) -> Value {
    if depth > MAX_SAMPLE_DEPTH || *budget == 0 {
        return Value::Null;
    }
    *budget -= 1;
    let reference = schema
        .get("$ref")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(r) = &reference {
        if seen.contains(r) {
            return Value::Null;
        }
        seen.push(r.clone());
    }
    let out = match resolve_ref(root, schema) {
        Some(s) => sample_resolved(root, s, depth, seen, budget),
        None => Value::Null,
    };
    if reference.is_some() {
        seen.pop();
    }
    out
}

fn sample_resolved(
    root: &Value,
    s: &Value,
    depth: usize,
    seen: &mut Vec<String>,
    budget: &mut usize,
) -> Value {
    if let Some(ex) = s.get("example") {
        return ex.clone();
    }
    if let Some(first) = s
        .get("enum")
        .and_then(Value::as_array)
        .and_then(|e| e.first())
    {
        return first.clone();
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(first) = s.get(key).and_then(Value::as_array).and_then(|l| l.first()) {
            return sample_budgeted(root, first, depth + 1, seen, budget);
        }
    }
    let props = object_properties(root, s, depth, seen, budget);
    let ty = s.get("type").and_then(Value::as_str).unwrap_or("");
    if !props.is_empty() || ty == "object" || s.get("allOf").is_some() {
        let mut obj = Map::new();
        for (k, prop) in props {
            let v = sample_budgeted(root, &prop, depth + 1, seen, budget);
            obj.insert(k, v);
        }
        return Value::Object(obj);
    }
    match ty {
        "array" => {
            let items = s.get("items").cloned().unwrap_or(Value::Null);
            json!([sample_budgeted(root, &items, depth + 1, seen, budget)])
        }
        "integer" | "number" => json!(0),
        "boolean" => json!(true),
        "string" => json!(match s.get("format").and_then(Value::as_str) {
            Some("date-time") => "2024-01-01T00:00:00Z",
            Some("date") => "2024-01-01",
            Some("uuid") => "00000000-0000-0000-0000-000000000000",
            Some("email") => "user@example.com",
            _ => "string",
        }),
        _ => Value::Null,
    }
}

/// `/pets/{petId}` → `/pets/{{petId}}`.
pub(crate) fn path_to_tabular(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) if !after.starts_with('{') => {
                out.push_str("{{");
                out.push_str(after[..end].trim());
                out.push_str("}}");
                rest = &after[end + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Base URL OpenAPI 3 dari `servers[0]`.
fn base_url_v3(doc: &Value, warn: &mut Warnings) -> String {
    let Some(server) = doc.pointer("/servers/0") else {
        return "{{base_url}}".into();
    };
    let mut url = server
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(vars) = server.get("variables").and_then(Value::as_object) {
        for (name, var) in vars {
            let default = match var.get("default") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            };
            url = url.replace(&format!("{{{name}}}"), &default);
        }
    }
    let url = url.trim_end_matches('/').to_string();
    if url.contains("://") {
        url
    } else {
        warn.add("The spec has a relative server URL; set base_url in the project environment");
        format!("{{{{base_url}}}}{url}")
    }
}

/// Base URL Swagger 2: scheme + host + basePath.
fn base_url_v2(doc: &Value) -> String {
    let base_path = str_at(doc, &["basePath"])
        .unwrap_or("")
        .trim_end_matches('/');
    match str_at(doc, &["host"]).filter(|h| !h.trim().is_empty()) {
        Some(host) => {
            let scheme = doc
                .pointer("/schemes/0")
                .and_then(Value::as_str)
                .unwrap_or("https");
            format!("{scheme}://{}{base_path}", host.trim())
        }
        None => format!("{{{{base_url}}}}{base_path}"),
    }
}

/// Skema security: `components.securitySchemes` atau `securityDefinitions`.
fn security_schemes(doc: &Value, flavor: Flavor) -> Map<String, Value> {
    let v = match flavor {
        Flavor::OpenApi3 => doc.pointer("/components/securitySchemes"),
        Flavor::Swagger2 => doc.get("securityDefinitions"),
    };
    let mut out = Map::new();
    for (k, s) in v.and_then(Value::as_object).into_iter().flatten() {
        if let Some(s) = resolve_ref(doc, s) {
            out.insert(k.clone(), s.clone());
        }
    }
    out
}

/// Nama skema pertama dari daftar `security`; `None` untuk `[]` atau `[{}]`.
fn first_scheme_name(sec: Option<&Value>) -> Option<String> {
    sec.and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_object)
        .find_map(|m| m.keys().next().cloned())
}

/// Skema security → auth. Nilai rahasia selalu kosong (spec tidak memuat rahasia).
fn scheme_to_auth(s: &Value, flavor: Flavor, warn: &mut Warnings) -> ParentAuth {
    let mut a = ParentAuth {
        auth_type: HttpAuthType::NoAuth,
        api_key_in_header: true,
        ..Default::default()
    };
    let ty = str_at(s, &["type"]).unwrap_or("");
    let manual = |warn: &mut Warnings, msg: &str| {
        warn.add(msg.to_string());
        OAuth2Grant::Manual
    };
    match ty {
        "http" => match str_at(s, &["scheme"])
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "bearer" => a.auth_type = HttpAuthType::BearerToken,
            "basic" => a.auth_type = HttpAuthType::BasicAuth,
            "digest" => a.auth_type = HttpAuthType::DigestAuth,
            _ => {}
        },
        "basic" => a.auth_type = HttpAuthType::BasicAuth,
        "apiKey" => {
            a.auth_type = HttpAuthType::ApiKey;
            a.api_key_name = str_at(s, &["name"]).unwrap_or("").to_string();
            a.api_key_in_header = str_at(s, &["in"]) != Some("query");
            if str_at(s, &["in"]) == Some("cookie") {
                warn.add("An API key sent as a cookie was imported as a header");
            }
        }
        "oauth2" => {
            a.auth_type = HttpAuthType::OAuth2;
            let (grant, token_url) = match flavor {
                Flavor::OpenApi3 => {
                    let flows = s.get("flows");
                    if let Some(f) = flows.and_then(|f| f.get("clientCredentials")) {
                        (OAuth2Grant::ClientCredentials, str_at(f, &["tokenUrl"]))
                    } else if let Some(f) = flows.and_then(|f| f.get("password")) {
                        (OAuth2Grant::Password, str_at(f, &["tokenUrl"]))
                    } else if let Some(f) = flows.and_then(|f| f.get("authorizationCode")) {
                        (
                            manual(warn, "Authorization code flow: get the token manually"),
                            str_at(f, &["tokenUrl"]),
                        )
                    } else {
                        (
                            manual(warn, "Implicit OAuth 2.0 flow: get the token manually"),
                            None,
                        )
                    }
                }
                Flavor::Swagger2 => match str_at(s, &["flow"]).unwrap_or("") {
                    "application" => (OAuth2Grant::ClientCredentials, str_at(s, &["tokenUrl"])),
                    "password" => (OAuth2Grant::Password, str_at(s, &["tokenUrl"])),
                    "accessCode" => (
                        manual(warn, "Authorization code flow: get the token manually"),
                        str_at(s, &["tokenUrl"]),
                    ),
                    _ => (
                        manual(warn, "Implicit OAuth 2.0 flow: get the token manually"),
                        None,
                    ),
                },
            };
            a.auth.oauth2_grant = grant;
            a.auth.oauth2_token_url = token_url.unwrap_or("").to_string();
        }
        "openIdConnect" => {
            a.auth_type = HttpAuthType::OAuth2;
            a.auth.oauth2_grant = manual(warn, "OpenID Connect: get the token manually");
        }
        _ => {}
    }
    a
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::http_collection::{HttpWorkspace, SavedRequest};
    use crate::models::structs::{HttpAuthType, HttpBodyType, HttpMethod};

    pub(crate) const PETSTORE: &str = r##"{
      "openapi": "3.0.3",
      "info": {"title": "Petstore", "version": "1.0.0"},
      "servers": [{"url": "https://api.test/v1"}],
      "tags": [{"name": "pets"}, {"name": "store"}],
      "security": [{"bearerAuth": []}],
      "components": {
        "securitySchemes": {"bearerAuth": {"type": "http", "scheme": "bearer"}},
        "schemas": {
          "Pet": {"type": "object", "required": ["name"], "properties": {
            "id": {"type": "integer", "format": "int64"},
            "name": {"type": "string"},
            "tag": {"$ref": "#/components/schemas/Tag"}
          }},
          "Tag": {"type": "object", "properties": {"label": {"type": "string", "enum": ["a", "b"]}}}
        }
      },
      "paths": {
        "/pets": {
          "get": {
            "tags": ["pets"], "summary": "List pets", "operationId": "listPets",
            "parameters": [
              {"name": "limit", "in": "query", "required": false, "schema": {"type": "integer"}},
              {"name": "X-Trace", "in": "header", "required": true, "example": "t1"},
              {"name": "session", "in": "cookie"}
            ]
          },
          "post": {
            "tags": ["pets"], "summary": "Create pet",
            "requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Pet"}}}}
          }
        },
        "/pets/{petId}": {
          "parameters": [{"name": "petId", "in": "path", "required": true}],
          "get": {"tags": ["pets"], "operationId": "showPet",
            "parameters": [{"name": "limit", "in": "query", "required": false}]},
          "delete": {"tags": ["pets"], "summary": "Delete pet", "security": []}
        },
        "/store/inventory": {
          "get": {"tags": ["store"], "summary": "Inventory"}
        },
        "/health": {
          "get": {"summary": "Health"},
          "trace": {"summary": "Trace it"}
        }
      }
    }"##;

    pub(crate) fn all_requests(ws: &HttpWorkspace) -> Vec<&SavedRequest> {
        fn walk<'a>(f: &'a crate::http_collection::HttpFolder, out: &mut Vec<&'a SavedRequest>) {
            out.extend(f.requests.iter());
            for c in &f.children {
                walk(c, out);
            }
        }
        let mut out: Vec<&SavedRequest> = ws.requests.iter().collect();
        for f in &ws.folders {
            walk(f, &mut out);
        }
        out
    }

    fn find<'a>(ws: &'a HttpWorkspace, method: HttpMethod, route: &str) -> &'a SavedRequest {
        all_requests(ws)
            .into_iter()
            .find(|r| r.method == method && r.route.as_deref() == Some(route))
            .unwrap_or_else(|| panic!("{method:?} {route} missing"))
    }

    fn import(text: &str) -> ImportResult {
        let doc: Value = serde_json::from_str(text).unwrap();
        import_openapi3(&doc, "spec.json").expect("import")
    }

    #[test]
    fn imports_paths_tags_and_params() {
        let r = import(PETSTORE);
        let ws = &r.workspaces[0];
        assert_eq!(ws.name, "Petstore");
        let folders: Vec<&str> = ws.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(folders, vec!["pets", "store"]);
        assert_eq!(ws.requests.len(), 1, "untagged Health at the root");
        assert_eq!(r.total_requests, 6);
        let show = find(ws, HttpMethod::GET, "/pets/{petId}");
        assert_eq!(show.url, "https://api.test/v1/pets/{{petId}}");
        assert_eq!(show.name, "showPet");
        assert!(show.params.iter().any(|(k, _, on)| k == "limit" && !on));
        let list = find(ws, HttpMethod::GET, "/pets");
        assert_eq!(list.name, "List pets");
        assert!(
            list.headers
                .iter()
                .any(|(k, v, on)| k == "X-Trace" && v == "t1" && *on)
        );
        assert!(!list.headers.iter().any(|(k, _, _)| k == "session"));
        assert!(r.warnings.iter().any(|w| w.contains("Cookie parameters")));
        assert!(r.warnings.iter().any(|w| w.contains("TRACE")));
    }

    #[test]
    fn json_body_from_schema_sample() {
        let r = import(PETSTORE);
        let create = find(&r.workspaces[0], HttpMethod::POST, "/pets");
        assert_eq!(create.body_type, HttpBodyType::Json);
        let body: Value = serde_json::from_str(&create.body_text).expect("json body");
        assert_eq!(body["id"], 0);
        assert_eq!(body["name"], "string");
        assert_eq!(body["tag"]["label"], "a");
    }

    #[test]
    fn security_maps_to_workspace_auth() {
        let r = import(PETSTORE);
        let ws = &r.workspaces[0];
        let auth = ws.auth.as_ref().expect("workspace auth");
        assert_eq!(auth.auth_type, HttpAuthType::BearerToken);
        assert!(auth.bearer_token.is_empty());
        let list = find(ws, HttpMethod::GET, "/pets");
        assert_eq!(list.auth_type, HttpAuthType::InheritParent);
    }

    #[test]
    fn operation_security_empty_is_no_auth() {
        let r = import(PETSTORE);
        let del = find(&r.workspaces[0], HttpMethod::DELETE, "/pets/{petId}");
        assert_eq!(del.auth_type, HttpAuthType::NoAuth);
    }

    #[test]
    fn cyclic_ref_terminates() {
        let doc: Value = serde_json::from_str(
            r##"{"components": {"schemas": {"Node": {"type": "object", "properties": {
                "name": {"type": "string"},
                "children": {"type": "array", "items": {"$ref": "#/components/schemas/Node"}}
            }}}}}"##,
        )
        .unwrap();
        let schema = serde_json::json!({"$ref": "#/components/schemas/Node"});
        let v = sample_from_schema(&doc, &schema, 0, &mut Vec::new());
        assert_eq!(v["name"], "string");
        assert_eq!(v["children"], serde_json::json!([null]));
        // Rantai $ref yang saling merujuk juga berhenti.
        let doc2: Value =
            serde_json::from_str(r##"{"a": {"$ref": "#/b"}, "b": {"$ref": "#/a"}}"##).unwrap();
        let v2 = sample_from_schema(
            &doc2,
            &serde_json::json!({"$ref": "#/a"}),
            0,
            &mut Vec::new(),
        );
        assert_eq!(v2, Value::Null);
    }

    #[test]
    fn server_variables_are_substituted() {
        let text = r#"{"openapi": "3.0.0", "info": {"title": "T"},
            "servers": [{"url": "https://{env}.api.test:{port}/v2",
                "variables": {"env": {"default": "staging"}, "port": {"default": "8443"}}}],
            "paths": {"/a": {"get": {}}}}"#;
        let r = import(text);
        assert_eq!(
            r.workspaces[0].requests[0].url,
            "https://staging.api.test:8443/v2/a"
        );
        assert_eq!(r.workspaces[0].requests[0].name, "GET /a");
    }

    #[test]
    fn relative_server_url_warns() {
        let text = r#"{"openapi": "3.0.0", "info": {"title": ""},
            "servers": [{"url": "/v1"}], "paths": {"/a": {"get": {}}}}"#;
        let r = import(text);
        assert_eq!(r.workspaces[0].name, "spec.json");
        assert_eq!(r.workspaces[0].requests[0].url, "{{base_url}}/v1/a");
        assert!(r.warnings.iter().any(|w| w.contains("relative server URL")));
        let none = import(r#"{"openapi": "3.0.0", "paths": {"/a": {"get": {}}}}"#);
        assert_eq!(none.workspaces[0].requests[0].url, "{{base_url}}/a");
    }

    #[test]
    fn path_and_ref_helpers() {
        assert_eq!(
            path_to_tabular("/pets/{petId}/x/{a}"),
            "/pets/{{petId}}/x/{{a}}"
        );
        let root = serde_json::json!({"a/b": {"c~d": 1}});
        let r = serde_json::json!({"$ref": "#/a~1b/c~0d"});
        assert_eq!(resolve_ref(&root, &r), Some(&serde_json::json!(1)));
        assert_eq!(
            resolve_ref(&root, &serde_json::json!({"$ref": "other.yaml#/x"})),
            None
        );
    }

    const SWAGGER: &str = r##"{
      "swagger": "2.0",
      "info": {"title": "Legacy", "version": "1"},
      "host": "legacy.test",
      "basePath": "/api/",
      "schemes": ["http", "https"],
      "consumes": ["application/json"],
      "securityDefinitions": {
        "basic": {"type": "basic"},
        "key": {"type": "apiKey", "name": "X-Key", "in": "header"},
        "cc": {"type": "oauth2", "flow": "application", "tokenUrl": "https://auth.test/token"},
        "pw": {"type": "oauth2", "flow": "password", "tokenUrl": "https://auth.test/token"},
        "code": {"type": "oauth2", "flow": "accessCode", "tokenUrl": "https://auth.test/token"}
      },
      "security": [{"basic": []}],
      "definitions": {
        "User": {"type": "object", "properties": {"email": {"type": "string", "format": "email"}}}
      },
      "paths": {
        "/users": {
          "post": {"summary": "Create user",
            "parameters": [{"name": "body", "in": "body", "schema": {"$ref": "#/definitions/User"}}]}
        },
        "/upload": {
          "post": {"summary": "Upload", "consumes": ["multipart/form-data"],
            "parameters": [
              {"name": "note", "in": "formData", "type": "string"},
              {"name": "file", "in": "formData", "type": "file"}
            ], "security": [{"key": []}]}
        },
        "/login": {
          "post": {"summary": "Login", "consumes": ["application/x-www-form-urlencoded"],
            "parameters": [{"name": "user", "in": "formData", "type": "string"}],
            "security": [{"cc": []}]}
        },
        "/pw": {"get": {"summary": "Pw", "security": [{"pw": []}]}},
        "/code": {"get": {"summary": "Code", "security": [{"code": []}]}}
      }
    }"##;

    fn import_v2(text: &str) -> ImportResult {
        let doc: Value = serde_json::from_str(text).unwrap();
        import_swagger2(&doc, "legacy.json").expect("import")
    }

    #[test]
    fn swagger2_base_url_from_host_and_base_path() {
        let r = import_v2(SWAGGER);
        let users = find(&r.workspaces[0], HttpMethod::POST, "/users");
        assert_eq!(users.url, "http://legacy.test/api/users");
        let nohost =
            import_v2(r#"{"swagger": "2.0", "basePath": "/v1", "paths": {"/a": {"get": {}}}}"#);
        assert_eq!(nohost.workspaces[0].requests[0].url, "{{base_url}}/v1/a");
    }

    #[test]
    fn swagger2_body_param_becomes_json_body() {
        let r = import_v2(SWAGGER);
        let users = find(&r.workspaces[0], HttpMethod::POST, "/users");
        assert_eq!(users.body_type, HttpBodyType::Json);
        let body: Value = serde_json::from_str(&users.body_text).unwrap();
        assert_eq!(body["email"], "user@example.com");
    }

    #[test]
    fn swagger2_formdata_file_becomes_multipart_file_row() {
        let r = import_v2(SWAGGER);
        let up = find(&r.workspaces[0], HttpMethod::POST, "/upload");
        assert_eq!(up.body_type, HttpBodyType::MultiPart);
        assert!(up.form_data.iter().any(|(k, _, _)| k == "note"));
        assert_eq!(up.form_files.len(), 1);
        assert_eq!(up.form_files[0].0, "file");
        assert!(!up.form_files[0].2);
        let login = find(&r.workspaces[0], HttpMethod::POST, "/login");
        assert_eq!(login.body_type, HttpBodyType::UrlEncoded);
    }

    #[test]
    fn swagger2_security_definitions() {
        use crate::http_auth::OAuth2Grant;
        let r = import_v2(SWAGGER);
        let ws = &r.workspaces[0];
        assert_eq!(ws.auth.as_ref().unwrap().auth_type, HttpAuthType::BasicAuth);
        let up = find(ws, HttpMethod::POST, "/upload");
        assert_eq!(up.auth_type, HttpAuthType::ApiKey);
        assert_eq!(up.api_key_name, "X-Key");
        assert!(up.api_key_in_header);
        let login = find(ws, HttpMethod::POST, "/login");
        assert_eq!(login.auth_type, HttpAuthType::OAuth2);
        assert_eq!(login.auth.oauth2_grant, OAuth2Grant::ClientCredentials);
        assert_eq!(login.auth.oauth2_token_url, "https://auth.test/token");
        assert_eq!(
            find(ws, HttpMethod::GET, "/pw").auth.oauth2_grant,
            OAuth2Grant::Password
        );
        assert_eq!(
            find(ws, HttpMethod::GET, "/code").auth.oauth2_grant,
            OAuth2Grant::Manual
        );
        assert!(r.warnings.iter().any(|w| w.contains("Authorization code")));
        // import_any meneruskan Swagger 2 dan OpenAPI 3.
        let any = crate::http_import::import_any(SWAGGER, "legacy.json").expect("any");
        assert_eq!(any.total_requests, 5);
        let any3 = crate::http_import::import_any(PETSTORE, "p.json").expect("any3");
        assert_eq!(any3.total_requests, 6);
    }

    /// Jumlah node JSON (untuk tes batas ukuran contoh body).
    fn count_nodes(v: &Value) -> usize {
        1 + match v {
            Value::Array(a) => a.iter().map(count_nodes).sum(),
            Value::Object(o) => o.values().map(count_nodes).sum(),
            _ => 0,
        }
    }

    #[test]
    fn wide_fanout_sample_is_bounded() {
        // 9 schema × 50 properti, tiap properti merujuk schema berikutnya:
        // tanpa batas node, contoh body berisi 50^8 node.
        let mut schemas = serde_json::Map::new();
        for i in 0..9 {
            let mut props = serde_json::Map::new();
            for p in 0..50 {
                let prop = if i < 8 {
                    serde_json::json!({"$ref": format!("#/components/schemas/S{}", i + 1)})
                } else {
                    serde_json::json!({"type": "string"})
                };
                props.insert(format!("p{p}"), prop);
            }
            schemas.insert(
                format!("S{i}"),
                serde_json::json!({"type": "object", "properties": props}),
            );
        }
        let doc = serde_json::json!({
            "openapi": "3.0.3",
            "info": {"title": "Wide", "version": "1"},
            "components": {"schemas": schemas},
            "paths": {"/x": {"post": {"requestBody": {"content": {"application/json": {
                "schema": {"$ref": "#/components/schemas/S0"}}}}}}}
        });
        let started = std::time::Instant::now();
        let r = import_openapi3(&doc, "w").expect("import");
        assert!(
            started.elapsed().as_secs_f32() < 5.0,
            "{:?}",
            started.elapsed()
        );
        let body = &all_requests(&r.workspaces[0])[0].body_text;
        let v: Value = serde_json::from_str(body).expect("json body");
        assert!(count_nodes(&v) <= 10_000, "{}", count_nodes(&v));
        assert!(body.len() < 2_000_000, "{}", body.len());
    }
}
