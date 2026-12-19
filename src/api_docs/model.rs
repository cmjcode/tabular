//! Model dokumen API: data polos (`Serialize`) yang dibaca semua renderer.
//!
//! [`build`] hanya menerima data (workspace, set business flow, environment
//! project) dan tidak pernah membaca keychain. Setiap nilai dari collection
//! yang bisa memuat rahasia lewat [`super::redact`] dulu.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::redact;
use crate::business_flows::BusinessFlowSet;
use crate::http_collection::{HttpFolder, HttpWorkspace, SavedExample, SavedRequest};
use crate::models::structs::HttpBodyType;
use crate::project::ProjectEnv;

/// Batas isi satu contoh respons di dokumen; sisanya dipotong.
pub const MAX_EXAMPLE_BYTES: usize = 16_384;

#[derive(Debug, Clone, Serialize)]
pub struct ApiDoc {
    /// "<project> API".
    pub title: String,
    /// RFC 3339.
    pub generated_at: String,
    pub environment: Option<String>,
    /// `BusinessFlowSet::summary`, boleh kosong.
    pub summary: String,
    pub servers: Vec<DocServer>,
    pub variables: Vec<DocVar>,
    /// Satu per folder (berjenjang diratakan dengan path "A / B"); root = "".
    pub sections: Vec<DocSection>,
    pub flows: Vec<DocFlow>,
    pub endpoint_count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocServer {
    pub name: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DocVar {
    pub name: String,
    pub value: DocVarValue,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum DocVarValue {
    Value(String),
    Secret,
    NotSet,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocSection {
    pub path: String,
    pub description: String,
    pub endpoints: Vec<DocEndpoint>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocEndpoint {
    /// Unik dalam dokumen, ASCII `[a-z0-9-]`, mis. "get-users-id".
    pub anchor: String,
    pub method: String,
    pub path: String,
    pub name: String,
    pub description: String,
    /// URL setelah substitusi variabel tidak rahasia.
    pub url: String,
    /// Jenis auth saja, tanpa nilai.
    pub auth: String,
    pub params: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Option<DocBody>,
    pub examples: Vec<DocExample>,
    pub tables: Vec<String>,
    pub source: Option<String>,
    /// Judul alur yang memakai endpoint ini.
    pub flows: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocBody {
    /// "JSON", "Form", "Multipart", "Binary" atau "Text".
    pub kind: String,
    pub content: String,
    /// Bahasa blok kode ("json", "xml", "graphql", "").
    pub language: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocExample {
    pub name: String,
    pub status: u16,
    pub content_type: Option<String>,
    pub body: String,
    /// Ukuran asli (byte) bila isi dipotong.
    pub truncated_from: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocFlow {
    pub title: String,
    pub why: String,
    pub steps: Vec<DocFlowStep>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocFlowStep {
    pub method: String,
    pub path: String,
    pub purpose: String,
    /// Anchor endpoint yang cocok, bila ada di collection.
    pub anchor: Option<String>,
}

/// Bahan dokumen. Environment hanya dipakai nilai variabel yang tidak rahasia.
pub struct DocInputs<'a> {
    pub project_name: &'a str,
    pub workspace: Option<&'a HttpWorkspace>,
    pub flows: Option<&'a BusinessFlowSet>,
    pub env: Option<&'a ProjectEnv>,
    pub now: chrono::DateTime<chrono::Utc>,
}

/// Anchor unik dari method + path: huruf kecil ASCII, angka dan `-`.
pub fn anchor_for(method: &str, path: &str, taken: &mut HashSet<String>) -> String {
    let mut slug = String::new();
    for c in format!("{method} {path}").chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() {
        "endpoint".to_string()
    } else {
        slug.to_string()
    };
    let mut candidate = base.clone();
    let mut n = 2;
    while taken.contains(&candidate) {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    taken.insert(candidate.clone());
    candidate
}

/// Path tampilan request: aturan yang sama dengan mock server.
fn endpoint_path(req: &SavedRequest) -> String {
    crate::mock_server::routes::request_template(req)
        .map(|t| crate::mock_server::routes::display_template(&t))
        .unwrap_or_else(|| "/".to_string())
}

/// Nilai variabel environment yang boleh dicetak, dan nama variabel rahasia.
fn env_values(env: Option<&ProjectEnv>) -> (Vec<(String, String)>, HashSet<String>) {
    let mut safe = Vec::new();
    let mut secret = HashSet::new();
    for v in env.map(|e| e.variables.as_slice()).unwrap_or_default() {
        let key = v.key.trim();
        if key.is_empty() {
            continue;
        }
        // Nilai yang terlihat rahasia (URL ber-password dll.) diperlakukan
        // sebagai rahasia walau tidak ditandai.
        if v.secret || crate::repo_setup::env_files::is_secret(key, &v.value) {
            secret.insert(key.to_string());
        } else {
            safe.push((key.to_string(), v.value.clone()));
        }
    }
    (safe, secret)
}

/// Nama variabel `{{name}}` dalam teks, urut kemunculan.
pub(crate) fn template_vars(text: &str, out: &mut Vec<String>) {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty()
            && !name.starts_with('$')
            && !crate::http_vars::is_dynamic(name)
            && !out.iter().any(|n| n == name)
        {
            out.push(name.to_string());
        }
        rest = &after[end + 2..];
    }
}

/// Ukuran yang mudah dibaca: "2.0 MB", "12.5 KB", "900 bytes".
pub(crate) fn human_size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} bytes")
    }
}

/// Potong teks di batas karakter tidak melebihi `max` byte.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn doc_example(ex: &SavedExample) -> DocExample {
    let body = redact::body(&ex.body);
    let content_type = ex
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let (body, truncated_from) = if body.len() > MAX_EXAMPLE_BYTES {
        let total = body.len();
        (
            format!(
                "{}\n\u{2026} (truncated, {} total)",
                cut(&body, MAX_EXAMPLE_BYTES),
                human_size(total)
            ),
            Some(total),
        )
    } else {
        (body, None)
    };
    DocExample {
        name: ex.name.clone(),
        status: ex.status,
        content_type,
        body,
        truncated_from,
    }
}

fn enabled_pairs(rows: &[(String, String, bool)]) -> Vec<(String, String)> {
    rows.iter()
        .filter(|(k, _, on)| *on && !k.trim().is_empty())
        .map(|(k, v, _)| (k.clone(), redact::header_value(k, v)))
        .collect()
}

fn doc_body(req: &SavedRequest) -> Option<DocBody> {
    let text = |kind: &str, language: &'static str| {
        (!req.body_text.trim().is_empty()).then(|| DocBody {
            kind: kind.to_string(),
            content: redact::body(&req.body_text),
            language,
        })
    };
    match req.body_type {
        HttpBodyType::NoBody => None,
        HttpBodyType::Json => text("JSON", "json"),
        HttpBodyType::Xml => text("Text", "xml"),
        HttpBodyType::GraphQL => text("Text", "graphql"),
        HttpBodyType::OtherText => text("Text", ""),
        HttpBodyType::UrlEncoded => {
            let lines: Vec<String> = enabled_pairs(&req.form_data)
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            (!lines.is_empty()).then(|| DocBody {
                kind: "Form".to_string(),
                content: lines.join("\n"),
                language: "",
            })
        }
        HttpBodyType::MultiPart => {
            let mut lines: Vec<String> = enabled_pairs(&req.form_data)
                .into_iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            for (name, path, on) in &req.form_files {
                if *on {
                    lines.push(format!("{name}: @{}", redact::file_name_only(path)));
                }
            }
            (!lines.is_empty()).then(|| DocBody {
                kind: "Multipart".to_string(),
                content: lines.join("\n"),
                language: "",
            })
        }
        HttpBodyType::BinaryFile => req.body_file.as_ref().map(|p| DocBody {
            kind: "Binary".to_string(),
            content: redact::file_name_only(p),
            language: "",
        }),
    }
}

/// Origin `scheme://host[:port]` dari URL yang sudah tersubstitusi.
fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // Userinfo tidak ikut ke daftar server.
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if authority.is_empty() || authority.contains("{{") || scheme.contains("{{") {
        return None;
    }
    Some(format!("{scheme}://{authority}"))
}

fn find_folder_name(folders: &[HttpFolder], id: &str) -> Option<String> {
    for f in folders {
        if f.id == id {
            return Some(f.name.clone());
        }
        if let Some(n) = find_folder_name(&f.children, id) {
            return Some(n);
        }
    }
    None
}

struct Builder<'a> {
    ws: &'a HttpWorkspace,
    vars: &'a [(String, String)],
    taken: HashSet<String>,
    /// Id request → anchor.
    anchors: HashMap<String, String>,
    sections: Vec<DocSection>,
    all_requests: Vec<SavedRequest>,
}

impl Builder<'_> {
    fn endpoint(&mut self, req: &SavedRequest) -> DocEndpoint {
        let method = req.method.label().to_string();
        let path = endpoint_path(req);
        let anchor = anchor_for(&method, &path, &mut self.taken);
        self.anchors.insert(req.id.clone(), anchor.clone());
        self.all_requests.push(req.clone());
        DocEndpoint {
            anchor,
            method,
            path,
            name: req.name.clone(),
            description: req.description.clone(),
            url: redact::url(&req.url, self.vars),
            auth: redact::auth_label(req, std::slice::from_ref(self.ws)),
            params: enabled_pairs(&req.params),
            headers: enabled_pairs(&req.headers),
            body: doc_body(req),
            examples: req.examples.iter().map(doc_example).collect(),
            tables: req.tables.clone(),
            source: req.source.clone(),
            flows: Vec::new(),
        }
    }

    fn section(&mut self, path: String, requests: &[SavedRequest]) {
        let endpoints: Vec<DocEndpoint> = requests.iter().map(|r| self.endpoint(r)).collect();
        if !endpoints.is_empty() {
            self.sections.push(DocSection {
                path,
                description: String::new(),
                endpoints,
            });
        }
    }

    fn folders(&mut self, parent: &str, folders: &[HttpFolder]) {
        for f in folders {
            let path = if parent.is_empty() {
                f.name.clone()
            } else {
                format!("{parent} / {}", f.name)
            };
            self.section(path.clone(), &f.requests);
            self.folders(&path, &f.children);
        }
    }
}

/// Susun dokumen. Redaksi diterapkan di sini lewat [`super::redact`].
pub fn build(inp: &DocInputs) -> ApiDoc {
    let (safe_vars, secret_vars) = env_values(inp.env);
    let empty_ws = HttpWorkspace::default();
    let ws = inp.workspace.unwrap_or(&empty_ws);
    let mut b = Builder {
        ws,
        vars: &safe_vars,
        taken: HashSet::new(),
        anchors: HashMap::new(),
        sections: Vec::new(),
        all_requests: Vec::new(),
    };
    if inp.workspace.is_some() {
        b.section(String::new(), &ws.requests);
        b.folders("", &ws.folders);
    }
    let Builder {
        mut sections,
        anchors,
        all_requests,
        ..
    } = b;

    // Alur bisnis: tiap langkah ditautkan ke anchor endpoint yang cocok.
    let catalog = [crate::http_tests::FolderCatalog {
        folder_id: ws.id.clone(),
        folder_name: ws.name.clone(),
        base_var: String::new(),
        base_url: String::new(),
        requests: all_requests,
    }];
    let mut flow_titles: HashMap<String, Vec<String>> = HashMap::new();
    let mut flows = Vec::new();
    for flow in inp.flows.map(|f| f.flows.as_slice()).unwrap_or_default() {
        let steps = flow
            .steps
            .iter()
            .map(|step| {
                let anchor = crate::business_flows::resolve_step(step, &catalog)
                    .and_then(|(_, req)| anchors.get(&req.id).cloned());
                if let Some(a) = &anchor {
                    let titles = flow_titles.entry(a.clone()).or_default();
                    if !titles.contains(&flow.title) {
                        titles.push(flow.title.clone());
                    }
                }
                DocFlowStep {
                    method: step.method.trim().to_ascii_uppercase(),
                    path: step.path.trim().to_string(),
                    purpose: step.purpose.clone(),
                    anchor,
                }
            })
            .collect();
        flows.push(DocFlow {
            title: flow.title.clone(),
            why: flow.why.clone(),
            steps,
        });
    }
    for ep in sections.iter_mut().flat_map(|s| s.endpoints.iter_mut()) {
        if let Some(titles) = flow_titles.remove(&ep.anchor) {
            ep.flows = titles;
        }
    }

    // Server: dari hasil analisis repository, lalu origin URL request.
    let mut servers: Vec<DocServer> = Vec::new();
    for s in inp.flows.map(|f| f.servers.as_slice()).unwrap_or_default() {
        let base_url = redact::url(&s.base_url, &safe_vars);
        if base_url.trim().is_empty() || servers.iter().any(|x| x.base_url == base_url) {
            continue;
        }
        let name = find_folder_name(&ws.folders, &s.folder_id)
            .or_else(|| (s.folder_id == ws.id).then(|| ws.name.clone()))
            .unwrap_or_else(|| s.folder_id.clone());
        servers.push(DocServer { name, base_url });
    }
    if servers.is_empty() {
        for section in &sections {
            for ep in &section.endpoints {
                if let Some(origin) = origin_of(&ep.url)
                    && !servers.iter().any(|x| x.base_url == origin)
                {
                    let name = if section.path.is_empty() {
                        ws.name.clone()
                    } else {
                        section.path.clone()
                    };
                    servers.push(DocServer {
                        name,
                        base_url: origin,
                    });
                }
            }
        }
    }

    // Variabel yang dipakai collection, nilai menurut D2.
    let mut names = Vec::new();
    let mut scan = |req: &SavedRequest| {
        template_vars(&req.url, &mut names);
        for (k, v, on) in req.params.iter().chain(&req.headers).chain(&req.form_data) {
            if *on {
                template_vars(k, &mut names);
                template_vars(v, &mut names);
            }
        }
        template_vars(&req.body_text, &mut names);
    };
    visit_requests(ws, &mut scan);
    for s in inp.flows.map(|f| f.servers.as_slice()).unwrap_or_default() {
        template_vars(&s.base_url, &mut names);
    }
    let variables = names
        .into_iter()
        .map(|name| {
            let value = if secret_vars.contains(&name) {
                DocVarValue::Secret
            } else if let Some((_, v)) = safe_vars.iter().find(|(k, _)| *k == name) {
                DocVarValue::Value(v.clone())
            } else {
                DocVarValue::NotSet
            };
            DocVar { name, value }
        })
        .collect();

    let endpoint_count = sections.iter().map(|s| s.endpoints.len()).sum();
    ApiDoc {
        title: format!("{} API", inp.project_name.trim()),
        generated_at: inp.now.to_rfc3339(),
        environment: inp.env.map(|e| e.name.clone()),
        summary: inp
            .flows
            .map(|f| f.summary.trim().to_string())
            .unwrap_or_default(),
        servers,
        variables,
        sections,
        flows,
        endpoint_count,
    }
}

/// Kunjungi semua request workspace dalam urutan collection.
fn visit_requests(ws: &HttpWorkspace, f: &mut dyn FnMut(&SavedRequest)) {
    fn folders(list: &[HttpFolder], f: &mut dyn FnMut(&SavedRequest)) {
        for folder in list {
            folder.requests.iter().for_each(&mut *f);
            folders(&folder.children, f);
        }
    }
    ws.requests.iter().for_each(&mut *f);
    folders(&ws.folders, f);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::business_flows::{BusinessFlow, FlowRequest};
    use crate::models::structs::HttpMethod;

    pub(crate) fn req(id: &str, method: HttpMethod, url: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            workspace_id: "ws".into(),
            name: id.into(),
            method,
            url: url.into(),
            ..Default::default()
        }
    }

    pub(crate) fn sample_ws() -> HttpWorkspace {
        HttpWorkspace {
            id: "ws".into(),
            name: "Shop".into(),
            requests: vec![req("health", HttpMethod::GET, "{{base_url}}/health")],
            folders: vec![HttpFolder {
                id: "f-orders".into(),
                name: "Orders".into(),
                requests: vec![
                    req("list", HttpMethod::GET, "{{base_url}}/orders"),
                    req("create", HttpMethod::POST, "{{base_url}}/orders"),
                ],
                children: vec![HttpFolder {
                    id: "f-refunds".into(),
                    name: "Refunds".into(),
                    parent_folder_id: Some("f-orders".into()),
                    requests: vec![req(
                        "refund",
                        HttpMethod::POST,
                        "{{base_url}}/orders/1/refunds",
                    )],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    pub(crate) fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-12-18T10:00:00Z")
            .map(|d| d.with_timezone(&chrono::Utc))
            .unwrap_or_default()
    }

    pub(crate) fn inputs<'a>(
        ws: Option<&'a HttpWorkspace>,
        flows: Option<&'a BusinessFlowSet>,
        env: Option<&'a ProjectEnv>,
    ) -> DocInputs<'a> {
        DocInputs {
            project_name: "Shop",
            workspace: ws,
            flows,
            env,
            now: now(),
        }
    }

    #[test]
    fn builds_sections_in_collection_order() {
        let ws = sample_ws();
        let doc = build(&inputs(Some(&ws), None, None));
        let paths: Vec<&str> = doc.sections.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, vec!["", "Orders", "Orders / Refunds"]);
        assert_eq!(doc.endpoint_count, 4);
        assert_eq!(doc.title, "Shop API");
        let orders: Vec<&str> = doc.sections[1]
            .endpoints
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(orders, vec!["list", "create"]);
        assert_eq!(doc.sections[1].endpoints[0].path, "/orders");
    }

    #[test]
    fn anchors_are_unique() {
        let ws = HttpWorkspace {
            id: "ws".into(),
            requests: vec![
                req("a", HttpMethod::GET, "https://x.test/users/{{id}}"),
                req("b", HttpMethod::GET, "https://x.test/users/{{id}}"),
            ],
            ..Default::default()
        };
        let doc = build(&inputs(Some(&ws), None, None));
        let anchors: Vec<&str> = doc.sections[0]
            .endpoints
            .iter()
            .map(|e| e.anchor.as_str())
            .collect();
        assert_eq!(anchors, vec!["get-users-id", "get-users-id-2"]);

        let mut taken = HashSet::new();
        assert_eq!(anchor_for("GET", "/", &mut taken), "get");
        assert_eq!(anchor_for("", "", &mut taken), "endpoint");
        assert_eq!(anchor_for("POST", "/ünï/{x}", &mut taken), "post-n-x");
    }

    #[test]
    fn flows_link_to_anchors() {
        let ws = sample_ws();
        let set = BusinessFlowSet {
            project_id: "p".into(),
            flows: vec![BusinessFlow {
                id: "checkout".into(),
                title: "Checkout".into(),
                why: "Customers buy".into(),
                steps: vec![
                    FlowRequest {
                        request_id: "create".into(),
                        method: "post".into(),
                        path: "/orders".into(),
                        purpose: "Create the order".into(),
                    },
                    FlowRequest {
                        request_id: String::new(),
                        method: "DELETE".into(),
                        path: "/nowhere".into(),
                        purpose: String::new(),
                    },
                ],
            }],
            ..Default::default()
        };
        let doc = build(&inputs(Some(&ws), Some(&set), None));
        let flow = &doc.flows[0];
        assert_eq!(flow.steps[0].method, "POST");
        assert_eq!(flow.steps[0].anchor.as_deref(), Some("post-orders"));
        assert_eq!(flow.steps[1].anchor, None);
        let create = &doc.sections[1].endpoints[1];
        assert_eq!(create.flows, vec!["Checkout".to_string()]);
    }

    #[test]
    fn empty_workspace_renders_a_note() {
        let doc = build(&inputs(None, None, None));
        assert!(doc.sections.is_empty());
        assert_eq!(doc.endpoint_count, 0);
        let empty = HttpWorkspace::default();
        let doc = build(&inputs(Some(&empty), None, None));
        assert!(doc.sections.is_empty());
        assert_eq!(doc.endpoint_count, 0);
    }

    #[test]
    fn examples_are_truncated() {
        let mut ws = sample_ws();
        let big = "a".repeat(2 * 1024 * 1024);
        ws.requests[0].examples = vec![
            SavedExample {
                id: "e1".into(),
                name: "OK".into(),
                status: 200,
                headers: vec![("Content-Type".into(), "text/plain".into())],
                body: big,
                ..Default::default()
            },
            SavedExample {
                id: "e2".into(),
                name: "Small".into(),
                status: 404,
                body: "nope".into(),
                ..Default::default()
            },
        ];
        let doc = build(&inputs(Some(&ws), None, None));
        let ex = &doc.sections[0].endpoints[0].examples;
        assert_eq!(ex[0].truncated_from, Some(2 * 1024 * 1024));
        assert!(ex[0].body.len() < MAX_EXAMPLE_BYTES + 100);
        assert!(ex[0].body.ends_with("\u{2026} (truncated, 2.0 MB total)"));
        assert_eq!(ex[0].content_type.as_deref(), Some("text/plain"));
        assert_eq!(ex[1].truncated_from, None);
        assert_eq!(ex[1].body, "nope");
    }

    #[test]
    fn variables_follow_environment() {
        let ws = sample_ws();
        let env = ProjectEnv {
            name: "Staging".into(),
            variables: vec![crate::project::EnvVar {
                key: "base_url".into(),
                value: "https://staging.shop.test".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let doc = build(&inputs(Some(&ws), None, Some(&env)));
        assert_eq!(doc.environment.as_deref(), Some("Staging"));
        assert_eq!(
            doc.variables,
            vec![DocVar {
                name: "base_url".into(),
                value: DocVarValue::Value("https://staging.shop.test".into()),
            }]
        );
        assert_eq!(
            doc.sections[0].endpoints[0].url,
            "https://staging.shop.test/health"
        );
        assert_eq!(doc.servers[0].base_url, "https://staging.shop.test");
        let doc = build(&inputs(Some(&ws), None, None));
        assert_eq!(doc.variables[0].value, DocVarValue::NotSet);
        assert!(doc.servers.is_empty());
    }
}
