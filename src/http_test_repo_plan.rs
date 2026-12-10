//! Usulan business flow dari repository: prompt untuk AI dan parser balasannya.
//!
//! Headless. Job latar belakang dan penerapan hasil ada di tahap berikutnya.

use serde_json::Value;

use crate::business_flows::{BusinessFlow, BusinessFlowSet, FlowLogin, FlowRequest, FlowServer};
use crate::http_tests::{FolderCatalog, catalog_text};
use crate::repo_scan::PromptMode;

/// Jumlah alur maksimum yang diterima dari balasan AI.
pub const MAX_FLOWS: usize = 8;
/// Jumlah langkah maksimum per alur.
pub const MAX_STEPS_PER_FLOW: usize = 12;

const MAX_SUMMARY: usize = 300;
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 200;
const MAX_NOTES: usize = 5;

const PLAN_FORMAT: &str = r#"{"summary":"Purchasing app","servers":[{"folder_id":"f1","base_url":"http://localhost:8080","evidence":".env.example PORT=8080"}],
 "login":{"request_id":"r_login","user_hint":"admin@example.com","evidence":"database/seeders/UserSeeder.php"},
 "flows":[{"title":"Create and remove a vendor","why":"Vendors are needed before orders",
           "steps":[{"request_id":"r_vendor_create","purpose":"create a vendor"},{"request_id":"r_vendor_get","purpose":"read it back"},{"request_id":"r_vendor_delete","purpose":"remove it"}]}],
 "notes":["Needs a seeded admin"]}"#;

/// Prompt sistem dan user untuk meminta usulan alur bisnis.
pub fn build_plan_prompts(
    catalogs: &[FolderCatalog],
    mode: PromptMode,
    hints: &str,
) -> (String, String) {
    let mut system = String::from(
        "You read a code repository and describe its business flows so a junior developer \
         can understand and test them.\n",
    );
    match mode {
        PromptMode::ReadRepo => {
            system.push_str("Read the repository in the current directory yourself.\n")
        }
        PromptMode::Snippets => system.push_str("You cannot read files; use the excerpts below.\n"),
    }
    system.push_str(
        "Use only request ids from the catalog.\n\
         A flow is a user journey across several requests, ordered create, read, update, \
         delete; give each step a one-line purpose in plain English.\n\
         Find the server base URL in config files (.env.example, docker-compose, framework \
         config) and cite the file.\n\
         Find the sign-in request and a test username from seeders or fixtures. Never include \
         passwords, tokens or secrets.\n\
         Reply with ONLY one JSON object, no prose and no markdown fence, shaped like this \
         example:\n",
    );
    system.push_str(PLAN_FORMAT);
    system.push('\n');

    let mut user = format!("Endpoint catalog:\n{}", catalog_text(catalogs));
    if mode == PromptMode::Snippets && !hints.trim().is_empty() {
        user.push_str("\nRepository excerpts:\n");
        user.push_str(&crate::repo_endpoints::redact_code_secrets(hints));
    }
    (system, user)
}

fn re_secret_value() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?i)((?:password|passwd|secret|token|api[_-]?key|pwd)\w*["']?\s*(?:[:=]|\bis\b)\s*)\S+"#,
        )
        .expect("regex secret valid")
    })
}

/// Samarkan nilai secret di teks bebas dari AI: nilai berkutip lewat
/// `redact_code_secrets`, nilai tanpa kutip (`password: x`, `... is x`) lewat regex.
fn scrub(s: &str) -> String {
    let a = crate::repo_endpoints::redact_code_secrets(s);
    re_secret_value()
        .replace_all(&a, format!("${{1}}{}", crate::http_ai::REDACTED))
        .into_owned()
}

/// Samarkan lalu potong per karakter (tanpa elipsis) agar panjang pasti <= `max`.
fn clip(s: &str, max: usize) -> String {
    scrub(s.trim()).chars().take(max).collect()
}

fn str_field(v: &Value, key: &str, max: usize) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .map(|s| clip(s, max))
        .unwrap_or_default()
}

/// Teks bebas (bukti, petunjuk user) yang menyebut secret dikosongkan seluruhnya.
fn safe_text(v: &Value, key: &str, max: usize) -> String {
    let s = str_field(v, key, max);
    let low = s.to_lowercase();
    const WORDS: [&str; 7] = [
        "password", "passwd", "secret", "token", "api_key", "apikey", "pwd",
    ];
    if WORDS.iter().any(|w| low.contains(w)) {
        String::new()
    } else {
        s
    }
}

/// Origin http(s) valid tanpa garis miring akhir; selain itu `None`.
fn clean_base_url(raw: &str) -> Option<String> {
    let t = raw.trim().trim_end_matches('/');
    let rest = t
        .strip_prefix("http://")
        .or_else(|| t.strip_prefix("https://"))?;
    if rest.is_empty()
        || rest.starts_with('/')
        || t.contains(['?', '#'])
        || rest.split('/').next().is_some_and(|a| a.contains('@'))
        || rest.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(t.to_string())
}

fn find_request<'a>(
    id: &str,
    catalogs: &'a [FolderCatalog],
) -> Option<&'a crate::http_collection::SavedRequest> {
    catalogs
        .iter()
        .flat_map(|c| c.requests.iter())
        .find(|r| r.id == id)
}

/// Parse balasan AI menjadi `BusinessFlowSet`. Hanya id request dari katalog
/// yang dipertahankan; method dan path diambil dari katalog, bukan dari AI.
pub fn parse_plan_reply(
    reply: &str,
    catalogs: &[FolderCatalog],
    project_id: &str,
) -> Result<BusinessFlowSet, String> {
    let json = crate::http_ai::extract_json(reply)?;
    let root: Value =
        serde_json::from_str(&json).map_err(|e| format!("The AI reply is not valid JSON: {e}"))?;
    if !root.is_object() {
        return Err("The AI reply is not a JSON object".into());
    }

    let mut set = BusinessFlowSet {
        project_id: project_id.to_string(),
        summary: str_field(&root, "summary", MAX_SUMMARY),
        ..Default::default()
    };

    if let Some(servers) = root.get("servers").and_then(Value::as_array) {
        for s in servers {
            let folder_id = str_field(s, "folder_id", MAX_TEXT);
            if !catalogs.iter().any(|c| c.folder_id == folder_id) {
                continue;
            }
            if set.servers.len() >= MAX_FLOWS
                || set.servers.iter().any(|x| x.folder_id == folder_id)
            {
                continue;
            }
            let Some(base_url) = s
                .get("base_url")
                .and_then(Value::as_str)
                .and_then(clean_base_url)
            else {
                continue;
            };
            set.servers.push(FlowServer {
                folder_id,
                base_url,
                evidence: safe_text(s, "evidence", MAX_TEXT),
            });
        }
    }

    if let Some(login) = root.get("login").filter(|l| l.is_object()) {
        let request_id = str_field(login, "request_id", MAX_TEXT);
        if find_request(&request_id, catalogs).is_some() {
            set.login = Some(FlowLogin {
                request_id,
                user_hint: safe_text(login, "user_hint", MAX_TEXT),
                evidence: safe_text(login, "evidence", MAX_TEXT),
            });
        }
    }

    if let Some(flows) = root.get("flows").and_then(Value::as_array) {
        for f in flows {
            if set.flows.len() >= MAX_FLOWS {
                break;
            }
            let title = str_field(f, "title", MAX_TITLE);
            let mut steps: Vec<FlowRequest> = Vec::new();
            for st in f
                .get("steps")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                if steps.len() >= MAX_STEPS_PER_FLOW {
                    break;
                }
                let id = str_field(st, "request_id", MAX_TEXT);
                let Some(req) = find_request(&id, catalogs) else {
                    continue;
                };
                if steps.iter().any(|x| x.request_id == id) {
                    continue;
                }
                steps.push(FlowRequest {
                    request_id: id,
                    method: req.method.label().to_string(),
                    path: crate::http_test_quick::request_path(req),
                    purpose: str_field(st, "purpose", MAX_TEXT),
                });
            }
            if title.is_empty() || steps.is_empty() {
                continue;
            }
            set.flows.push(BusinessFlow {
                id: String::new(),
                title,
                why: str_field(f, "why", MAX_TEXT),
                steps,
            });
        }
    }

    if set.flows.is_empty() {
        return Err("The AI reply did not match any flow to the saved requests".into());
    }

    if let Some(notes) = root.get("notes").and_then(Value::as_array) {
        set.notes = notes
            .iter()
            .filter_map(Value::as_str)
            .map(|n| clip(n, MAX_TEXT))
            .filter(|n| !n.is_empty())
            .take(MAX_NOTES)
            .collect();
    }

    set.assign_ids();
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::SavedRequest;
    use crate::models::structs::HttpMethod;

    fn req(id: &str, method: HttpMethod, route: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            method,
            route: Some(route.into()),
            ..Default::default()
        }
    }

    fn catalog() -> FolderCatalog {
        FolderCatalog {
            folder_id: "f1".into(),
            folder_name: "Shop API".into(),
            base_var: "base_url_shop_api".into(),
            base_url: "http://staging.example.com".into(),
            requests: vec![
                req("r_login", HttpMethod::POST, "/auth/login"),
                req("r_vendor_create", HttpMethod::POST, "/vendors"),
                req("r_vendor_get", HttpMethod::GET, "/vendors/:id"),
                req("r_vendor_delete", HttpMethod::DELETE, "/vendors/:id"),
            ],
        }
    }

    const FULL: &str = r#"{"summary":"Purchasing app","servers":[{"folder_id":"f1","base_url":"http://localhost:8080","evidence":".env.example PORT=8080"}],
 "login":{"request_id":"r_login","user_hint":"admin@example.com","evidence":"database/seeders/UserSeeder.php"},
 "flows":[{"title":"Create and remove a vendor","why":"Vendors are needed before orders",
           "steps":[{"request_id":"r_vendor_create","purpose":"create a vendor"},{"request_id":"r_vendor_get","purpose":"read it back"},{"request_id":"r_vendor_delete","purpose":"remove it"}]}],
 "notes":["Needs a seeded admin"]}"#;

    #[test]
    fn parse_reads_full_plan() {
        let set = parse_plan_reply(FULL, &[catalog()], "p1").unwrap();
        assert_eq!(set.project_id, "p1");
        assert_eq!(set.summary, "Purchasing app");
        assert_eq!(set.servers[0].base_url, "http://localhost:8080");
        let login = set.login.as_ref().unwrap();
        assert_eq!(login.request_id, "r_login");
        assert_eq!(login.user_hint, "admin@example.com");
        assert_eq!(set.flows[0].id, "bf_1");
        assert_eq!(set.flows[0].steps.len(), 3);
        assert_eq!(set.flows[0].steps[0].method, "POST");
        assert_eq!(set.flows[0].steps[0].path, "/vendors");
        assert_eq!(set.notes, vec!["Needs a seeded admin".to_string()]);
    }

    #[test]
    fn parse_drops_unknown_ids() {
        let reply = r#"{"servers":[{"folder_id":"fx","base_url":"http://a.b"}],
          "login":{"request_id":"r_ghost"},
          "flows":[{"title":"T","steps":[{"request_id":"r_ghost"},{"request_id":"r_vendor_get"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        assert!(set.servers.is_empty());
        assert!(set.login.is_none());
        assert_eq!(set.flows[0].steps.len(), 1);
        assert_eq!(set.flows[0].steps[0].request_id, "r_vendor_get");
    }

    #[test]
    fn parse_errors_when_no_flow_left() {
        let reply = r#"{"flows":[{"title":"T","steps":[{"request_id":"r_ghost"}]}]}"#;
        let err = parse_plan_reply(reply, &[catalog()], "p").unwrap_err();
        assert!(err.contains("did not match any flow"), "{err}");
    }

    #[test]
    fn parse_accepts_fenced_reply() {
        let reply = format!("Here is the plan:\n```json\n{FULL}\n```\nDone.");
        assert!(parse_plan_reply(&reply, &[catalog()], "p").is_ok());
    }

    #[test]
    fn parse_rejects_prose_only() {
        assert!(parse_plan_reply("I could not find anything.", &[catalog()], "p").is_err());
    }

    #[test]
    fn parse_rejects_non_http_base_url() {
        for bad in [
            "file:///etc",
            "localhost:8080",
            "http://u:p@host",
            "http://h/?token=abc",
            "http://h/#frag",
        ] {
            let reply = format!(
                r#"{{"servers":[{{"folder_id":"f1","base_url":"{bad}"}}],
                "flows":[{{"title":"T","steps":[{{"request_id":"r_login"}}]}}]}}"#
            );
            let set = parse_plan_reply(&reply, &[catalog()], "p").unwrap();
            assert!(set.servers.is_empty(), "{bad}");
        }
        let reply = r#"{"servers":[{"folder_id":"f1","base_url":"https://x.io:9000/"}],
            "flows":[{"title":"T","steps":[{"request_id":"r_login"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        assert_eq!(set.servers[0].base_url, "https://x.io:9000");
    }

    #[test]
    fn parse_ignores_secrets() {
        let reply = r#"{"login":{"request_id":"r_login","user_hint":"admin","password":"secret123","token":"tok999","evidence":"DB_PASSWORD=hunter2"},
          "servers":[{"folder_id":"f1","base_url":"http://a.b","evidence":"DB_PASSWORD=hunter2"}],
          "flows":[{"title":"T","steps":[{"request_id":"r_login"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        let dbg = format!("{set:?}");
        for s in ["secret123", "hunter2", "tok999"] {
            assert!(!dbg.contains(s), "{s}");
        }
        assert_eq!(set.login.unwrap().user_hint, "admin");
    }

    #[test]
    fn parse_redacts_secrets_in_free_text() {
        let reply = r#"{"summary":"DB_PASSWORD=hunter2 here","notes":["Admin password is admin123"],
          "flows":[{"title":"T password: admin123","why":"uses DB_PASSWORD=hunter2",
            "steps":[{"request_id":"r_login","purpose":"send password: admin123"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        let dbg = format!("{set:?}");
        for s in ["hunter2", "admin123"] {
            assert!(!dbg.contains(s), "{s}: {dbg}");
        }
    }

    #[test]
    fn parse_caps_counts_and_lengths() {
        let long = "x".repeat(500);
        let flows: Vec<String> = (0..12)
            .map(|i| {
                let steps: Vec<String> = (0..20)
                    .map(|_| r#"{"request_id":"r_login"}"#.to_string())
                    .collect();
                format!(r#"{{"title":"{long}{i}","steps":[{}]}}"#, steps.join(","))
            })
            .collect();
        let reply = format!(r#"{{"flows":[{}]}}"#, flows.join(","));
        let set = parse_plan_reply(&reply, &[catalog()], "p").unwrap();
        assert_eq!(set.flows.len(), MAX_FLOWS);
        assert_eq!(set.flows[0].title.chars().count(), 120);

        // 20 step berbeda dibatasi 12.
        let mut cat = catalog();
        cat.requests = (0..20)
            .map(|i| req(&format!("r{i}"), HttpMethod::GET, "/x"))
            .collect();
        let steps: Vec<String> = (0..20)
            .map(|i| format!(r#"{{"request_id":"r{i}"}}"#))
            .collect();
        let reply = format!(
            r#"{{"flows":[{{"title":"T","steps":[{}]}}]}}"#,
            steps.join(",")
        );
        let set = parse_plan_reply(&reply, &[cat], "p").unwrap();
        assert_eq!(set.flows[0].steps.len(), MAX_STEPS_PER_FLOW);
    }

    #[test]
    fn parse_dedups_steps_in_flow() {
        let reply = r#"{"flows":[{"title":"T","steps":[{"request_id":"r_login"},{"request_id":"r_vendor_get"},{"request_id":"r_login"}]}]}"#;
        let set = parse_plan_reply(reply, &[catalog()], "p").unwrap();
        let ids: Vec<&str> = set.flows[0]
            .steps
            .iter()
            .map(|s| s.request_id.as_str())
            .collect();
        assert_eq!(ids, ["r_login", "r_vendor_get"]);
    }

    #[test]
    fn prompt_lists_catalog_and_rules() {
        let (sys, user) = build_plan_prompts(&[catalog()], PromptMode::ReadRepo, "");
        assert!(user.contains("id=r_vendor_create"));
        assert!(sys.contains("Never include passwords"));
        assert!(!sys.contains("one group per flow"));
    }
}
