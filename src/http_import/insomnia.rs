//! Import ekspor Insomnia: v4 (JSON, daftar `resources`) dan v5 (YAML,
//! pohon `collection`).

use serde_json::Value;

use super::{ImportResult, as_bool, str_at};
use crate::http_auth::OAuth2Grant;
use crate::http_collection::{HttpFolder, HttpWorkspace, SavedRequest, YaakEnvironment, unique_id};
use crate::models::structs::{HttpAuthType, HttpBodyType, HttpMethod};

const TAG_WARNING: &str = "Insomnia template tags were kept as text";

/// Ubah template Insomnia `{{ _.base_url }}` menjadi `{{base_url}}`. Tag
/// `{% … %}` dibiarkan sebagai teks.
pub(crate) fn convert_template(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let inner = after[..end].trim();
                let inner = inner.strip_prefix("_.").unwrap_or(inner).trim();
                out.push_str("{{");
                out.push_str(inner);
                out.push_str("}}");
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

/// Konteks konversi satu import (penanda tag template).
#[derive(Default)]
struct Conv {
    tags: bool,
}

impl Conv {
    fn s(&mut self, v: Option<&Value>) -> String {
        match v {
            Some(Value::String(s)) => {
                // Tag template `{% … %}` tetap teks; catat untuk satu peringatan.
                self.tags |= s.contains("{%");
                convert_template(s)
            }
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    }

    /// Baris `[{name, value, disabled}]`.
    fn rows(&mut self, v: Option<&Value>) -> Vec<(String, String, bool)> {
        let mut out = Vec::new();
        for item in v.and_then(Value::as_array).into_iter().flatten() {
            let name = self.s(item.get("name"));
            let value = self.s(item.get("value"));
            if name.is_empty() && value.is_empty() {
                continue;
            }
            let enabled = !item.get("disabled").map(as_bool).unwrap_or(false);
            out.push((name, value, enabled));
        }
        out
    }

    fn request(&mut self, r: &Value, ws_id: &str, folder_id: Option<String>) -> SavedRequest {
        let method = match str_at(r, &["method"])
            .unwrap_or("GET")
            .to_ascii_uppercase()
            .as_str()
        {
            "POST" => HttpMethod::POST,
            "PUT" => HttpMethod::PUT,
            "DELETE" => HttpMethod::DELETE,
            "PATCH" => HttpMethod::PATCH,
            "HEAD" => HttpMethod::HEAD,
            "OPTIONS" => HttpMethod::OPTIONS,
            _ => HttpMethod::GET,
        };
        let mut req = SavedRequest {
            id: unique_id("req"),
            workspace_id: ws_id.to_string(),
            folder_id,
            name: self.s(r.get("name")),
            url: self.s(r.get("url")),
            method,
            params: self.rows(r.get("parameters")),
            headers: self.rows(r.get("headers")),
            description: self.s(r.get("description")),
            ..Default::default()
        };
        self.body(r.get("body"), &mut req);
        self.auth(r.get("authentication"), &mut req);
        if req.form_data.is_empty() {
            req.form_data = vec![(String::new(), String::new(), true)];
        }
        req
    }

    fn body(&mut self, body: Option<&Value>, req: &mut SavedRequest) {
        let Some(body) = body else { return };
        let mime = str_at(body, &["mimeType"])
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = self.s(body.get("text"));
        if mime.contains("json") {
            req.body_type = HttpBodyType::Json;
            req.body_text = text;
        } else if mime == "application/x-www-form-urlencoded" {
            req.body_type = HttpBodyType::UrlEncoded;
            req.form_data = self.rows(body.get("params"));
        } else if mime.starts_with("multipart/") {
            req.body_type = HttpBodyType::MultiPart;
            for p in body
                .get("params")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let name = self.s(p.get("name"));
                let enabled = !p.get("disabled").map(as_bool).unwrap_or(false);
                if str_at(p, &["type"]) == Some("file") {
                    let file = str_at(p, &["fileName"]).unwrap_or("");
                    req.form_files
                        .push((name, std::path::PathBuf::from(file), enabled));
                } else {
                    let value = self.s(p.get("value"));
                    req.form_data.push((name, value, enabled));
                }
            }
        } else if mime == "application/graphql" {
            req.body_type = HttpBodyType::GraphQL;
            // Insomnia menyimpan `{"query", "variables"}` sebagai teks.
            req.graphql = crate::graphql::GraphqlBody::from_legacy_body_text(&text);
            req.body_text = text;
        } else if mime.contains("xml") {
            req.body_type = HttpBodyType::Xml;
            req.body_text = text;
        } else if mime == "application/octet-stream" {
            req.body_type = HttpBodyType::BinaryFile;
            if let Some(f) = str_at(body, &["fileName"]).filter(|f| !f.is_empty()) {
                req.body_file = Some(std::path::PathBuf::from(f));
            }
        } else if !text.is_empty() {
            req.body_type = HttpBodyType::OtherText;
            req.body_text = text;
        }
    }

    fn auth(&mut self, a: Option<&Value>, req: &mut SavedRequest) {
        let Some(a) = a.filter(|a| a.as_object().is_some_and(|m| !m.is_empty())) else {
            // Tanpa authentication: ikut collection.
            req.auth_type = HttpAuthType::InheritParent;
            return;
        };
        if a.get("disabled").map(as_bool).unwrap_or(false) {
            req.auth_type = HttpAuthType::NoAuth;
            return;
        }
        req.api_key_in_header = true;
        match str_at(a, &["type"])
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "bearer" => {
                req.auth_type = HttpAuthType::BearerToken;
                req.bearer_token = self.s(a.get("token"));
            }
            "basic" | "digest" | "ntlm" => {
                req.auth_type = match str_at(a, &["type"]).unwrap_or("") {
                    "digest" => HttpAuthType::DigestAuth,
                    "ntlm" => HttpAuthType::NtlmAuth,
                    _ => HttpAuthType::BasicAuth,
                };
                req.basic_user = self.s(a.get("username"));
                req.basic_pass = self.s(a.get("password"));
            }
            "apikey" => {
                req.auth_type = HttpAuthType::ApiKey;
                req.api_key_name = self.s(a.get("key"));
                req.api_key_value = self.s(a.get("value"));
                req.api_key_in_header = str_at(a, &["addTo"]) != Some("queryParams");
            }
            "oauth2" => {
                req.auth_type = HttpAuthType::OAuth2;
                req.auth.oauth2_grant = match str_at(a, &["grantType"]).unwrap_or("") {
                    "client_credentials" => OAuth2Grant::ClientCredentials,
                    "password" => OAuth2Grant::Password,
                    "authorization_code" => OAuth2Grant::AuthorizationCode,
                    _ => OAuth2Grant::Manual,
                };
                req.auth.oauth2_auth_url = self.s(a.get("authorizationUrl"));
                req.auth.oauth2_callback_url = self.s(a.get("redirectUrl"));
                req.auth.oauth2_disable_pkce =
                    a.get("usePkce").and_then(|v| v.as_bool()) == Some(false);
                req.auth.oauth2_token_url = self.s(a.get("accessTokenUrl"));
                req.auth.oauth2_client_id = self.s(a.get("clientId"));
                req.auth.oauth2_client_secret = self.s(a.get("clientSecret"));
                req.auth.oauth2_username = self.s(a.get("username"));
                req.auth.oauth2_password = self.s(a.get("password"));
                req.auth.oauth2_scope = self.s(a.get("scope"));
            }
            "none" | "" => req.auth_type = HttpAuthType::NoAuth,
            _ => req.auth_type = HttpAuthType::InheritParent,
        }
    }

    /// `data` environment → baris variabel (object bersarang diratakan `a.b`).
    fn env_vars(&mut self, data: Option<&Value>) -> Vec<(String, String)> {
        fn walk(conv: &mut Conv, prefix: &str, v: &Value, out: &mut Vec<(String, String)>) {
            match v {
                Value::Object(m) => {
                    for (k, item) in m {
                        let key = if prefix.is_empty() {
                            k.clone()
                        } else {
                            format!("{prefix}.{k}")
                        };
                        walk(conv, &key, item, out);
                    }
                }
                Value::Null => {}
                other => out.push((prefix.to_string(), conv.s(Some(other)))),
            }
        }
        let mut out = Vec::new();
        if let Some(d) = data {
            walk(self, "", d, &mut out);
        }
        out
    }

    fn finish(self, mut warnings: Vec<String>) -> Vec<String> {
        if self.tags {
            warnings.push(TAG_WARNING.into());
        }
        warnings
    }
}

fn count_requests(ws: &HttpWorkspace) -> usize {
    fn f(folder: &HttpFolder) -> usize {
        folder.requests.len() + folder.children.iter().map(f).sum::<usize>()
    }
    ws.requests.len() + ws.folders.iter().map(f).sum::<usize>()
}

/// Import ekspor Insomnia v4 (`_type: export`, `__export_format: 4`).
pub fn import_insomnia_v4(doc: &Value) -> Result<ImportResult, String> {
    use std::collections::HashMap;
    let resources = doc
        .get("resources")
        .and_then(Value::as_array)
        .ok_or("The Insomnia export has no resources")?;
    let mut conv = Conv::default();
    let kind = |r: &Value| str_at(r, &["_type"]).unwrap_or("").to_string();
    let id_of = |r: &Value| str_at(r, &["_id"]).unwrap_or("").to_string();
    let parent_of = |r: &Value| str_at(r, &["parentId"]).unwrap_or("").to_string();

    let mut workspaces: Vec<(String, HttpWorkspace)> = resources
        .iter()
        .filter(|r| kind(r) == "workspace")
        .map(|r| {
            let ws = HttpWorkspace {
                id: unique_id("ws"),
                name: conv.s(r.get("name")),
                ..Default::default()
            };
            (id_of(r), ws)
        })
        .collect();
    if workspaces.is_empty() {
        let ws = HttpWorkspace {
            id: unique_id("ws"),
            name: "Insomnia".into(),
            ..Default::default()
        };
        workspaces.push((String::new(), ws));
    }
    let by_id: HashMap<String, &Value> = resources.iter().map(|r| (id_of(r), r)).collect();
    // Workspace Insomnia induk dari sebuah resource (rantai parentId, dibatasi).
    let ws_keys: Vec<String> = workspaces.iter().map(|(id, _)| id.clone()).collect();
    let root_of = |start: &str| -> usize {
        let mut cur = start.to_string();
        for _ in 0..64 {
            if let Some(i) = ws_keys.iter().position(|id| *id == cur) {
                return i;
            }
            match by_id.get(&cur) {
                Some(r) => cur = parent_of(r),
                None => break,
            }
        }
        0
    };
    // Id folder Tabular untuk setiap request_group.
    let groups: Vec<(String, String, String)> = resources
        .iter()
        .filter(|r| kind(r) == "request_group")
        .map(|r| (id_of(r), parent_of(r), conv.s(r.get("name"))))
        .collect();
    let folder_ids: HashMap<String, String> = groups
        .iter()
        .map(|(gid, _, _)| (gid.clone(), unique_id("folder")))
        .collect();
    let ws_ids: Vec<String> = workspaces.iter().map(|(_, w)| w.id.clone()).collect();
    let mut by_parent: HashMap<String, Vec<SavedRequest>> = HashMap::new();
    let mut skipped = 0usize;
    for r in resources {
        match kind(r).as_str() {
            "workspace" | "request_group" => {}
            "request" => {
                let parent = parent_of(r);
                let ws_id = ws_ids[root_of(&parent)].clone();
                let req = conv.request(r, &ws_id, folder_ids.get(&parent).cloned());
                by_parent.entry(parent).or_default().push(req);
            }
            "environment" => {
                let i = root_of(&parent_of(r));
                let variables = conv.env_vars(r.get("data"));
                if !variables.is_empty() {
                    let name = conv.s(r.get("name"));
                    workspaces[i].1.environments.push(YaakEnvironment {
                        id: unique_id("env"),
                        name,
                        variables,
                    });
                }
            }
            _ => skipped += 1,
        }
    }

    fn build(
        gid: &str,
        depth: usize,
        groups: &[(String, String, String)],
        folder_ids: &HashMap<String, String>,
        by_parent: &mut HashMap<String, Vec<SavedRequest>>,
    ) -> HttpFolder {
        let Some((_, parent, name)) = groups.iter().find(|(id, _, _)| id == gid) else {
            return HttpFolder::default();
        };
        let mut children = Vec::new();
        if depth < 32 {
            for (cid, _, _) in groups.iter().filter(|(_, p, _)| p == gid) {
                children.push(build(cid, depth + 1, groups, folder_ids, by_parent));
            }
        }
        HttpFolder {
            id: folder_ids.get(gid).cloned().unwrap_or_default(),
            name: name.clone(),
            parent_folder_id: folder_ids.get(parent).cloned(),
            requests: by_parent.remove(gid).unwrap_or_default(),
            children,
            ..Default::default()
        }
    }
    for (gid, parent, _) in &groups {
        if folder_ids.contains_key(parent) {
            continue;
        }
        let folder = build(gid, 0, &groups, &folder_ids, &mut by_parent);
        let i = root_of(parent);
        workspaces[i].1.folders.push(folder);
    }
    // Request langsung di workspace (atau induknya tidak dikenal).
    for (parent, reqs) in by_parent {
        let i = root_of(&parent);
        for mut r in reqs {
            r.folder_id = None;
            workspaces[i].1.requests.push(r);
        }
    }
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!(
            "Skipped {skipped} Insomnia items that are not HTTP requests (cookie jars, specs, tests, gRPC, WebSocket)"
        ));
    }
    let workspaces: Vec<HttpWorkspace> = workspaces.into_iter().map(|(_, w)| w).collect();
    let total_requests = workspaces.iter().map(count_requests).sum();
    Ok(ImportResult {
        workspaces,
        total_requests,
        warnings: conv.finish(warnings),
    })
}

/// Import Insomnia v5 (`type: collection.insomnia.rest/5.x`, biasanya YAML).
pub fn import_insomnia_v5(doc: &Value, source_name: &str) -> Result<ImportResult, String> {
    let mut conv = Conv::default();
    let name = conv.s(doc.get("name"));
    let mut ws = HttpWorkspace {
        id: unique_id("ws"),
        name: if name.trim().is_empty() {
            source_name.to_string()
        } else {
            name
        },
        ..Default::default()
    };
    let mut skipped = 0usize;

    fn items(
        conv: &mut Conv,
        list: Option<&Value>,
        ws_id: &str,
        parent: Option<&str>,
        depth: usize,
        skipped: &mut usize,
    ) -> (Vec<HttpFolder>, Vec<SavedRequest>) {
        let mut folders = Vec::new();
        let mut requests = Vec::new();
        for item in list.and_then(Value::as_array).into_iter().flatten() {
            if item.get("children").is_some() {
                let id = unique_id("folder");
                let (children, reqs) = if depth < 32 {
                    items(
                        conv,
                        item.get("children"),
                        ws_id,
                        Some(&id),
                        depth + 1,
                        skipped,
                    )
                } else {
                    (Vec::new(), Vec::new())
                };
                folders.push(HttpFolder {
                    name: conv.s(item.get("name")),
                    parent_folder_id: parent.map(str::to_string),
                    requests: reqs,
                    children,
                    id,
                    ..Default::default()
                });
            } else if item.get("url").is_some() {
                requests.push(conv.request(item, ws_id, parent.map(str::to_string)));
            } else {
                *skipped += 1;
            }
        }
        (folders, requests)
    }
    let ws_id = ws.id.clone();
    let (folders, requests) = items(
        &mut conv,
        doc.get("collection"),
        &ws_id,
        None,
        0,
        &mut skipped,
    );
    ws.folders = folders;
    ws.requests = requests;
    // environments: { name, data, subEnvironments: [{ name, data }] }
    if let Some(env) = doc.get("environments") {
        for e in std::iter::once(env).chain(
            env.get("subEnvironments")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        ) {
            let variables = conv.env_vars(e.get("data"));
            if !variables.is_empty() {
                let name = conv.s(e.get("name"));
                ws.environments.push(YaakEnvironment {
                    id: unique_id("env"),
                    name: if name.is_empty() {
                        "Base Environment".into()
                    } else {
                        name
                    },
                    variables,
                });
            }
        }
    }
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!(
            "Skipped {skipped} Insomnia items that are not HTTP requests (cookie jars, specs, tests, gRPC, WebSocket)"
        ));
    }
    let total_requests = count_requests(&ws);
    Ok(ImportResult {
        workspaces: vec![ws],
        total_requests,
        warnings: conv.finish(warnings),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const V4: &str = r#"{"_type": "export", "__export_format": 4, "resources": [
      {"_id": "wrk_1", "_type": "workspace", "name": "Shop"},
      {"_id": "fld_a", "_type": "request_group", "parentId": "wrk_1", "name": "Orders"},
      {"_id": "fld_b", "_type": "request_group", "parentId": "fld_a", "name": "Admin"},
      {"_id": "req_1", "_type": "request", "parentId": "fld_a", "name": "Create order",
        "method": "POST", "url": "{{ _.base_url }}/orders",
        "body": {"mimeType": "application/json", "text": "{\"sku\": \"{{_.sku}}\"}"},
        "headers": [{"name": "X-Trace", "value": "1"}, {"name": "X-Off", "value": "2", "disabled": true}],
        "authentication": {"type": "bearer", "token": "{{ _.token }}"}},
      {"_id": "req_2", "_type": "request", "parentId": "fld_b", "name": "Login form",
        "method": "POST", "url": "https://shop.test/login",
        "body": {"mimeType": "application/x-www-form-urlencoded",
          "params": [{"name": "user", "value": "u"}, {"name": "note", "value": "{% now 'iso' %}"}]},
        "authentication": {"type": "basic", "username": "admin", "password": "hunter2"}},
      {"_id": "req_3", "_type": "request", "parentId": "wrk_1", "name": "Upload",
        "method": "PUT", "url": "https://shop.test/files", "parameters": [{"name": "q", "value": "1"}],
        "body": {"mimeType": "multipart/form-data",
          "params": [{"name": "doc", "type": "file", "fileName": "/tmp/a.pdf"}, {"name": "t", "value": "x"}]},
        "authentication": {}},
      {"_id": "env_1", "_type": "environment", "parentId": "wrk_1", "name": "Base",
        "data": {"base_url": "https://shop.test", "nested": {"a": 1}}},
      {"_id": "jar_1", "_type": "cookie_jar", "parentId": "wrk_1"},
      {"_id": "spc_1", "_type": "api_spec", "parentId": "wrk_1"}
    ]}"#;

    #[test]
    fn v4_tree_requests_and_auth() {
        let doc: Value = serde_json::from_str(V4).unwrap();
        let r = import_insomnia_v4(&doc).expect("v4");
        assert_eq!(r.total_requests, 3);
        let ws = &r.workspaces[0];
        assert_eq!(ws.name, "Shop");
        assert_eq!(ws.folders.len(), 1);
        let orders = &ws.folders[0];
        assert_eq!(orders.name, "Orders");
        assert_eq!(orders.children[0].name, "Admin");
        assert_eq!(
            orders.children[0].parent_folder_id.as_deref(),
            Some(orders.id.as_str())
        );
        let create = &orders.requests[0];
        assert_eq!(create.method, HttpMethod::POST);
        assert_eq!(create.url, "{{base_url}}/orders");
        assert_eq!(create.body_type, HttpBodyType::Json);
        assert_eq!(create.body_text, "{\"sku\": \"{{sku}}\"}");
        assert_eq!(create.auth_type, HttpAuthType::BearerToken);
        assert_eq!(create.bearer_token, "{{token}}");
        assert!(
            create
                .headers
                .contains(&("X-Off".into(), "2".into(), false))
        );
        let login = &orders.children[0].requests[0];
        assert_eq!(login.body_type, HttpBodyType::UrlEncoded);
        assert_eq!(login.form_data[0], ("user".into(), "u".into(), true));
        assert_eq!(login.auth_type, HttpAuthType::BasicAuth);
        assert_eq!(login.basic_user, "admin");
        let upload = &ws.requests[0];
        assert_eq!(upload.body_type, HttpBodyType::MultiPart);
        assert_eq!(upload.form_files[0].0, "doc");
        assert_eq!(
            upload.form_files[0].1,
            std::path::PathBuf::from("/tmp/a.pdf")
        );
        assert_eq!(upload.auth_type, HttpAuthType::InheritParent);
        assert_eq!(upload.params, vec![("q".into(), "1".into(), true)]);
        let env = &ws.environments[0];
        assert!(
            env.variables
                .contains(&("base_url".into(), "https://shop.test".into()))
        );
        assert!(env.variables.contains(&("nested.a".into(), "1".into())));
        assert!(r.warnings.iter().any(|w| w == TAG_WARNING));
    }

    #[test]
    fn v5_yaml_collection() {
        let text = "type: collection.insomnia.rest/5.0
name: Shop v5
collection:
  - name: Orders
    children:
      - url: \"{{ _.base_url }}/orders\"
        name: Create order
        method: POST
        body:
          mimeType: application/json
          text: |
            {\"sku\": 1}
        headers:
          - name: X-Trace
            value: \"1\"
        authentication:
          type: bearer
          token: \"{{ _.token }}\"
      - name: Admin
        children:
          - url: https://shop.test/login
            name: Login
            method: POST
            authentication:
              type: apikey
              key: X-Key
              value: \"{{ _.key }}\"
              addTo: queryParams
  - url: https://shop.test/health
    name: Health
environments:
  name: Base Environment
  data:
    base_url: https://shop.test
";
        let doc = crate::http_import::parse_document(text).expect("yaml");
        assert_eq!(
            crate::http_import::detect(&doc),
            crate::http_import::ImportFormat::InsomniaV5
        );
        let r = import_insomnia_v5(&doc, "shop.yaml").expect("v5");
        assert_eq!(r.total_requests, 3);
        let ws = &r.workspaces[0];
        assert_eq!(ws.name, "Shop v5");
        assert_eq!(ws.folders[0].name, "Orders");
        let create = &ws.folders[0].requests[0];
        assert_eq!(create.url, "{{base_url}}/orders");
        assert_eq!(create.body_type, HttpBodyType::Json);
        assert!(create.body_text.contains("\"sku\""));
        assert_eq!(create.bearer_token, "{{token}}");
        let login = &ws.folders[0].children[0].requests[0];
        assert_eq!(login.auth_type, HttpAuthType::ApiKey);
        assert!(!login.api_key_in_header);
        assert_eq!(ws.requests[0].name, "Health");
        assert_eq!(
            ws.environments[0].variables,
            vec![("base_url".into(), "https://shop.test".into())]
        );
    }

    #[test]
    fn template_vars_are_converted() {
        assert_eq!(
            convert_template("{{ _.base_url }}/a/{{_.id}}"),
            "{{base_url}}/a/{{id}}"
        );
        assert_eq!(convert_template("{{ plain }}"), "{{plain}}");
        assert_eq!(convert_template("{% now %} x"), "{% now %} x");
        assert_eq!(convert_template("{{ open"), "{{ open");
    }

    #[test]
    fn unsupported_resources_are_counted() {
        let doc: Value = serde_json::from_str(V4).unwrap();
        let r = import_insomnia_v4(&doc).unwrap();
        assert!(
            r.warnings
                .iter()
                .any(|w| w.starts_with("Skipped 2 Insomnia items")),
            "{:?}",
            r.warnings
        );
    }
}
