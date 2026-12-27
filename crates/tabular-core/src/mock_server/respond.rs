//! Jawaban mock untuk satu permintaan: pilih route, pilih contoh, CORS,
//! dan respons error (404/405/501). Murni, tanpa I/O.

use crate::http_collection::SavedExample;
use crate::models::structs::HttpMethod;

use super::routes::{Lookup, MockRoutes, split_path};

/// Permintaan masuk yang sudah dipisah dari transport HTTP.
#[derive(Clone, Debug, Default)]
pub struct MockRequest {
    pub method: String,
    /// Path tanpa query.
    pub path: String,
    /// Query string mentah (tanpa `?`).
    pub query: String,
    pub headers: Vec<(String, String)>,
}

/// Respons yang dikirim balik, plus info untuk log.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MockResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Pola route yang cocok (`GET /users/{id}`).
    pub matched: Option<String>,
    /// Nama contoh yang dipakai.
    pub example: Option<String>,
}

/// Opsi server yang memengaruhi respons.
#[derive(Clone, Debug, PartialEq)]
pub struct MockOptions {
    /// Header CORS + jawaban preflight OPTIONS.
    pub cors: bool,
    /// Jeda buatan sebelum menjawab (diterapkan oleh server).
    pub delay_ms: u64,
    /// Mode LAN yang dipilih eksplisit: Host dan Origin apa pun diterima.
    /// `false` = hanya localhost, 127.0.0.1 dan [::1] (menahan DNS
    /// rebinding dan situs lain yang membaca contoh dari 127.0.0.1).
    pub allow_remote: bool,
}

impl Default for MockOptions {
    fn default() -> Self {
        Self {
            cors: true,
            delay_ms: 0,
            allow_remote: false,
        }
    }
}

/// Header contoh yang tidak diteruskan: diatur ulang oleh server, atau tidak
/// lagi benar karena body sudah di-decode saat disimpan.
const DROPPED_HEADERS: &[&str] = &[
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "content-encoding",
    "date",
];

fn header<'a>(req: &'a MockRequest, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
}

fn query_param(req: &MockRequest, name: &str) -> Option<String> {
    url::form_urlencoded::parse(req.query.as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.trim().to_string())
}

fn parse_method(m: &str) -> Option<HttpMethod> {
    Some(match m.trim().to_ascii_uppercase().as_str() {
        "GET" => HttpMethod::GET,
        "POST" => HttpMethod::POST,
        "PUT" => HttpMethod::PUT,
        "DELETE" => HttpMethod::DELETE,
        "PATCH" => HttpMethod::PATCH,
        "HEAD" => HttpMethod::HEAD,
        "OPTIONS" => HttpMethod::OPTIONS,
        _ => return None,
    })
}

/// Pilih contoh: nama (`X-Mock-Example` / `?__example=`), lalu status
/// (`X-Mock-Status`), lalu default, lalu yang pertama.
pub fn select_example<'a>(
    examples: &'a [SavedExample],
    req: &MockRequest,
) -> Option<&'a SavedExample> {
    let by_name = header(req, "x-mock-example")
        .map(str::to_string)
        .or_else(|| query_param(req, "__example"))
        .filter(|n| !n.is_empty());
    if let Some(name) = by_name
        && let Some(e) = examples
            .iter()
            .find(|e| e.name.trim().eq_ignore_ascii_case(&name))
    {
        return Some(e);
    }
    if let Some(status) = header(req, "x-mock-status").and_then(|s| s.parse::<u16>().ok())
        && let Some(e) = examples.iter().find(|e| e.status == status)
    {
        return Some(e);
    }
    examples
        .iter()
        .find(|e| e.is_default)
        .or_else(|| examples.first())
}

fn json_response(status: u16, value: serde_json::Value) -> MockResponse {
    MockResponse {
        status,
        headers: vec![("Content-Type".to_string(), "application/json".to_string())],
        body: serde_json::to_vec(&value).unwrap_or_default(),
        matched: None,
        example: None,
    }
}

/// Content-Type contoh: dari header contoh, JSON bila body ter-parse,
/// selain itu teks.
fn infer_content_type(body: &str) -> &'static str {
    if !body.trim().is_empty() && serde_json::from_str::<serde_json::Value>(body).is_ok() {
        "application/json"
    } else {
        "text/plain; charset=utf-8"
    }
}

/// Nama host loopback yang selalu diterima (tanpa port).
fn is_loopback_name(host: &str) -> bool {
    matches!(
        host.trim().to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    )
}

/// Header `Host` (`nama[:port]`) menunjuk ke loopback.
fn is_local_host_header(value: &str) -> bool {
    let v = value.trim();
    let host = if v.starts_with('[') {
        match v.find(']') {
            Some(end) => &v[..=end],
            None => return false,
        }
    } else {
        match v.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            Some(_) => return false,
            None => v,
        }
    };
    is_loopback_name(host)
}

/// Origin (`skema://host[:port]`) berasal dari halaman loopback.
fn is_local_origin(origin: &str) -> bool {
    url::Url::parse(origin.trim())
        .ok()
        .and_then(|u| u.host_str().map(is_loopback_name))
        .unwrap_or(false)
}

fn add_cors(resp: &mut MockResponse, req: &MockRequest, opts: &MockOptions) {
    // Tanpa Allow-Credentials: contoh tidak pernah dibaca dengan cookie
    // pengguna. Origin di luar loopback hanya dipantulkan di mode LAN.
    match header(req, "origin").filter(|o| !o.is_empty()) {
        Some(origin) if opts.allow_remote || is_local_origin(origin) => {
            resp.headers
                .push(("Access-Control-Allow-Origin".into(), origin.to_string()));
        }
        Some(_) => {}
        None => resp
            .headers
            .push(("Access-Control-Allow-Origin".into(), "*".into())),
    }
    resp.headers.push(("Vary".into(), "Origin".into()));
}

fn method_list(methods: &[HttpMethod]) -> String {
    methods
        .iter()
        .map(|m| m.label())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Jawab satu permintaan mock.
pub fn respond(routes: &MockRoutes, req: &MockRequest, opts: &MockOptions) -> MockResponse {
    // Host di luar loopback (DNS rebinding) ditolak kecuali mode LAN.
    // Permintaan tanpa Host (HTTP/1.0) tidak berasal dari browser.
    if !opts.allow_remote
        && let Some(host) = header(req, "host")
        && !is_local_host_header(host)
    {
        let mut resp = json_response(
            421,
            serde_json::json!({
                "error": "This mock server only answers requests for localhost, 127.0.0.1 or [::1]",
            }),
        );
        if req.method.eq_ignore_ascii_case("HEAD") {
            resp.body.clear();
        }
        return resp;
    }
    let mut resp = respond_inner(routes, req, opts);
    if opts.cors {
        add_cors(&mut resp, req, opts);
    }
    if req.method.eq_ignore_ascii_case("HEAD") {
        resp.body.clear();
    }
    resp
}

fn respond_inner(routes: &MockRoutes, req: &MockRequest, opts: &MockOptions) -> MockResponse {
    let segs = split_path(&req.path);
    let method = parse_method(&req.method);

    // Preflight CORS untuk path yang dikenal.
    if opts.cors
        && method == Some(HttpMethod::OPTIONS)
        && header(req, "access-control-request-method").is_some()
    {
        let methods = routes.methods_for_path(&segs);
        if !methods.is_empty() {
            let mut headers = vec![
                ("Access-Control-Allow-Methods".into(), method_list(&methods)),
                ("Access-Control-Max-Age".into(), "600".into()),
            ];
            if let Some(h) = header(req, "access-control-request-headers") {
                headers.push(("Access-Control-Allow-Headers".into(), h.to_string()));
            }
            return MockResponse {
                status: 204,
                headers,
                body: Vec::new(),
                matched: Some(format!("OPTIONS {}", req.path)),
                example: None,
            };
        }
    }

    let lookup = match &method {
        Some(m) => routes.find(m, &segs),
        None => {
            let methods = routes.methods_for_path(&segs);
            if methods.is_empty() {
                Lookup::NotFound
            } else {
                Lookup::WrongMethod(methods)
            }
        }
    };
    let route = match lookup {
        Lookup::Found(r) => r,
        Lookup::WrongMethod(methods) => {
            let allow = method_list(&methods);
            let mut resp = json_response(
                405,
                serde_json::json!({
                    "error": format!("Method {} is not mocked for {}", req.method, req.path),
                    "allow": allow,
                }),
            );
            resp.headers.push(("Allow".into(), allow));
            return resp;
        }
        Lookup::NotFound => {
            return json_response(
                404,
                serde_json::json!({
                    "error": format!("No mocked route for {} {}", req.method, req.path),
                    "similar": routes.similar(&segs, 10),
                }),
            );
        }
    };
    let matched = format!("{} {}", route.method.label(), route.template);
    let Some(ex) = select_example(&route.examples, req) else {
        let mut resp = json_response(
            501,
            serde_json::json!({
                "error": format!("No example saved for {matched}"),
                "hint": "Send the request in Tabular and use Save as Example",
            }),
        );
        resp.matched = Some(matched);
        return resp;
    };
    let mut headers: Vec<(String, String)> = ex
        .headers
        .iter()
        .filter(|(k, _)| !DROPPED_HEADERS.contains(&k.trim().to_ascii_lowercase().as_str()))
        .cloned()
        .collect();
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        headers.push((
            "Content-Type".into(),
            infer_content_type(&ex.body).to_string(),
        ));
    }
    MockResponse {
        // Status tidak valid dari data lama dijawab 200.
        status: if (100..600).contains(&ex.status) {
            ex.status
        } else {
            200
        },
        headers,
        body: ex.body.clone().into_bytes(),
        matched: Some(matched),
        example: Some(ex.name.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::routes::compile;
    use super::*;
    use crate::http_collection::{HttpWorkspace, SavedRequest};

    fn ex(name: &str, status: u16, body: &str, is_default: bool) -> SavedExample {
        SavedExample {
            id: name.into(),
            name: name.into(),
            status,
            body: body.into(),
            is_default,
            ..Default::default()
        }
    }

    fn routes() -> MockRoutes {
        compile(&HttpWorkspace {
            id: "ws".into(),
            requests: vec![
                SavedRequest {
                    id: "u".into(),
                    name: "Get user".into(),
                    url: "{{base_url}}/users/{{id}}".into(),
                    examples: vec![
                        ex("200 OK", 200, "{\"id\":1}", false),
                        ex("Not found", 404, "{\"error\":\"x\"}", false),
                        ex("Teapot", 418, "short and stout", true),
                    ],
                    ..Default::default()
                },
                SavedRequest {
                    id: "p".into(),
                    name: "Create user".into(),
                    method: HttpMethod::POST,
                    url: "{{base_url}}/users".into(),
                    ..Default::default()
                },
                SavedRequest {
                    id: "l".into(),
                    name: "List users".into(),
                    url: "{{base_url}}/users".into(),
                    examples: vec![SavedExample {
                        headers: vec![
                            ("Content-Type".into(), "application/xml".into()),
                            ("Content-Encoding".into(), "gzip".into()),
                        ],
                        ..ex("xml", 200, "<a/>", false)
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
    }

    fn get(path: &str, query: &str, headers: &[(&str, &str)]) -> MockRequest {
        MockRequest {
            method: "GET".into(),
            path: path.into(),
            query: query.into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    fn no_cors() -> MockOptions {
        MockOptions {
            cors: false,
            delay_ms: 0,
            allow_remote: false,
        }
    }

    #[test]
    fn selects_example_by_header_query_status_default() {
        let r = routes();
        let o = no_cors();
        let name = |req: MockRequest| respond(&r, &req, &o).example;
        assert_eq!(
            name(get("/users/1", "", &[("X-Mock-Example", "not FOUND")])).as_deref(),
            Some("Not found")
        );
        assert_eq!(
            name(get("/users/1", "__example=200%20OK", &[])).as_deref(),
            Some("200 OK")
        );
        assert_eq!(
            name(get("/users/1", "", &[("x-mock-status", "404")])).as_deref(),
            Some("Not found")
        );
        // Nama tidak dikenal: jatuh ke aturan berikutnya (default).
        assert_eq!(
            name(get("/users/1", "", &[("X-Mock-Example", "nope")])).as_deref(),
            Some("Teapot")
        );
        let resp = respond(&r, &get("/users/1", "", &[]), &o);
        assert_eq!(resp.status, 418);
        assert_eq!(resp.matched.as_deref(), Some("GET /users/{id}"));
    }

    #[test]
    fn no_example_is_501_with_hint() {
        let r = routes();
        let mut req = get("/users", "", &[]);
        req.method = "POST".into();
        let resp = respond(&r, &req, &no_cors());
        assert_eq!(resp.status, 501);
        let v: serde_json::Value = serde_json::from_slice(&resp.body).expect("json");
        assert_eq!(v["error"], "No example saved for POST /users");
        assert_eq!(
            v["hint"],
            "Send the request in Tabular and use Save as Example"
        );
    }

    #[test]
    fn unknown_is_404_wrong_method_is_405() {
        let r = routes();
        let resp = respond(&r, &get("/users/1/posts", "", &[]), &no_cors());
        assert_eq!(resp.status, 404);
        let v: serde_json::Value = serde_json::from_slice(&resp.body).expect("json");
        let similar: Vec<String> = serde_json::from_value(v["similar"].clone()).expect("similar");
        assert!(
            similar.contains(&"GET /users/{id}".to_string()),
            "{similar:?}"
        );
        let mut req = get("/users/1", "", &[]);
        req.method = "DELETE".into();
        let resp = respond(&r, &req, &no_cors());
        assert_eq!(resp.status, 405);
        assert!(resp.headers.contains(&("Allow".into(), "GET".into())));
        req.method = "TRACE".into();
        assert_eq!(respond(&r, &req, &no_cors()).status, 405);
    }

    #[test]
    fn cors_preflight_and_simple() {
        let r = routes();
        let o = MockOptions::default();
        let mut pre = get(
            "/users",
            "",
            &[
                ("Origin", "http://localhost:5173"),
                ("Access-Control-Request-Method", "POST"),
                ("Access-Control-Request-Headers", "content-type, x-tenant"),
            ],
        );
        pre.method = "OPTIONS".into();
        let resp = respond(&r, &pre, &o);
        assert_eq!(resp.status, 204);
        let h = |resp: &MockResponse, k: &str| {
            resp.headers
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            h(&resp, "Access-Control-Allow-Methods").as_deref(),
            Some("POST, GET")
        );
        assert_eq!(
            h(&resp, "Access-Control-Allow-Headers").as_deref(),
            Some("content-type, x-tenant")
        );
        assert_eq!(
            h(&resp, "Access-Control-Allow-Origin").as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(h(&resp, "Access-Control-Allow-Credentials"), None);
        let simple = respond(&r, &get("/users/1", "", &[]), &o);
        assert_eq!(
            h(&simple, "Access-Control-Allow-Origin").as_deref(),
            Some("*")
        );
        assert_eq!(h(&simple, "Access-Control-Allow-Credentials"), None);
        assert_eq!(h(&simple, "Vary").as_deref(), Some("Origin"));
        let off = respond(
            &r,
            &get("/users/1", "", &[("Origin", "http://x")]),
            &no_cors(),
        );
        assert_eq!(h(&off, "Access-Control-Allow-Origin"), None);
    }

    fn header_of(resp: &MockResponse, k: &str) -> Option<String> {
        resp.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.clone())
    }

    #[test]
    fn cors_echoes_only_loopback_origins_without_credentials() {
        let r = routes();
        let o = MockOptions::default();
        for origin in [
            "http://localhost:5173",
            "http://127.0.0.1:8080",
            "http://[::1]:3000",
            "https://LOCALHOST",
        ] {
            let resp = respond(&r, &get("/users/1", "", &[("Origin", origin)]), &o);
            assert_eq!(
                header_of(&resp, "Access-Control-Allow-Origin").as_deref(),
                Some(origin),
                "{origin}"
            );
            assert_eq!(header_of(&resp, "Access-Control-Allow-Credentials"), None);
        }
        for origin in [
            "https://evil.example",
            "http://localhost.evil.example",
            "http://127.0.0.1.nip.io",
            "null",
        ] {
            let resp = respond(&r, &get("/users/1", "", &[("Origin", origin)]), &o);
            assert_eq!(
                header_of(&resp, "Access-Control-Allow-Origin"),
                None,
                "{origin}"
            );
            assert_eq!(header_of(&resp, "Access-Control-Allow-Credentials"), None);
        }
        // Mode LAN eksplisit: origin apa pun dipantulkan, tetap tanpa kredensial.
        let lan = MockOptions {
            allow_remote: true,
            ..MockOptions::default()
        };
        let resp = respond(
            &r,
            &get("/users/1", "", &[("Origin", "http://192.168.1.20:5173")]),
            &lan,
        );
        assert_eq!(
            header_of(&resp, "Access-Control-Allow-Origin").as_deref(),
            Some("http://192.168.1.20:5173")
        );
        assert_eq!(header_of(&resp, "Access-Control-Allow-Credentials"), None);
    }

    #[test]
    fn rejects_foreign_host_unless_lan() {
        let r = routes();
        let o = MockOptions::default();
        for host in ["localhost:8080", "127.0.0.1", "[::1]:3000", "LocalHost"] {
            let resp = respond(&r, &get("/users/1", "", &[("Host", host)]), &o);
            assert_eq!(resp.status, 418, "{host}");
        }
        for host in [
            "evil.example",
            "evil.example:8080",
            "127.0.0.1.nip.io:80",
            "localhost.evil.example",
            "[::2]:80",
        ] {
            let resp = respond(
                &r,
                &get(
                    "/users/1",
                    "",
                    &[("Host", host), ("Origin", "http://localhost")],
                ),
                &o,
            );
            assert_eq!(resp.status, 421, "{host}");
            assert_eq!(resp.example, None);
            assert_eq!(header_of(&resp, "Access-Control-Allow-Origin"), None);
            let body = String::from_utf8_lossy(&resp.body);
            assert!(!body.contains("stout"), "{body}");
        }
        let lan = MockOptions {
            allow_remote: true,
            ..MockOptions::default()
        };
        let resp = respond(
            &r,
            &get("/users/1", "", &[("Host", "192.168.1.5:4000")]),
            &lan,
        );
        assert_eq!(resp.status, 418);
    }

    #[test]
    fn content_type_inference() {
        let r = routes();
        let o = no_cors();
        let ct = |resp: &MockResponse| {
            resp.headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.clone())
                .collect::<Vec<_>>()
        };
        let json = respond(&r, &get("/users/1", "__example=200 OK", &[]), &o);
        assert_eq!(ct(&json), ["application/json"]);
        let text = respond(&r, &get("/users/1", "", &[]), &o);
        assert_eq!(ct(&text), ["text/plain; charset=utf-8"]);
        let xml = respond(&r, &get("/users", "", &[]), &o);
        assert_eq!(ct(&xml), ["application/xml"]);
        assert!(
            !xml.headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-encoding"))
        );
        let mut head = get("/users", "", &[]);
        head.method = "HEAD".into();
        let resp = respond(&r, &head, &o);
        assert_eq!(resp.status, 200);
        assert!(resp.body.is_empty());
    }
}
