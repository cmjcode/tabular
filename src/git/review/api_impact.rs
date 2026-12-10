//! Dampak merge request ke API: route yang ditambah/dihapus/tersentuh
//! (scanner route `repo_endpoints`), request tersimpan yang terpengaruh,
//! serta suite integration test dan business flow yang memanggilnya.
//!
//! Headless dan murni: menerima isi file dan data project yang sudah dimuat.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use crate::business_flows::BusinessFlowSet;
use crate::http_collection::{HttpFolder, HttpWorkspace, SavedRequest, extract_endpoint_url};
use crate::http_tests::HttpTestSuite;
pub use crate::repo_endpoints::RouteHit;
use crate::repo_endpoints::{CODE_EXTS, route_key, scan_file};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteDelta {
    pub added: Vec<RouteHit>,
    pub removed: Vec<RouteHit>,
    /// Route yang tetap ada tetapi file-nya berubah.
    pub touched: Vec<RouteHit>,
}

impl RouteDelta {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.touched.is_empty()
    }

    /// `route_key` semua route di ketiga daftar.
    pub fn keys(&self) -> HashSet<String> {
        self.added
            .iter()
            .chain(&self.removed)
            .chain(&self.touched)
            .map(|h| route_key(&h.method, &h.path))
            .collect()
    }
}

fn is_code(path: &str) -> bool {
    let ext = path
        .rsplit('/')
        .next()
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    CODE_EXTS.contains(&ext.as_str())
}

/// Route per kunci, urutan kemunculan pertama.
fn hits_by_key(path: &str, text: Option<&str>) -> BTreeMap<String, RouteHit> {
    let mut out = BTreeMap::new();
    if let Some(text) = text {
        for h in scan_file(path, text) {
            out.entry(route_key(&h.method, &h.path)).or_insert(h);
        }
    }
    out
}

/// `files`: (path relatif, isi di base, isi di head); `None` = file tidak ada
/// di revisi itu. Hanya file ber-ekstensi kode yang dipindai.
pub fn route_delta(files: &[(String, Option<String>, Option<String>)]) -> RouteDelta {
    let mut d = RouteDelta::default();
    let mut seen = HashSet::new();
    for (path, base, head) in files {
        if !is_code(path) {
            continue;
        }
        let before = hits_by_key(path, base.as_deref());
        let after = hits_by_key(path, head.as_deref());
        for (k, h) in &after {
            if !seen.insert(k.clone()) {
                continue;
            }
            if before.contains_key(k) {
                d.touched.push(h.clone());
            } else {
                d.added.push(h.clone());
            }
        }
        for (k, h) in &before {
            if !after.contains_key(k) && seen.insert(k.clone()) {
                d.removed.push(h.clone());
            }
        }
    }
    d
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointRef {
    pub folder: String,
    pub request_id: String,
    pub name: String,
    pub method: String,
    pub path: String,
    pub tables: Vec<String>,
}

/// `{{var}}` di URL menjadi parameter path `{var}`.
fn normalize_templates(path: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"\{\{\s*([^}]*?)\s*\}\}").expect("regex valid"));
    r.replace_all(path, "{$1}").into_owned()
}

/// Path request: template route bila ada, kalau tidak path dari URL.
fn request_path(r: &SavedRequest) -> String {
    match r.route.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(route) => normalize_templates(route),
        None => normalize_templates(&extract_endpoint_url(&r.url)),
    }
}

fn request_key(r: &SavedRequest) -> String {
    route_key(r.method.label(), &request_path(r))
}

/// Nama tabel tanpa schema, lowercase.
fn short_table(name: &str) -> String {
    name.rsplit('.').next().unwrap_or(name).to_ascii_lowercase()
}

/// Request tersimpan di folder yang `repo_key()` == `repo_key` (folder anak
/// ikut repository induknya) yang `source` file-nya berubah, atau
/// `route_key(method, route|path(url))` ada di `delta.keys()`.
/// atau salah satu `tables`-nya ada di `tables` (tabel yang diubah secara
/// breaking oleh MR).
pub fn affected_requests(
    workspaces: &[HttpWorkspace],
    repo_key: &str,
    changed_files: &[String],
    delta: &RouteDelta,
    tables: &[String],
) -> Vec<EndpointRef> {
    let keys = delta.keys();
    let changed: HashSet<&str> = changed_files.iter().map(String::as_str).collect();
    let tables: HashSet<String> = tables.iter().map(|t| short_table(t)).collect();
    let mut out = Vec::new();
    struct Want<'a> {
        repo_key: &'a str,
        keys: &'a HashSet<String>,
        changed: &'a HashSet<&'a str>,
        tables: &'a HashSet<String>,
    }
    fn walk(folders: &[HttpFolder], inherited: bool, w: &Want, out: &mut Vec<EndpointRef>) {
        for f in folders {
            let own = f.repo_url.is_some() || f.local_repo_path().is_some();
            let linked = if own {
                f.repo_key().as_deref() == Some(w.repo_key)
            } else {
                inherited
            };
            if linked {
                for r in &f.requests {
                    let file = r
                        .source
                        .as_deref()
                        .map(|s| s.rsplit_once(':').map_or(s, |(p, _)| p));
                    let by_file = file.is_some_and(|p| w.changed.contains(p));
                    let by_table = r.tables.iter().any(|t| w.tables.contains(&short_table(t)));
                    if by_file || by_table || w.keys.contains(&request_key(r)) {
                        out.push(EndpointRef {
                            folder: f.name.clone(),
                            request_id: r.id.clone(),
                            name: r.name.clone(),
                            method: r.method.label().to_string(),
                            path: request_path(r),
                            tables: r.tables.clone(),
                        });
                    }
                }
            }
            walk(&f.children, linked, w, out);
        }
    }
    let repo_key = repo_key.to_ascii_lowercase();
    let want = Want {
        repo_key: &repo_key,
        keys: &keys,
        changed: &changed,
        tables: &tables,
    };
    for ws in workspaces {
        walk(&ws.folders, false, &want, &mut out);
    }
    out.sort_by(|a, b| (&a.folder, &a.name).cmp(&(&b.folder, &b.name)));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverageKind {
    Suite,
    Flow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageRef {
    pub kind: CoverageKind,
    pub id: String,
    pub name: String,
    pub project_id: Option<String>,
    pub matched_steps: usize,
}

fn wanted_keys(endpoints: &[EndpointRef], delta: &RouteDelta) -> HashSet<String> {
    let mut keys = delta.keys();
    keys.extend(endpoints.iter().map(|e| route_key(&e.method, &e.path)));
    keys
}

/// Kunci route tiap langkah HTTP suite (langkah DB dilewati).
fn suite_step_keys(suite: &HttpTestSuite) -> impl Iterator<Item = String> + '_ {
    suite
        .steps
        .iter()
        .filter(|s| !s.is_db())
        .map(|s| request_key(&s.request))
}

/// Suite yang punya langkah HTTP ke salah satu endpoint (`route_key` dari
/// `request.route` atau path URL) atau ke route di `delta`.
pub fn covering_suites(
    suites: &[HttpTestSuite],
    endpoints: &[EndpointRef],
    delta: &RouteDelta,
) -> Vec<CoverageRef> {
    let keys = wanted_keys(endpoints, delta);
    suites
        .iter()
        .filter_map(|s| {
            let n = suite_step_keys(s).filter(|k| keys.contains(k)).count();
            (n > 0).then(|| CoverageRef {
                kind: CoverageKind::Suite,
                id: s.id.clone(),
                name: s.name.clone(),
                project_id: s.project_id.clone(),
                matched_steps: n,
            })
        })
        .collect()
}

fn flow_step_key(method: &str, path: &str) -> String {
    route_key(method, &normalize_templates(path))
}

/// Business flow yang langkahnya memanggil endpoint atau route di `delta`.
pub fn covering_flows(
    set: &BusinessFlowSet,
    endpoints: &[EndpointRef],
    delta: &RouteDelta,
) -> Vec<CoverageRef> {
    let keys = wanted_keys(endpoints, delta);
    set.flows
        .iter()
        .filter_map(|f| {
            let n = f
                .steps
                .iter()
                .filter(|s| keys.contains(&flow_step_key(&s.method, &s.path)))
                .count();
            (n > 0).then(|| CoverageRef {
                kind: CoverageKind::Flow,
                id: f.id.clone(),
                name: f.title.clone(),
                project_id: Some(set.project_id.clone()).filter(|p| !p.is_empty()),
                matched_steps: n,
            })
        })
        .collect()
}

fn steps_label(n: usize) -> String {
    if n == 1 {
        "1 step".to_string()
    } else {
        format!("{n} steps")
    }
}

/// `route_key` → pemakai, mis. `suite "Checkout" (2 steps)` atau
/// `flow "Order to cash" (1 step)`.
pub fn route_users(
    suites: &[HttpTestSuite],
    set: &BusinessFlowSet,
) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for s in suites {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for k in suite_step_keys(s) {
            *counts.entry(k).or_default() += 1;
        }
        for (k, n) in counts {
            out.entry(k)
                .or_default()
                .push(format!("suite \"{}\" ({})", s.name, steps_label(n)));
        }
    }
    for f in &set.flows {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for st in &f.steps {
            *counts
                .entry(flow_step_key(&st.method, &st.path))
                .or_default() += 1;
        }
        for (k, n) in counts {
            out.entry(k)
                .or_default()
                .push(format!("flow \"{}\" ({})", f.title, steps_label(n)));
        }
    }
    out
}

/// Peringatan "route dihapus masih dipakai", mis. `DELETE /orders/{id} was
/// removed but suite "Checkout" (2 steps) and flow "Order to cash" (1 step)
/// still call it`.
pub fn removed_routes_in_use(
    delta: &RouteDelta,
    users: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    delta
        .removed
        .iter()
        .filter_map(|h| {
            let who = users.get(&route_key(&h.method, &h.path))?;
            (!who.is_empty()).then(|| {
                format!(
                    "{} {} was removed but {} still call it",
                    h.method,
                    h.path,
                    who.join(" and ")
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_reading_a_broken_table_are_affected() {
        let ws = HttpWorkspace {
            id: "w".into(),
            name: "W".into(),
            folders: vec![folder(
                "f1",
                "App API",
                "https://github.com/org/app",
                vec![
                    req(
                        "r1",
                        HttpMethod::GET,
                        "/a",
                        "src/r.js:3",
                        &["public.orders"],
                    ),
                    req("r2", HttpMethod::GET, "/b", "src/q.js:3", &["users"]),
                ],
            )],
            ..Default::default()
        };
        let got = affected_requests(
            &[ws],
            "github.com/org/app",
            &[],
            &RouteDelta::default(),
            &["Orders".to_string()],
        );
        let ids: Vec<&str> = got.iter().map(|e| e.request_id.as_str()).collect();
        assert_eq!(ids, vec!["r1"]);
    }
    use crate::business_flows::{BusinessFlow, BusinessFlowSet, FlowRequest};
    use crate::http_collection::{HttpFolder, HttpWorkspace, SavedRequest};
    use crate::http_tests::{HttpTestStep, HttpTestSuite, StepKind};
    use crate::models::structs::HttpMethod;

    fn hit(method: &str, path: &str) -> RouteHit {
        RouteHit {
            method: method.into(),
            path: path.into(),
            file: "src/r.js".into(),
            line: 1,
            framework: "express",
        }
    }

    fn req(
        id: &str,
        method: HttpMethod,
        route: &str,
        source: &str,
        tables: &[&str],
    ) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            name: format!("req {id}"),
            method,
            url: format!("{{{{base_url}}}}{route}"),
            route: Some(route.into()),
            source: Some(source.into()),
            tables: tables.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        }
    }

    fn folder(id: &str, name: &str, repo: &str, requests: Vec<SavedRequest>) -> HttpFolder {
        HttpFolder {
            id: id.into(),
            name: name.into(),
            repo_url: Some(repo.into()),
            requests,
            ..Default::default()
        }
    }

    fn step(method: HttpMethod, url: &str, route: Option<&str>) -> HttpTestStep {
        HttpTestStep {
            name: format!("{} {url}", method.label()),
            request: SavedRequest {
                method,
                url: url.into(),
                route: route.map(str::to_string),
                ..Default::default()
            },
            enabled: true,
            ..Default::default()
        }
    }

    fn suite(name: &str, steps: Vec<HttpTestStep>) -> HttpTestSuite {
        HttpTestSuite {
            id: format!("s-{name}"),
            name: name.into(),
            project_id: Some("p1".into()),
            steps,
            ..Default::default()
        }
    }

    #[test]
    fn route_delta_added_removed_touched() {
        let base = "app.get('/a', h);\napp.delete('/orders/:id', h);\n";
        let head = "app.get('/a', h);\napp.post('/b', h);\n";
        let d = route_delta(&[
            ("src/r.js".into(), Some(base.into()), Some(head.into())),
            ("docs/r.md".into(), None, Some("app.get('/doc', h);".into())),
        ]);
        let keys = |v: &[RouteHit]| -> Vec<String> {
            v.iter()
                .map(|h| format!("{} {}", h.method, h.path))
                .collect()
        };
        assert_eq!(keys(&d.added), vec!["POST /b"]);
        assert_eq!(keys(&d.removed), vec!["DELETE /orders/{id}"]);
        assert_eq!(keys(&d.touched), vec!["GET /a"]);
        assert!(!d.is_empty());
        assert!(d.keys().contains("DELETE /orders/{}"));

        let new_file = route_delta(&[("src/n.js".into(), None, Some(head.into()))]);
        assert_eq!(new_file.added.len(), 2);
        assert!(new_file.removed.is_empty() && new_file.touched.is_empty());
    }

    #[test]
    fn affected_requests_by_source_file_and_route() {
        let ws = HttpWorkspace {
            id: "w".into(),
            name: "W".into(),
            folders: vec![
                folder(
                    "f1",
                    "App API",
                    "https://github.com/org/app",
                    vec![
                        req("r2", HttpMethod::POST, "/b", "src/other.js:1", &[]),
                        req("r1", HttpMethod::GET, "/a", "src/r.js:3", &["orders"]),
                    ],
                ),
                folder(
                    "f2",
                    "Other API",
                    "https://github.com/org/other",
                    vec![req("r3", HttpMethod::POST, "/b", "src/r.js:1", &[])],
                ),
            ],
            ..Default::default()
        };
        let delta = RouteDelta {
            added: vec![hit("POST", "/b")],
            ..Default::default()
        };
        let got = affected_requests(
            &[ws],
            "github.com/org/app",
            &["src/r.js".into()],
            &delta,
            &[],
        );
        let ids: Vec<&str> = got.iter().map(|e| e.request_id.as_str()).collect();
        assert_eq!(ids, vec!["r1", "r2"]);
        assert_eq!(got[0].folder, "App API");
        assert_eq!(got[0].method, "GET");
        assert_eq!(got[0].path, "/a");
        assert_eq!(got[0].tables, vec!["orders".to_string()]);
    }

    #[test]
    fn covering_suites_and_flows_match_route_keys() {
        let mut db = step(HttpMethod::GET, "", None);
        db.kind = StepKind::DbQuery;
        let s = suite(
            "Checkout",
            vec![
                step(HttpMethod::GET, "http://x/a", None),
                step(HttpMethod::POST, "{{base_url}}/b", Some("/b")),
                db,
                step(HttpMethod::GET, "http://x/health", None),
            ],
        );
        let delta = RouteDelta {
            added: vec![hit("POST", "/b")],
            touched: vec![hit("GET", "/a")],
            ..Default::default()
        };
        let refs = covering_suites(&[s], &[], &delta);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].kind, CoverageKind::Suite);
        assert_eq!(refs[0].name, "Checkout");
        assert_eq!(refs[0].matched_steps, 2);

        let set = BusinessFlowSet {
            project_id: "p1".into(),
            flows: vec![BusinessFlow {
                id: "fl1".into(),
                title: "Order to cash".into(),
                steps: vec![FlowRequest {
                    method: "GET".into(),
                    path: "/a".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let flows = covering_flows(&set, &[], &delta);
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].kind, CoverageKind::Flow);
        assert_eq!(flows[0].project_id.as_deref(), Some("p1"));

        let ep = EndpointRef {
            folder: "F".into(),
            request_id: "r".into(),
            name: "n".into(),
            method: "GET".into(),
            path: "/health".into(),
            tables: vec![],
        };
        let by_endpoint = covering_suites(
            &[suite(
                "Smoke",
                vec![step(HttpMethod::GET, "http://x/health", None)],
            )],
            &[ep],
            &RouteDelta::default(),
        );
        assert_eq!(by_endpoint.len(), 1);
    }

    #[test]
    fn removed_route_used_by_suite_is_reported() {
        let s = suite(
            "Checkout",
            vec![
                step(HttpMethod::DELETE, "{{base_url}}/orders/{{id}}", None),
                step(HttpMethod::DELETE, "{{base_url}}/orders/{{order_id}}", None),
            ],
        );
        let set = BusinessFlowSet::default();
        let users = route_users(&[s], &set);
        let delta = RouteDelta {
            removed: vec![hit("DELETE", "/orders/{id}"), hit("GET", "/nobody")],
            ..Default::default()
        };
        let w = removed_routes_in_use(&delta, &users);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("DELETE /orders/{id}"), "{}", w[0]);
        assert!(w[0].contains("Checkout"), "{}", w[0]);
        assert!(w[0].contains("2 steps"), "{}", w[0]);
    }
}
