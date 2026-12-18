//! Import dan ekspor collection HTTP: OpenAPI 3 / Swagger 2, Insomnia, HAR,
//! serta ekspor Postman v2.1 dan OpenAPI 3.
//!
//! Headless: tidak memakai `window_egui`, tidak menyentuh jaringan. Setiap
//! importer menghasilkan [`HttpWorkspace`] dari model yang sudah ada.

pub mod export_openapi;
pub mod export_postman;
pub mod har;
pub mod insomnia;
pub mod openapi;
pub mod resync;

use serde_json::Value;

use crate::http_collection::HttpWorkspace;

/// Format dokumen yang dikenali.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    OpenApi3,
    Swagger2,
    InsomniaV4,
    InsomniaV5,
    Har,
    Postman,
    Unknown,
}

/// Hasil import bersama semua format.
#[derive(Debug, Default)]
pub struct ImportResult {
    pub workspaces: Vec<HttpWorkspace>,
    pub total_requests: usize,
    pub warnings: Vec<String>,
}

/// Pesan untuk YAML yang tidak terbaca parser subset.
const UNREADABLE_YAML: &str =
    "Could not read this YAML file; export the spec as JSON and try again";

/// Kunci tingkat atas yang dikenali detektor; YAML tanpa salah satunya
/// dianggap tidak terbaca (bukan collection kosong yang tampak sukses).
const KNOWN_KEYS: &[&str] = &["openapi", "swagger", "_type", "type", "log", "info", "item"];

/// Teks file → JSON (JSON langsung, selain itu YAML subset).
pub fn parse_document(text: &str) -> Result<Value, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return serde_json::from_str(trimmed).map_err(|e| format!("Invalid JSON: {e}"));
    }
    let yaml = crate::repo_setup::yaml::parse(trimmed);
    let known = match &yaml {
        crate::repo_setup::yaml::Yaml::Map(entries) => entries
            .iter()
            .any(|(k, _)| KNOWN_KEYS.contains(&k.as_str())),
        _ => false,
    };
    if !known {
        return Err(UNREADABLE_YAML.to_string());
    }
    Ok(yaml_to_json(&yaml))
}

/// YAML subset → JSON; semua scalar menjadi string.
pub fn yaml_to_json(y: &crate::repo_setup::yaml::Yaml) -> Value {
    use crate::repo_setup::yaml::Yaml;
    match y {
        Yaml::Null => Value::Null,
        Yaml::Str(s) => Value::String(s.clone()),
        Yaml::List(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        Yaml::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), yaml_to_json(v)))
                .collect(),
        ),
    }
}

/// Angka atau string angka (YAML menjadikan semua scalar string).
fn num_or_str(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.trim().to_string()),
        _ => None,
    }
}

/// Kenali format dokumen.
pub fn detect(doc: &Value) -> ImportFormat {
    if !doc.is_object() {
        return ImportFormat::Unknown;
    }
    if let Some(v) = doc.get("openapi").and_then(num_or_str)
        && v.starts_with('3')
    {
        return ImportFormat::OpenApi3;
    }
    if doc.get("swagger").and_then(num_or_str).as_deref() == Some("2.0") {
        return ImportFormat::Swagger2;
    }
    if str_at(doc, &["_type"]) == Some("export")
        && doc.get("__export_format").and_then(num_or_str).as_deref() == Some("4")
    {
        return ImportFormat::InsomniaV4;
    }
    if str_at(doc, &["type"]).is_some_and(|t| t.starts_with("collection.insomnia.rest/5")) {
        return ImportFormat::InsomniaV5;
    }
    if doc.pointer("/log/entries").is_some_and(Value::is_array) {
        return ImportFormat::Har;
    }
    if doc.pointer("/info/_postman_id").is_some()
        || str_at(doc, &["info", "schema"]).is_some_and(|s| s.contains("getpostman"))
        || doc.get("item").is_some_and(Value::is_array)
    {
        return ImportFormat::Postman;
    }
    // Environment Postman: `values` berisi {key, value}.
    if doc.get("values").is_some_and(Value::is_array)
        && (doc.get("_postman_variable_scope").is_some() || doc.get("name").is_some())
    {
        return ImportFormat::Postman;
    }
    ImportFormat::Unknown
}

/// Import apa pun yang dikenali; Postman diteruskan ke
/// `http_collection::import_postman_json`.
pub fn import_any(text: &str, source_name: &str) -> Result<ImportResult, String> {
    import_any_detected(text, source_name).map(|(_, r)| r)
}

/// Seperti [`import_any`], ditambah format yang dikenali (untuk pesan UI dan
/// untuk menandai sumber OpenAPI).
pub fn import_any_detected(
    text: &str,
    source_name: &str,
) -> Result<(ImportFormat, ImportResult), String> {
    let doc = parse_document(text)?;
    let format = detect(&doc);
    let mut result = match format {
        ImportFormat::OpenApi3 => openapi::import_openapi3(&doc, source_name)?,
        ImportFormat::Swagger2 => openapi::import_swagger2(&doc, source_name)?,
        ImportFormat::InsomniaV4 => insomnia::import_insomnia_v4(&doc)?,
        ImportFormat::InsomniaV5 => insomnia::import_insomnia_v5(&doc, source_name)?,
        ImportFormat::Har => har::import_har(&doc, source_name)?,
        ImportFormat::Postman => {
            // Lewat teks JSON dari dokumen agar Postman berformat YAML juga terbaca.
            let r = crate::http_collection::import_postman_json(&doc.to_string())?;
            ImportResult {
                workspaces: r.workspaces,
                total_requests: r.total_requests,
                warnings: r.warnings,
            }
        }
        ImportFormat::Unknown => {
            return Err(
                "This file was not recognized as OpenAPI, Swagger, Insomnia, HAR or Postman".into(),
            );
        }
    };
    // Tanpa request dan tanpa variabel environment, hasilnya collection kosong
    // yang tampak sukses: laporkan sebagai gagal. YAML yang hanya terbaca
    // sebagian berakhir di sini juga.
    let has_vars = result
        .workspaces
        .iter()
        .flat_map(|w| &w.environments)
        .any(|e| !e.variables.is_empty());
    if result.total_requests == 0 && !has_vars {
        let trimmed = text.trim_start_matches('\u{feff}').trim_start();
        if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
            return Err(UNREADABLE_YAML.to_string());
        }
        return Err(format!(
            "No requests were found in this {} file",
            format.label()
        ));
    }
    let stripped: usize = result.workspaces.iter_mut().map(strip_secrets).sum();
    if stripped > 0 {
        result.warnings.push(secrets_warning(stripped));
    }
    Ok((format, result))
}

/// Peringatan saat nilai rahasia dibuang dari hasil import.
pub(crate) fn secrets_warning(n: usize) -> String {
    format!(
        "{n} secret values (tokens, passwords, keys) were not imported; enter them in the collection auth or a project environment"
    )
}

/// Kosongkan nilai rahasia literal di hasil import; kembalikan jumlahnya.
///
/// File collection disimpan sebagai JSON biasa, jadi import tidak boleh
/// menulis token/password/kunci di sana. Rujukan variabel (`{{token}}`)
/// tetap, karena bukan rahasia itu sendiri.
pub(crate) fn strip_secrets(ws: &mut HttpWorkspace) -> usize {
    fn blank(v: &mut String) -> usize {
        if v.trim().is_empty() || v.contains("{{") {
            0
        } else {
            v.clear();
            1
        }
    }
    fn auth_parts(
        bearer: &mut String,
        pass: &mut String,
        key: &mut String,
        extra: &mut crate::http_auth::HttpAuthExtra,
    ) -> usize {
        let mut n = blank(bearer) + blank(pass) + blank(key);
        for (_, v) in extra.secret_fields_mut() {
            n += blank(v);
        }
        // Token OAuth 1.0 bukan field rahasia di model, tetapi tetap kredensial.
        n + blank(&mut extra.oauth1_token)
    }
    fn parent(a: &mut Option<crate::http_collection::ParentAuth>) -> usize {
        match a {
            Some(a) => auth_parts(
                &mut a.bearer_token,
                &mut a.basic_pass,
                &mut a.api_key_value,
                &mut a.auth,
            ),
            None => 0,
        }
    }
    fn request(r: &mut crate::http_collection::SavedRequest) -> usize {
        let mut n = auth_parts(
            &mut r.bearer_token,
            &mut r.basic_pass,
            &mut r.api_key_value,
            &mut r.auth,
        );
        for (k, v, _) in &mut r.headers {
            let lower = k.trim().to_ascii_lowercase();
            if lower == "authorization"
                || lower == "cookie"
                || crate::http_tests::is_sensitive_var(k)
            {
                n += blank(v);
            }
        }
        // Param query dan baris form (mis. form login HAR dengan `password`).
        for (k, v, _) in r.params.iter_mut().chain(r.form_data.iter_mut()) {
            if crate::http_tests::is_sensitive_var(k) {
                n += blank(v);
            }
        }
        n + strip_url_secrets(&mut r.url)
    }
    fn folder(f: &mut crate::http_collection::HttpFolder, depth: usize) -> usize {
        let mut n = parent(&mut f.auth);
        n += f.requests.iter_mut().map(request).sum::<usize>();
        if depth < 64 {
            n += f
                .children
                .iter_mut()
                .map(|c| folder(c, depth + 1))
                .sum::<usize>();
        }
        n
    }
    let mut n = parent(&mut ws.auth);
    n += ws.requests.iter_mut().map(request).sum::<usize>();
    n += ws.folders.iter_mut().map(|f| folder(f, 0)).sum::<usize>();
    for env in &mut ws.environments {
        for (k, v) in &mut env.variables {
            if crate::http_tests::is_sensitive_var(k) {
                n += blank(v);
            }
        }
    }
    n
}

/// Buang `user:pass@` dan nilai query bernama rahasia (`?api_key=…`) dari URL;
/// kembalikan jumlah nilai yang dibuang. Rujukan `{{var}}` tetap.
pub(crate) fn strip_url_secrets(url: &mut String) -> usize {
    let mut n = 0;
    let (head, fragment) = match url.find('#') {
        Some(i) => (url[..i].to_string(), url[i..].to_string()),
        None => (url.clone(), String::new()),
    };
    let (mut base, query) = match head.find('?') {
        Some(i) => (head[..i].to_string(), Some(head[i + 1..].to_string())),
        None => (head, None),
    };
    if let Some(pos) = base.find("://") {
        let start = pos + 3;
        let end = base[start..].find('/').map_or(base.len(), |i| start + i);
        if let Some(at) = base[start..end].rfind('@') {
            let userinfo = &base[start..start + at];
            if !userinfo.contains("{{") {
                base.replace_range(start..start + at + 1, "");
                n += 1;
            }
        }
    }
    let query = query.map(|q| {
        q.split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, v))
                    if !v.is_empty()
                        && !v.contains("{{")
                        && crate::http_tests::is_sensitive_var(k) =>
                {
                    n += 1;
                    format!("{k}=")
                }
                _ => pair.to_string(),
            })
            .collect::<Vec<_>>()
            .join("&")
    });
    if n > 0 {
        let mut out = base;
        if let Some(q) = query {
            out.push('?');
            out.push_str(&q);
        }
        out.push_str(&fragment);
        *url = out;
    }
    n
}

impl ImportFormat {
    /// Nama format untuk pesan UI.
    pub fn label(self) -> &'static str {
        match self {
            ImportFormat::OpenApi3 => "OpenAPI 3",
            ImportFormat::Swagger2 => "Swagger 2",
            ImportFormat::InsomniaV4 | ImportFormat::InsomniaV5 => "Insomnia",
            ImportFormat::Har => "HAR",
            ImportFormat::Postman => "Postman",
            ImportFormat::Unknown => "Unknown",
        }
    }
}

/// String pada jalur kunci `path`.
pub(crate) fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for key in path {
        cur = cur.get(key)?;
    }
    cur.as_str()
}

/// `true`, `"true"`, `"yes"`.
pub(crate) fn as_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "yes"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_each_format() {
        assert_eq!(detect(&json!({"openapi": "3.0.3"})), ImportFormat::OpenApi3);
        assert_eq!(detect(&json!({"openapi": "3.1.0"})), ImportFormat::OpenApi3);
        assert_eq!(detect(&json!({"swagger": "2.0"})), ImportFormat::Swagger2);
        assert_eq!(
            detect(&json!({"_type": "export", "__export_format": 4, "resources": []})),
            ImportFormat::InsomniaV4
        );
        // Dari YAML angka menjadi string.
        assert_eq!(
            detect(&json!({"_type": "export", "__export_format": "4"})),
            ImportFormat::InsomniaV4
        );
        assert_eq!(
            detect(&json!({"type": "collection.insomnia.rest/5.0", "collection": []})),
            ImportFormat::InsomniaV5
        );
        assert_eq!(detect(&json!({"log": {"entries": []}})), ImportFormat::Har);
        assert_eq!(
            detect(&json!({"info": {"_postman_id": "x", "name": "n"}})),
            ImportFormat::Postman
        );
        assert_eq!(
            detect(
                &json!({"info": {"name": "n", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}})
            ),
            ImportFormat::Postman
        );
        assert_eq!(detect(&json!({"item": []})), ImportFormat::Postman);
    }

    #[test]
    fn yaml_spec_parses_to_json() {
        let text = "openapi: 3.0.0
info:
  title: Pets
  version: 1.0.0
  description: |
    Line one
    Line two
paths:
  /pets:
    get:
      summary: List pets
      parameters:
        - name: limit
          in: query
      responses:
        '200':
          description: ok
";
        let doc = parse_document(text).expect("yaml");
        assert_eq!(doc["paths"]["/pets"]["get"]["summary"], "List pets");
        assert_eq!(doc["paths"]["/pets"]["get"]["parameters"][0]["in"], "query");
        assert!(
            doc["info"]["description"]
                .as_str()
                .unwrap()
                .contains("Line two")
        );
        assert_eq!(detect(&doc), ImportFormat::OpenApi3);
    }

    #[test]
    fn unreadable_yaml_is_an_error() {
        for text in ["just some words", "- a\n- b\n", "foo: bar\nbaz: 1\n", ""] {
            let err = parse_document(text).expect_err(text);
            assert!(err.contains("Could not read this YAML file"), "{err}");
        }
        // JSON rusak yang tampak seperti JSON juga error yang jelas.
        assert!(parse_document("{\"openapi\": ").is_err());
    }

    #[test]
    fn unknown_json_is_unknown() {
        assert_eq!(detect(&json!({"hello": "world"})), ImportFormat::Unknown);
        assert_eq!(detect(&json!([1, 2])), ImportFormat::Unknown);
        let err = import_any("{\"hello\": 1}", "x.json").expect_err("unknown");
        assert!(err.contains("not recognized"), "{err}");
    }

    #[test]
    fn postman_goes_through_existing_importer() {
        let text = r#"{"info":{"_postman_id":"p1","name":"Shop","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item":[{"name":"List","request":{"method":"GET","url":"http://h/x"}}]}"#;
        let r = import_any(text, "shop.json").expect("postman");
        assert_eq!(r.total_requests, 1);
        assert_eq!(r.workspaces[0].name, "Shop");
    }

    #[test]
    fn helpers_read_paths_and_flags() {
        let v = json!({"a": {"b": "x"}, "t": true, "s": "yes", "f": "no"});
        assert_eq!(str_at(&v, &["a", "b"]), Some("x"));
        assert_eq!(str_at(&v, &["a", "c"]), None);
        assert!(as_bool(&v["t"]) && as_bool(&v["s"]) && !as_bool(&v["f"]));
    }

    #[test]
    fn imports_never_keep_literal_secrets() {
        let pm = r#"{
          "info": {"name": "P", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
          "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "LIT-1"}]},
          "variable": [{"key": "api_token", "value": "LIT-2"}, {"key": "host", "value": "h.test"}],
          "item": [
            {"name": "r", "request": {"method": "GET", "url": "https://h.test/a",
              "header": [{"key": "Authorization", "value": "Bearer LIT-3"}, {"key": "X-Ref", "value": "{{token}}"}],
              "auth": {"type": "basic", "basic": [{"key": "username", "value": "u"}, {"key": "password", "value": "LIT-4"}]}}},
            {"name": "k", "request": {"method": "GET", "url": "https://h.test/b",
              "auth": {"type": "apikey", "apikey": [{"key": "key", "value": "X-Key"}, {"key": "value", "value": "{{api_token}}"}]}}}
          ]
        }"#;
        let r = import_any(pm, "p.json").expect("import");
        let json = serde_json::to_string(&r.workspaces).expect("json");
        assert!(!json.contains("LIT-"), "{json}");
        // Rujukan variabel dan nilai biasa tetap.
        for kept in ["{{api_token}}", "{{token}}", "h.test", "X-Key", "\"u\""] {
            assert!(json.contains(kept), "missing {kept}");
        }
        assert!(
            r.warnings.iter().any(|w| w.contains("secret values")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn postman_environment_is_detected() {
        let env = r#"{"name": "Staging", "_postman_variable_scope": "environment",
          "values": [{"key": "host", "value": "h.test", "enabled": true},
                     {"key": "api_token", "value": "LIT", "enabled": true}]}"#;
        let (format, r) = import_any_detected(env, "env.json").expect("env");
        assert_eq!(format, ImportFormat::Postman);
        let json = serde_json::to_string(&r.workspaces).expect("json");
        assert!(json.contains("h.test") && !json.contains("LIT"), "{json}");
    }

    #[test]
    fn zero_request_imports_are_errors() {
        let empty = r#"{"info": {"name": "E", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}, "item": []}"#;
        let e = import_any(empty, "e.json").expect_err("empty postman");
        assert!(e.contains("No requests"), "{e}");

        let har = r#"{"log": {"entries": [
            {"request": {"method": "GET", "url": "data:image/png;base64,AAAA", "headers": []}},
            {"request": {"method": "GET", "url": "wss://h.test/socket", "headers": []}}
        ]}}"#;
        let e = import_any(har, "x.har").expect_err("har without http");
        assert!(e.contains("No requests") && e.contains("HAR"), "{e}");

        // Subset YAML berhenti di scalar multi-baris: kunci `openapi` terbaca,
        // `paths` tidak.
        let partial = "openapi: 3.0.0\ninfo:\n  title: T\n  description: first line\n    continued here\npaths:\n  /a:\n    get:\n      summary: A\n";
        match import_any(partial, "p.yaml") {
            Err(e) => assert!(e.contains("export the spec as JSON"), "{e}"),
            Ok(r) => assert!(
                r.total_requests > 0,
                "partial YAML must not look like success"
            ),
        }
        let only_openapi = "openapi: 3.0.0\ninfo:\n  title: T\n";
        assert!(import_any(only_openapi, "o.yaml").is_err());
        // OpenAPI dengan `paths: {}` (YAML) memakai pesan YAML.
        let no_ops = "openapi: 3.0.0\ninfo:\n  title: T\npaths: {}\n";
        let e = import_any(no_ops, "n.yaml").expect_err("no operations");
        assert!(e.contains("export the spec as JSON"), "{e}");
    }

    #[test]
    fn aliased_megabyte_scalar_is_rejected_quickly() {
        let mut text = format!(
            "openapi: 3.0.0\ninfo:\n  title: &big {}\nx-refs:\n",
            "x".repeat(1024 * 1024)
        );
        for _ in 0..200 {
            text.push_str("  - *big\n");
        }
        let started = std::time::Instant::now();
        assert!(import_any(&text, "bomb.yaml").is_err());
        assert!(
            started.elapsed().as_secs_f32() < 5.0,
            "{:?}",
            started.elapsed()
        );
    }
}
