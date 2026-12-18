//! Import dan ekspor collection HTTP: OpenAPI 3 / Swagger 2, Insomnia, HAR,
//! serta ekspor Postman v2.1 dan OpenAPI 3.
//!
//! Headless: tidak memakai `window_egui`, tidak menyentuh jaringan. Setiap
//! importer menghasilkan [`HttpWorkspace`] dari model yang sudah ada.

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
    let result = match format {
        ImportFormat::OpenApi3 => openapi::import_openapi3(&doc, source_name)?,
        ImportFormat::Swagger2 => openapi::import_swagger2(&doc, source_name)?,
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
        other => return Err(format!("{} import is not available yet", other.label())),
    };
    Ok((format, result))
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
}
