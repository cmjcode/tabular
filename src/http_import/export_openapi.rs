//! Ekspor collection sebagai OpenAPI 3.0.3.
//!
//! Hanya struktur (path, method, parameter, contoh body, skema auth) yang
//! diekspor; nilai rahasia tidak pernah ikut.

use serde_json::{Map, Value, json};

use crate::http_collection::{HttpFolder, HttpWorkspace, ParentAuth, SavedRequest};
use crate::models::structs::{HttpAuthType, HttpBodyType};

/// Header yang tidak dijadikan parameter: diatur oleh auth/body/klien.
const SKIPPED_HEADERS: [&str; 4] = ["authorization", "content-type", "accept", "cookie"];

/// Path template request: `route`, atau path URL dengan `{{x}}` → `{x}`.
pub(crate) fn route_of(req: &SavedRequest) -> String {
    if let Some(r) = req
        .route
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        return normalize_path(&vars_to_braces(r));
    }
    let url = req.url.trim();
    let url = url.split(['?', '#']).next().unwrap_or("");
    let path = if let Some(rest) = url.strip_prefix("{{") {
        // `{{base}}/users` → buang variabel origin di depan.
        match rest.find("}}") {
            Some(end) => &rest[end + 2..],
            None => "",
        }
    } else if let Some(pos) = url.find("://") {
        let after = &url[pos + 3..];
        after.find('/').map(|i| &after[i..]).unwrap_or("")
    } else {
        url
    };
    normalize_path(&vars_to_braces(path))
}

fn normalize_path(p: &str) -> String {
    let p = p.trim();
    if p.is_empty() {
        "/".to_string()
    } else if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    }
}

/// `{{x}}` → `{x}`.
fn vars_to_braces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                out.push('{');
                out.push_str(after[..end].trim());
                out.push('}');
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Origin URL (`https://host:port`), `{{base_url}}` untuk URL berbasis
/// variabel, `None` untuk URL relatif.
fn origin_of(url: &str) -> Option<(String, bool)> {
    let url = url.trim();
    if url.starts_with("{{") {
        return Some(("{{base_url}}".to_string(), true));
    }
    let pos = url.find("://")?;
    let after = &url[pos + 3..];
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..end];
    // `user:pass@host` → `host`: kredensial tidak masuk `servers`.
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    Some((format!("{}{}", &url[..pos + 3], host), false))
}

/// Nama `{x}` di route.
fn path_params(route: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = route;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else { break };
        let name = after[..end].trim();
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

fn request_auth(r: &SavedRequest) -> ParentAuth {
    ParentAuth {
        auth_type: r.auth_type.clone(),
        bearer_token: String::new(),
        basic_user: String::new(),
        basic_pass: String::new(),
        api_key_name: r.api_key_name.clone(),
        api_key_value: String::new(),
        api_key_in_header: r.api_key_in_header,
        auth: r.auth.clone(),
    }
}

/// Kumpulan skema keamanan yang dipakai, dalam urutan pertama muncul.
#[derive(Default)]
struct Schemes {
    list: Vec<(String, Value)>,
}

impl Schemes {
    /// Nama skema untuk auth ini (didaftarkan bila baru); `None` bila jenis
    /// auth tidak punya padanan OpenAPI.
    fn name_for(&mut self, a: &ParentAuth) -> Option<String> {
        let (name, scheme) = match a.auth_type {
            HttpAuthType::BearerToken | HttpAuthType::JwtBearer => (
                "bearerAuth".to_string(),
                json!({"type": "http", "scheme": "bearer"}),
            ),
            HttpAuthType::BasicAuth => (
                "basicAuth".to_string(),
                json!({"type": "http", "scheme": "basic"}),
            ),
            HttpAuthType::DigestAuth => (
                "digestAuth".to_string(),
                json!({"type": "http", "scheme": "digest"}),
            ),
            HttpAuthType::ApiKey => {
                let key = if a.api_key_name.trim().is_empty() {
                    "X-API-Key"
                } else {
                    a.api_key_name.trim()
                };
                let place = if a.api_key_in_header {
                    "header"
                } else {
                    "query"
                };
                (
                    format!("apiKey_{key}"),
                    json!({"type": "apiKey", "name": key, "in": place}),
                )
            }
            HttpAuthType::OAuth2 => {
                let x = &a.auth;
                let scopes = scopes_map(&x.oauth2_scope);
                let flow = match x.oauth2_grant {
                    crate::http_auth::OAuth2Grant::Password => "password",
                    _ => "clientCredentials",
                };
                let mut flows = Map::new();
                flows.insert(
                    flow.to_string(),
                    json!({"tokenUrl": x.oauth2_token_url, "scopes": scopes}),
                );
                (
                    "oauth2".to_string(),
                    json!({"type": "oauth2", "flows": Value::Object(flows)}),
                )
            }
            _ => return None,
        };
        if !self.list.iter().any(|(n, _)| *n == name) {
            self.list.push((name.clone(), scheme));
        }
        Some(name)
    }
}

fn scopes_map(scope: &str) -> Value {
    let mut m = Map::new();
    for s in scope.split_whitespace() {
        m.insert(s.to_string(), json!(""));
    }
    Value::Object(m)
}

struct Ctx {
    paths: Map<String, Value>,
    seen: Vec<(String, String)>,
    skipped: Vec<String>,
    servers: Vec<String>,
    variable_origin: bool,
    schemes: Schemes,
}

/// Collection → dokumen OpenAPI 3.0.3.
pub fn to_openapi3(ws: &HttpWorkspace) -> Value {
    let mut ctx = Ctx {
        paths: Map::new(),
        seen: Vec::new(),
        skipped: Vec::new(),
        servers: Vec::new(),
        variable_origin: false,
        schemes: Schemes::default(),
    };
    let root_auth = ws.auth.clone();
    for r in &ws.requests {
        add_operation(&mut ctx, r, None, root_auth.as_ref());
    }
    for f in &ws.folders {
        add_folder(&mut ctx, f, root_auth.as_ref(), 0);
    }

    let mut info = json!({"title": ws.name, "version": "1.0.0"});
    if ctx.variable_origin {
        info["description"] = json!(
            "Some request URLs start with a variable; set the {{base_url}} server to the real address."
        );
    }
    if !ctx.skipped.is_empty() {
        info["x-tabular-skipped"] = json!(ctx.skipped);
    }
    let mut doc = json!({
        "openapi": "3.0.3",
        "info": info,
        "paths": Value::Object(ctx.paths),
    });
    if !ctx.servers.is_empty() {
        doc["servers"] = Value::Array(ctx.servers.iter().map(|u| json!({"url": u})).collect());
    }
    if !ctx.schemes.list.is_empty() {
        let mut m = Map::new();
        for (n, s) in ctx.schemes.list {
            m.insert(n, s);
        }
        doc["components"] = json!({"securitySchemes": Value::Object(m)});
    }
    doc
}

fn add_folder(ctx: &mut Ctx, f: &HttpFolder, inherited: Option<&ParentAuth>, depth: usize) {
    let auth = f.auth.as_ref().or(inherited);
    for r in &f.requests {
        add_operation(ctx, r, Some(&f.name), auth);
    }
    if depth < 32 {
        for c in &f.children {
            add_folder(ctx, c, auth, depth + 1);
        }
    }
}

fn add_operation(
    ctx: &mut Ctx,
    r: &SavedRequest,
    tag: Option<&str>,
    inherited: Option<&ParentAuth>,
) {
    let route = route_of(r);
    let method = r.method.label().to_ascii_lowercase();
    if ctx.seen.iter().any(|(p, m)| *p == route && *m == method) {
        ctx.skipped.push(r.name.clone());
        return;
    }
    ctx.seen.push((route.clone(), method.clone()));
    if let Some((origin, variable)) = origin_of(&r.url) {
        ctx.variable_origin |= variable;
        if !ctx.servers.contains(&origin) {
            ctx.servers.push(origin);
        }
    }

    let mut params: Vec<Value> = path_params(&route)
        .into_iter()
        .map(|n| json!({"name": n, "in": "path", "required": true, "schema": {"type": "string"}}))
        .collect();
    for (k, v, on) in &r.params {
        if *on && !k.trim().is_empty() {
            params.push(param("query", k, v));
        }
    }
    for (k, v, on) in &r.headers {
        let lower = k.trim().to_ascii_lowercase();
        // Header rahasia (X-Api-Key, X-Auth-Token, …) tidak diekspor sama sekali.
        if *on
            && !lower.is_empty()
            && !SKIPPED_HEADERS.contains(&lower.as_str())
            && !crate::http_tests::is_sensitive_var(k.trim())
        {
            params.push(param("header", k.trim(), v));
        }
    }

    let mut op = json!({"summary": r.name});
    if !r.description.trim().is_empty() {
        op["description"] = json!(r.description);
    }
    if let Some(t) = tag {
        op["tags"] = json!([t]);
    }
    if !params.is_empty() {
        op["parameters"] = Value::Array(params);
    }
    if let Some(body) = request_body(r) {
        op["requestBody"] = body;
    }
    // Auth efektif: milik request, kecuali "inherit" → folder/workspace.
    let own = request_auth(r);
    let effective = if r.auth_type == HttpAuthType::InheritParent {
        inherited.cloned()
    } else {
        Some(own)
    };
    match effective {
        Some(a) if a.auth_type == HttpAuthType::NoAuth => op["security"] = json!([]),
        Some(a) => {
            if let Some(name) = ctx.schemes.name_for(&a) {
                op["security"] = json!([{ name: [] }]);
            }
        }
        None => {}
    }
    op["responses"] = json!({"default": {"description": "Response"}});

    let entry = ctx
        .paths
        .entry(route)
        .or_insert_with(|| Value::Object(Map::new()));
    entry[method.as_str()] = op;
}

fn param(place: &str, name: &str, value: &str) -> Value {
    let mut p = json!({"name": name, "in": place, "schema": {"type": "string"}});
    // Contoh hanya untuk nilai literal; `{{var}}` tidak berarti bagi pembaca
    // spec, dan nilai bernama rahasia (`access_token`) tidak pernah ditulis.
    if !value.is_empty() && !value.contains("{{") && !crate::http_tests::is_sensitive_var(name) {
        p["example"] = json!(value);
    }
    p
}

fn form_schema(r: &SavedRequest, with_files: bool) -> Value {
    let mut props = Map::new();
    for (k, _, on) in &r.form_data {
        if *on && !k.trim().is_empty() {
            props.insert(k.trim().to_string(), json!({"type": "string"}));
        }
    }
    if with_files {
        for (k, _, on) in &r.form_files {
            if *on && !k.trim().is_empty() {
                props.insert(
                    k.trim().to_string(),
                    json!({"type": "string", "format": "binary"}),
                );
            }
        }
    }
    json!({"type": "object", "properties": Value::Object(props)})
}

fn request_body(r: &SavedRequest) -> Option<Value> {
    let (media, content) = match r.body_type {
        HttpBodyType::NoBody => return None,
        HttpBodyType::Json | HttpBodyType::GraphQL => {
            let mut c = json!({"schema": {"type": "object"}});
            if !r.body_text.trim().is_empty() {
                c["example"] = serde_json::from_str::<Value>(&r.body_text)
                    .unwrap_or_else(|_| json!(r.body_text));
            }
            ("application/json", c)
        }
        HttpBodyType::Xml => ("application/xml", text_content(&r.body_text)),
        HttpBodyType::OtherText => ("text/plain", text_content(&r.body_text)),
        HttpBodyType::UrlEncoded => (
            "application/x-www-form-urlencoded",
            json!({"schema": form_schema(r, false)}),
        ),
        HttpBodyType::MultiPart => (
            "multipart/form-data",
            json!({"schema": form_schema(r, true)}),
        ),
        HttpBodyType::BinaryFile => (
            "application/octet-stream",
            json!({"schema": {"type": "string", "format": "binary"}}),
        ),
    };
    let mut m = Map::new();
    m.insert(media.to_string(), content);
    Some(json!({"content": Value::Object(m)}))
}

fn text_content(text: &str) -> Value {
    let mut c = json!({"schema": {"type": "string"}});
    if !text.trim().is_empty() {
        c["example"] = json!(text);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_import::openapi::{import_openapi3, tests::all_requests};
    use crate::models::structs::HttpMethod;

    fn req(name: &str, method: HttpMethod, url: &str) -> SavedRequest {
        SavedRequest {
            id: name.into(),
            name: name.into(),
            method,
            url: url.into(),
            auth_type: HttpAuthType::InheritParent,
            ..Default::default()
        }
    }

    fn sample() -> HttpWorkspace {
        let mut get_user = req(
            "Get user",
            HttpMethod::GET,
            "https://api.example.com/v1/users/{{id}}",
        );
        get_user.route = Some("/v1/users/{id}".into());
        let mut list = req(
            "List users",
            HttpMethod::GET,
            "https://api.example.com/v1/users",
        );
        list.params = vec![
            ("page".into(), "1".into(), true),
            ("off".into(), "x".into(), false),
        ];
        list.headers = vec![
            ("X-Trace".into(), "t".into(), true),
            ("Authorization".into(), "Bearer x".into(), true),
        ];
        let mut create = req(
            "Create user",
            HttpMethod::POST,
            "https://api.example.com/v1/users",
        );
        create.body_type = HttpBodyType::Json;
        create.body_text = r#"{"name":"a"}"#.into();
        create.auth_type = HttpAuthType::BasicAuth;
        let health = req("Health", HttpMethod::GET, "https://api.example.com/health");
        HttpWorkspace {
            id: "w".into(),
            name: "Users API".into(),
            requests: vec![health],
            folders: vec![HttpFolder {
                id: "f".into(),
                name: "users".into(),
                requests: vec![get_user, list, create],
                ..Default::default()
            }],
            auth: Some(ParentAuth {
                auth_type: HttpAuthType::BearerToken,
                bearer_token: "S3CR3T".into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn openapi_export_roundtrips_routes() {
        let ws = sample();
        let doc = to_openapi3(&ws);
        assert_eq!(doc["openapi"], "3.0.3");
        assert_eq!(doc["servers"][0]["url"], "https://api.example.com");
        assert!(!doc.to_string().contains("S3CR3T"));
        let users = &doc["paths"]["/v1/users"]["get"];
        let names: Vec<&str> = users["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["page", "X-Trace"]);
        assert_eq!(
            doc["paths"]["/v1/users"]["post"]["security"],
            json!([{"basicAuth": []}])
        );
        assert_eq!(
            doc["paths"]["/v1/users"]["get"]["security"],
            json!([{"bearerAuth": []}])
        );
        assert_eq!(
            doc["paths"]["/v1/users"]["post"]["requestBody"]["content"]["application/json"]["example"],
            json!({"name": "a"})
        );

        let back = import_openapi3(&doc, "x").unwrap();
        let w = &back.workspaces[0];
        let mut got: Vec<(String, String)> = all_requests(w)
            .iter()
            .map(|r| {
                (
                    r.method.label().to_string(),
                    r.route.clone().unwrap_or_default(),
                )
            })
            .collect();
        got.sort();
        let mut want = vec![
            ("GET".to_string(), "/health".to_string()),
            ("GET".into(), "/v1/users".into()),
            ("GET".into(), "/v1/users/{id}".into()),
            ("POST".into(), "/v1/users".into()),
        ];
        want.sort();
        assert_eq!(got, want);
        let folders: Vec<&str> = w.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(folders, vec!["users"]);
        assert_eq!(w.requests.len(), 1, "untagged request stays at the root");
    }

    #[test]
    fn export_route_from_url_vars() {
        let r = req("x", HttpMethod::GET, "{{base}}/users/{{id}}?q=1");
        assert_eq!(route_of(&r), "/users/{id}");
        let ws = HttpWorkspace {
            name: "W".into(),
            requests: vec![r],
            ..Default::default()
        };
        let doc = to_openapi3(&ws);
        assert!(doc["paths"]["/users/{id}"]["get"].is_object());
        assert_eq!(doc["servers"][0]["url"], "{{base_url}}");
        assert!(
            doc["info"]["description"]
                .as_str()
                .unwrap()
                .contains("base_url")
        );
        assert_eq!(
            doc["paths"]["/users/{id}"]["get"]["parameters"][0],
            json!({"name": "id", "in": "path", "required": true, "schema": {"type": "string"}})
        );
        assert_eq!(
            route_of(&req("y", HttpMethod::GET, "not a url")),
            "/not a url"
        );
        assert_eq!(route_of(&req("z", HttpMethod::GET, "")), "/");
        assert_eq!(route_of(&req("h", HttpMethod::GET, "https://h.io")), "/");
    }

    #[test]
    fn duplicate_operations_are_reported() {
        let ws = HttpWorkspace {
            name: "W".into(),
            requests: vec![
                req("First", HttpMethod::GET, "https://h.io/a"),
                req("Second", HttpMethod::GET, "https://h.io/a?x=1"),
                req("Post", HttpMethod::POST, "https://h.io/a"),
            ],
            ..Default::default()
        };
        let doc = to_openapi3(&ws);
        assert_eq!(doc["info"]["x-tabular-skipped"], json!(["Second"]));
        assert_eq!(doc["paths"]["/a"]["get"]["summary"], "First");
        assert!(doc["paths"]["/a"]["post"].is_object());
    }

    #[test]
    fn sensitive_header_and_query_values_are_not_exported() {
        let mut r = req(
            "Secret",
            HttpMethod::GET,
            "https://bob:hunter2@api.example.com/items?access_token=QS-LEAK",
        );
        r.headers = vec![
            ("X-Api-Key".into(), "HDR-LEAK".into(), true),
            ("X-Trace".into(), "t1".into(), true),
        ];
        r.params = vec![
            ("access_token".into(), "QRY-LEAK".into(), true),
            ("page".into(), "2".into(), true),
        ];
        let ws = HttpWorkspace {
            name: "W".into(),
            requests: vec![r],
            ..Default::default()
        };
        let text = to_openapi3(&ws).to_string();
        for leak in [
            "HDR-LEAK",
            "QRY-LEAK",
            "QS-LEAK",
            "hunter2",
            "bob",
            "X-Api-Key",
        ] {
            assert!(!text.contains(leak), "{leak} in {text}");
        }
        // Nilai biasa tetap menjadi contoh; parameter rahasia tetap terdaftar tanpa contoh.
        assert!(text.contains("t1") && text.contains("\"access_token\""));
        assert!(text.contains("https://api.example.com"));
    }
}
