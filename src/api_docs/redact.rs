//! Lapisan redaksi tunggal untuk dokumen API.
//!
//! Semua nilai dari collection yang bisa memuat rahasia (auth, header, body,
//! URL, path file) lewat modul ini sebelum masuk ke [`super::ApiDoc`]. Renderer
//! tidak pernah membaca `SavedRequest` langsung, jadi tidak ada jalur lain
//! untuk token, password, cookie atau variabel rahasia.

use std::sync::LazyLock;

use regex::Regex;

use crate::http_collection::{HttpWorkspace, ParentAuth, SavedRequest};
use crate::models::structs::HttpAuthType;
use crate::repo_setup::env_files::{is_secret, is_secret_key};

pub const REDACTED: &str = "<redacted>";

/// Nama header/kunci yang nilainya tidak boleh tampil.
pub(crate) fn is_secret_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
    ) {
        return true;
    }
    // `-` dinormalkan ke `_` supaya `X-Api-Key` cocok dengan pola `API_KEY`.
    let norm = lower.replace('-', "_");
    // Nama pendek yang lazim membawa kunci, tanda tangan atau sesi tetapi
    // tidak tertangkap pola `is_secret_key`.
    if matches!(
        norm.as_str(),
        "key"
            | "sig"
            | "signature"
            | "x_amz_signature"
            | "x_amz_security_token"
            | "x_goog_signature"
            | "jwt"
            | "sid"
            | "session"
            | "session_id"
            | "sessionid"
    ) {
        return true;
    }
    is_secret_key(&norm)
}

static JWT_VALUE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^eyJ[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]*$").ok());

/// Nilai yang tampak rahasia apa pun namanya: JWT (tiga segmen base64url
/// diawali `eyJ`) atau `Bearer <token>` (juga dalam bentuk ter-encode URL).
pub(crate) fn looks_like_secret_value(value: &str) -> bool {
    let v = value.trim().trim_matches('"');
    let lower = v.to_ascii_lowercase();
    if lower.starts_with("bearer ")
        || lower.starts_with("bearer%20")
        || lower.starts_with("bearer+")
    {
        return true;
    }
    JWT_VALUE.as_ref().is_some_and(|re| re.is_match(v))
}

/// Nilai berupa template `{{var}}` saja bukan rahasia; tetap ditampilkan.
fn is_template(value: &str) -> bool {
    let v = value.trim();
    v.starts_with("{{") && v.ends_with("}}") && v.matches("{{").count() == 1
}

/// Label jenis auth tanpa nilai apa pun.
fn type_label(
    auth_type: &HttpAuthType,
    api_key_name: &str,
    api_key_in_header: bool,
    extra: &crate::http_auth::HttpAuthExtra,
) -> String {
    match auth_type {
        HttpAuthType::NoAuth => "None".to_string(),
        HttpAuthType::BearerToken => "Bearer token".to_string(),
        HttpAuthType::BasicAuth => "Basic".to_string(),
        HttpAuthType::ApiKey => {
            let name = api_key_name.trim();
            let name = if name.is_empty() { "api_key" } else { name };
            if api_key_in_header {
                format!("API key in header `{name}`")
            } else {
                format!("API key in query parameter `{name}`")
            }
        }
        HttpAuthType::InternalToken => {
            let header = extra.internal_header.trim();
            let header = if header.is_empty() {
                "X-Internal-Token"
            } else {
                header
            };
            format!("Token in header `{header}`")
        }
        HttpAuthType::AwsSignature => "AWS Signature".to_string(),
        HttpAuthType::DigestAuth => "Digest".to_string(),
        HttpAuthType::JwtBearer => "JWT bearer".to_string(),
        HttpAuthType::OAuth1 => "OAuth 1.0".to_string(),
        HttpAuthType::OAuth2 => "OAuth 2.0".to_string(),
        HttpAuthType::NtlmAuth => "NTLM".to_string(),
        HttpAuthType::InheritParent => "Inherited".to_string(),
    }
}

fn parent_label(pa: &ParentAuth) -> String {
    type_label(
        &pa.auth_type,
        &pa.api_key_name,
        pa.api_key_in_header,
        &pa.auth,
    )
}

/// Deskripsi auth request: jenisnya saja, atau sumber pewarisannya.
pub fn auth_label(req: &SavedRequest, workspaces: &[HttpWorkspace]) -> String {
    if req.auth_type != HttpAuthType::InheritParent {
        return type_label(
            &req.auth_type,
            &req.api_key_name,
            req.api_key_in_header,
            &req.auth,
        );
    }
    let ws = workspaces
        .iter()
        .find(|w| w.id == req.workspace_id)
        .or_else(|| workspaces.first());
    let Some(ws) = ws else {
        return "Inherited (not set)".to_string();
    };
    match crate::http_collection::resolve_parent_auth_source(ws, req.folder_id.as_deref()) {
        Some((name, pa)) => {
            let from_collection = ws.auth.as_ref().is_some_and(|a| std::ptr::eq(a, pa));
            let what = if from_collection {
                "collection"
            } else {
                "folder"
            };
            format!("Inherited from {what} '{name}': {}", parent_label(pa))
        }
        None => "Inherited (not set)".to_string(),
    }
}

/// Nilai header atau parameter: rahasia menjadi [`REDACTED`].
pub fn header_value(name: &str, value: &str) -> String {
    if is_template(value) && !name.eq_ignore_ascii_case("cookie") {
        return value.to_string();
    }
    let lower = value.trim().to_ascii_lowercase();
    if is_secret_name(name)
        || is_secret(&name.replace('-', "_"), value)
        || looks_like_secret_value(value)
        || lower.starts_with("bearer ")
        || lower.starts_with("basic ")
    {
        return REDACTED.to_string();
    }
    redact_userinfo(value)
}

fn redact_json(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, child) in map.iter_mut() {
                let keep = child.as_str().is_some_and(is_template) || child.is_null();
                if is_secret_name(k) && !keep {
                    *child = serde_json::Value::String(REDACTED.to_string());
                } else {
                    redact_json(child);
                }
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(redact_json),
        serde_json::Value::String(s) if looks_like_secret_value(s) => {
            *s = REDACTED.to_string();
        }
        serde_json::Value::String(s) => {
            let cleaned = redact_userinfo(s);
            if cleaned != *s {
                *s = cleaned;
            }
        }
        _ => {}
    }
}

static KEY_VALUE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"("?)([A-Za-z0-9_.\-]+)("?\s*[:=]\s*)("(?:[^"\\\n]|\\.)*"|[^&\s,;"<]+)"#).ok()
});

static XML_ELEMENT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"<([A-Za-z_][A-Za-z0-9_.:\-]*)>([^<]*)</([A-Za-z_][A-Za-z0-9_.:\-]*)>").ok()
});

/// Body request/contoh. JSON: nilai di bawah kunci rahasia diganti
/// (rekursif). Bukan JSON: pola `key=value`, `"key": "value"` dan
/// `<key>value</key>`.
pub fn body(text: &str) -> String {
    if text.trim().is_empty() {
        return text.to_string();
    }
    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(text)
        && (v.is_object() || v.is_array())
    {
        redact_json(&mut v);
        return serde_json::to_string_pretty(&v).unwrap_or_else(|_| REDACTED.to_string());
    }
    let Some(kv) = KEY_VALUE.as_ref() else {
        return REDACTED.to_string();
    };
    let out = kv.replace_all(text, |c: &regex::Captures| {
        let (q1, key, sep, value) = (&c[1], &c[2], &c[3], &c[4]);
        let bare = value.trim_matches('"');
        if (is_secret_name(key) || looks_like_secret_value(bare)) && !is_template(bare) {
            let quoted = value.starts_with('"');
            if quoted {
                format!("{q1}{key}{sep}\"{REDACTED}\"")
            } else {
                format!("{q1}{key}{sep}{REDACTED}")
            }
        } else {
            c[0].to_string()
        }
    });
    let out = match XML_ELEMENT.as_ref() {
        Some(xml) => xml
            .replace_all(&out, |c: &regex::Captures| {
                if c[1] == c[3] && is_secret_name(&c[1]) && !is_template(&c[2]) {
                    format!("<{0}>{REDACTED}</{0}>", &c[1])
                } else {
                    c[0].to_string()
                }
            })
            .into_owned(),
        None => out.into_owned(),
    };
    redact_userinfo(&out)
}

/// `scheme://user:pass@host` → `scheme://user:<redacted>@host`, untuk setiap
/// URL di dalam teks.
fn redact_userinfo(text: &str) -> String {
    if !text.contains("://") || !text.contains('@') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find("://") {
        out.push_str(&rest[..idx + 3]);
        let after = &rest[idx + 3..];
        let end = after
            .find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace() || c == '"')
            .unwrap_or(after.len());
        let authority = &after[..end];
        match authority.rsplit_once('@') {
            Some((userinfo, host)) => {
                match userinfo.split_once(':') {
                    Some((user, _)) => {
                        out.push_str(user);
                        out.push(':');
                        out.push_str(REDACTED);
                    }
                    None => out.push_str(userinfo),
                }
                out.push('@');
                out.push_str(host);
            }
            None => out.push_str(authority),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// URL request: substitusi variabel tidak rahasia (D2), userinfo dan nilai
/// query dengan kunci rahasia disamarkan.
pub fn url(raw: &str, vars: &[(String, String)]) -> String {
    let mut s = raw.trim().to_string();
    for (name, value) in vars {
        for pat in [format!("{{{{{name}}}}}"), format!("{{{{ {name} }}}}")] {
            if s.contains(&pat) {
                s = s.replace(&pat, value);
            }
        }
    }
    let s = redact_userinfo(&s);
    let Some((base, query)) = s.split_once('?') else {
        return s;
    };
    let (query, fragment) = match query.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (query, None),
    };
    let pairs: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, v))
                if (is_secret_name(k) || looks_like_secret_value(v)) && !is_template(v) =>
            {
                format!("{k}={REDACTED}")
            }
            _ => pair.to_string(),
        })
        .collect();
    let mut out = format!("{base}?{}", pairs.join("&"));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Nama file saja, tanpa folder lokal pengguna.
pub fn file_name_only(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::api_docs::model::tests::{inputs, req, sample_ws};
    use crate::api_docs::{DocVarValue, build};
    use crate::http_collection::SavedExample;
    use crate::models::structs::{HttpBodyType, HttpMethod};
    use crate::project::{EnvVar, ProjectEnv};

    pub(crate) const SECRETS: [&str; 6] = [
        "hunter2",
        "tok-9f8e7d6c",
        "key-abc123xyz",
        "sess-cookie-777",
        "env-secret-555",
        "basicpass-42",
    ];

    /// Workspace dan environment berisi semua jenis rahasia (Review Focus 1).
    pub(crate) fn secret_fixture() -> (HttpWorkspace, ProjectEnv) {
        let mut ws = sample_ws();
        let mut bearer = req(
            "me",
            HttpMethod::GET,
            "{{base_url}}/me?api_key=key-abc123xyz",
        );
        bearer.auth_type = HttpAuthType::BearerToken;
        bearer.bearer_token = "tok-9f8e7d6c".into();
        bearer.headers = vec![
            ("X-Api-Key".into(), "key-abc123xyz".into(), true),
            ("Cookie".into(), "sid=sess-cookie-777".into(), true),
            ("Accept".into(), "application/json".into(), true),
        ];
        let mut basic = req(
            "login",
            HttpMethod::POST,
            "https://admin:hunter2@api.shop.test/login",
        );
        basic.auth_type = HttpAuthType::BasicAuth;
        basic.basic_user = "admin".into();
        basic.basic_pass = "basicpass-42".into();
        basic.body_type = HttpBodyType::Json;
        basic.body_text = r#"{"user":"a","password":"hunter2"}"#.into();
        basic.examples = vec![SavedExample {
            id: "e".into(),
            name: "OK".into(),
            status: 200,
            headers: vec![("Set-Cookie".into(), "sid=sess-cookie-777".into())],
            body: r#"{"token":"tok-9f8e7d6c","ok":true}"#.into(),
            ..Default::default()
        }];
        let mut form = req("form", HttpMethod::POST, "{{base_url}}/form");
        form.body_type = HttpBodyType::UrlEncoded;
        form.form_data = vec![
            ("password".into(), "hunter2".into(), true),
            ("name".into(), "bob".into(), true),
        ];
        ws.requests.extend([bearer, basic, form]);
        let env = ProjectEnv {
            name: "Production".into(),
            variables: vec![
                EnvVar {
                    key: "base_url".into(),
                    value: "https://api.shop.test".into(),
                    ..Default::default()
                },
                EnvVar {
                    key: "signing".into(),
                    value: "env-secret-555".into(),
                    secret: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        (ws, env)
    }

    #[test]
    fn no_secret_reaches_any_format() {
        let (mut ws, env) = secret_fixture();
        ws.requests[0].url = "{{base_url}}/health?sig={{signing}}".into();
        let doc = build(&inputs(Some(&ws), None, Some(&env)));
        let json = serde_json::to_string(&doc).unwrap_or_default();
        assert!(json.contains("Bearer token"), "{json}");
        for s in SECRETS {
            assert!(!json.contains(s), "{s} leaked: {json}");
        }
        let signing = doc.variables.iter().find(|v| v.name == "signing");
        assert_eq!(signing.map(|v| &v.value), Some(&DocVarValue::Secret));
    }

    #[test]
    fn json_body_keys_redacted_recursively() {
        let out = body(r#"{"user":{"password":"x","name":"a"},"list":[{"token":"t"}]}"#);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        assert_eq!(v["user"]["password"], REDACTED);
        assert_eq!(v["user"]["name"], "a");
        assert_eq!(v["list"][0]["token"], REDACTED);
        // Template variabel bukan rahasia.
        let out = body(r#"{"password":"{{login_password}}"}"#);
        assert!(out.contains("{{login_password}}"));
        // Bukan JSON valid (template tanpa kutip): pola teks.
        let out = body("{\"id\": {{id}}, \"secret\": \"s3cr3t\"}");
        assert!(!out.contains("s3cr3t"), "{out}");
        let out = body("user=a&password=s3cr3t&x=1");
        assert_eq!(out, "user=a&password=<redacted>&x=1");
        let out = body("<login><password>s3cr3t</password><name>a</name></login>");
        assert!(
            !out.contains("s3cr3t") && out.contains("<name>a</name>"),
            "{out}"
        );
    }

    #[test]
    fn url_userinfo_redacted() {
        assert_eq!(
            url("https://admin:hunter2@api.test/x", &[]),
            "https://admin:<redacted>@api.test/x"
        );
        assert_eq!(url("https://bob@api.test/x", &[]), "https://bob@api.test/x");
        let vars = vec![("base_url".to_string(), "https://api.test".to_string())];
        assert_eq!(
            url("{{base_url}}/x?token=abc&page=2#top", &vars),
            "https://api.test/x?token=<redacted>&page=2#top"
        );
        assert_eq!(url("{{ base_url }}/y", &vars), "https://api.test/y");
        assert_eq!(url("{{other}}/y", &vars), "{{other}}/y");
    }

    #[test]
    fn short_secret_names_and_token_values_redacted() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl";
        let u = url(
            &format!(
                "https://s3.test/f?key=K1&sig=S2&signature=S3&X-Amz-Signature=S4\
                 &jwt=J5&sid=I6&session=E7&page=2&q={jwt}&ref=Bearer%20B8"
            ),
            &[],
        );
        for leaked in ["K1", "S2", "S3", "S4", "J5", "I6", "E7", "B8", jwt] {
            assert!(!u.contains(leaked), "{leaked} leaked: {u}");
        }
        assert!(u.contains("page=2"), "{u}");
        assert!(u.contains("key=<redacted>"), "{u}");
        // Template tetap tampil.
        assert!(url("https://h/x?sig={{sig}}", &[]).contains("sig={{sig}}"));
        let out = body(&format!(
            r#"{{"key":"K1","sid":"I6","session":"E7","jwt":"J5","note":"{jwt}","h":"Bearer B8","name":"a"}}"#
        ));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        for k in ["key", "sid", "session", "jwt", "note", "h"] {
            assert_eq!(v[k], REDACTED, "{k}: {out}");
        }
        assert_eq!(v["name"], "a");
        let out = body(&format!("sig=S2&id=7&t={jwt}"));
        assert_eq!(out, "sig=<redacted>&id=7&t=<redacted>");
        assert_eq!(header_value("X-Session", jwt), REDACTED);
        assert_eq!(header_value("Session", "abc"), REDACTED);
        assert!(!looks_like_secret_value("eyJ-not-a-jwt"));
        assert!(!looks_like_secret_value("plain text"));
    }

    #[test]
    fn auth_label_names_inherited_source() {
        let mut ws = sample_ws();
        ws.folders[0].auth = Some(ParentAuth {
            auth_type: HttpAuthType::ApiKey,
            api_key_name: "X-Api-Key".into(),
            api_key_value: "key-abc123xyz".into(),
            api_key_in_header: true,
            ..Default::default()
        });
        ws.auth = Some(ParentAuth {
            auth_type: HttpAuthType::BearerToken,
            bearer_token: "tok".into(),
            ..Default::default()
        });
        let mut r = req("x", HttpMethod::GET, "/x");
        r.auth_type = HttpAuthType::InheritParent;
        r.folder_id = Some("f-refunds".into());
        let label = auth_label(&r, std::slice::from_ref(&ws));
        assert_eq!(
            label,
            "Inherited from folder 'Orders': API key in header `X-Api-Key`"
        );
        r.folder_id = None;
        assert_eq!(
            auth_label(&r, std::slice::from_ref(&ws)),
            "Inherited from collection 'Shop': Bearer token"
        );
        ws.auth = None;
        assert_eq!(
            auth_label(&r, std::slice::from_ref(&ws)),
            "Inherited (not set)"
        );
    }

    #[test]
    fn headers_and_files() {
        assert_eq!(header_value("Authorization", "Bearer abc"), REDACTED);
        assert_eq!(header_value("X-Trace", "Bearer abc"), REDACTED);
        assert_eq!(header_value("X-Auth-Token", "{{token}}"), "{{token}}");
        assert_eq!(header_value("Accept", "text/html"), "text/html");
        assert_eq!(
            file_name_only(std::path::Path::new("/Users/me/secret/a.png")),
            "a.png"
        );
    }
}
