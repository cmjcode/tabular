//! Import file HAR (rekaman jaringan browser) menjadi collection.
//!
//! Cookie, Authorization, pseudo-header HTTP/2 dan header transport tidak
//! diimpor: rekaman browser berisi sesi login pengguna.

use serde_json::Value;

use super::{ImportResult, str_at};
use crate::http_collection::{HttpFolder, HttpWorkspace, SavedRequest, unique_id};
use crate::models::structs::{HttpBodyType, HttpMethod};

/// Batas entry HAR yang diimpor.
pub const MAX_HAR_ENTRIES: usize = 5_000;

/// Header yang tidak pernah diimpor (selain pseudo-header `:...`).
const DROPPED_HEADERS: &[&str] = &["host", "content-length", "connection"];

/// Import HAR.
pub fn import_har(doc: &Value, source_name: &str) -> Result<ImportResult, String> {
    import_har_with_cap(doc, source_name, MAX_HAR_ENTRIES)
}

/// Seperti [`import_har`] dengan batas entry yang bisa diatur (untuk test).
pub(crate) fn import_har_with_cap(
    doc: &Value,
    source_name: &str,
    cap: usize,
) -> Result<ImportResult, String> {
    let entries = doc
        .pointer("/log/entries")
        .and_then(Value::as_array)
        .ok_or("The HAR file has no log.entries")?;
    let ws_id = unique_id("ws");
    let mut folders: Vec<(String, HttpFolder)> = Vec::new();
    let mut seen: Vec<(String, String, String)> = Vec::new();
    let (mut duplicates, mut over_cap, mut dropped_auth, mut skipped_urls) = (0, 0, 0, 0);
    let mut total = 0;
    for entry in entries {
        if total >= cap {
            over_cap += 1;
            continue;
        }
        let Some(req) = entry.get("request") else {
            continue;
        };
        let raw_url = str_at(req, &["url"]).unwrap_or("");
        let Ok(url) = url::Url::parse(raw_url) else {
            skipped_urls += 1;
            continue;
        };
        if !matches!(url.scheme(), "http" | "https") {
            skipped_urls += 1;
            continue;
        }
        let method_text = str_at(req, &["method"])
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let body_text = str_at(req, &["postData", "text"]).unwrap_or("").to_string();
        let key = (method_text.clone(), raw_url.to_string(), body_text.clone());
        if seen.contains(&key) {
            duplicates += 1;
            continue;
        }
        seen.push(key);

        let method = match method_text.as_str() {
            "POST" => HttpMethod::POST,
            "PUT" => HttpMethod::PUT,
            "DELETE" => HttpMethod::DELETE,
            "PATCH" => HttpMethod::PATCH,
            "HEAD" => HttpMethod::HEAD,
            "OPTIONS" => HttpMethod::OPTIONS,
            _ => HttpMethod::GET,
        };
        let params: Vec<(String, String, bool)> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned(), true))
            .collect();
        let mut base = url.clone();
        base.set_query(None);
        base.set_fragment(None);
        // `user:pass@` tidak ikut ke collection.
        let _ = base.set_username("");
        let _ = base.set_password(None);
        let mut had_auth = false;
        let mut headers = Vec::new();
        for h in req
            .get("headers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = str_at(h, &["name"]).unwrap_or("").to_string();
            let lower = name.to_ascii_lowercase();
            if name.is_empty() || name.starts_with(':') || DROPPED_HEADERS.contains(&lower.as_str())
            {
                continue;
            }
            if lower == "cookie" || lower == "authorization" {
                had_auth = true;
                continue;
            }
            let value = str_at(h, &["value"]).unwrap_or("").to_string();
            headers.push((name, value, true));
        }
        if had_auth {
            dropped_auth += 1;
        }
        let host = url.host_str().unwrap_or("").to_string();
        let folder_i = match folders.iter().position(|(h, _)| *h == host) {
            Some(i) => i,
            None => {
                folders.push((
                    host.clone(),
                    HttpFolder {
                        id: unique_id("folder"),
                        name: host.clone(),
                        ..Default::default()
                    },
                ));
                folders.len() - 1
            }
        };
        let mut r = SavedRequest {
            id: unique_id("req"),
            workspace_id: ws_id.clone(),
            folder_id: Some(folders[folder_i].1.id.clone()),
            name: format!("{} {}", method.label(), url.path()),
            url: base.to_string(),
            method,
            params,
            headers,
            form_data: Vec::new(),
            ..Default::default()
        };
        set_body(req.get("postData"), &mut r, body_text);
        if r.form_data.is_empty() {
            r.form_data = vec![(String::new(), String::new(), true)];
        }
        folders[folder_i].1.requests.push(r);
        total += 1;
    }
    let mut warnings = Vec::new();
    if dropped_auth > 0 {
        warnings.push(format!(
            "Dropped Cookie/Authorization headers from {dropped_auth} requests; set auth on the collection instead"
        ));
    }
    if duplicates > 0 {
        warnings.push(format!("Skipped {duplicates} duplicate requests"));
    }
    if over_cap > 0 {
        warnings.push(format!(
            "Only the first {cap} requests were imported; {over_cap} more were skipped"
        ));
    }
    if skipped_urls > 0 {
        warnings.push(format!(
            "Skipped {skipped_urls} entries that are not HTTP(S) URLs"
        ));
    }
    let ws = HttpWorkspace {
        id: ws_id,
        name: format!("HAR: {source_name}"),
        folders: folders.into_iter().map(|(_, f)| f).collect(),
        ..Default::default()
    };
    Ok(ImportResult {
        workspaces: vec![ws],
        total_requests: total,
        warnings,
    })
}

fn set_body(post: Option<&Value>, r: &mut SavedRequest, text: String) {
    let Some(post) = post else { return };
    let mime = str_at(post, &["mimeType"])
        .unwrap_or("")
        .to_ascii_lowercase();
    let params = post
        .get("params")
        .and_then(Value::as_array)
        .filter(|p| !p.is_empty());
    if let Some(params) = params {
        r.body_type = if mime.starts_with("multipart/") {
            HttpBodyType::MultiPart
        } else {
            HttpBodyType::UrlEncoded
        };
        for p in params {
            let name = str_at(p, &["name"]).unwrap_or("").to_string();
            if p.get("fileName").is_some() {
                r.body_type = HttpBodyType::MultiPart;
                r.form_files.push((name, std::path::PathBuf::new(), false));
            } else {
                let value = str_at(p, &["value"]).unwrap_or("").to_string();
                r.form_data.push((name, value, true));
            }
        }
    } else if !text.is_empty() {
        r.body_type = if mime.contains("json") {
            HttpBodyType::Json
        } else {
            HttpBodyType::OtherText
        };
        r.body_text = text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(method: &str, url: &str, headers: Value, post: Option<Value>) -> Value {
        let mut req = json!({"method": method, "url": url, "headers": headers});
        if let Some(p) = post {
            req["postData"] = p;
        }
        json!({"request": req, "response": {"status": 200}})
    }

    fn har(entries: Vec<Value>) -> Value {
        json!({"log": {"version": "1.2", "entries": entries}})
    }

    #[test]
    fn har_groups_by_host_and_splits_query() {
        let doc = har(vec![
            entry(
                "GET",
                "https://a.test/users?page=2&q=x%20y",
                json!([]),
                None,
            ),
            entry(
                "POST",
                "https://b.test/login",
                json!([]),
                Some(json!({"mimeType": "application/json", "text": "{\"u\":1}"})),
            ),
            entry("GET", "https://a.test/items", json!([]), None),
        ]);
        let r = import_har(&doc, "session.har").unwrap();
        let ws = &r.workspaces[0];
        assert_eq!(ws.name, "HAR: session.har");
        let names: Vec<&str> = ws.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["a.test", "b.test"]);
        let users = &ws.folders[0].requests[0];
        assert_eq!(users.name, "GET /users");
        assert_eq!(users.url, "https://a.test/users");
        assert_eq!(
            users.params,
            vec![
                ("page".into(), "2".into(), true),
                ("q".into(), "x y".into(), true)
            ]
        );
        let login = &ws.folders[1].requests[0];
        assert_eq!(login.body_type, HttpBodyType::Json);
        assert_eq!(r.total_requests, 3);
    }

    #[test]
    fn har_drops_cookies_auth_and_pseudo_headers() {
        let doc = har(vec![entry(
            "GET",
            "https://a.test/me",
            json!([
                {"name": ":authority", "value": "a.test"},
                {"name": "Cookie", "value": "session=SECRET1"},
                {"name": "Authorization", "value": "Bearer SECRET2"},
                {"name": "Host", "value": "a.test"},
                {"name": "Accept", "value": "application/json"}
            ]),
            None,
        )]);
        let r = import_har(&doc, "x.har").unwrap();
        let req = &r.workspaces[0].folders[0].requests[0];
        assert_eq!(
            req.headers,
            vec![("Accept".into(), "application/json".into(), true)]
        );
        let json = serde_json::to_string(&r.workspaces).unwrap();
        assert!(!json.contains("SECRET"));
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("Dropped Cookie/Authorization headers from 1 requests"))
        );
    }

    #[test]
    fn har_dedupes_identical_entries() {
        let e = entry("GET", "https://a.test/x?a=1", json!([]), None);
        let doc = har(vec![
            e.clone(),
            e,
            entry("GET", "https://a.test/x?a=2", json!([]), None),
        ]);
        let r = import_har(&doc, "x.har").unwrap();
        assert_eq!(r.total_requests, 2);
        assert!(
            r.warnings
                .iter()
                .any(|w| w == "Skipped 1 duplicate requests")
        );
    }

    #[test]
    fn har_skips_data_urls() {
        let doc = har(vec![
            entry("GET", "data:image/png;base64,AAAA", json!([]), None),
            entry("GET", "chrome-extension://abc/x.js", json!([]), None),
            entry("GET", "https://a.test/ok", json!([]), None),
        ]);
        let r = import_har(&doc, "x.har").unwrap();
        assert_eq!(r.total_requests, 1);
    }

    #[test]
    fn har_caps_entries() {
        let entries = (0..5)
            .map(|i| entry("GET", &format!("https://a.test/{i}"), json!([]), None))
            .collect();
        let r = import_har_with_cap(&har(entries), "x.har", 3).unwrap();
        assert_eq!(r.total_requests, 3);
        assert!(r.warnings.iter().any(|w| w.contains("first 3 requests")));
    }

    #[test]
    fn har_form_params_and_files() {
        let doc = har(vec![entry(
            "POST",
            "https://a.test/up",
            json!([]),
            Some(json!({
                "mimeType": "multipart/form-data; boundary=x",
                "params": [{"name": "t", "value": "1"}, {"name": "f", "fileName": "a.png"}]
            })),
        )]);
        let r = import_har(&doc, "x.har").unwrap();
        let req = &r.workspaces[0].folders[0].requests[0];
        assert_eq!(req.body_type, HttpBodyType::MultiPart);
        assert_eq!(req.form_data, vec![("t".into(), "1".into(), true)]);
        assert_eq!(req.form_files[0].0, "f");
    }

    #[test]
    fn har_login_form_and_userinfo_are_blanked() {
        let har = r#"{"log": {"entries": [{"request": {
            "method": "POST",
            "url": "https://bob:HAR-PASS-URL@login.test/session",
            "headers": [{"name": "Content-Type", "value": "application/x-www-form-urlencoded"}],
            "postData": {"mimeType": "application/x-www-form-urlencoded",
                "params": [{"name": "username", "value": "alice"},
                           {"name": "password", "value": "HAR-PASS-FORM"}]}
        }}]}}"#;
        let r = crate::http_import::import_any(har, "login.har").expect("import");
        let json = serde_json::to_string(&r.workspaces).expect("json");
        assert!(!json.contains("HAR-PASS"), "{json}");
        assert!(!json.contains("bob@") && !json.contains("bob:"), "{json}");
        assert!(
            json.contains("alice") && json.contains("https://login.test/session"),
            "{json}"
        );
    }
}
