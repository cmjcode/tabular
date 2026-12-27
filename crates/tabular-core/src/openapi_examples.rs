//! Contoh respons dari dokumen OpenAPI 3 / Swagger 2 untuk request collection.
//!
//! Headless dan tanpa jaringan. Dipakai saat import dan re-sync OpenAPI supaya
//! mock server langsung punya jawaban untuk setiap operasi. Hanya memakai API
//! publik importer (`resolve_ref`, `sample_from_schema`); dokumen sudah
//! di-parse oleh `http_import::parse_document`.

use serde_json::Value;

use crate::http_collection::{HttpFolder, HttpWorkspace, SavedExample, SavedRequest};
use crate::http_import::openapi::{resolve_ref, sample_from_schema};

/// Batas ukuran body satu contoh; contoh lebih besar dilewati.
const MAX_EXAMPLE_BODY: usize = 256 * 1024;
/// Batas jumlah contoh per request.
const MAX_EXAMPLES_PER_REQUEST: usize = 20;

/// Isi `examples` setiap request (yang belum punya contoh) dari respons
/// operasi yang cocok di `doc` (method + `route`). Mengembalikan jumlah
/// request yang mendapat contoh.
pub fn fill_examples(doc: &Value, workspaces: &mut [HttpWorkspace]) -> usize {
    let swagger2 = doc.get("swagger").is_some();
    let mut filled = 0;
    for ws in workspaces.iter_mut() {
        for req in ws.requests.iter_mut() {
            filled += usize::from(fill_request(doc, swagger2, req));
        }
        filled += fill_folders(doc, swagger2, &mut ws.folders);
    }
    filled
}

fn fill_folders(doc: &Value, swagger2: bool, folders: &mut [HttpFolder]) -> usize {
    let mut filled = 0;
    for f in folders.iter_mut() {
        for req in f.requests.iter_mut() {
            filled += usize::from(fill_request(doc, swagger2, req));
        }
        filled += fill_folders(doc, swagger2, &mut f.children);
    }
    filled
}

fn fill_request(doc: &Value, swagger2: bool, req: &mut SavedRequest) -> bool {
    if !req.examples.is_empty() {
        return false;
    }
    let Some(route) = req.route.as_deref() else {
        return false;
    };
    let method = req.method.label().to_ascii_lowercase();
    // `paths` memakai key path apa adanya; JSON pointer tidak dipakai karena
    // path berisi `/` dan `~`.
    let Some(op) = doc
        .get("paths")
        .and_then(|p| p.get(route))
        .and_then(|item| resolve_ref(doc, item))
        .and_then(|item| item.get(method.as_str()))
    else {
        return false;
    };
    let examples = examples_for_operation(doc, swagger2, op);
    if examples.is_empty() {
        return false;
    }
    req.examples = examples;
    true
}

/// Semua contoh untuk satu operasi, urut kode status. Default = 2xx pertama,
/// selain itu contoh pertama.
pub fn examples_for_operation(doc: &Value, swagger2: bool, op: &Value) -> Vec<SavedExample> {
    let Some(responses) = op.get("responses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut codes: Vec<(u16, &Value)> = responses
        .iter()
        .filter_map(|(code, resp)| Some((code.trim().parse::<u16>().ok()?, resp)))
        .filter(|(code, _)| (100..600).contains(code))
        .collect();
    codes.sort_by_key(|(c, _)| *c);

    let mut out = Vec::new();
    for (status, resp) in codes {
        let Some(resp) = resolve_ref(doc, resp) else {
            continue;
        };
        let description = resp
            .get("description")
            .and_then(Value::as_str)
            .and_then(|d| d.lines().next())
            .map(|d| d.trim().chars().take(40).collect::<String>())
            .unwrap_or_default();
        let base_name = if description.is_empty() {
            status.to_string()
        } else {
            format!("{status} {description}")
        };
        let bodies = if swagger2 {
            bodies_swagger2(doc, resp)
        } else {
            bodies_openapi3(doc, resp)
        };
        if bodies.is_empty() {
            // Respons tanpa body (mis. 204) tetap jadi contoh.
            out.push(new_example(base_name, status, None, String::new()));
            continue;
        }
        for b in bodies {
            if b.body.len() > MAX_EXAMPLE_BODY {
                continue;
            }
            let name = match &b.label {
                Some(label) => format!("{status} {label}"),
                None => base_name.clone(),
            };
            out.push(new_example(name, status, b.content_type, b.body));
        }
        if out.len() >= MAX_EXAMPLES_PER_REQUEST {
            out.truncate(MAX_EXAMPLES_PER_REQUEST);
            break;
        }
    }
    let default_idx = out
        .iter()
        .position(|e| (200..300).contains(&e.status))
        .unwrap_or(0);
    if let Some(e) = out.get_mut(default_idx) {
        e.is_default = true;
    }
    out
}

struct Body {
    label: Option<String>,
    content_type: Option<String>,
    body: String,
}

fn new_example(
    name: String,
    status: u16,
    content_type: Option<String>,
    body: String,
) -> SavedExample {
    SavedExample {
        id: crate::http_collection::unique_id("ex"),
        name,
        status,
        headers: content_type
            .map(|ct| vec![("Content-Type".to_string(), ct)])
            .unwrap_or_default(),
        body,
        is_default: false,
        saved_at: None,
    }
}

/// Pilih media type: JSON lebih dulu, selain itu yang pertama.
fn pick_media(content: &serde_json::Map<String, Value>) -> Option<(&String, &Value)> {
    content
        .iter()
        .find(|(k, _)| k.to_ascii_lowercase().contains("json"))
        .or_else(|| content.iter().next())
}

fn render_value(value: &Value, content_type: &str) -> String {
    match value {
        Value::String(s) if !content_type.to_ascii_lowercase().contains("json") => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn bodies_openapi3(doc: &Value, resp: &Value) -> Vec<Body> {
    let Some((ct, media)) = resp
        .get("content")
        .and_then(Value::as_object)
        .and_then(pick_media)
    else {
        return Vec::new();
    };
    let media = resolve_ref(doc, media).unwrap_or(media);
    if let Some(v) = media.get("example") {
        return vec![Body {
            label: None,
            content_type: Some(ct.clone()),
            body: render_value(v, ct),
        }];
    }
    if let Some(map) = media.get("examples").and_then(Value::as_object) {
        let named: Vec<Body> = map
            .iter()
            .filter_map(|(key, ex)| {
                let ex = resolve_ref(doc, ex)?;
                // `externalValue` tidak diambil (tanpa jaringan).
                let v = ex.get("value")?;
                Some(Body {
                    label: Some(key.clone()),
                    content_type: Some(ct.clone()),
                    body: render_value(v, ct),
                })
            })
            .collect();
        if !named.is_empty() {
            return named;
        }
    }
    match media.get("schema") {
        Some(schema) => vec![Body {
            label: None,
            content_type: Some(ct.clone()),
            body: render_value(&sample_from_schema(doc, schema, 0, &mut Vec::new()), ct),
        }],
        None => Vec::new(),
    }
}

fn bodies_swagger2(doc: &Value, resp: &Value) -> Vec<Body> {
    if let Some((ct, v)) = resp
        .get("examples")
        .and_then(Value::as_object)
        .and_then(pick_media)
    {
        return vec![Body {
            label: None,
            content_type: Some(ct.clone()),
            body: render_value(v, ct),
        }];
    }
    let ct = doc
        .get("produces")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("application/json")
        .to_string();
    match resp.get("schema") {
        Some(schema) => vec![Body {
            label: None,
            body: render_value(&sample_from_schema(doc, schema, 0, &mut Vec::new()), &ct),
            content_type: Some(ct),
        }],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::HttpMethod;

    const SPEC3: &str = r##"{
      "openapi": "3.0.0",
      "info": {"title": "Pets", "version": "1"},
      "paths": {
        "/pets/{id}": {
          "get": {
            "responses": {
              "404": {"$ref": "#/components/responses/NotFound"},
              "200": {
                "description": "A pet",
                "content": {"application/json": {
                  "examples": {
                    "cat": {"value": {"id": 1, "name": "Tom"}},
                    "dog": {"$ref": "#/components/examples/Dog"}
                  }
                }}
              }
            }
          },
          "delete": {"responses": {"204": {"description": "Deleted"}}}
        },
        "/pets": {
          "get": {"responses": {"200": {"description": "List",
            "content": {"application/json": {"schema": {"type": "array",
              "items": {"$ref": "#/components/schemas/Pet"}}}}}}}
        }
      },
      "components": {
        "schemas": {"Pet": {"type": "object", "properties": {"id": {"type": "integer"}}}},
        "examples": {"Dog": {"value": {"id": 2, "name": "Rex"}}},
        "responses": {"NotFound": {"description": "Not found",
          "content": {"application/json": {"example": {"error": "missing"}}}}}
      }
    }"##;

    fn req(id: &str, method: HttpMethod, route: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            method,
            route: Some(route.into()),
            ..Default::default()
        }
    }

    #[test]
    fn openapi3_examples_named_ref_and_schema() {
        let doc: Value = serde_json::from_str(SPEC3).expect("spec");
        let mut ws = vec![HttpWorkspace {
            id: "ws".into(),
            requests: vec![
                req("a", HttpMethod::GET, "/pets/{id}"),
                req("b", HttpMethod::DELETE, "/pets/{id}"),
                req("c", HttpMethod::GET, "/pets"),
                req("d", HttpMethod::POST, "/pets"),
            ],
            ..Default::default()
        }];
        assert_eq!(fill_examples(&doc, &mut ws), 3);
        let a = &ws[0].requests[0].examples;
        let names: Vec<_> = a.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["200 cat", "200 dog", "404 Not found"]);
        assert!(a[0].is_default && !a[1].is_default && !a[2].is_default);
        assert!(a[1].body.contains("Rex"));
        assert!(a[2].body.contains("missing"));
        assert_eq!(
            a[0].headers,
            vec![("Content-Type".to_string(), "application/json".to_string())]
        );
        let b = &ws[0].requests[1].examples;
        assert_eq!((b[0].status, b[0].body.as_str()), (204, ""));
        let c = &ws[0].requests[2].examples;
        let v: Value = serde_json::from_str(&c[0].body).expect("json");
        assert!(v.is_array());
        assert!(ws[0].requests[3].examples.is_empty());
    }

    #[test]
    fn existing_examples_are_kept() {
        let doc: Value = serde_json::from_str(SPEC3).expect("spec");
        let mut r = req("a", HttpMethod::GET, "/pets/{id}");
        r.examples = vec![SavedExample {
            name: "mine".into(),
            status: 200,
            ..Default::default()
        }];
        let mut ws = vec![HttpWorkspace {
            requests: vec![r],
            ..Default::default()
        }];
        assert_eq!(fill_examples(&doc, &mut ws), 0);
        assert_eq!(ws[0].requests[0].examples[0].name, "mine");
    }

    #[test]
    fn swagger2_examples_and_schema() {
        let doc: Value = serde_json::from_str(
            r#"{"swagger": "2.0", "info": {"title": "t", "version": "1"},
              "paths": {"/u": {"get": {"responses": {
                "200": {"description": "ok", "examples": {"application/json": {"n": 1}}},
                "500": {"description": "boom", "schema": {"type": "object",
                   "properties": {"msg": {"type": "string"}}}}
              }}}}}"#,
        )
        .expect("spec");
        let mut ws = vec![HttpWorkspace {
            requests: vec![req("a", HttpMethod::GET, "/u")],
            ..Default::default()
        }];
        assert_eq!(fill_examples(&doc, &mut ws), 1);
        let e = &ws[0].requests[0].examples;
        assert_eq!(e.len(), 2);
        assert!(e[0].is_default && e[0].body.contains("\"n\""));
        assert_eq!(e[1].status, 500);
        assert!(e[1].body.contains("msg"));
    }
}
