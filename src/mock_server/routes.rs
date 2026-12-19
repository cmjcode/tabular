//! Tabel route mock dari satu collection HTTP.
//!
//! Murni (tanpa I/O): `compile` mengubah request collection menjadi pola path,
//! `find` mencocokkan path masuk ke route terbaik.

use crate::http_collection::{HttpWorkspace, SavedExample, SavedRequest, extract_endpoint_url};
use crate::models::structs::HttpMethod;

/// Satu segmen pola path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seg {
    /// Literal (huruf kecil, sudah di-decode).
    Lit(String),
    /// Parameter (`{id}` / `{{id}}`), cocok dengan segmen apa pun.
    Param,
}

/// Satu route mock: method + pola path + contoh respons request asalnya.
#[derive(Clone, Debug)]
pub struct MockRoute {
    pub method: HttpMethod,
    pub segs: Vec<Seg>,
    /// Pola untuk tampilan, mis. `/users/{id}`.
    pub template: String,
    pub request_id: String,
    pub request_name: String,
    pub examples: Vec<SavedExample>,
}

impl MockRoute {
    /// Jumlah segmen literal (route lebih spesifik menang).
    fn literal_count(&self) -> usize {
        self.segs
            .iter()
            .filter(|s| matches!(s, Seg::Lit(_)))
            .count()
    }

    /// Posisi literal pertama (lebih awal menang bila jumlah literal sama).
    fn first_literal(&self) -> usize {
        self.segs
            .iter()
            .position(|s| matches!(s, Seg::Lit(_)))
            .unwrap_or(usize::MAX)
    }

    fn matches(&self, path: &[String]) -> bool {
        self.segs.len() == path.len()
            && self.segs.iter().zip(path).all(|(s, p)| match s {
                Seg::Lit(l) => l == p,
                Seg::Param => true,
            })
    }
}

/// Hasil compile collection.
#[derive(Clone, Debug, Default)]
pub struct MockRoutes {
    pub routes: Vec<MockRoute>,
    /// Request yang tidak dilayani, dengan alasannya (untuk tampilan).
    pub skipped: Vec<String>,
}

/// Hasil pencarian route.
#[derive(Debug)]
pub enum Lookup<'a> {
    Found(&'a MockRoute),
    /// Path dikenal, method tidak: daftar method yang terdaftar.
    WrongMethod(Vec<HttpMethod>),
    NotFound,
}

/// Pecah path permintaan menjadi segmen: query/fragment dibuang,
/// percent-decoding, huruf kecil, segmen kosong (slash ganda/akhir) dibuang.
pub fn split_path(path: &str) -> Vec<String> {
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .to_lowercase()
        })
        .collect()
}

/// Ubah pola path (`/users/{id}`, `/users/{{id}}`, `/users/:id`) menjadi segmen.
fn template_segs(template: &str) -> Vec<Seg> {
    split_path(template)
        .into_iter()
        .map(|s| {
            if s.contains('{') {
                Seg::Param
            } else {
                Seg::Lit(s)
            }
        })
        .collect()
}

/// Tampilan pola: `{{id}}` menjadi `{id}`.
pub(crate) fn display_template(normalized: &str) -> String {
    normalized.replace("{{", "{").replace("}}", "}")
}

/// Pola path request. `route` (template asli) dipakai, kecuali path URL
/// berakhiran pola yang sama dengan prefix tambahan (mis. `/v1` dari server
/// spec) — maka path URL dipakai supaya klien yang memanggil `/v1/...` cocok.
pub(crate) fn request_template(req: &SavedRequest) -> Option<String> {
    let from_url = (!req.url.trim().is_empty())
        .then(|| crate::repo_endpoints::normalize_route("", &extract_endpoint_url(&req.url)));
    let Some(route) = req.route.as_deref().filter(|r| !r.trim().is_empty()) else {
        return from_url;
    };
    let route = crate::repo_endpoints::normalize_route("", route);
    if let Some(url) = &from_url {
        let (u, r) = (template_segs(url), template_segs(&route));
        if u.len() > r.len() && u[u.len() - r.len()..] == r[..] {
            return from_url;
        }
    }
    Some(route)
}

/// Compile collection menjadi tabel route. Duplikat (method + pola sama)
/// dilewati dengan alasan; urutan collection menentukan pemenang.
pub fn compile(ws: &HttpWorkspace) -> MockRoutes {
    let mut all: Vec<&SavedRequest> = ws.requests.iter().collect();
    for f in &ws.folders {
        all.extend(f.all_requests());
    }
    let mut out = MockRoutes::default();
    for req in all {
        let Some(normalized) = request_template(req) else {
            out.skipped.push(format!("{} (no URL)", req.display_name()));
            continue;
        };
        let segs = template_segs(&normalized);
        let template = display_template(&normalized);
        if let Some(first) = out
            .routes
            .iter()
            .find(|r| r.method == req.method && r.segs == segs)
        {
            out.skipped.push(format!(
                "{} {} (duplicate of {})",
                req.method.label(),
                template,
                first.request_name
            ));
            continue;
        }
        out.routes.push(MockRoute {
            method: req.method.clone(),
            segs,
            template,
            request_id: req.id.clone(),
            request_name: req.display_name(),
            examples: req.examples.clone(),
        });
    }
    out
}

impl MockRoutes {
    /// Route terbaik untuk `method` + `path` (segmen dari [`split_path`]).
    /// HEAD memakai route GET bila tidak ada route HEAD.
    pub fn find(&self, method: &HttpMethod, path: &[String]) -> Lookup<'_> {
        if let Some(r) = self.best(method, path) {
            return Lookup::Found(r);
        }
        if *method == HttpMethod::HEAD
            && let Some(r) = self.best(&HttpMethod::GET, path)
        {
            return Lookup::Found(r);
        }
        let methods = self.methods_for_path(path);
        if methods.is_empty() {
            Lookup::NotFound
        } else {
            Lookup::WrongMethod(methods)
        }
    }

    fn best(&self, method: &HttpMethod, path: &[String]) -> Option<&MockRoute> {
        let mut best: Option<&MockRoute> = None;
        for r in self
            .routes
            .iter()
            .filter(|r| r.method == *method && r.matches(path))
        {
            let better = match best {
                None => true,
                Some(b) => {
                    (r.literal_count(), std::cmp::Reverse(r.first_literal()))
                        > (b.literal_count(), std::cmp::Reverse(b.first_literal()))
                }
            };
            if better {
                best = Some(r);
            }
        }
        best
    }

    /// Method terdaftar untuk path ini (urut, tanpa duplikat).
    pub fn methods_for_path(&self, path: &[String]) -> Vec<HttpMethod> {
        let mut out: Vec<HttpMethod> = Vec::new();
        for r in self.routes.iter().filter(|r| r.matches(path)) {
            if !out.contains(&r.method) {
                out.push(r.method.clone());
            }
        }
        out
    }

    /// Pola route yang segmen pertamanya sama dengan `path` (untuk saran 404).
    pub fn similar(&self, path: &[String], limit: usize) -> Vec<String> {
        let first = path.first();
        let mut out: Vec<String> = Vec::new();
        for r in &self.routes {
            let same = match (r.segs.first(), first) {
                (Some(Seg::Lit(l)), Some(p)) => l == p,
                (Some(Seg::Param), Some(_)) => true,
                (None, None) => true,
                _ => false,
            };
            let label = format!("{} {}", r.method.label(), r.template);
            if same && !out.contains(&label) {
                out.push(label);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::HttpFolder;

    pub(crate) fn req(
        id: &str,
        method: HttpMethod,
        url: &str,
        route: Option<&str>,
    ) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            name: id.into(),
            method,
            url: url.into(),
            route: route.map(str::to_string),
            ..Default::default()
        }
    }

    fn ws(requests: Vec<SavedRequest>) -> HttpWorkspace {
        HttpWorkspace {
            id: "ws".into(),
            requests,
            ..Default::default()
        }
    }

    fn found<'a>(r: &'a MockRoutes, m: HttpMethod, path: &str) -> Option<&'a str> {
        match r.find(&m, &split_path(path)) {
            Lookup::Found(route) => Some(route.request_id.as_str()),
            _ => None,
        }
    }

    #[test]
    fn literal_segments_win() {
        let r = compile(&ws(vec![
            req("by_id", HttpMethod::GET, "{{base_url}}/users/{{id}}", None),
            req("me", HttpMethod::GET, "{{base_url}}/users/me", None),
            req("any", HttpMethod::GET, "{{base_url}}/{x}/me", None),
        ]));
        assert_eq!(found(&r, HttpMethod::GET, "/users/me"), Some("me"));
        assert_eq!(found(&r, HttpMethod::GET, "/users/42"), Some("by_id"));
        assert_eq!(found(&r, HttpMethod::GET, "/teams/me"), Some("any"));
    }

    #[test]
    fn path_normalization() {
        let r = compile(&ws(vec![
            req(
                "a",
                HttpMethod::GET,
                "https://api.example.com/Users/{id}?x=1",
                None,
            ),
            req("b", HttpMethod::GET, "{{base_url}}/orders", Some("/orders")),
        ]));
        assert_eq!(r.routes[0].template, "/Users/{id}");
        assert_eq!(found(&r, HttpMethod::GET, "/users/7/"), Some("a"));
        assert_eq!(found(&r, HttpMethod::GET, "//USERS/7?q=2"), Some("a"));
        assert_eq!(found(&r, HttpMethod::GET, "/users/%7Bid%7D"), Some("a"));
        assert_eq!(found(&r, HttpMethod::GET, "/%75sers/7"), Some("a"));
        assert_eq!(found(&r, HttpMethod::GET, "/orders"), Some("b"));
        assert_eq!(found(&r, HttpMethod::GET, "/users"), None);
    }

    #[test]
    fn server_prefix_from_url_is_kept() {
        let r = compile(&ws(vec![req(
            "p",
            HttpMethod::GET,
            "https://api.test/v1/pets/{{petId}}",
            Some("/pets/{petId}"),
        )]));
        assert_eq!(r.routes[0].template, "/v1/pets/{petId}");
        // URL berisi nilai contoh, bukan pola: route dipakai.
        let r = compile(&ws(vec![req(
            "q",
            HttpMethod::GET,
            "http://localhost/users/5",
            Some("/users/{id}"),
        )]));
        assert_eq!(r.routes[0].template, "/users/{id}");
    }

    #[test]
    fn nested_folders_and_duplicates() {
        let mut w = ws(vec![req("top", HttpMethod::GET, "/users/{id}", None)]);
        w.folders = vec![HttpFolder {
            id: "f".into(),
            name: "F".into(),
            children: vec![HttpFolder {
                id: "g".into(),
                name: "G".into(),
                requests: vec![
                    req("deep", HttpMethod::POST, "/users", None),
                    req("dup", HttpMethod::GET, "/users/{{other}}", None),
                ],
                ..Default::default()
            }],
            ..Default::default()
        }];
        let r = compile(&w);
        assert_eq!(r.routes.len(), 2);
        assert_eq!(found(&r, HttpMethod::POST, "/users"), Some("deep"));
        assert_eq!(r.skipped, vec!["GET /users/{other} (duplicate of top)"]);
    }

    #[test]
    fn head_falls_back_to_get() {
        let r = compile(&ws(vec![req("g", HttpMethod::GET, "/a", None)]));
        assert_eq!(found(&r, HttpMethod::HEAD, "/a"), Some("g"));
        assert!(matches!(
            r.find(&HttpMethod::POST, &split_path("/a")),
            Lookup::WrongMethod(m) if m == vec![HttpMethod::GET]
        ));
        assert!(matches!(
            r.find(&HttpMethod::GET, &split_path("/b")),
            Lookup::NotFound
        ));
    }
}
