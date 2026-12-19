//! Lapisan dokumen OpenAPI bersama dan loader kontrak (OpenAPI 3.x, Swagger 2).
//!
//! Lapisan dokumen dipakai juga oleh importer `crate::http_import`:
//! [`load_document`] (JSON atau YAML subset bertipe), [`resolve_ref`],
//! [`dialect`] dan [`server_urls`]. Sisanya khusus contract test: operasi
//! (method + template path), respons terdokumentasi per status beserta
//! skemanya, dan pencocokan path request. Lihat ADR 0051.

use serde_json::Value;

use crate::repo_setup::yaml::Yaml;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecDialect {
    Swagger2,
    OpenApi30,
    OpenApi31,
}

impl SpecDialect {
    pub fn label(self) -> &'static str {
        match self {
            SpecDialect::Swagger2 => "Swagger 2.0",
            SpecDialect::OpenApi30 => "OpenAPI 3.0",
            SpecDialect::OpenApi31 => "OpenAPI 3.1",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResponseDoc {
    /// "200", "2XX" atau "default".
    pub status: String,
    /// (media type, schema). Kosong = tanpa body terdokumentasi.
    pub schemas: Vec<(String, Value)>,
    /// `$ref` respons yang tidak bisa di-resolve (eksternal, hilang, siklis).
    pub unresolved: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    /// Huruf besar, mis. "GET".
    pub method: String,
    /// Template, mis. "/users/{id}".
    pub path: String,
    pub operation_id: Option<String>,
    pub responses: Vec<ResponseDoc>,
}

impl Operation {
    /// Kunci tampilan, mis. "GET /users/{id}".
    pub fn key(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenApiSpec {
    pub dialect: SpecDialect,
    /// Prefix path dari `servers[].url` (OAS3) atau `basePath` (Swagger 2), tanpa "/" akhir.
    pub base_paths: Vec<String>,
    pub operations: Vec<Operation>,
    /// Dokumen utuh untuk resolve `$ref`.
    pub root: Value,
}

pub const MAX_SPEC_BYTES: u64 = 20 * 1024 * 1024;

/// Batas panjang rantai `$ref`.
const MAX_REF_DEPTH: usize = 32;

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Kata kunci skema yang nilainya angka (YAML tidak menyimpan tipe skalar).
const NUMBER_KEYS: [&str; 11] = [
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "minProperties",
    "maxProperties",
    "multipleOf",
];

/// Kata kunci skema yang nilainya boolean.
const BOOL_KEYS: [&str; 8] = [
    "nullable",
    "uniqueItems",
    "readOnly",
    "writeOnly",
    "deprecated",
    "additionalProperties",
    "exclusiveMinimum",
    "exclusiveMaximum",
];

/// Pesan untuk YAML yang tidak terbaca parser subset.
pub const UNREADABLE_YAML: &str =
    "Could not read this YAML file; export the spec as JSON and try again";

/// Kunci tingkat atas yang dikenali (OpenAPI, Swagger, Insomnia, HAR,
/// Postman); YAML tanpa salah satunya dianggap tidak terbaca, bukan dokumen
/// kosong yang tampak sukses.
const KNOWN_KEYS: &[&str] = &["openapi", "swagger", "_type", "type", "log", "info", "item"];

/// Teks file → JSON: JSON bila diawali `{`/`[`, selain itu YAML subset dengan
/// tipe kata kunci skema dipulihkan (lihat [`yaml_to_json`]). BOM dibuang.
pub fn load_document(text: &str) -> Result<Value, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return serde_json::from_str(trimmed).map_err(|e| format!("Invalid JSON: {e}"));
    }
    let yaml = crate::repo_setup::yaml::parse(trimmed);
    let known = match &yaml {
        Yaml::Map(entries) => entries
            .iter()
            .any(|(k, _)| KNOWN_KEYS.contains(&k.as_str())),
        _ => false,
    };
    if !known {
        return Err(UNREADABLE_YAML.to_string());
    }
    Ok(yaml_to_json(&yaml, None, false))
}

/// Versi sebagai teks: `"3.0.1"` atau angka JSON `3.1`.
fn version_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Dialek dokumen: Swagger `2`/`2.0`; OpenAPI `3.0*` → 3.0; `3` atau `3.*`
/// lainnya (3.1, 3.2, …) → 3.1 (JSON Schema 2020-12).
pub fn dialect(doc: &Value) -> Option<SpecDialect> {
    if let Some(v) = doc.get("swagger").and_then(version_text)
        && (v == "2" || v == "2.0")
    {
        return Some(SpecDialect::Swagger2);
    }
    let v = doc.get("openapi").and_then(version_text)?;
    if v.starts_with("3.0") {
        Some(SpecDialect::OpenApi30)
    } else if v == "3" || v.starts_with("3.") {
        Some(SpecDialect::OpenApi31)
    } else {
        None
    }
}

/// Ikuti `$ref` lokal (`#/...`, JSON Pointer `~0`/`~1`). Tanpa `$ref`
/// mengembalikan `v`. Ref eksternal, rantai terlalu panjang, atau siklus
/// menghasilkan `None`.
pub fn resolve_ref<'a>(root: &'a Value, v: &'a Value) -> Option<&'a Value> {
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
        // `Value::pointer` sudah menangani `~0`/`~1`.
        cur = root.pointer(pointer)?;
    }
    None
}

/// URL server dokumen, urut seperti di dokumen, tanpa "/" akhir.
///
/// OpenAPI 3: `servers[].url` dengan `{variabel}` diganti nilai `default`-nya
/// (bisa relatif, mis. `/v1`). Swagger 2: `scheme://host` + `basePath`, atau
/// `basePath` saja bila tanpa host. Kosong bila dokumen tidak menyebutnya.
pub fn server_urls(doc: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if dialect(doc) == Some(SpecDialect::Swagger2) {
        let base_path = doc
            .get("basePath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .trim_end_matches('/');
        let host = doc
            .get("host")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|h| !h.is_empty());
        match host {
            Some(host) => {
                let scheme = doc
                    .pointer("/schemes/0")
                    .and_then(Value::as_str)
                    .unwrap_or("https");
                out.push(format!("{scheme}://{host}{base_path}"));
            }
            None if !base_path.is_empty() => out.push(base_path.to_string()),
            None => {}
        }
        return out;
    }
    for server in doc
        .get("servers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mut url) = server
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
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
        let url = url.trim().trim_end_matches('/').to_string();
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// Parse dokumen kontrak (JSON atau YAML).
pub fn parse(text: &str) -> Result<OpenApiSpec, String> {
    let root = load_document(text)?;
    let Some(dialect) = dialect(&root) else {
        return Err("not an OpenAPI 3 or Swagger 2 document".to_string());
    };
    let mut base_paths: Vec<String> = Vec::new();
    for u in server_urls(&root) {
        let p = url_path(&u);
        if !p.is_empty() && !base_paths.contains(&p) {
            base_paths.push(p);
        }
    }
    let mut operations = Vec::new();
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            let Some(item) = resolve_ref(&root, item).and_then(Value::as_object) else {
                continue;
            };
            for m in METHODS {
                let Some(op) = item.get(m).and_then(|o| resolve_ref(&root, o)) else {
                    continue;
                };
                operations.push(Operation {
                    method: m.to_ascii_uppercase(),
                    path: path.clone(),
                    operation_id: op
                        .get("operationId")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    responses: responses(&root, dialect, op),
                });
            }
        }
    }
    Ok(OpenApiSpec {
        dialect,
        base_paths,
        operations,
        root,
    })
}

/// Baca file kontrak (maksimal [`MAX_SPEC_BYTES`]).
pub fn load(path: &std::path::Path) -> Result<OpenApiSpec, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if meta.len() > MAX_SPEC_BYTES {
        return Err(format!(
            "the contract file is larger than {} MB",
            MAX_SPEC_BYTES / (1024 * 1024)
        ));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse(&text)
}

/// Respons terdokumentasi satu operasi.
fn responses(root: &Value, dialect: SpecDialect, op: &Value) -> Vec<ResponseDoc> {
    let Some(map) = op.get("responses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let produces: Vec<String> = op
        .get("produces")
        .or_else(|| root.get("produces"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec!["application/json".to_string()]);
    map.iter()
        .map(|(code, raw)| {
            let status = if code.eq_ignore_ascii_case("default") {
                "default".to_string()
            } else {
                code.to_ascii_uppercase()
            };
            let Some(resp) = resolve_ref(root, raw) else {
                let r = raw.get("$ref").and_then(Value::as_str).unwrap_or("$ref");
                return ResponseDoc {
                    status,
                    schemas: Vec::new(),
                    unresolved: Some(r.to_string()),
                };
            };
            let mut schemas = Vec::new();
            match dialect {
                SpecDialect::Swagger2 => {
                    if let Some(s) = resp.get("schema") {
                        for m in &produces {
                            schemas.push((m.clone(), s.clone()));
                        }
                    }
                }
                _ => {
                    for (media, m) in resp
                        .get("content")
                        .and_then(Value::as_object)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(s) = m.get("schema") {
                            schemas.push((media.to_ascii_lowercase(), s.clone()));
                        }
                    }
                }
            }
            ResponseDoc {
                status,
                schemas,
                unresolved: None,
            }
        })
        .collect()
}

/// Path dari URL server (`https://h/v1` → `/v1`, `/v1/` → `/v1`), tanpa query.
fn url_path(u: &str) -> String {
    let u = u.trim();
    let path = match u.find("://") {
        Some(i) => {
            let rest = &u[i + 3..];
            rest.find('/').map(|j| &rest[j..]).unwrap_or("")
        }
        None => u,
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.trim_end_matches('/').to_string()
}

fn segments(path: &str) -> Vec<&str> {
    path.split('/').filter(|s| !s.is_empty()).collect()
}

/// Bagian `path` yang memuat `n` segmen pertama, mis. (`/v2/users/1`, 1) → `/v2`.
fn prefix_of(path: &str, n: usize) -> &str {
    let mut seen = 0;
    let bytes = path.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' {
            i += 1;
            continue;
        }
        let end = path[i..].find('/').map_or(path.len(), |j| i + j);
        seen += 1;
        if seen == n {
            return &path[..end];
        }
        i = end;
    }
    path
}

/// Cocokkan satu segmen request dengan segmen template; `Some(true)` = literal.
fn segment_matches(template: &str, actual: &str) -> Option<bool> {
    if !template.contains('{') {
        return (template == actual).then_some(true);
    }
    if template.starts_with('{') && template.ends_with('}') && template.matches('{').count() == 1 {
        return (!actual.is_empty()).then_some(false);
    }
    // Template sebagian, mis. `{id}.json`: bagian literal harus berurutan.
    let mut pattern = String::from("^");
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        pattern.push_str(&regex::escape(&rest[..open]));
        pattern.push_str("[^/]+");
        rest = match rest[open..].find('}') {
            Some(close) => &rest[open + close + 1..],
            None => "",
        };
    }
    pattern.push_str(&regex::escape(rest));
    pattern.push('$');
    regex::Regex::new(&pattern)
        .ok()
        .filter(|re| re.is_match(actual))
        .map(|_| false)
}

/// Jumlah segmen literal bila `template` cocok dengan `actual`.
fn path_score(template: &[&str], actual: &[&str]) -> Option<usize> {
    if template.len() != actual.len() {
        return None;
    }
    let mut literal = 0;
    for (t, a) in template.iter().zip(actual) {
        if segment_matches(t, a)? {
            literal += 1;
        }
    }
    Some(literal)
}

/// Operasi yang cocok dengan request.
#[derive(Debug, Clone, PartialEq)]
pub struct OperationMatch<'a> {
    pub op: &'a Operation,
    /// Prefix path yang dilewati (gateway tak dikenal, mis. `/v2`); hanya bila
    /// dokumen tidak punya base path dan template punya segmen literal.
    pub skipped_prefix: Option<String>,
}

impl OpenApiSpec {
    /// Operasi untuk method + path URL (host diabaikan, base path dilepas).
    pub fn find_operation(&self, method: &str, url_path: &str) -> Option<&Operation> {
        self.match_operation(method, url_path).map(|m| m.op)
    }

    /// Seperti [`Self::find_operation`], ditambah prefix yang dilewati.
    pub fn match_operation<'s>(
        &'s self,
        method: &str,
        url_path: &str,
    ) -> Option<OperationMatch<'s>> {
        let raw = if url_path.contains("://") {
            self::url_path(url_path)
        } else {
            url_path
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_string()
        };
        let mut candidates: Vec<String> = vec![raw.clone()];
        for base in &self.base_paths {
            if let Some(rest) = raw.strip_prefix(base.as_str())
                && (rest.is_empty() || rest.starts_with('/'))
            {
                candidates.insert(0, rest.to_string());
            }
        }
        // (skor: cocok persis lebih dulu, lalu segmen literal terbanyak; skor
        // sama → yang dideklarasikan lebih dulu).
        let mut best: Option<((u8, usize), OperationMatch<'s>)> = None;
        for cand in &candidates {
            let actual = segments(cand);
            for op in self
                .operations
                .iter()
                .filter(|o| o.method.eq_ignore_ascii_case(method))
            {
                let template = segments(&op.path);
                let has_literal = template.iter().any(|t| !t.contains('{'));
                let (score, skipped) = match path_score(&template, &actual) {
                    Some(l) => (Some((2, l)), None),
                    // Tanpa base path terdokumentasi, prefix gateway yang tidak
                    // dikenal (`/v2/...`) boleh dilewati, tetapi hanya untuk
                    // template yang punya segmen literal: `/` dan `/{tenant}`
                    // tidak boleh menangkap semua request.
                    None if self.base_paths.is_empty()
                        && has_literal
                        && actual.len() > template.len() =>
                    {
                        let cut = actual.len() - template.len();
                        (
                            path_score(&template, &actual[cut..]).map(|l| (1, l)),
                            Some(cut),
                        )
                    }
                    None => (None, None),
                };
                if let Some(s) = score
                    && best.as_ref().is_none_or(|(b, _)| s > *b)
                {
                    let skipped_prefix = skipped.map(|cut| prefix_of(cand, cut).to_string());
                    best = Some((s, OperationMatch { op, skipped_prefix }));
                }
            }
        }
        best.map(|(_, m)| m)
    }

    /// Dialek skema: OpenApi30 untuk Swagger 2 / OAS 3.0, Draft2020 untuk 3.1.
    pub fn dialect_for_schemas(&self) -> crate::json_schema_check::Dialect {
        match self.dialect {
            SpecDialect::OpenApi31 => crate::json_schema_check::Dialect::Draft2020,
            _ => crate::json_schema_check::Dialect::OpenApi30,
        }
    }
}

/// Respons terdokumentasi untuk status: persis > "4XX" > "default".
pub fn response_for(op: &Operation, status: u16) -> Option<&ResponseDoc> {
    let exact = status.to_string();
    let range = format!("{}XX", status / 100);
    op.responses
        .iter()
        .find(|r| r.status == exact)
        .or_else(|| op.responses.iter().find(|r| r.status == range))
        .or_else(|| op.responses.iter().find(|r| r.status == "default"))
}

/// Teks polos YAML menjadi angka/bool/null bila berupa literal JSON.
fn literal_or_string(s: &str) -> Value {
    match serde_json::from_str::<Value>(s.trim()) {
        Ok(v @ (Value::Number(_) | Value::Bool(_) | Value::Null)) => v,
        _ => Value::String(s.to_string()),
    }
}

/// YAML → JSON. Parser YAML internal tidak menyimpan tipe skalar maupun tanda
/// kutip, jadi tipe dipulihkan per kata kunci skema; skalar lain tetap string.
/// `string_typed` = map induk punya `type: string`, sehingga nilai
/// `enum`/`const`/`default` tetap string ("1", "true", "200").
fn yaml_to_json(y: &Yaml, key: Option<&str>, string_typed: bool) -> Value {
    match y {
        Yaml::Null => Value::Null,
        Yaml::Str(s) => {
            let k = key.unwrap_or("");
            let t = s.trim();
            if BOOL_KEYS.contains(&k) && (t == "true" || t == "false") {
                return Value::Bool(t == "true");
            }
            if NUMBER_KEYS.contains(&k) {
                if let Ok(i) = t.parse::<i64>() {
                    return Value::from(i);
                }
                if let Some(n) = t.parse::<f64>().ok().and_then(serde_json::Number::from_f64) {
                    return Value::Number(n);
                }
            }
            if (k == "const" || k == "default") && !string_typed {
                return literal_or_string(s);
            }
            Value::String(s.clone())
        }
        Yaml::List(items) => Value::Array(
            items
                .iter()
                .map(|item| match (key, item) {
                    (Some("enum"), Yaml::Str(s)) if !string_typed => literal_or_string(s),
                    _ => yaml_to_json(item, None, false),
                })
                .collect(),
        ),
        Yaml::Map(entries) => {
            let is_string = entries
                .iter()
                .any(|(k, v)| k == "type" && matches!(v, Yaml::Str(t) if t.trim() == "string"));
            Value::Object(
                entries
                    .iter()
                    .map(|(k, v)| (k.clone(), yaml_to_json(v, Some(k), is_string)))
                    .collect(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OAS3: &str = r##"{"openapi":"3.0.3","servers":[{"url":"https://api.x.io/v1"}],
      "paths":{
        "/users/{id}":{"get":{"operationId":"getUser","responses":{
          "200":{"description":"ok","content":{"application/json":{"schema":{"$ref":"#/components/schemas/User"}}}},
          "404":{"description":"not found"},
          "default":{"$ref":"#/components/responses/Error"}}}},
        "/users":{"post":{"responses":{"201":{"description":"created"}}}}},
      "components":{
        "schemas":{"User":{"type":"object","properties":{"id":{"type":"integer"}}}},
        "responses":{"Error":{"description":"e","content":{"application/json":{"schema":{"type":"object"}}}}}}}"##;

    #[test]
    fn parses_openapi3_json_operations_and_refs() {
        let spec = parse(OAS3).unwrap();
        assert_eq!(spec.dialect, SpecDialect::OpenApi30);
        assert_eq!(spec.base_paths, ["/v1"]);
        assert_eq!(spec.operations.len(), 2);
        let get = spec.find_operation("GET", "/v1/users/7").unwrap();
        assert_eq!(get.operation_id.as_deref(), Some("getUser"));
        assert_eq!(response_for(get, 200).unwrap().schemas.len(), 1);
        assert!(response_for(get, 404).unwrap().schemas.is_empty());
        let fallback = response_for(get, 500).unwrap();
        assert_eq!(fallback.status, "default");
        assert_eq!(fallback.schemas.len(), 1, "response $ref resolved");
        assert_eq!(
            spec.dialect_for_schemas(),
            crate::json_schema_check::Dialect::OpenApi30
        );
    }

    #[test]
    fn parses_swagger2_with_base_path_and_produces() {
        let spec = parse(
            r#"{"swagger":"2.0","basePath":"/api/","produces":["application/json"],
              "paths":{"/items":{
                "get":{"produces":["application/xml"],"responses":{"200":{"schema":{"type":"array"}}}},
                "post":{"responses":{"201":{"schema":{"type":"object"}},"4XX":{"description":"bad"}}}}}}"#,
        )
        .unwrap();
        assert_eq!(spec.dialect, SpecDialect::Swagger2);
        assert_eq!(spec.base_paths, ["/api"]);
        let get = spec.find_operation("get", "/api/items").unwrap();
        assert_eq!(
            response_for(get, 200).unwrap().schemas[0].0,
            "application/xml"
        );
        let post = spec.find_operation("POST", "/api/items/").unwrap();
        assert_eq!(
            response_for(post, 201).unwrap().schemas[0].0,
            "application/json"
        );
        assert_eq!(response_for(post, 422).unwrap().status, "4XX");
        assert!(response_for(post, 500).is_none());
    }

    #[test]
    fn matches_paths_with_base_and_literals() {
        let spec = parse(
            r#"{"openapi":"3.0.0","servers":[{"url":"https://api.x.io/v1"}],"paths":{
              "/users/{id}":{"get":{"responses":{}}},
              "/users/me":{"get":{"responses":{}}},
              "/files/{name}.json":{"get":{"responses":{}}}}}"#,
        )
        .unwrap();
        let path = |m: &str, u: &str| spec.find_operation(m, u).map(|o| o.path.clone());
        assert_eq!(
            path("GET", "https://staging.x.io/v1/users/42/").as_deref(),
            Some("/users/{id}")
        );
        assert_eq!(path("GET", "/v1/users/me").as_deref(), Some("/users/me"));
        assert_eq!(
            path("GET", "/v1/users/42?x=1").as_deref(),
            Some("/users/{id}")
        );
        assert_eq!(
            path("GET", "/v1/files/a.json").as_deref(),
            Some("/files/{name}.json")
        );
        assert_eq!(path("POST", "/v1/users/42"), None);
        assert_eq!(path("GET", "/v2/users/42"), None);
        let bare = parse(r#"{"openapi":"3.0.0","paths":{"/users/{id}":{"get":{"responses":{}}}}}"#)
            .unwrap();
        assert_eq!(
            bare.find_operation("GET", "/v2/users/42")
                .map(|o| o.path.as_str()),
            Some("/users/{id}")
        );
        assert_eq!(
            bare.match_operation("GET", "/gw/v2/users/42")
                .and_then(|m| m.skipped_prefix)
                .as_deref(),
            Some("/gw/v2")
        );
        assert_eq!(
            bare.match_operation("GET", "/users/42")
                .and_then(|m| m.skipped_prefix)
                .as_deref(),
            None
        );
    }

    #[test]
    fn suffix_match_needs_a_literal_segment() {
        let spec = parse(
            r#"{"openapi":"3.0.0","paths":{
              "/":{"get":{"responses":{}}},
              "/{tenant}":{"get":{"responses":{}}},
              "/health":{"get":{"responses":{}}}}}"#,
        )
        .unwrap();
        let path = |u: &str| spec.find_operation("GET", u).map(|o| o.path.clone());
        assert_eq!(path("/").as_deref(), Some("/"));
        assert_eq!(path("/acme").as_deref(), Some("/{tenant}"));
        assert_eq!(path("/acme/orders/1"), None);
        assert_eq!(path("/internal/health").as_deref(), Some("/health"));
    }

    #[test]
    fn equal_scores_keep_declaration_order() {
        let spec = parse(
            r#"{"openapi":"3.0.0","paths":{
              "/{y}/b":{"get":{"responses":{}}},
              "/a/{x}":{"get":{"responses":{}}}}}"#,
        )
        .unwrap();
        assert_eq!(spec.operations[0].path, "/{y}/b");
        assert_eq!(
            spec.find_operation("GET", "/a/b").map(|o| o.path.as_str()),
            Some("/{y}/b")
        );
    }

    #[test]
    fn unresolvable_response_ref_is_kept() {
        let spec = parse(
            r##"{"openapi":"3.0.0","paths":{"/a":{"get":{"responses":{
              "200":{"$ref":"#/components/responses/Missing"}}}}}}"##,
        )
        .unwrap();
        let op = spec.find_operation("GET", "/a").unwrap();
        assert_eq!(
            response_for(op, 200).unwrap().unresolved.as_deref(),
            Some("#/components/responses/Missing")
        );
    }

    /// Satu fixture untuk importer dan contract test: variabel server,
    /// path item `$ref`, versi 3.2.
    const SHARED: &str = r##"{"openapi":"3.2.0","info":{"title":"Shared"},
      "servers":[{"url":"https://{env}.x.io/{ver}","variables":{
        "env":{"default":"staging"},"ver":{"default":"v1"}}}],
      "paths":{"/users/{id}":{"$ref":"#/components/pathItems/User"}},
      "components":{"pathItems":{"User":{"get":{"responses":{
        "200":{"description":"ok","content":{"application/json":{"schema":{"type":"object"}}}}}}}}}}"##;

    #[test]
    fn shared_fixture_imports_and_matches_as_contract() {
        let doc = load_document(SHARED).unwrap();
        assert_eq!(dialect(&doc), Some(SpecDialect::OpenApi31));
        assert_eq!(server_urls(&doc), ["https://staging.x.io/v1"]);
        let imported = crate::http_import::import_any(SHARED, "shared.json").unwrap();
        assert_eq!(imported.total_requests, 1);
        assert_eq!(
            imported.workspaces[0].requests[0].url,
            "https://staging.x.io/v1/users/{{id}}"
        );
        let spec = parse(SHARED).unwrap();
        assert_eq!(spec.base_paths, ["/v1"]);
        let op = spec
            .find_operation("GET", "https://prod.x.io/v1/users/7")
            .unwrap();
        assert_eq!(op.key(), "GET /users/{id}");
        assert_eq!(response_for(op, 200).unwrap().schemas.len(), 1);
    }

    #[test]
    fn importer_and_contract_share_the_document_layer() {
        assert_eq!(
            dialect(&json!({"openapi": "3.0.3"})),
            Some(SpecDialect::OpenApi30)
        );
        assert_eq!(
            dialect(&json!({"openapi": 3.1})),
            Some(SpecDialect::OpenApi31)
        );
        assert_eq!(
            dialect(&json!({"swagger": "2.0"})),
            Some(SpecDialect::Swagger2)
        );
        assert_eq!(dialect(&json!({"openapi": "2.0"})), None);
        assert_eq!(
            server_urls(&json!({"swagger": "2.0", "host": "h.io", "basePath": "/api/"})),
            ["https://h.io/api"]
        );
        let err = load_document("just words").unwrap_err();
        assert_eq!(err, UNREADABLE_YAML);
        assert_eq!(
            crate::http_import::parse_document("\u{feff}openapi: 3.0.0\ninfo:\n  title: T\n")
                .unwrap(),
            load_document("openapi: 3.0.0\ninfo:\n  title: T\n").unwrap()
        );
    }

    #[test]
    fn yaml_specs_get_typed_keywords() {
        let yaml = r#"openapi: 3.0.0
paths:
  /n:
    get:
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                type: object
                properties:
                  n:
                    type: integer
                    minimum: 1
                    nullable: true
                  code:
                    type: string
                    pattern: "^[0-9]+$"
                  kind:
                    enum: [1, "a", true]
                  code2:
                    type: string
                    enum: ["1", 'true', "200"]
                    default: "200"
                    const: "1"
"#;
        let spec = parse(yaml).unwrap();
        let op = spec.find_operation("GET", "/n").unwrap();
        let schema = &response_for(op, 200).unwrap().schemas[0].1;
        let props = &schema["properties"];
        assert_eq!(props["n"]["minimum"], json!(1));
        assert_eq!(props["n"]["nullable"], json!(true));
        assert_eq!(props["code"]["pattern"], json!("^[0-9]+$"));
        assert_eq!(props["kind"]["enum"], json!([1, "a", true]));
        assert_eq!(props["code2"]["enum"], json!(["1", "true", "200"]));
        assert_eq!(props["code2"]["default"], json!("200"));
        assert_eq!(props["code2"]["const"], json!("1"));
        let check = |v: Value| {
            crate::json_schema_check::validate(schema, &v, &spec.root, spec.dialect_for_schemas())
        };
        assert!(check(json!({"n": null})).is_empty());
        assert!(!check(json!({"n": 0})).is_empty());
    }

    #[test]
    fn rejects_other_documents() {
        assert!(
            parse(r#"{"foo":1}"#)
                .unwrap_err()
                .contains("not an OpenAPI")
        );
        assert!(parse("foo: bar\n").is_err());
        let path = std::env::temp_dir().join(format!(
            "tabular-openapi-big-{}-{}.json",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(21 * 1024 * 1024).unwrap();
        let err = load(&path).unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(err.contains("larger than"), "{err}");
    }
}
