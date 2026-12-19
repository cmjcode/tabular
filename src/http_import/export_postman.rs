//! Ekspor collection sebagai Postman Collection v2.1.
//!
//! Tanpa "Include credentials", setiap nilai rahasia (token, password, nilai
//! API key, secret OAuth/AWS/JWT, header/param/baris form/variabel bernama
//! rahasia, `user:pass@` di URL) dikosongkan lewat `strip_secrets`. Teks body
//! mentah tidak diperiksa. Kunci yang dipakai sama
//! dengan yang dibaca importer Postman (`http_collection::parse_postman_*`).

use serde_json::{Value, json};

use crate::http_auth::{HttpAuthExtra, OAuth1Method, OAuth2Grant};
use crate::http_collection::{HttpFolder, HttpWorkspace, ParentAuth, SavedRequest};
use crate::models::structs::{HttpAuthType, HttpBodyType};

const SCHEMA: &str = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";

/// Pilihan ekspor.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExportOptions {
    /// Sertakan token, password, dan kunci. Bawaan: tidak.
    pub include_credentials: bool,
}

/// Collection → JSON Postman v2.1.
pub fn to_postman_v21(ws: &HttpWorkspace, opts: ExportOptions) -> Value {
    // Tanpa kredensial: kosongkan rahasia di seluruh collection (header,
    // param, URL, baris form, environment), bukan hanya blok auth.
    let stripped;
    let ws = if opts.include_credentials {
        ws
    } else {
        let mut copy = ws.clone();
        super::strip_secrets(&mut copy);
        stripped = copy;
        &stripped
    };
    let mut items: Vec<Value> = ws.folders.iter().map(|f| folder_item(f, opts, 0)).collect();
    items.extend(ws.requests.iter().map(|r| request_item(r, opts)));
    let mut out = json!({
        "info": {"_postman_id": ws.id, "name": ws.name, "schema": SCHEMA},
        "item": items,
    });
    if let Some(a) = ws.auth.as_ref().and_then(|a| auth_json(a, opts)) {
        out["auth"] = a;
    }
    let vars: Vec<Value> = ws
        .environments
        .first()
        .map(|e| {
            e.variables
                .iter()
                .map(|(k, v)| {
                    let v = if opts.include_credentials
                        || v.contains("{{")
                        || !crate::http_tests::is_sensitive_var(k)
                    {
                        v.clone()
                    } else {
                        String::new()
                    };
                    json!({"key": k, "value": v})
                })
                .collect()
        })
        .unwrap_or_default();
    if !vars.is_empty() {
        out["variable"] = Value::Array(vars);
    }
    out
}

fn folder_item(f: &HttpFolder, opts: ExportOptions, depth: usize) -> Value {
    let mut items: Vec<Value> = if depth < 32 {
        f.children
            .iter()
            .map(|c| folder_item(c, opts, depth + 1))
            .collect()
    } else {
        Vec::new()
    };
    items.extend(f.requests.iter().map(|r| request_item(r, opts)));
    let mut out = json!({"name": f.name, "item": items});
    if let Some(a) = f.auth.as_ref().and_then(|a| auth_json(a, opts)) {
        out["auth"] = a;
    }
    out
}

/// Baris tak kosong sebagai `[{key, value, disabled}]`.
fn kv_rows(rows: &[(String, String, bool)]) -> Vec<Value> {
    rows.iter()
        .filter(|(k, v, _)| !k.is_empty() || !v.is_empty())
        .map(|(k, v, on)| json!({"key": k, "value": v, "disabled": !on}))
        .collect()
}

fn request_item(r: &SavedRequest, opts: ExportOptions) -> Value {
    let query = kv_rows(&r.params);
    let enabled: Vec<String> = r
        .params
        .iter()
        .filter(|(k, _, on)| *on && !k.is_empty())
        .map(|(k, v, _)| format!("{k}={v}"))
        .collect();
    let mut raw = r.url.clone();
    if !enabled.is_empty() {
        raw.push(if raw.contains('?') { '&' } else { '?' });
        raw.push_str(&enabled.join("&"));
    }
    let mut request = json!({
        "method": r.method.label(),
        "header": kv_rows(&r.headers),
        "url": {"raw": raw, "query": query},
    });
    if !r.description.is_empty() {
        request["description"] = json!(r.description);
    }
    if let Some(b) = body_json(r) {
        request["body"] = b;
    }
    let own = ParentAuth {
        auth_type: r.auth_type.clone(),
        bearer_token: r.bearer_token.clone(),
        basic_user: r.basic_user.clone(),
        basic_pass: r.basic_pass.clone(),
        api_key_name: r.api_key_name.clone(),
        api_key_value: r.api_key_value.clone(),
        api_key_in_header: r.api_key_in_header,
        auth: r.auth.clone(),
    };
    if let Some(a) = auth_json(&own, opts) {
        request["auth"] = a;
    }
    json!({"name": r.name, "request": request})
}

fn body_json(r: &SavedRequest) -> Option<Value> {
    let raw = |lang: &str| json!({"mode": "raw", "raw": r.body_text, "options": {"raw": {"language": lang}}});
    Some(match r.body_type {
        HttpBodyType::NoBody => return None,
        HttpBodyType::Json => raw("json"),
        HttpBodyType::Xml => raw("xml"),
        HttpBodyType::OtherText => raw("text"),
        HttpBodyType::UrlEncoded => {
            json!({"mode": "urlencoded", "urlencoded": kv_rows(&r.form_data)})
        }
        HttpBodyType::MultiPart => {
            let mut rows: Vec<Value> = r
                .form_data
                .iter()
                .filter(|(k, v, _)| !k.is_empty() || !v.is_empty())
                .map(|(k, v, on)| json!({"key": k, "value": v, "type": "text", "disabled": !on}))
                .collect();
            rows.extend(r.form_files.iter().map(|(k, path, on)| {
                json!({"key": k, "type": "file", "src": path.to_string_lossy(), "disabled": !on})
            }));
            json!({"mode": "formdata", "formdata": rows})
        }
        HttpBodyType::BinaryFile => json!({
            "mode": "file",
            "file": {"src": r.body_file.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()}
        }),
        HttpBodyType::GraphQL => {
            // Body GraphQL Tabular: teks query; variabel (bila ada) di JSON `{query, variables}`.
            let (query, variables) = match serde_json::from_str::<Value>(&r.body_text) {
                Ok(v) if v.get("query").is_some() => (
                    v["query"].as_str().unwrap_or("").to_string(),
                    v.get("variables")
                        .map(|x| x.to_string())
                        .unwrap_or_default(),
                ),
                _ => (r.body_text.clone(), String::new()),
            };
            json!({"mode": "graphql", "graphql": {"query": query, "variables": variables}})
        }
    })
}

/// Pasangan Postman `{key, value, type: "string"}`.
fn pairs(list: &[(&str, Value)]) -> Value {
    Value::Array(
        list.iter()
            .map(|(k, v)| json!({"key": k, "value": v, "type": "string"}))
            .collect(),
    )
}

/// Auth → JSON Postman. `InheritParent` → tanpa kunci `auth`.
fn auth_json(a: &ParentAuth, opts: ExportOptions) -> Option<Value> {
    // Rujukan `{{var}}` bukan rahasia; tetap ditulis.
    let secret = |s: &str| {
        if opts.include_credentials || s.contains("{{") {
            json!(s)
        } else {
            json!("")
        }
    };
    let x: &HttpAuthExtra = &a.auth;
    let (kind, list): (&str, Vec<(&str, Value)>) = match a.auth_type {
        HttpAuthType::InheritParent => return None,
        HttpAuthType::NoAuth => return Some(json!({"type": "noauth"})),
        HttpAuthType::BearerToken => ("bearer", vec![("token", secret(&a.bearer_token))]),
        HttpAuthType::BasicAuth => (
            "basic",
            vec![
                ("username", json!(a.basic_user)),
                ("password", secret(&a.basic_pass)),
            ],
        ),
        HttpAuthType::ApiKey => (
            "apikey",
            vec![
                ("key", json!(a.api_key_name)),
                ("value", secret(&a.api_key_value)),
                (
                    "in",
                    json!(if a.api_key_in_header {
                        "header"
                    } else {
                        "query"
                    }),
                ),
            ],
        ),
        HttpAuthType::DigestAuth => (
            "digest",
            vec![
                ("username", json!(a.basic_user)),
                ("password", secret(&a.basic_pass)),
            ],
        ),
        HttpAuthType::NtlmAuth => (
            "ntlm",
            vec![
                ("username", json!(a.basic_user)),
                ("password", secret(&a.basic_pass)),
                ("domain", json!(x.ntlm_domain)),
                ("workstation", json!(x.ntlm_workstation)),
            ],
        ),
        HttpAuthType::JwtBearer => (
            "jwt",
            vec![
                ("algorithm", json!(x.jwt_algorithm.label())),
                (
                    if x.jwt_algorithm.is_asymmetric() {
                        "privateKey"
                    } else {
                        "secret"
                    },
                    secret(&x.jwt_secret),
                ),
                ("isSecretBase64Encoded", json!(x.jwt_secret_base64)),
                ("payload", json!(x.jwt_payload)),
                ("headerPrefix", json!(x.jwt_prefix)),
            ],
        ),
        HttpAuthType::OAuth1 => (
            "oauth1",
            vec![
                ("consumerKey", json!(x.oauth1_consumer_key)),
                ("consumerSecret", secret(&x.oauth1_consumer_secret)),
                ("token", json!(x.oauth1_token)),
                ("tokenSecret", secret(&x.oauth1_token_secret)),
                ("realm", json!(x.oauth1_realm)),
                (
                    "signatureMethod",
                    json!(match x.oauth1_method {
                        OAuth1Method::HmacSha256 => "HMAC-SHA256",
                        OAuth1Method::Plaintext => "PLAINTEXT",
                        _ => "HMAC-SHA1",
                    }),
                ),
            ],
        ),
        HttpAuthType::OAuth2 => (
            "oauth2",
            vec![
                ("accessToken", secret(&x.oauth2_access_token)),
                ("headerPrefix", json!(x.oauth2_prefix)),
                ("accessTokenUrl", json!(x.oauth2_token_url)),
                ("clientId", json!(x.oauth2_client_id)),
                ("clientSecret", secret(&x.oauth2_client_secret)),
                ("scope", json!(x.oauth2_scope)),
                ("username", json!(x.oauth2_username)),
                ("password", secret(&x.oauth2_password)),
                (
                    "client_authentication",
                    json!(if x.oauth2_client_auth_in_body {
                        "body"
                    } else {
                        "header"
                    }),
                ),
                (
                    "grant_type",
                    json!(match x.oauth2_grant {
                        OAuth2Grant::ClientCredentials => "client_credentials",
                        OAuth2Grant::Password => "password_credentials",
                        OAuth2Grant::AuthorizationCode if !x.oauth2_disable_pkce => {
                            "authorization_code_with_pkce"
                        }
                        _ => "authorization_code",
                    }),
                ),
                ("authUrl", json!(x.oauth2_auth_url)),
                ("redirect_uri", json!(x.oauth2_callback_url)),
                ("refreshToken", secret(&x.oauth2_refresh_token)),
            ],
        ),
        HttpAuthType::AwsSignature => (
            "awsv4",
            vec![
                ("accessKey", json!(x.aws_access_key)),
                ("secretKey", secret(&x.aws_secret_key)),
                ("sessionToken", secret(&x.aws_session_token)),
                ("region", json!(x.aws_region)),
                ("service", json!(x.aws_service)),
            ],
        ),
        HttpAuthType::InternalToken => {
            // Postman tidak punya jenis ini: kirim sebagai header API key.
            (
                "apikey",
                vec![
                    (
                        "key",
                        json!(if x.internal_header.is_empty() {
                            crate::http_auth::DEFAULT_INTERNAL_HEADER
                        } else {
                            x.internal_header.as_str()
                        }),
                    ),
                    ("value", secret(&x.internal_token)),
                    ("in", json!("header")),
                ],
            )
        }
    };
    let mut out = json!({"type": kind});
    out[kind] = pairs(&list);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::import_postman_json;
    use crate::models::structs::HttpMethod;
    use std::path::PathBuf;

    fn rows(r: &[(String, String, bool)]) -> Vec<(String, String, bool)> {
        r.iter()
            .filter(|(k, v, _)| !k.is_empty() || !v.is_empty())
            .cloned()
            .collect()
    }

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
        let mut list = req("List", HttpMethod::GET, "https://api.test/users");
        list.params = vec![
            ("page".into(), "2".into(), true),
            ("off".into(), "x".into(), false),
        ];
        list.headers = vec![("Accept".into(), "application/json".into(), true)];
        let mut create = req("Create", HttpMethod::POST, "https://api.test/users");
        create.body_type = HttpBodyType::Json;
        create.body_text = r#"{"a":1}"#.into();
        create.auth_type = HttpAuthType::BasicAuth;
        create.basic_user = "admin".into();
        let mut form = req("Form", HttpMethod::POST, "https://api.test/login");
        form.body_type = HttpBodyType::UrlEncoded;
        form.form_data = vec![("user".into(), "u".into(), true)];
        let mut upload = req("Upload", HttpMethod::PUT, "{{base}}/files");
        upload.body_type = HttpBodyType::MultiPart;
        upload.form_data = vec![("note".into(), "n".into(), true)];
        upload.form_files = vec![("file".into(), PathBuf::from("/tmp/a.png"), true)];
        let mut ping = req("Ping", HttpMethod::GET, "https://api.test/ping");
        ping.auth_type = HttpAuthType::NoAuth;
        HttpWorkspace {
            id: "ws1".into(),
            name: "Round".into(),
            requests: vec![ping],
            folders: vec![HttpFolder {
                id: "f1".into(),
                name: "users".into(),
                requests: vec![list, create],
                children: vec![HttpFolder {
                    id: "f2".into(),
                    name: "forms".into(),
                    requests: vec![form, upload],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            auth: Some(ParentAuth {
                auth_type: HttpAuthType::BearerToken,
                bearer_token: "{{token}}".into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn postman_roundtrip_keeps_structure() {
        let ws = sample();
        let json = to_postman_v21(&ws, ExportOptions::default());
        assert_eq!(json["info"]["schema"], SCHEMA);
        assert_eq!(json["info"]["_postman_id"], "ws1");
        let back = import_postman_json(&json.to_string()).expect("import");
        let w = &back.workspaces[0];
        assert_eq!(w.name, "Round");
        assert_eq!(back.total_requests, 5);
        assert_eq!(
            w.auth.as_ref().map(|a| a.auth_type.clone()),
            Some(HttpAuthType::BearerToken)
        );
        // Rujukan variabel bukan rahasia: tetap ada.
        assert_eq!(w.auth.as_ref().unwrap().bearer_token, "{{token}}");
        assert_eq!(w.folders[0].name, "users");
        assert_eq!(w.folders[0].children[0].name, "forms");

        let pairs = [
            (&ws.requests[0], &w.requests[0]),
            (&ws.folders[0].requests[0], &w.folders[0].requests[0]),
            (&ws.folders[0].requests[1], &w.folders[0].requests[1]),
            (
                &ws.folders[0].children[0].requests[0],
                &w.folders[0].children[0].requests[0],
            ),
            (
                &ws.folders[0].children[0].requests[1],
                &w.folders[0].children[0].requests[1],
            ),
        ];
        for (a, b) in pairs {
            assert_eq!(a.name, b.name);
            assert_eq!(a.method, b.method, "{}", a.name);
            assert_eq!(a.url, b.url, "{}", a.name);
            assert_eq!(rows(&a.params), rows(&b.params), "{}", a.name);
            assert_eq!(rows(&a.headers), rows(&b.headers), "{}", a.name);
            assert_eq!(a.body_type, b.body_type, "{}", a.name);
            assert_eq!(a.auth_type, b.auth_type, "{}", a.name);
        }
        let create = &w.folders[0].requests[1];
        assert_eq!(create.body_text, r#"{"a":1}"#);
        assert_eq!(create.basic_user, "admin");
        let upload = &w.folders[0].children[0].requests[1];
        assert_eq!(
            rows(&upload.form_data),
            vec![("note".into(), "n".into(), true)]
        );
        assert_eq!(
            upload.form_files,
            vec![("file".to_string(), PathBuf::from("/tmp/a.png"), true)]
        );
        let form = &w.folders[0].children[0].requests[0];
        assert_eq!(
            rows(&form.form_data),
            vec![("user".into(), "u".into(), true)]
        );
    }

    #[test]
    fn export_strips_every_secret_field() {
        let mut ws = sample();
        let fill = |r: &mut SavedRequest, t: HttpAuthType| {
            r.auth_type = t;
            r.bearer_token = "S3CR3T-bearer_token".into();
            r.basic_pass = "S3CR3T-basic_pass".into();
            r.api_key_value = "S3CR3T-api_key_value".into();
            for (name, v) in r.auth.secret_fields_mut() {
                *v = format!("S3CR3T-{name}");
            }
        };
        // Tiap jenis auth sekali, agar setiap field rahasia benar-benar ditulis.
        let kinds = [
            HttpAuthType::BearerToken,
            HttpAuthType::BasicAuth,
            HttpAuthType::ApiKey,
            HttpAuthType::DigestAuth,
            HttpAuthType::NtlmAuth,
            HttpAuthType::JwtBearer,
            HttpAuthType::OAuth1,
            HttpAuthType::OAuth2,
            HttpAuthType::AwsSignature,
            HttpAuthType::InternalToken,
        ];
        ws.requests = kinds
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let mut r = req(&format!("r{i}"), HttpMethod::GET, "https://h.test/");
                fill(&mut r, k.clone());
                r
            })
            .collect();
        ws.auth = Some(ParentAuth {
            auth_type: HttpAuthType::BearerToken,
            bearer_token: "S3CR3T-parent".into(),
            ..Default::default()
        });
        ws.environments = vec![crate::http_collection::YaakEnvironment {
            id: "e".into(),
            name: "Vars".into(),
            variables: vec![
                ("api_token".into(), "S3CR3T-env".into()),
                ("host".into(), "h.test".into()),
            ],
        }];

        // Rahasia di luar blok auth: header, param query (juga di URL), baris form.
        let mut leaky = req(
            "leaky",
            HttpMethod::POST,
            "https://u:S3CR3T-userinfo@h.test/x?api_key=S3CR3T-urlquery&page=1",
        );
        leaky.headers = vec![("Authorization".into(), "Bearer S3CR3T-header".into(), true)];
        leaky.params = vec![("api_key".into(), "S3CR3T-param".into(), true)];
        leaky.body_type = HttpBodyType::UrlEncoded;
        leaky.form_data = vec![
            ("username".into(), "alice".into(), true),
            ("password".into(), "S3CR3T-form".into(), true),
        ];
        leaky.auth.oauth1_token = "S3CR3T-oauth1_token".into();
        leaky.auth_type = HttpAuthType::OAuth1;
        ws.requests.push(leaky);

        let hidden_json = to_postman_v21(&ws, ExportOptions::default());
        let hidden = hidden_json.to_string();
        let raw = hidden_json["item"]
            .as_array()
            .and_then(|items| items.iter().find(|i| i["name"] == "leaky"))
            .and_then(|i| i["request"]["url"]["raw"].as_str())
            .unwrap_or_default()
            .to_string();
        assert!(raw.contains("api_key=") && !raw.contains("S3CR3T"), "{raw}");
        assert!(hidden.contains("alice") && hidden.contains("page=1"));
        assert!(!hidden.contains("S3CR3T"), "{hidden}");
        assert!(hidden.contains("h.test"));

        let shown = to_postman_v21(
            &ws,
            ExportOptions {
                include_credentials: true,
            },
        )
        .to_string();
        for name in [
            "bearer_token",
            "basic_pass",
            "api_key_value",
            "parent",
            "env",
            "header",
            "param",
            "urlquery",
            "userinfo",
            "form",
            "oauth1_token",
        ]
        .into_iter()
        .chain(crate::http_auth::HttpAuthExtra::SECRET_FIELD_NAMES)
        {
            assert!(shown.contains(&format!("S3CR3T-{name}")), "missing {name}");
        }
    }
}
