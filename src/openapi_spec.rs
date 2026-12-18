//! Loader OpenAPI minimal (OpenAPI 3.0/3.1 dan Swagger 2) untuk contract test.
//!
//! Hanya yang dibutuhkan pemeriksa kontrak: operasi (method + template path),
//! respons terdokumentasi per status beserta skemanya, base path dari
//! `servers`/`basePath`, dan dokumen utuh untuk resolve `$ref` lokal. Importer
//! OpenAPI (Gelombang 2) harus dibangun di atas [`parse`], bukan parser kedua.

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

/// Parse dokumen: JSON bila diawali `{`, selain itu YAML.
pub fn parse(text: &str) -> Result<OpenApiSpec, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root: Value = if text.trim_start().starts_with('{') {
        serde_json::from_str(text).map_err(|e| format!("the contract is not valid JSON: {e}"))?
    } else {
        yaml_to_json(&crate::repo_setup::yaml::parse(text), None)
    };
    let version = |key: &str| {
        root.get(key).and_then(|v| match v {
            Value::String(s) => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
    };
    let not_spec = || "not an OpenAPI 3 or Swagger 2 document".to_string();
    let dialect = match (version("swagger"), version("openapi")) {
        (Some(v), _) if v == "2.0" || v == "2" => SpecDialect::Swagger2,
        (_, Some(v)) if v.starts_with("3.0") => SpecDialect::OpenApi30,
        (_, Some(v)) if v.starts_with("3.1") => SpecDialect::OpenApi31,
        _ => return Err(not_spec()),
    };
    let base_paths = match dialect {
        SpecDialect::Swagger2 => root
            .get("basePath")
            .and_then(Value::as_str)
            .map(url_path)
            .filter(|p| !p.is_empty())
            .into_iter()
            .collect(),
        _ => {
            let mut out: Vec<String> = Vec::new();
            for s in root
                .get("servers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(p) = s.get("url").and_then(Value::as_str).map(url_path)
                    && !p.is_empty()
                    && !out.contains(&p)
                {
                    out.push(p);
                }
            }
            out
        }
    };
    let mut operations = Vec::new();
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            let Some(item) = item.as_object() else {
                continue;
            };
            for m in METHODS {
                let Some(op) = item.get(m) else {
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
        .map(|(code, resp)| {
            let resp = resolve(root, resp);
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
            let status = if code.eq_ignore_ascii_case("default") {
                "default".to_string()
            } else {
                code.to_ascii_uppercase()
            };
            ResponseDoc { status, schemas }
        })
        .collect()
}

/// Ikuti `$ref` lokal (`#/a/b`) beberapa kali; ref yang tidak ketemu = nilai asal.
fn resolve<'a>(root: &'a Value, mut v: &'a Value) -> &'a Value {
    for _ in 0..16 {
        let Some(r) = v.get("$ref").and_then(Value::as_str) else {
            return v;
        };
        let Some(ptr) = r.strip_prefix('#') else {
            return v;
        };
        match root.pointer(ptr) {
            Some(next) => v = next,
            None => return v,
        }
    }
    v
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

impl OpenApiSpec {
    /// Operasi untuk method + path URL (host diabaikan, base path dilepas).
    pub fn find_operation(&self, method: &str, url_path: &str) -> Option<&Operation> {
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
        // (skor: cocok persis lebih dulu, lalu segmen literal terbanyak).
        let mut best: Option<((u8, usize), &Operation)> = None;
        for cand in &candidates {
            let actual = segments(cand);
            for op in self
                .operations
                .iter()
                .filter(|o| o.method.eq_ignore_ascii_case(method))
            {
                let template = segments(&op.path);
                let score = match path_score(&template, &actual) {
                    Some(l) => Some((2, l)),
                    // Tanpa base path terdokumentasi, prefix gateway yang tidak
                    // dikenal (`/v2/...`) boleh dilewati.
                    None if self.base_paths.is_empty() && actual.len() > template.len() => {
                        path_score(&template, &actual[actual.len() - template.len()..])
                            .map(|l| (1, l))
                    }
                    None => None,
                };
                if let Some(s) = score
                    && best.as_ref().is_none_or(|(b, _)| s > *b)
                {
                    best = Some((s, op));
                }
            }
        }
        best.map(|(_, op)| op)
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
fn yaml_to_json(y: &Yaml, key: Option<&str>) -> Value {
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
            if k == "const" || k == "default" {
                return literal_or_string(s);
            }
            Value::String(s.clone())
        }
        Yaml::List(items) => Value::Array(
            items
                .iter()
                .map(|item| match (key, item) {
                    (Some("enum"), Yaml::Str(s)) => literal_or_string(s),
                    _ => yaml_to_json(item, None),
                })
                .collect(),
        ),
        Yaml::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), yaml_to_json(v, Some(k))))
                .collect(),
        ),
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
"#;
        let spec = parse(yaml).unwrap();
        let op = spec.find_operation("GET", "/n").unwrap();
        let schema = &response_for(op, 200).unwrap().schemas[0].1;
        let props = &schema["properties"];
        assert_eq!(props["n"]["minimum"], json!(1));
        assert_eq!(props["n"]["nullable"], json!(true));
        assert_eq!(props["code"]["pattern"], json!("^[0-9]+$"));
        assert_eq!(props["kind"]["enum"], json!([1, "a", true]));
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
