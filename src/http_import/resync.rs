//! Sinkron ulang collection dari spec OpenAPI yang berubah, tanpa
//! menghilangkan perubahan pengguna.
//!
//! Operasi dicocokkan lewat `(method, route)`. Request tanpa `route` tidak
//! pernah disentuh. Operasi yang hilang dari spec dipindah ke folder
//! [`REMOVED_FOLDER`], tidak dihapus.

use crate::http_collection::{HttpFolder, HttpWorkspace, SavedRequest, unique_id};
use crate::models::structs::{HttpBodyType, HttpMethod};

/// Folder tujuan request yang operasinya hilang dari spec.
pub const REMOVED_FOLDER: &str = "Removed from spec";

/// Rencana perubahan, ditampilkan ke pengguna sebelum ditulis.
#[derive(Debug, Default)]
pub struct ResyncPlan {
    /// Request baru beserta nama folder tag-nya (`None` = root).
    pub added: Vec<(Option<String>, SavedRequest)>,
    /// (id lama, hasil gabung).
    pub updated: Vec<(String, SavedRequest)>,
    /// Id request yang dipindah ke [`REMOVED_FOLDER`].
    pub removed: Vec<String>,
    pub unchanged: usize,
}

impl ResyncPlan {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }

    /// Ringkasan untuk dialog konfirmasi.
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return "No changes".into();
        }
        format!(
            "Add {}, update {}, move {} to \"{REMOVED_FOLDER}\"",
            self.added.len(),
            self.updated.len(),
            self.removed.len()
        )
    }
}

/// Request beserta nama folder root tempatnya (folder bersarang memakai
/// nama folder root).
fn flatten(ws: &HttpWorkspace) -> Vec<(Option<String>, &SavedRequest)> {
    fn walk<'a>(f: &'a HttpFolder, top: &str, out: &mut Vec<(Option<String>, &'a SavedRequest)>) {
        out.extend(f.requests.iter().map(|r| (Some(top.to_string()), r)));
        for c in &f.children {
            walk(c, top, out);
        }
    }
    let mut out: Vec<(Option<String>, &SavedRequest)> =
        ws.requests.iter().map(|r| (None, r)).collect();
    for f in &ws.folders {
        walk(f, &f.name, &mut out);
    }
    out
}

fn op_key(r: &SavedRequest) -> Option<(HttpMethod, String)> {
    r.route.clone().map(|route| (r.method.clone(), route))
}

/// Bandingkan collection lama dengan hasil import spec baru.
pub fn plan_resync(existing: &HttpWorkspace, fresh: &HttpWorkspace) -> ResyncPlan {
    let old = flatten(existing);
    let new = flatten(fresh);
    let mut plan = ResyncPlan::default();
    for (folder, f) in &new {
        let Some(key) = op_key(f) else { continue };
        match old.iter().find(|(_, o)| op_key(o).as_ref() == Some(&key)) {
            Some((_, o)) => {
                let merged = merge_request(o, f);
                if same_content(&merged, o) {
                    plan.unchanged += 1;
                } else {
                    plan.updated.push((o.id.clone(), merged));
                }
            }
            None => plan.added.push((folder.clone(), (*f).clone())),
        }
    }
    for (folder, o) in &old {
        let Some(key) = op_key(o) else { continue };
        if folder.as_deref() == Some(REMOVED_FOLDER) {
            continue;
        }
        if !new.iter().any(|(_, f)| op_key(f).as_ref() == Some(&key)) {
            plan.removed.push(o.id.clone());
        }
    }
    plan
}

fn same_content(a: &SavedRequest, b: &SavedRequest) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

/// Pecah URL menjadi (asal, path, sisa `?query#fragmen`). Asal adalah
/// `{{var}}` di depan, `scheme://host:port`, atau host tanpa skema
/// (`localhost:8080`); `://` di dalam query (`?next=https://x`) diabaikan.
fn split_url(url: &str) -> (&str, &str, &str) {
    let origin_end = if url.starts_with("{{") {
        url.find("}}").map_or(0, |j| j + 2)
    } else {
        let first_sep = url.find(['/', '?', '#']).unwrap_or(url.len());
        match url.find("://") {
            Some(i) if i < first_sep => {
                let rest = &url[i + 3..];
                i + 3 + rest.find(['/', '?', '#']).unwrap_or(rest.len())
            }
            // Host tanpa skema; URL yang diawali `/` tidak punya asal.
            _ => first_sep,
        }
    };
    let (origin, rest) = url.split_at(origin_end);
    let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
    let (path, tail) = rest.split_at(path_end);
    (origin, path, tail)
}

/// URL hasil re-sync. URL pengguna dipakai apa adanya (nilai path seperti
/// `{{petId}}` → `42`, query, host lain) kecuali base path spec berubah dan
/// path lama masih berbentuk template; saat itu hanya base path yang diganti.
fn merge_url(old: &str, fresh: &str, route: Option<&str>) -> String {
    let Some(route) = route else {
        return old.to_string();
    };
    let template = super::openapi::path_to_tabular(route);
    let (_, fresh_path, _) = split_url(fresh);
    let Some(new_base) = fresh_path.strip_suffix(template.as_str()) else {
        return old.to_string();
    };
    let (old_origin, old_path, old_tail) = split_url(old);
    if old_path.starts_with(new_base) {
        return old.to_string();
    }
    match old_path.strip_suffix(template.as_str()) {
        Some(_) => format!("{old_origin}{new_base}{template}{old_tail}"),
        None => old.to_string(),
    }
}

/// Gabung request lama dengan versi baru dari spec. Dari spec: base path
/// URL bila berubah (lihat [`merge_url`]), method, route, deskripsi. Dari pengguna:
/// nama, auth, script, nilai baris param/header yang sudah ada, dan body
/// yang sudah diisi.
fn merge_request(old: &SavedRequest, fresh: &SavedRequest) -> SavedRequest {
    let mut out = old.clone();
    out.url = merge_url(&old.url, &fresh.url, fresh.route.as_deref());
    out.method = fresh.method.clone();
    out.route = fresh.route.clone();
    out.description = fresh.description.clone();
    append_rows(&mut out.params, &fresh.params);
    append_rows(&mut out.headers, &fresh.headers);
    if old.body_type == HttpBodyType::NoBody {
        out.body_type = fresh.body_type.clone();
        out.form_data = fresh.form_data.clone();
        out.form_files = fresh.form_files.clone();
    }
    if old.body_text.is_empty() {
        out.body_text = fresh.body_text.clone();
    }
    // Contoh respons milik user tidak ditimpa; request tanpa contoh
    // mengambil contoh dari spec.
    if old.examples.is_empty() {
        out.examples = fresh.examples.clone();
    }
    out
}

/// Tambahkan baris dari spec yang namanya belum ada (baris kosong diabaikan).
fn append_rows(rows: &mut Vec<(String, String, bool)>, fresh: &[(String, String, bool)]) {
    for row in fresh {
        if row.0.trim().is_empty() {
            continue;
        }
        if !rows.iter().any(|(k, _, _)| k.eq_ignore_ascii_case(&row.0)) {
            // Baris kosong penutup tetap di paling bawah.
            let at = rows
                .iter()
                .rposition(|(k, v, _)| !k.is_empty() || !v.is_empty())
                .map_or(0, |i| i + 1);
            rows.insert(at, row.clone());
        }
    }
}

/// Lepas request `id` dari workspace dan kembalikan.
fn take_request(ws: &mut HttpWorkspace, id: &str) -> Option<SavedRequest> {
    fn in_folders(folders: &mut [HttpFolder], id: &str) -> Option<SavedRequest> {
        for f in folders {
            if let Some(i) = f.requests.iter().position(|r| r.id == id) {
                return Some(f.requests.remove(i));
            }
            if let Some(r) = in_folders(&mut f.children, id) {
                return Some(r);
            }
        }
        None
    }
    if let Some(i) = ws.requests.iter().position(|r| r.id == id) {
        return Some(ws.requests.remove(i));
    }
    in_folders(&mut ws.folders, id)
}

fn find_request_mut<'a>(ws: &'a mut HttpWorkspace, id: &str) -> Option<&'a mut SavedRequest> {
    fn in_folders<'a>(folders: &'a mut [HttpFolder], id: &str) -> Option<&'a mut SavedRequest> {
        for f in folders {
            if let Some(r) = f.requests.iter_mut().find(|r| r.id == id) {
                return Some(r);
            }
            if let Some(r) = in_folders(&mut f.children, id) {
                return Some(r);
            }
        }
        None
    }
    if let Some(r) = ws.requests.iter_mut().find(|r| r.id == id) {
        return Some(r);
    }
    in_folders(&mut ws.folders, id)
}

/// Id folder root bernama `name`; dibuat bila belum ada.
fn root_folder(ws: &mut HttpWorkspace, name: &str) -> usize {
    if let Some(i) = ws.folders.iter().position(|f| f.name == name) {
        return i;
    }
    ws.folders.push(HttpFolder {
        id: unique_id("folder"),
        name: name.to_string(),
        ..Default::default()
    });
    ws.folders.len() - 1
}

/// Terapkan rencana ke workspace (pemanggil yang menyimpan).
pub fn apply_resync(ws: &mut HttpWorkspace, plan: ResyncPlan) {
    for (id, merged) in plan.updated {
        if let Some(slot) = find_request_mut(ws, &id) {
            *slot = merged;
        }
    }
    for id in plan.removed {
        if let Some(mut r) = take_request(ws, &id) {
            let i = root_folder(ws, REMOVED_FOLDER);
            r.folder_id = Some(ws.folders[i].id.clone());
            ws.folders[i].requests.push(r);
        }
    }
    for (folder, mut r) in plan.added {
        r.workspace_id = ws.id.clone();
        match folder {
            Some(name) => {
                let i = root_folder(ws, &name);
                r.folder_id = Some(ws.folders[i].id.clone());
                ws.folders[i].requests.push(r);
            }
            None => {
                r.folder_id = None;
                ws.requests.push(r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_import::openapi::import_openapi3;
    use crate::http_import::openapi::tests::all_requests;

    fn spec(paths: &str) -> HttpWorkspace {
        let text = format!(
            r#"{{"openapi": "3.0.0", "info": {{"title": "S"}},
                "servers": [{{"url": "https://api.test/v1"}}], "paths": {{{paths}}}}}"#
        );
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        import_openapi3(&doc, "s.json")
            .unwrap()
            .workspaces
            .remove(0)
    }

    const V1: &str = r#"
        "/a": {"get": {"tags": ["t1"], "summary": "A"}},
        "/b": {"get": {"tags": ["t1"], "summary": "B"}},
        "/c": {"get": {"tags": ["t2"], "summary": "C",
            "parameters": [{"name": "q", "in": "query"}]}}"#;
    const V2: &str = r#"
        "/a": {"get": {"tags": ["t1"], "summary": "A"}},
        "/c": {"get": {"tags": ["t2"], "summary": "C",
            "parameters": [{"name": "q", "in": "query"}, {"name": "page", "in": "query"}]}},
        "/d": {"post": {"tags": ["t2"], "summary": "D"}}"#;

    fn by_route<'a>(ws: &'a HttpWorkspace, route: &str) -> &'a SavedRequest {
        all_requests(ws)
            .into_iter()
            .find(|r| r.route.as_deref() == Some(route))
            .unwrap()
    }

    #[test]
    fn resync_keeps_user_edits_and_moves_removed() {
        let mut ws = spec(V1);
        let c_id = by_route(&ws, "/c").id.clone();
        {
            let c = find_request_mut(&mut ws, &c_id).unwrap();
            c.name = "My C".into();
            c.headers.push(("X-Tenant".into(), "acme".into(), true));
            c.url = "http://localhost:8080/v1/c".into();
            c.params[0].1 = "mine".into();
        }
        let plan = plan_resync(&ws, &spec(V2));
        assert_eq!(
            plan.summary(),
            "Add 1, update 1, move 1 to \"Removed from spec\""
        );
        assert_eq!(plan.unchanged, 1);
        apply_resync(&mut ws, plan);
        let c = by_route(&ws, "/c");
        assert_eq!(c.id, c_id);
        assert_eq!(c.name, "My C");
        assert!(
            c.headers
                .iter()
                .any(|(k, v, _)| k == "X-Tenant" && v == "acme")
        );
        assert_eq!(c.url, "http://localhost:8080/v1/c");
        assert_eq!(c.params[0].1, "mine");
        assert!(c.params.iter().any(|(k, _, _)| k == "page"));
        let t2 = ws.folders.iter().find(|f| f.name == "t2").unwrap();
        assert!(t2.requests.iter().any(|r| r.route.as_deref() == Some("/d")));
        assert_eq!(ws.folders.iter().filter(|f| f.name == "t2").count(), 1);
        let removed = ws
            .folders
            .iter()
            .find(|f| f.name == REMOVED_FOLDER)
            .unwrap();
        assert_eq!(removed.requests.len(), 1);
        assert_eq!(removed.requests[0].name, "B");
        // Sinkron kedua dengan spec yang sama: tidak ada yang berubah, dan
        // request di "Removed from spec" tidak dipindah lagi.
        let again = plan_resync(&ws, &spec(V2));
        assert!(again.is_empty(), "{}", again.summary());
    }

    #[test]
    fn resync_keeps_saved_examples_and_fills_empty() {
        use crate::http_collection::SavedExample;
        let mut ws = spec(V1);
        let a_id = by_route(&ws, "/a").id.clone();
        find_request_mut(&mut ws, &a_id).unwrap().examples = vec![SavedExample {
            name: "mine".into(),
            status: 200,
            ..Default::default()
        }];
        let mut fresh = spec(V1);
        for r in ["/a", "/b"] {
            let id = by_route(&fresh, r).id.clone();
            find_request_mut(&mut fresh, &id).unwrap().examples = vec![SavedExample {
                name: "spec".into(),
                status: 200,
                ..Default::default()
            }];
        }
        let plan = plan_resync(&ws, &fresh);
        apply_resync(&mut ws, plan);
        assert_eq!(by_route(&ws, "/a").examples[0].name, "mine");
        assert_eq!(by_route(&ws, "/b").examples[0].name, "spec");
        assert!(by_route(&ws, "/c").examples.is_empty());
    }

    #[test]
    fn identical_spec_plans_nothing() {
        let ws = spec(V1);
        let plan = plan_resync(&ws, &spec(V1));
        assert!(plan.is_empty());
        assert_eq!(plan.unchanged, 3);
        assert_eq!(plan.summary(), "No changes");
    }

    #[test]
    fn requests_without_route_are_untouched() {
        let mut ws = spec(V1);
        ws.requests.push(SavedRequest {
            id: "mine".into(),
            name: "Hand made".into(),
            url: "http://x/y".into(),
            ..Default::default()
        });
        let plan = plan_resync(&ws, &spec(V1));
        assert!(plan.is_empty());
        let plan = plan_resync(&ws, &spec(r#""/a": {"get": {}}"#));
        assert!(!plan.removed.contains(&"mine".to_string()));
        apply_resync(&mut ws, plan);
        assert!(ws.requests.iter().any(|r| r.id == "mine"));
    }

    #[test]
    fn old_workspace_json_without_source_parses() {
        let ws: HttpWorkspace = serde_json::from_str(r#"{"id": "w", "name": "W"}"#).unwrap();
        assert!(ws.openapi_source.is_none());
        let json = serde_json::to_string(&ws).unwrap();
        assert!(!json.contains("openapi_source"));
        let with = HttpWorkspace {
            openapi_source: Some(crate::http_collection::OpenApiSource {
                location: "https://x/openapi.json".into(),
                spec_hash: "ab".into(),
                synced_at: 1,
            }),
            ..ws
        };
        let back: HttpWorkspace =
            serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.openapi_source, with.openapi_source);
    }

    #[test]
    fn resync_keeps_url_edits() {
        let v1 = r#""/pets/{petId}": {"get": {"summary": "P"}},
            "/login": {"get": {"summary": "L"}}"#;
        let mut ws = spec(v1);
        let p_id = by_route(&ws, "/pets/{petId}").id.clone();
        let l_id = by_route(&ws, "/login").id.clone();
        find_request_mut(&mut ws, &p_id).unwrap().url = "{{host}}/v1/pets/42?next=https://x".into();
        find_request_mut(&mut ws, &l_id).unwrap().url =
            "localhost:8080/v1/login?next=https://x".into();
        // Spec berubah (deskripsi baru) tanpa mengubah base path.
        let v2 = r#""/pets/{petId}": {"get": {"summary": "P", "description": "new"}},
            "/login": {"get": {"summary": "L", "description": "new"}}"#;
        let plan = plan_resync(&ws, &spec(v2));
        apply_resync(&mut ws, plan);
        assert_eq!(
            by_route(&ws, "/pets/{petId}").url,
            "{{host}}/v1/pets/42?next=https://x"
        );
        assert_eq!(
            by_route(&ws, "/login").url,
            "localhost:8080/v1/login?next=https://x"
        );

        // Base path spec berubah: hanya base path URL template yang diganti.
        let v3 = format!(
            r#"{{"openapi": "3.0.0", "info": {{"title": "S"}},
                "servers": [{{"url": "https://api.test/v2"}}], "paths": {{{v1}}}}}"#
        );
        let fresh = import_openapi3(&serde_json::from_str(&v3).unwrap(), "s")
            .unwrap()
            .workspaces
            .remove(0);
        let mut ws2 = spec(v1);
        let l2 = by_route(&ws2, "/login").id.clone();
        find_request_mut(&mut ws2, &l2).unwrap().url =
            "http://localhost:8080/v1/login?next=https://x".into();
        let plan2 = plan_resync(&ws2, &fresh);
        apply_resync(&mut ws2, plan2);
        assert_eq!(
            by_route(&ws2, "/login").url,
            "http://localhost:8080/v2/login?next=https://x"
        );
        assert_eq!(
            by_route(&ws2, "/pets/{petId}").url,
            "https://api.test/v2/pets/{{petId}}"
        );
    }
}
