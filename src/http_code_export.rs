//! Generate ready-to-run source code (curl / Python / JavaScript / Node.js /
//! Go / PHP / Rust) that reproduces the request currently built in the HTTP
//! client panel, for the "Copy as Code" dialog. This is the mirror of
//! [`crate::curl_import`]: that module turns pasted text into an
//! `HttpClientState`, this one turns an `HttpClientState` into text.
//!
//! Rahasia (token, password, secret key) hanya ditulis apa adanya bila user
//! memilih [`SecretMode::Inline`]; selain itu diganti placeholder
//! `YOUR_...`. Kode selalu menyebut pilihan itu dalam komentar.

use crate::models::structs::{CodeLang, HttpAuthType, HttpBodyType, HttpClientState, RequestKind};

/// Cara menulis nilai rahasia di kode hasil ekspor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SecretMode {
    /// Rahasia diganti placeholder `YOUR_...` (bawaan).
    #[default]
    Placeholders,
    /// Rahasia ditulis apa adanya (user memintanya secara eksplisit).
    Inline,
}

/// Generate source code for `state` in the given target `lang`.
pub fn generate(lang: &CodeLang, state: &HttpClientState, secrets: SecretMode) -> String {
    let export = build_export(state, secrets);
    let code = match (state.kind, lang) {
        (RequestKind::WebSocket, CodeLang::Curl) => to_websocat(&export),
        (RequestKind::Sse, CodeLang::Curl) => to_curl_sse(&export),
        (RequestKind::WebSocket | RequestKind::Sse, _) => stream_pointer(lang, state.kind),
        (_, CodeLang::Curl) => to_curl(&export),
        (_, CodeLang::Python) => to_python(&export),
        (_, CodeLang::JavaScript) => to_javascript(&export),
        (_, CodeLang::NodeJs) => to_nodejs(&export),
        (_, CodeLang::Go) => to_go(&export),
        (_, CodeLang::Php) => to_php(&export),
        (_, CodeLang::Rust) => to_rust(&export),
    };
    with_notes(lang, &export, code)
}

/// Komentar di awal kode: rahasia, tanda tangan yang kedaluwarsa, galat auth.
fn with_notes(lang: &CodeLang, export: &ReqExport, code: String) -> String {
    let mut notes: Vec<String> = Vec::new();
    match export.secrets {
        _ if !export.had_secret => {}
        SecretMode::Placeholders => notes.push(
            "Secrets are replaced with placeholders (YOUR_...). Turn on \"Include secrets\" to put the real values in the code."
                .into(),
        ),
        SecretMode::Inline => {
            notes.push("This code contains secrets in plain text. Do not commit or share it.".into())
        }
    }
    notes.extend(export.notes.iter().cloned());
    if notes.is_empty() {
        return code;
    }
    let prefix = match lang {
        CodeLang::Curl | CodeLang::Python => "#",
        _ => "//",
    };
    let block: String = notes.iter().map(|n| format!("{prefix} {n}\n")).collect();
    match lang {
        // PHP: komentar sesudah tag pembuka.
        CodeLang::Php => match code.strip_prefix("<?php\n\n") {
            Some(rest) => format!("<?php\n\n{block}\n{rest}"),
            None => format!("{block}{code}"),
        },
        _ => format!("{block}\n{code}"),
    }
}

// ─── Intermediate representation ─────────────────────────────────────────────
//
// Every language renderer consumes this instead of `HttpClientState`
// directly, so the "what does this request actually send" logic (enabled
// rows only, auth → headers/query/basic-auth split, body → content-type)
// lives in one place and matches what `execute_request` in `http_client.rs`
// really does over the wire.

struct ReqExport {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    basic_auth: Option<(String, String)>,
    body: BodyExport,
    auth: AuthExport,
    /// Path file body "Binary".
    binary_file: Option<String>,
    /// Bagian file multipart (nama field, path).
    files: Vec<(String, String)>,
    secrets: SecretMode,
    /// Ada nilai rahasia yang ditulis (asli atau placeholder).
    had_secret: bool,
    /// Komentar tambahan di awal kode (tanda tangan, galat auth).
    notes: Vec<String>,
}

/// Cara auth diekspor, di luar header/basic auth biasa.
enum AuthExport {
    /// Tanpa auth, atau sudah masuk `headers`/`basic_auth`.
    Headers,
    /// Handshake yang hanya bisa dilakukan library: Digest atau NTLM.
    Handshake {
        kind: HandshakeKind,
        user: String,
        pass: String,
    },
    /// Token OAuth 2.0 belum ada: dibaca dari environment `ACCESS_TOKEN`.
    TokenFromEnv {
        prefix: String,
        /// Perintah curl untuk mengambil token (client credentials/password).
        token_curl: Option<String>,
    },
    /// AWS SigV4: cURL menandatangani sendiri (`--aws-sigv4`), bahasa lain
    /// memakai header yang ditandatangani saat ekspor (`signed_headers`).
    Aws {
        region: String,
        service: String,
        key: String,
        secret: String,
        session: String,
        signed_headers: Vec<(String, String)>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HandshakeKind {
    Digest,
    Ntlm,
}

enum BodyExport {
    None,
    Raw { content_type: String, text: String },
    Form(Vec<(String, String)>),
    Multipart(Vec<(String, String)>),
    Unsupported(&'static str),
}

impl BodyExport {
    /// The `Content-Type` this body implies, if any isn't already user-set.
    /// `Multipart` deliberately returns `None` — every HTTP library in these
    /// generators sets the multipart boundary header itself.
    fn content_type(&self) -> Option<&str> {
        match self {
            BodyExport::Raw { content_type, .. } if !content_type.is_empty() => Some(content_type),
            BodyExport::Form(_) => Some("application/x-www-form-urlencoded"),
            _ => None,
        }
    }
}

fn enabled_pairs(rows: &[(String, String, bool)]) -> Vec<(String, String)> {
    rows.iter()
        .filter(|(k, _, en)| *en && !k.is_empty())
        .map(|(k, v, _)| (k.clone(), v.clone()))
        .collect()
}

/// Penulis nilai rahasia sesuai [`SecretMode`]; mencatat bila ada rahasia.
struct Masker {
    mode: SecretMode,
    used: bool,
}

impl Masker {
    fn sec(&mut self, value: &str, name: &str) -> String {
        if value.is_empty() {
            return String::new();
        }
        self.used = true;
        match self.mode {
            SecretMode::Inline => value.to_string(),
            SecretMode::Placeholders => format!("YOUR_{name}"),
        }
    }

    /// Header "Prefix token": prefix dipertahankan, token disamarkan.
    fn credential_header(&mut self, value: &str, name: &str) -> String {
        match value.split_once(' ') {
            Some((prefix, token)) => format!("{prefix} {}", self.sec(token, name)),
            None => self.sec(value, name),
        }
    }
}

/// Nama placeholder dari nama header/parameter: `X-Api-Key` → `X_API_KEY`.
fn placeholder_name(key: &str) -> String {
    let name: String = key
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    match name.trim_matches('_') {
        "" => "SECRET".to_string(),
        n => n.to_string(),
    }
}

/// Samarkan baris (header, param, form) yang namanya rahasia menurut
/// `is_secret`; aturan nama sama dengan `http_import::strip_secrets`.
/// Rujukan `{{var}}` dibiarkan, karena bukan rahasia itu sendiri.
fn mask_named_rows(rows: &mut [(String, String)], m: &mut Masker, is_secret: fn(&str) -> bool) {
    for (k, v) in rows {
        if v.contains("{{") || !is_secret(k) {
            continue;
        }
        *v = if k.trim().eq_ignore_ascii_case("authorization") {
            m.credential_header(v, "AUTHORIZATION")
        } else {
            m.sec(v, &placeholder_name(k))
        };
    }
}

/// Waktu tanda tangan untuk komentar kedaluwarsa.
fn signed_note(what: &str, expiry: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    format!(
        "{what}: signed at {} UTC; the signature expires{expiry}. Export again for a fresh one.",
        now.format("%Y-%m-%d %H:%M:%S")
    )
}

/// Perintah curl untuk mengambil access token (client credentials/password).
fn token_curl(a: &crate::http_auth::HttpAuthExtra, m: &mut Masker) -> Option<String> {
    let url = a.oauth2_token_url.trim();
    if url.is_empty() {
        return None;
    }
    let mut form = crate::http_auth::oauth2::token_form(a).ok()?;
    for (k, v) in &mut form {
        match k.as_str() {
            "client_secret" => *v = m.sec(v, "CLIENT_SECRET"),
            "password" => *v = m.sec(v, "PASSWORD"),
            _ => {}
        }
    }
    let mut cmd = format!("curl -s -X POST {}", sh_quoted(url));
    if !a.oauth2_client_auth_in_body && !a.oauth2_client_id.is_empty() {
        let secret = m.sec(&a.oauth2_client_secret, "CLIENT_SECRET");
        cmd.push_str(&format!(
            " -u {}",
            sh_quoted(&format!("{}:{secret}", a.oauth2_client_id))
        ));
    }
    for (k, v) in form {
        cmd.push_str(&format!(
            " --data-urlencode {}",
            sh_quoted(&format!("{k}={v}"))
        ));
    }
    cmd.push_str(" | jq -r .access_token");
    Some(cmd)
}

/// Byte body yang ditandatangani AWS; `None` = UNSIGNED-PAYLOAD (file).
fn aws_body_bytes(body: &BodyExport, has_files: bool) -> Option<Vec<u8>> {
    if has_files {
        return None;
    }
    match body {
        BodyExport::Raw { text, .. } => Some(text.as_bytes().to_vec()),
        BodyExport::Form(pairs) => Some(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish()
                .into_bytes(),
        ),
        BodyExport::Multipart(_) => None,
        _ => Some(Vec::new()),
    }
}

fn build_export(state: &HttpClientState, secrets: SecretMode) -> ReqExport {
    // "Inherit from Parent": ekspor auth folder/collection yang benar-benar
    // dikirim, bukan request tanpa auth.
    let inherited;
    let state = if state.auth_type == HttpAuthType::InheritParent {
        let spec = crate::http_send::RequestSpec::from_state(state);
        let mut s = state.clone();
        s.auth_type = spec.auth_type;
        s.bearer_token = spec.bearer_token;
        s.basic_user = spec.basic_user;
        s.basic_pass = spec.basic_pass;
        s.api_key_name = spec.api_key_name;
        s.api_key_value = spec.api_key_value;
        s.api_key_in_header = spec.api_key_in_header;
        s.auth = spec.auth;
        inherited = s;
        &inherited
    } else {
        state
    };
    let mut m = Masker {
        mode: secrets,
        used: false,
    };
    // Header, param dan baris form buatan user bernama rahasia (Authorization,
    // Cookie, X-Api-Key, `password`, ...) ikut disamarkan, bukan hanya tab auth.
    let mut headers = enabled_pairs(&state.headers);
    mask_named_rows(&mut headers, &mut m, crate::http_import::is_secret_header);
    let mut query = enabled_pairs(&state.params);
    mask_named_rows(&mut query, &mut m, crate::http_tests::is_sensitive_var);
    let mut basic_auth = None;
    let mut notes = Vec::new();

    // Kunci API di query ikut URL; nilainya disamarkan seperti rahasia lain.
    if state.auth_type == HttpAuthType::ApiKey
        && !state.api_key_in_header
        && !state.api_key_name.is_empty()
    {
        query.push((
            state.api_key_name.clone(),
            m.sec(&state.api_key_value, "API_KEY"),
        ));
    }

    let raw_url = if state.env_vars.is_empty() {
        state.url.clone()
    } else if secrets == SecretMode::Inline {
        crate::http_tests::substitute_known(&state.url, &state.env_vars)
    } else {
        // Variabel rahasia (namanya, atau ditandai secret di environment)
        // tetap `{{NAMA}}`, nilainya tidak pernah masuk kode.
        let public: std::collections::HashMap<String, String> = state
            .env_vars
            .iter()
            .filter(|(k, _)| {
                let secret = crate::http_tests::is_sensitive_var(k)
                    || state.env_secret_keys.contains(k.as_str());
                m.used |= secret && state.url.contains(k.as_str());
                !secret
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        crate::http_tests::substitute_known(&state.url, &public)
    };
    let mut url = match state.resolved_env.as_ref() {
        Some(env) => crate::http_env::apply_host_to_url(&raw_url, &env.env.host),
        None => raw_url,
    };
    // Nilai query bernama rahasia dan `user:pass@` di URL itu sendiri.
    crate::http_import::replace_url_secrets(&mut url, &mut |name, value| {
        m.sec(value, &placeholder_name(name))
    });
    if !query.is_empty() {
        let qs: String = query
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&qs);
    }

    let form_rows = |m: &mut Masker| {
        let mut rows = enabled_pairs(&state.form_data);
        mask_named_rows(&mut rows, m, crate::http_tests::is_sensitive_var);
        rows
    };
    let body = match &state.body_type {
        HttpBodyType::NoBody => BodyExport::None,
        HttpBodyType::BinaryFile if state.body_file.is_none() => {
            BodyExport::Unsupported("Binary body has no file chosen")
        }
        HttpBodyType::BinaryFile => BodyExport::None,
        HttpBodyType::UrlEncoded => BodyExport::Form(form_rows(&mut m)),
        HttpBodyType::MultiPart => BodyExport::Multipart(form_rows(&mut m)),
        HttpBodyType::Json => BodyExport::Raw {
            content_type: "application/json".to_string(),
            text: state.body_text.clone(),
        },
        HttpBodyType::GraphQL => {
            // Body JSON sama dengan yang dikirim; variables rusak → body_text
            // apa adanya plus catatan.
            let g = crate::graphql::GraphqlBody::effective(&state.graphql, &state.body_text);
            let text = if g.query.trim().is_empty() {
                state.body_text.clone()
            } else {
                match g.to_json_body() {
                    Ok(t) => t,
                    Err(e) => {
                        notes.push(e);
                        state.body_text.clone()
                    }
                }
            };
            BodyExport::Raw {
                content_type: "application/json".to_string(),
                text,
            }
        }
        HttpBodyType::Xml => BodyExport::Raw {
            content_type: "application/xml".to_string(),
            text: state.body_text.clone(),
        },
        HttpBodyType::OtherText => BodyExport::Raw {
            content_type: String::new(),
            text: state.body_text.clone(),
        },
    };
    let binary_file = (state.body_type == HttpBodyType::BinaryFile)
        .then(|| state.body_file.as_ref().map(|p| p.display().to_string()))
        .flatten();
    let files: Vec<(String, String)> = if state.body_type == HttpBodyType::MultiPart {
        state
            .form_files
            .iter()
            .filter(|(k, _, on)| *on && !k.trim().is_empty())
            .map(|(k, p, _)| (k.clone(), p.display().to_string()))
            .collect()
    } else {
        Vec::new()
    };

    let a = &state.auth;
    let now = chrono::Utc::now();
    let mut auth = AuthExport::Headers;
    match &state.auth_type {
        HttpAuthType::BearerToken => {
            headers.push((
                "Authorization".to_string(),
                format!("Bearer {}", m.sec(&state.bearer_token, "BEARER_TOKEN")),
            ));
        }
        // Header yang sama dengan yang dikirim aplikasi (JWT ditandatangani
        // sekarang, OAuth 2.0 dengan access token yang sudah ada).
        HttpAuthType::JwtBearer | HttpAuthType::InternalToken | HttpAuthType::OAuth2 => {
            let spec = crate::http_send::RequestSpec::from_state(state);
            match crate::http_auth::static_headers(&spec) {
                Ok(h) if !h.is_empty() => {
                    for (k, v) in h {
                        let v = match state.auth_type {
                            HttpAuthType::InternalToken => m.sec(&v, "INTERNAL_TOKEN"),
                            HttpAuthType::JwtBearer => m.credential_header(&v, "JWT"),
                            _ => m.credential_header(&v, "ACCESS_TOKEN"),
                        };
                        headers.push((k, v));
                    }
                }
                Ok(_) => {
                    let prefix = match a.oauth2_prefix.trim() {
                        "" => "Bearer".to_string(),
                        p => p.to_string(),
                    };
                    let token_curl = token_curl(a, &mut m);
                    if token_curl.is_none() {
                        notes.push(
                            "Get a token with Tabular (Auth > Get New Access Token) and export ACCESS_TOKEN."
                                .into(),
                        );
                    }
                    auth = AuthExport::TokenFromEnv { prefix, token_curl };
                }
                Err(e) => notes.push(format!("The JWT could not be signed: {e}")),
            }
        }
        HttpAuthType::DigestAuth | HttpAuthType::NtlmAuth => {
            let kind = if state.auth_type == HttpAuthType::DigestAuth {
                HandshakeKind::Digest
            } else {
                HandshakeKind::Ntlm
            };
            let domain = a.ntlm_domain.trim();
            let user = if kind == HandshakeKind::Ntlm
                && !domain.is_empty()
                && !state.basic_user.contains('\\')
            {
                format!("{domain}\\{}", state.basic_user)
            } else {
                state.basic_user.clone()
            };
            auth = AuthExport::Handshake {
                kind,
                user,
                pass: m.sec(&state.basic_pass, "PASSWORD"),
            };
        }
        HttpAuthType::BasicAuth => {
            basic_auth = Some((
                state.basic_user.clone(),
                m.sec(&state.basic_pass, "PASSWORD"),
            ));
        }
        HttpAuthType::ApiKey => {
            if !state.api_key_name.is_empty() && state.api_key_in_header {
                headers.push((
                    state.api_key_name.clone(),
                    m.sec(&state.api_key_value, "API_KEY"),
                ));
            }
        }
        HttpAuthType::OAuth1 => match reqwest::Url::parse(&url) {
            Ok(parsed) => {
                let form = match &body {
                    BodyExport::Form(pairs) => pairs.clone(),
                    _ => Vec::new(),
                };
                // PLAINTEXT: tanda tangannya adalah secret itu sendiri.
                let mut signer = a.clone();
                if a.oauth1_method == crate::http_auth::OAuth1Method::Plaintext {
                    signer.oauth1_consumer_secret =
                        m.sec(&a.oauth1_consumer_secret, "CONSUMER_SECRET");
                    signer.oauth1_token_secret = m.sec(&a.oauth1_token_secret, "TOKEN_SECRET");
                } else {
                    m.used |= !a.oauth1_consumer_secret.is_empty();
                }
                let header = crate::http_auth::sign::oauth1_header(
                    &signer,
                    state.method.label(),
                    &parsed,
                    &form,
                    &crate::http_auth::sign::OAuth1Nonce::fresh(),
                );
                headers.push(("Authorization".into(), header));
                notes.push(signed_note("OAuth 1.0", "", now));
            }
            Err(e) => notes.push(format!("OAuth 1.0 needs a valid URL to sign: {e}")),
        },
        HttpAuthType::AwsSignature => {
            let has_files = binary_file.is_some() || !files.is_empty();
            let body_bytes = aws_body_bytes(&body, has_files);
            let signed = reqwest::Url::parse(&url)
                .map_err(|e| format!("AWS Signature needs a valid URL to sign: {e}"))
                .and_then(|parsed| {
                    crate::http_auth::sign::aws_sigv4(
                        a,
                        state.method.label(),
                        &parsed,
                        body_bytes.as_deref(),
                        now,
                    )
                });
            let signed_headers = match signed {
                Ok(h) => h
                    .into_iter()
                    // Host diisi klien HTTP sendiri.
                    .filter(|(k, _)| !k.eq_ignore_ascii_case("host"))
                    .map(|(k, v)| {
                        let v = if k.eq_ignore_ascii_case("x-amz-security-token") {
                            m.sec(&v, "AWS_SESSION_TOKEN")
                        } else {
                            v
                        };
                        (k, v)
                    })
                    .collect(),
                Err(e) => {
                    notes.push(e);
                    Vec::new()
                }
            };
            let region = match a.aws_region.trim() {
                "" => "us-east-1".to_string(),
                r => r.to_string(),
            };
            auth = AuthExport::Aws {
                region,
                service: a.aws_service.trim().to_string(),
                key: a.aws_access_key.trim().to_string(),
                secret: m.sec(a.aws_secret_key.trim(), "AWS_SECRET_KEY"),
                session: m.sec(a.aws_session_token.trim(), "AWS_SESSION_TOKEN"),
                signed_headers,
            };
        }
        HttpAuthType::InheritParent | HttpAuthType::NoAuth => {}
    }

    ReqExport {
        method: state.method.label().to_string(),
        url,
        headers,
        basic_auth,
        body,
        auth,
        binary_file,
        files,
        secrets,
        had_secret: m.used,
        notes,
    }
}

/// Custom headers plus the body's implied `Content-Type`, unless the user
/// already set one explicitly. AWS: header yang ditandatangani saat ekspor
/// (`with_signed`), kecuali cURL yang menandatangani sendiri.
fn effective_headers(export: &ReqExport, with_signed: bool) -> Vec<(String, String)> {
    let mut headers = export.headers.clone();
    if let Some(ct) = export.body.content_type()
        && !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        headers.push(("Content-Type".to_string(), ct.to_string()));
    }
    if with_signed && let AuthExport::Aws { signed_headers, .. } = &export.auth {
        headers.extend(signed_headers.iter().cloned());
    }
    headers
}

/// Catatan AWS untuk bahasa selain cURL (header ditandatangani saat ekspor).
fn aws_signed_comment(export: &ReqExport, prefix: &str) -> String {
    match &export.auth {
        AuthExport::Aws { signed_headers, .. } if !signed_headers.is_empty() => format!(
            "{prefix} AWS Signature v4: {}\n",
            signed_note("headers", " (AWS: after 15 minutes)", chrono::Utc::now())
        ),
        _ => String::new(),
    }
}

/// Komentar library untuk Digest/NTLM di bahasa tanpa dukungan bawaan.
fn handshake_comment(kind: HandshakeKind, lang: &CodeLang, prefix: &str) -> String {
    let (what, lib) = match (kind, lang) {
        (HandshakeKind::Digest, CodeLang::JavaScript) => {
            ("Digest", "a library such as digest-fetch (npm)")
        }
        (HandshakeKind::Digest, CodeLang::NodeJs) => {
            ("Digest", "a library such as digest-fetch (npm)")
        }
        (HandshakeKind::Digest, CodeLang::Go) => ("Digest", "github.com/icholy/digest"),
        (HandshakeKind::Digest, _) => ("Digest", "the diqwest crate"),
        (HandshakeKind::Ntlm, CodeLang::JavaScript) => (
            "NTLM",
            "the browser itself (it negotiates NTLM when the server asks) or httpntlm in Node.js",
        ),
        (HandshakeKind::Ntlm, CodeLang::NodeJs) => ("NTLM", "the httpntlm package (npm)"),
        (HandshakeKind::Ntlm, CodeLang::Go) => ("NTLM", "github.com/Azure/go-ntlmssp"),
        (HandshakeKind::Ntlm, _) => (
            "NTLM",
            "curl --ntlm (there is no maintained NTLM crate for reqwest)",
        ),
    };
    format!(
        "{prefix} {what} authentication needs a handshake: use {lib}. The request below is sent without auth.\n"
    )
}

fn header_entries(headers: &[(String, String)]) -> Vec<String> {
    headers
        .iter()
        .map(|(k, v)| format!("{}: {},", quoted(k), quoted(v)))
        .collect()
}

// ─── String-literal escaping helpers ─────────────────────────────────────────

/// A double-quoted string literal using JSON escaping rules — valid source
/// for JavaScript, Go, Rust, and Python (double-quoted strings).
fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

/// A single-quoted shell literal, safe to paste into a curl command.
fn sh_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A single-quoted PHP string literal. PHP double-quoted strings interpolate
/// `$variables`, so single-quoting is the safe default for arbitrary content.
fn php_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// A Go string literal. Prefers a raw backtick string (readable for JSON/XML
/// bodies); falls back to a JSON-escaped double-quoted literal when the
/// content itself contains a backtick or carriage return.
fn go_string_literal(s: &str) -> String {
    if !s.contains('`') && !s.contains('\r') {
        format!("`{s}`")
    } else {
        quoted(s)
    }
}

/// A Rust string literal. Prefers a raw string (`r#"..."#`, readable for
/// JSON/XML bodies); falls back to a JSON-escaped double-quoted literal
/// (valid Rust escaping too) when the content contains `"#`.
fn rust_string_literal(s: &str) -> String {
    if !s.contains("\"#") {
        format!("r#\"{s}\"#")
    } else {
        quoted(s)
    }
}

// ─── curl ─────────────────────────────────────────────────────────────────

/// Request stream hanya diekspor di tab cURL; bahasa lain mendapat petunjuk.
fn stream_pointer(lang: &CodeLang, kind: RequestKind) -> String {
    let what = match kind {
        RequestKind::WebSocket => "WebSocket requests are exported as a websocat command",
        _ => "Server-Sent Events requests are exported as a curl -N command",
    };
    match lang {
        CodeLang::Python => format!("# {what}: open the cURL tab.\n"),
        CodeLang::Php => format!("<?php\n\n// {what}: open the cURL tab.\n"),
        _ => format!("// {what}: open the cURL tab.\n"),
    }
}

/// Header stream: header request tanpa Content-Type body, plus token dari
/// environment bila ada.
fn stream_header_flags(export: &ReqExport) -> String {
    let mut out = String::new();
    for (k, v) in &export.headers {
        out.push_str(&format!(" \\\n  -H {}", sh_quoted(&format!("{k}: {v}"))));
    }
    if let AuthExport::TokenFromEnv { prefix, .. } = &export.auth {
        out.push_str(&format!(
            " \\\n  -H \"Authorization: {prefix} $ACCESS_TOKEN\""
        ));
    }
    out
}

/// WebSocket sebagai perintah `websocat`.
fn to_websocat(export: &ReqExport) -> String {
    let mut out = String::from(
        "# websocat (https://github.com/vi/websocat) opens the WebSocket; type a message and press Enter to send it.\n",
    );
    if matches!(export.auth, AuthExport::TokenFromEnv { .. }) {
        out.push_str("# export ACCESS_TOKEN=...\n");
    }
    out.push_str("websocat");
    out.push_str(&stream_header_flags(export));
    if let Some((user, pass)) = &export.basic_auth {
        out.push_str(&format!(
            " \\\n  --basic-auth {}",
            sh_quoted(&format!("{user}:{pass}"))
        ));
    }
    out.push_str(&format!(
        " \\\n  {}\n",
        sh_quoted(&crate::http_send::normalize_ws_url(&export.url))
    ));
    out
}

/// SSE sebagai `curl -N` (tanpa buffer) dengan `Accept: text/event-stream`.
fn to_curl_sse(export: &ReqExport) -> String {
    let mut out = String::new();
    if matches!(export.auth, AuthExport::TokenFromEnv { .. }) {
        out.push_str("# export ACCESS_TOKEN=...\n\n");
    }
    out.push_str("curl -N");
    let has_accept = export
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("accept"));
    if !has_accept {
        out.push_str(" \\\n  -H 'Accept: text/event-stream'");
    }
    out.push_str(&stream_header_flags(export));
    if let Some((user, pass)) = &export.basic_auth {
        out.push_str(&format!(
            " \\\n  -u {}",
            sh_quoted(&format!("{user}:{pass}"))
        ));
    }
    out.push_str(&format!(" \\\n  {}\n", sh_quoted(&export.url)));
    out
}

fn to_curl(export: &ReqExport) -> String {
    let mut out = String::new();
    let mut env_header = None;
    if let AuthExport::TokenFromEnv { prefix, token_curl } = &export.auth {
        match token_curl {
            Some(cmd) => out.push_str(&format!("ACCESS_TOKEN=$({cmd})\n\n")),
            None => out.push_str("# export ACCESS_TOKEN=...\n\n"),
        }
        env_header = Some(format!("\"Authorization: {prefix} $ACCESS_TOKEN\""));
    }
    out.push_str(&format!(
        "curl -X {} {}",
        export.method,
        sh_quoted(&export.url)
    ));
    for (k, v) in effective_headers(export, false) {
        out.push_str(&format!(" \\\n  -H {}", sh_quoted(&format!("{k}: {v}"))));
    }
    if let Some(h) = env_header {
        out.push_str(&format!(" \\\n  -H {h}"));
    }

    if let Some((user, pass)) = &export.basic_auth {
        out.push_str(&format!(
            " \\\n  -u {}",
            sh_quoted(&format!("{user}:{pass}"))
        ));
    }
    match &export.auth {
        AuthExport::Handshake { kind, user, pass } => {
            let flag = match kind {
                HandshakeKind::Digest => "--digest",
                HandshakeKind::Ntlm => "--ntlm",
            };
            out.push_str(&format!(
                " \\\n  {flag} -u {}",
                sh_quoted(&format!("{user}:{pass}"))
            ));
        }
        AuthExport::Aws {
            region,
            service,
            key,
            secret,
            session,
            ..
        } => {
            out.push_str(&format!(
                " \\\n  --aws-sigv4 {}",
                sh_quoted(&format!("aws:amz:{region}:{service}"))
            ));
            out.push_str(&format!(
                " \\\n  --user {}",
                sh_quoted(&format!("{key}:{secret}"))
            ));
            if !session.is_empty() {
                out.push_str(&format!(
                    " \\\n  -H {}",
                    sh_quoted(&format!("x-amz-security-token: {session}"))
                ));
            }
        }
        _ => {}
    }

    match &export.body {
        BodyExport::None => {}
        BodyExport::Raw { text, .. } => {
            if !text.is_empty() {
                out.push_str(&format!(" \\\n  -d {}", sh_quoted(text)));
            }
        }
        BodyExport::Form(pairs) => {
            for (k, v) in pairs {
                out.push_str(&format!(" \\\n  -d {}", sh_quoted(&format!("{k}={v}"))));
            }
        }
        BodyExport::Multipart(pairs) => {
            for (k, v) in pairs {
                out.push_str(&format!(" \\\n  -F {}", sh_quoted(&format!("{k}={v}"))));
            }
        }
        BodyExport::Unsupported(msg) => {
            out.push_str(&format!("\n# NOTE: {msg}"));
        }
    }
    for (k, path) in &export.files {
        out.push_str(&format!(" \\\n  -F {}", sh_quoted(&format!("{k}=@{path}"))));
    }
    if let Some(path) = &export.binary_file {
        out.push_str(&format!(
            " \\\n  --data-binary {}",
            sh_quoted(&format!("@{path}"))
        ));
    }

    out.push('\n');
    out
}

// ─── Python (requests) ───────────────────────────────────────────────────

fn to_python(export: &ReqExport) -> String {
    let mut imports = vec!["import requests".to_string()];
    let mut pre = String::new();
    let mut kwargs = vec!["headers=headers".to_string()];

    let mut headers_src: Vec<String> = effective_headers(export, true)
        .iter()
        .map(|(k, v)| format!("    {}: {},", quoted(k), quoted(v)))
        .collect();
    match &export.auth {
        AuthExport::TokenFromEnv { prefix, token_curl } => {
            imports.push("import os".into());
            if let Some(cmd) = token_curl {
                pre.push_str(&format!(
                    "# Get a token first: export ACCESS_TOKEN=$({cmd})\n"
                ));
            }
            headers_src.push(format!(
                "    \"Authorization\": {} + os.environ[\"ACCESS_TOKEN\"],",
                quoted(&format!("{prefix} "))
            ));
        }
        AuthExport::Handshake { kind, user, pass } => match kind {
            HandshakeKind::Digest => {
                imports.push("from requests.auth import HTTPDigestAuth".into());
                kwargs.push(format!(
                    "auth=HTTPDigestAuth({}, {})",
                    quoted(user),
                    quoted(pass)
                ));
            }
            HandshakeKind::Ntlm => {
                imports.push(
                    "from requests_ntlm import HttpNtlmAuth  # pip install requests_ntlm".into(),
                );
                kwargs.push(format!(
                    "auth=HttpNtlmAuth({}, {})",
                    quoted(user),
                    quoted(pass)
                ));
            }
        },
        _ => {}
    }

    let mut out = imports.join("\n");
    out.push_str("\n\n");
    out.push_str(&aws_signed_comment(export, "#"));
    out.push_str(&pre);
    out.push_str(&format!("url = {}\n\n", quoted(&export.url)));
    if headers_src.is_empty() {
        out.push_str("headers = {}\n\n");
    } else {
        out.push_str("headers = {\n");
        for l in &headers_src {
            out.push_str(l);
            out.push('\n');
        }
        out.push_str("}\n\n");
    }

    match &export.body {
        BodyExport::None => {}
        BodyExport::Unsupported(msg) => {
            out.push_str(&format!("# NOTE: {msg}\n\n"));
        }
        BodyExport::Raw { text, .. } => {
            out.push_str(&format!("payload = {}\n\n", quoted(text)));
            kwargs.push("data=payload".to_string());
        }
        BodyExport::Form(pairs) => {
            out.push_str("payload = {\n");
            for (k, v) in pairs {
                out.push_str(&format!("    {}: {},\n", quoted(k), quoted(v)));
            }
            out.push_str("}\n\n");
            kwargs.push("data=payload".to_string());
        }
        BodyExport::Multipart(pairs) => {
            out.push_str("files = {\n");
            for (k, v) in pairs {
                out.push_str(&format!("    {}: (None, {}),\n", quoted(k), quoted(v)));
            }
            for (k, path) in &export.files {
                out.push_str(&format!(
                    "    {}: open({}, \"rb\"),\n",
                    quoted(k),
                    quoted(path)
                ));
            }
            out.push_str("}\n\n");
            kwargs.push("files=files".to_string());
        }
    }
    if let Some(path) = &export.binary_file {
        out.push_str(&format!("payload = open({}, \"rb\")\n\n", quoted(path)));
        kwargs.push("data=payload".to_string());
    }

    if let Some((user, pass)) = &export.basic_auth {
        kwargs.push(format!("auth=({}, {})", quoted(user), quoted(pass)));
    }

    out.push_str(&format!(
        "response = requests.{}(url, {})\n\n",
        export.method.to_lowercase(),
        kwargs.join(", ")
    ));
    out.push_str("print(response.status_code)\nprint(response.text)\n");
    out
}

// ─── JavaScript (browser fetch) ──────────────────────────────────────────

fn to_javascript(export: &ReqExport) -> String {
    let mut header_lines = header_entries(&effective_headers(export, true));

    let mut leading_comment = aws_signed_comment(export, "//");
    if let Some((user, pass)) = &export.basic_auth {
        leading_comment.push_str(
            "// btoa() is a browser global; in Node.js use Buffer.from(...).toString(\"base64\")\n",
        );
        header_lines.push(format!(
            "Authorization: \"Basic \" + btoa({}),",
            quoted(&format!("{user}:{pass}"))
        ));
    }
    match &export.auth {
        AuthExport::TokenFromEnv { prefix, token_curl } => {
            if let Some(cmd) = token_curl {
                leading_comment.push_str(&format!("// Get a token: {cmd}\n"));
            }
            leading_comment.push_str(
                "// Browsers have no environment variables: paste the access token here.\nconst ACCESS_TOKEN = \"YOUR_ACCESS_TOKEN\";\n\n",
            );
            header_lines.push(format!(
                "Authorization: {} + ACCESS_TOKEN,",
                quoted(&format!("{prefix} "))
            ));
        }
        AuthExport::Handshake { kind, .. } => {
            leading_comment.push_str(&handshake_comment(*kind, &CodeLang::JavaScript, "//"));
        }
        _ => {}
    }

    let mut preamble = String::new();
    let mut body_line: Option<String> = None;
    match &export.body {
        BodyExport::None => {}
        BodyExport::Unsupported(msg) => preamble.push_str(&format!("// NOTE: {msg}\n\n")),
        BodyExport::Raw { text, .. } => body_line = Some(format!("  body: {},", quoted(text))),
        BodyExport::Form(pairs) => {
            let obj = pairs
                .iter()
                .map(|(k, v)| format!("{}: {}", quoted(k), quoted(v)))
                .collect::<Vec<_>>()
                .join(", ");
            body_line = Some(format!(
                "  body: new URLSearchParams({{ {obj} }}).toString(),"
            ));
        }
        BodyExport::Multipart(pairs) => {
            preamble.push_str("const formData = new FormData();\n");
            for (k, v) in pairs {
                preamble.push_str(&format!("formData.append({}, {});\n", quoted(k), quoted(v)));
            }
            for (k, path) in &export.files {
                preamble.push_str(&format!(
                    "// {}: pick the file with <input type=file>; browsers cannot read local paths ({path})\n// formData.append({}, fileInput.files[0]);\n",
                    k,
                    quoted(k)
                ));
            }
            preamble.push('\n');
            body_line = Some("  body: formData,".to_string());
        }
    }
    if let Some(path) = &export.binary_file {
        preamble.push_str(&format!(
            "// Pick the file with <input type=file>; browsers cannot read local paths ({path})\n// then send it with body: fileInput.files[0]\n\n"
        ));
    }

    let mut out = leading_comment;
    out.push_str(&preamble);
    out.push_str(&format!("fetch({}, {{\n", quoted(&export.url)));
    out.push_str(&format!("  method: {},\n", quoted(&export.method)));
    if !header_lines.is_empty() {
        out.push_str("  headers: {\n");
        for l in &header_lines {
            out.push_str(&format!("    {l}\n"));
        }
        out.push_str("  },\n");
    }
    if let Some(b) = &body_line {
        out.push_str(&format!("{b}\n"));
    }
    out.push_str(
        "})\n  .then((res) => res.text())\n  .then(console.log)\n  .catch(console.error);\n",
    );
    out
}

// ─── Node.js (axios) ──────────────────────────────────────────────────────

fn to_nodejs(export: &ReqExport) -> String {
    let mut header_lines = header_entries(&effective_headers(export, true));
    let mut requires = vec!["const axios = require(\"axios\");".to_string()];
    let needs_fs = export.binary_file.is_some() || !export.files.is_empty();
    if needs_fs {
        requires.push("const fs = require(\"fs\");".into());
    }

    let mut preamble = aws_signed_comment(export, "//");
    match &export.auth {
        AuthExport::TokenFromEnv { prefix, token_curl } => {
            if let Some(cmd) = token_curl {
                preamble.push_str(&format!(
                    "// Get a token first: export ACCESS_TOKEN=$({cmd})\n"
                ));
            }
            header_lines.push(format!(
                "Authorization: {} + process.env.ACCESS_TOKEN,",
                quoted(&format!("{prefix} "))
            ));
        }
        AuthExport::Handshake { kind, .. } => {
            preamble.push_str(&handshake_comment(*kind, &CodeLang::NodeJs, "//"));
        }
        _ => {}
    }
    let mut data_line: Option<String> = None;
    match &export.body {
        BodyExport::None => {}
        BodyExport::Unsupported(msg) => preamble.push_str(&format!("// NOTE: {msg}\n\n")),
        BodyExport::Raw { text, .. } => {
            data_line = Some(format!("  data: {},", quoted(text)));
        }
        BodyExport::Form(pairs) => {
            let obj = pairs
                .iter()
                .map(|(k, v)| format!("{}: {}", quoted(k), quoted(v)))
                .collect::<Vec<_>>()
                .join(", ");
            preamble.push_str(&format!(
                "const payload = new URLSearchParams({{ {obj} }}).toString();\n\n"
            ));
            data_line = Some("  data: payload,".to_string());
        }
        BodyExport::Multipart(pairs) => {
            requires
                .push("// npm install form-data\nconst FormData = require(\"form-data\");".into());
            preamble.push_str("const form = new FormData();\n");
            for (k, v) in pairs {
                preamble.push_str(&format!("form.append({}, {});\n", quoted(k), quoted(v)));
            }
            for (k, path) in &export.files {
                preamble.push_str(&format!(
                    "form.append({}, fs.createReadStream({}));\n",
                    quoted(k),
                    quoted(path)
                ));
            }
            preamble.push('\n');
            data_line = Some("  data: form,".to_string());
            header_lines.push("...form.getHeaders(),".to_string());
        }
    }
    if let Some(path) = &export.binary_file {
        data_line = Some(format!("  data: fs.readFileSync({}),", quoted(path)));
    }

    let mut out = requires.join("\n");
    out.push_str("\n\n");
    out.push_str(&preamble);
    out.push_str("axios({\n");
    out.push_str(&format!(
        "  method: {},\n",
        quoted(&export.method.to_lowercase())
    ));
    out.push_str(&format!("  url: {},\n", quoted(&export.url)));
    if !header_lines.is_empty() {
        out.push_str("  headers: {\n");
        for l in &header_lines {
            out.push_str(&format!("    {l}\n"));
        }
        out.push_str("  },\n");
    }
    if let Some(d) = &data_line {
        out.push_str(&format!("{d}\n"));
    }
    if let Some((user, pass)) = &export.basic_auth {
        out.push_str(&format!(
            "  auth: {{ username: {}, password: {} }},\n",
            quoted(user),
            quoted(pass)
        ));
    }
    out.push_str("})\n  .then((res) => console.log(res.data))\n  .catch(console.error);\n");
    out
}

// ─── Go (net/http) ────────────────────────────────────────────────────────

fn to_go(export: &ReqExport) -> String {
    let mut imports = vec!["\"fmt\"", "\"io\"", "\"net/http\""];
    let mut preamble = String::new();
    let is_multipart = matches!(export.body, BodyExport::Multipart(_));

    let mut body_expr = match &export.body {
        BodyExport::None => "nil".to_string(),
        BodyExport::Unsupported(msg) => {
            preamble.push_str(&format!("\t// NOTE: {msg}\n"));
            "nil".to_string()
        }
        BodyExport::Raw { text, .. } => {
            imports.push("\"strings\"");
            preamble.push_str(&format!(
                "\tpayload := strings.NewReader({})\n",
                go_string_literal(text)
            ));
            "payload".to_string()
        }
        BodyExport::Form(pairs) => {
            imports.push("\"net/url\"");
            imports.push("\"strings\"");
            preamble.push_str("\tform := url.Values{}\n");
            for (k, v) in pairs {
                preamble.push_str(&format!(
                    "\tform.Set({}, {})\n",
                    go_string_literal(k),
                    go_string_literal(v)
                ));
            }
            preamble.push_str("\tpayload := strings.NewReader(form.Encode())\n");
            "payload".to_string()
        }
        BodyExport::Multipart(pairs) => {
            imports.push("\"bytes\"");
            imports.push("\"mime/multipart\"");
            preamble.push_str("\tvar buf bytes.Buffer\n\twriter := multipart.NewWriter(&buf)\n");
            for (k, v) in pairs {
                preamble.push_str(&format!(
                    "\twriter.WriteField({}, {})\n",
                    go_string_literal(k),
                    go_string_literal(v)
                ));
            }
            for (i, (k, path)) in export.files.iter().enumerate() {
                imports.push("\"os\"");
                imports.push("\"path/filepath\"");
                preamble.push_str(&format!(
                    "\tf{i}, err := os.Open({p})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\tdefer f{i}.Close()\n\tpart{i}, err := writer.CreateFormFile({k}, filepath.Base({p}))\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\tio.Copy(part{i}, f{i})\n",
                    p = go_string_literal(path),
                    k = go_string_literal(k),
                ));
            }
            preamble.push_str("\twriter.Close()\n\tpayload := &buf\n");
            "payload".to_string()
        }
    };
    if let Some(path) = &export.binary_file {
        imports.push("\"os\"");
        preamble.push_str(&format!(
            "\tfile, err := os.Open({})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\tdefer file.Close()\n",
            go_string_literal(path)
        ));
        body_expr = "file".to_string();
    }
    let mut auth_comment = aws_signed_comment(export, "\t//");
    if let AuthExport::Handshake { kind, .. } = &export.auth {
        auth_comment.push_str(&handshake_comment(*kind, &CodeLang::Go, "\t//"));
    }
    if let AuthExport::TokenFromEnv { token_curl, .. } = &export.auth {
        imports.push("\"os\"");
        if let Some(cmd) = token_curl {
            auth_comment.push_str(&format!(
                "\t// Get a token first: export ACCESS_TOKEN=$({cmd})\n"
            ));
        }
    }

    imports.sort();
    imports.dedup();

    let mut out = String::from("package main\n\nimport (\n");
    for imp in &imports {
        out.push_str(&format!("\t{imp}\n"));
    }
    out.push_str(")\n\nfunc main() {\n");
    out.push_str(&auth_comment);
    out.push_str(&format!("\turl := {}\n", go_string_literal(&export.url)));
    out.push_str(&preamble);
    out.push('\n');
    out.push_str(&format!(
        "\treq, err := http.NewRequest({}, url, {})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\n",
        go_string_literal(&export.method),
        body_expr
    ));

    let headers = effective_headers(export, true);
    let mut wrote_header_setup = false;
    if is_multipart {
        out.push_str("\treq.Header.Set(\"Content-Type\", writer.FormDataContentType())\n");
        wrote_header_setup = true;
    }
    for (k, v) in &headers {
        out.push_str(&format!(
            "\treq.Header.Add({}, {})\n",
            go_string_literal(k),
            go_string_literal(v)
        ));
        wrote_header_setup = true;
    }
    if let AuthExport::TokenFromEnv { prefix, .. } = &export.auth {
        out.push_str(&format!(
            "\treq.Header.Add(\"Authorization\", {}+os.Getenv(\"ACCESS_TOKEN\"))\n",
            go_string_literal(&format!("{prefix} "))
        ));
        wrote_header_setup = true;
    }
    if let Some((user, pass)) = &export.basic_auth {
        out.push_str(&format!(
            "\treq.SetBasicAuth({}, {})\n",
            go_string_literal(user),
            go_string_literal(pass)
        ));
        wrote_header_setup = true;
    }
    if wrote_header_setup {
        out.push('\n');
    }

    out.push_str(
        "\tclient := &http.Client{}\n\tresp, err := client.Do(req)\n\tif err != nil {\n\t\tpanic(err)\n\t}\n\tdefer resp.Body.Close()\n\n\tbody, _ := io.ReadAll(resp.Body)\n\tfmt.Println(resp.StatusCode)\n\tfmt.Println(string(body))\n}\n",
    );
    out
}

// ─── PHP (cURL) ───────────────────────────────────────────────────────────

fn to_php(export: &ReqExport) -> String {
    let mut out = String::from("<?php\n\n");
    out.push_str(&aws_signed_comment(export, "//"));
    if let AuthExport::TokenFromEnv {
        token_curl: Some(cmd),
        ..
    } = &export.auth
    {
        out.push_str(&format!(
            "// Get a token first: export ACCESS_TOKEN=$({cmd})\n"
        ));
    }
    out.push_str("$curl = curl_init();\n\ncurl_setopt_array($curl, [\n");
    out.push_str(&format!(
        "    CURLOPT_URL => {},\n",
        php_quoted(&export.url)
    ));
    out.push_str("    CURLOPT_RETURNTRANSFER => true,\n");
    out.push_str(&format!(
        "    CURLOPT_CUSTOMREQUEST => {},\n",
        php_quoted(&export.method)
    ));

    match &export.body {
        BodyExport::None => {}
        BodyExport::Unsupported(msg) => {
            out.push_str(&format!("    // NOTE: {msg}\n"));
        }
        BodyExport::Raw { text, .. } => {
            out.push_str(&format!(
                "    CURLOPT_POSTFIELDS => {},\n",
                php_quoted(text)
            ));
        }
        BodyExport::Form(pairs) => {
            let joined = pairs
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            out.push_str(&format!(
                "    CURLOPT_POSTFIELDS => {},\n",
                php_quoted(&joined)
            ));
        }
        BodyExport::Multipart(pairs) => {
            out.push_str("    CURLOPT_POSTFIELDS => [\n");
            for (k, v) in pairs {
                out.push_str(&format!(
                    "        {} => {},\n",
                    php_quoted(k),
                    php_quoted(v)
                ));
            }
            for (k, path) in &export.files {
                out.push_str(&format!(
                    "        {} => new CURLFile({}),\n",
                    php_quoted(k),
                    php_quoted(path)
                ));
            }
            out.push_str("    ],\n");
        }
    }
    if let Some(path) = &export.binary_file {
        out.push_str(&format!(
            "    CURLOPT_POSTFIELDS => file_get_contents({}),\n",
            php_quoted(path)
        ));
    }

    if let Some((user, pass)) = &export.basic_auth {
        out.push_str(&format!(
            "    CURLOPT_USERPWD => {},\n",
            php_quoted(&format!("{user}:{pass}"))
        ));
    }
    if let AuthExport::Handshake { kind, user, pass } = &export.auth {
        let flag = match kind {
            HandshakeKind::Digest => "CURLAUTH_DIGEST",
            HandshakeKind::Ntlm => "CURLAUTH_NTLM",
        };
        out.push_str(&format!("    CURLOPT_HTTPAUTH => {flag},\n"));
        out.push_str(&format!(
            "    CURLOPT_USERPWD => {},\n",
            php_quoted(&format!("{user}:{pass}"))
        ));
    }

    let headers = effective_headers(export, true);
    let env_header = match &export.auth {
        AuthExport::TokenFromEnv { prefix, .. } => Some(format!(
            "{} . getenv('ACCESS_TOKEN')",
            php_quoted(&format!("Authorization: {prefix} "))
        )),
        _ => None,
    };
    if !headers.is_empty() || env_header.is_some() {
        out.push_str("    CURLOPT_HTTPHEADER => [\n");
        for (k, v) in &headers {
            out.push_str(&format!("        {},\n", php_quoted(&format!("{k}: {v}"))));
        }
        if let Some(h) = env_header {
            out.push_str(&format!("        {h},\n"));
        }
        out.push_str("    ],\n");
    }

    out.push_str(
        "]);\n\n$response = curl_exec($curl);\n$err = curl_error($curl);\ncurl_close($curl);\n\nif ($err) {\n    echo \"cURL Error: \" . $err;\n} else {\n    echo $response;\n}\n",
    );
    out
}

// ─── Rust (reqwest) ───────────────────────────────────────────────────────
//
// Uses `reqwest::blocking`, the same crate (async form) this app itself uses
// to execute requests in `http_client.rs::execute_request`.

fn to_rust(export: &ReqExport) -> String {
    let method_call = match export.method.as_str() {
        "GET" => format!("client.get({})", quoted(&export.url)),
        "POST" => format!("client.post({})", quoted(&export.url)),
        "PUT" => format!("client.put({})", quoted(&export.url)),
        "DELETE" => format!("client.delete({})", quoted(&export.url)),
        "PATCH" => format!("client.patch({})", quoted(&export.url)),
        "HEAD" => format!("client.head({})", quoted(&export.url)),
        other => format!(
            "client.request(reqwest::Method::{other}, {})",
            quoted(&export.url)
        ),
    };

    let mut out = String::from(
        "use reqwest::blocking::Client;\n\nfn main() -> Result<(), Box<dyn std::error::Error>> {\n",
    );
    out.push_str(&aws_signed_comment(export, "    //"));
    match &export.auth {
        AuthExport::Handshake { kind, .. } => {
            out.push_str(&handshake_comment(*kind, &CodeLang::Rust, "    //"));
        }
        AuthExport::TokenFromEnv { token_curl, .. } => {
            if let Some(cmd) = token_curl {
                out.push_str(&format!(
                    "    // Get a token first: export ACCESS_TOKEN=$({cmd})\n"
                ));
            }
            out.push_str("    let access_token = std::env::var(\"ACCESS_TOKEN\")?;\n");
        }
        _ => {}
    }
    out.push_str("    let client = Client::new();\n\n");

    if let BodyExport::Unsupported(msg) = &export.body {
        out.push_str(&format!("    // NOTE: {msg}\n"));
    }
    if let BodyExport::Multipart(pairs) = &export.body {
        out.push_str("    let form = reqwest::blocking::multipart::Form::new()\n");
        for (k, v) in pairs {
            out.push_str(&format!("        .text({}, {})\n", quoted(k), quoted(v)));
        }
        for (k, path) in &export.files {
            out.push_str(&format!(
                "        .file({}, {})?\n",
                quoted(k),
                quoted(path)
            ));
        }
        out.push_str("        ;\n\n");
    }

    out.push_str(&format!("    let response = {method_call}\n"));

    for (k, v) in effective_headers(export, true) {
        out.push_str(&format!(
            "        .header({}, {})\n",
            quoted(&k),
            quoted(&v)
        ));
    }
    if let AuthExport::TokenFromEnv { prefix, .. } = &export.auth {
        out.push_str(&format!(
            "        .header(\"Authorization\", format!(\"{} {{access_token}}\"))\n",
            prefix
                .replace('"', "\\\"")
                .replace('{', "{{")
                .replace('}', "}}")
        ));
    }
    if let Some((user, pass)) = &export.basic_auth {
        out.push_str(&format!(
            "        .basic_auth({}, Some({}))\n",
            quoted(user),
            quoted(pass)
        ));
    }

    match &export.body {
        BodyExport::None | BodyExport::Unsupported(_) => {}
        BodyExport::Raw { text, .. } => {
            out.push_str(&format!("        .body({})\n", rust_string_literal(text)));
        }
        BodyExport::Form(pairs) => {
            let items = pairs
                .iter()
                .map(|(k, v)| format!("({}, {})", quoted(k), quoted(v)))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("        .form(&[{items}])\n"));
        }
        BodyExport::Multipart(_) => {
            out.push_str("        .multipart(form)\n");
        }
    }
    if let Some(path) = &export.binary_file {
        out.push_str(&format!(
            "        .body(std::fs::read({})?)\n",
            quoted(path)
        ));
    }

    out.push_str("        .send()?;\n\n");
    out.push_str("    println!(\"{}\", response.status());\n    println!(\"{}\", response.text()?);\n\n    Ok(())\n}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::HttpMethod;

    /// Ekspor dengan rahasia ditulis apa adanya (perilaku tes lama).
    fn code_for(lang: &CodeLang, s: &HttpClientState) -> String {
        generate(lang, s, SecretMode::Inline)
    }

    fn fresh() -> HttpClientState {
        let mut s = HttpClientState::default();
        // Default state ships an empty "Accept: */*" header and empty rows;
        // start each test from a clean slate so assertions are precise.
        s.headers.clear();
        s.params.clear();
        s.form_data.clear();
        s
    }

    #[test]
    fn generates_curl_for_simple_get() {
        let mut s = fresh();
        s.url = "https://api.example.com/users".to_string();
        s.method = HttpMethod::GET;
        let code = code_for(&CodeLang::Curl, &s);
        assert!(code.contains("curl -X GET 'https://api.example.com/users'"));
    }

    #[test]
    fn generates_curl_includes_json_body_and_headers() {
        let mut s = fresh();
        s.url = "https://api.example.com/users".to_string();
        s.method = HttpMethod::POST;
        s.body_type = HttpBodyType::Json;
        s.body_text = r#"{"name":"Jayuda"}"#.to_string();
        s.headers
            .push(("X-Trace".to_string(), "abc".to_string(), true));
        let code = code_for(&CodeLang::Curl, &s);
        assert!(code.contains("-X POST"));
        assert!(code.contains("Content-Type: application/json"));
        assert!(code.contains(r#"{"name":"Jayuda"}"#));
        assert!(code.contains("X-Trace: abc"));
    }

    #[test]
    fn generates_python_with_bearer_auth() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.method = HttpMethod::GET;
        s.auth_type = HttpAuthType::BearerToken;
        s.bearer_token = "abc123".to_string();
        let code = code_for(&CodeLang::Python, &s);
        assert!(code.contains("import requests"));
        assert!(code.contains("\"Authorization\": \"Bearer abc123\""));
        assert!(code.contains("requests.get(url, headers=headers)"));
    }

    #[test]
    fn generates_python_urlencoded_form() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.method = HttpMethod::POST;
        s.body_type = HttpBodyType::UrlEncoded;
        s.form_data.push(("a".to_string(), "1".to_string(), true));
        s.form_data.push(("b".to_string(), "2".to_string(), true));
        let code = code_for(&CodeLang::Python, &s);
        assert!(code.contains("\"a\": \"1\""));
        assert!(code.contains("\"b\": \"2\""));
        assert!(code.contains("data=payload"));
    }

    #[test]
    fn generates_javascript_fetch_basic_shape() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.method = HttpMethod::GET;
        let code = code_for(&CodeLang::JavaScript, &s);
        assert!(code.contains(r#"fetch("https://api.example.com/x""#));
        assert!(code.contains(r#"method: "GET""#));
    }

    #[test]
    fn generates_nodejs_axios_with_basic_auth() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.method = HttpMethod::GET;
        s.auth_type = HttpAuthType::BasicAuth;
        s.basic_user = "alice".to_string();
        s.basic_pass = "secret".to_string();
        let code = code_for(&CodeLang::NodeJs, &s);
        assert!(code.contains("require(\"axios\")"));
        assert!(code.contains("auth: { username: \"alice\", password: \"secret\" }"));
    }

    #[test]
    fn file_bodies_export_everywhere_but_browser_js() {
        let mut s = fresh();
        s.url = "https://api.example.com/up".to_string();
        s.method = HttpMethod::POST;
        s.body_type = HttpBodyType::BinaryFile;
        s.body_file = Some("/tmp/a b.bin".into());
        let curl = code_for(&CodeLang::Curl, &s);
        assert!(curl.contains("--data-binary '@/tmp/a b.bin'"), "{curl}");
        let expect_binary = [
            (CodeLang::Python, "open(\"/tmp/a b.bin\", \"rb\")"),
            (CodeLang::NodeJs, "fs.readFileSync(\"/tmp/a b.bin\")"),
            (CodeLang::Go, "os.Open(`/tmp/a b.bin`)"),
            (CodeLang::Php, "file_get_contents('/tmp/a b.bin')"),
            (CodeLang::Rust, "std::fs::read(\"/tmp/a b.bin\")?"),
        ];
        for (lang, needle) in &expect_binary {
            let code = code_for(lang, &s);
            assert!(code.contains(needle), "{lang:?}: {code}");
            assert!(!code.contains("exported for cURL only"), "{lang:?}: {code}");
        }
        let js = code_for(&CodeLang::JavaScript, &s);
        assert!(js.contains("browsers cannot read local paths"), "{js}");

        s.body_type = HttpBodyType::MultiPart;
        s.form_data = vec![("name".into(), "a".into(), true)];
        s.form_files = vec![("doc".into(), "/tmp/b.txt".into(), true)];
        let curl = code_for(&CodeLang::Curl, &s);
        assert!(curl.contains("-F 'name=a'"), "{curl}");
        assert!(curl.contains("-F 'doc=@/tmp/b.txt'"), "{curl}");
        let expect_parts = [
            (CodeLang::Python, "\"doc\": open(\"/tmp/b.txt\", \"rb\")"),
            (
                CodeLang::NodeJs,
                "form.append(\"doc\", fs.createReadStream(\"/tmp/b.txt\"))",
            ),
            (CodeLang::Go, "writer.CreateFormFile(`doc`"),
            (CodeLang::Php, "'doc' => new CURLFile('/tmp/b.txt')"),
            (CodeLang::Rust, ".file(\"doc\", \"/tmp/b.txt\")?"),
        ];
        for (lang, needle) in &expect_parts {
            let code = code_for(lang, &s);
            assert!(code.contains(needle), "{lang:?}: {code}");
            assert!(code.contains("name"), "{lang:?}: {code}");
        }
        let js = code_for(&CodeLang::JavaScript, &s);
        assert!(js.contains("browsers cannot read local paths"), "{js}");
        assert!(js.contains("formData.append(\"name\", \"a\")"), "{js}");
    }

    #[test]
    fn inherited_auth_is_exported() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.auth_type = HttpAuthType::InheritParent;
        s.saved_workspace_id = Some("ws".into());
        s.workspaces = vec![crate::http_collection::HttpWorkspace {
            id: "ws".into(),
            auth: Some(crate::http_collection::ParentAuth {
                auth_type: HttpAuthType::BearerToken,
                bearer_token: "T".into(),
                ..Default::default()
            }),
            ..Default::default()
        }];
        let code = code_for(&CodeLang::Curl, &s);
        assert!(code.contains("Authorization: Bearer T"), "{code}");
    }

    #[test]
    fn generates_go_with_query_params() {
        let mut s = fresh();
        s.url = "https://api.example.com/search".to_string();
        s.method = HttpMethod::GET;
        s.params.push(("q".to_string(), "rust".to_string(), true));
        let code = code_for(&CodeLang::Go, &s);
        assert!(code.contains("package main"));
        assert!(code.contains("net/http"));
        assert!(code.contains("api.example.com/search?q=rust"));
    }

    #[test]
    fn generates_php_with_headers() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.method = HttpMethod::GET;
        s.headers
            .push(("Accept".to_string(), "application/json".to_string(), true));
        let code = code_for(&CodeLang::Php, &s);
        assert!(code.contains("curl_init()"));
        assert!(code.contains("'Accept: application/json'"));
    }

    #[test]
    fn generates_rust_reqwest_with_json_body() {
        let mut s = fresh();
        s.url = "https://api.example.com/users".to_string();
        s.method = HttpMethod::POST;
        s.body_type = HttpBodyType::Json;
        s.body_text = r#"{"name":"Jayuda"}"#.to_string();
        let code = code_for(&CodeLang::Rust, &s);
        assert!(code.contains("use reqwest::blocking::Client"));
        assert!(code.contains("client.post(\"https://api.example.com/users\")"));
        assert!(code.contains(".header(\"Content-Type\", \"application/json\")"));
        assert!(code.contains(r#"{"name":"Jayuda"}"#));
    }

    #[test]
    fn generates_rust_reqwest_with_basic_auth() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.auth_type = HttpAuthType::BasicAuth;
        s.basic_user = "alice".to_string();
        s.basic_pass = "secret".to_string();
        let code = code_for(&CodeLang::Rust, &s);
        assert!(code.contains(".basic_auth(\"alice\", Some(\"secret\"))"));
    }

    #[test]
    fn disabled_rows_are_excluded_from_every_language() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.headers
            .push(("X-Off".to_string(), "nope".to_string(), false));
        s.params
            .push(("off".to_string(), "nope".to_string(), false));
        for lang in CodeLang::all() {
            let code = code_for(&lang, &s);
            assert!(!code.contains("X-Off"), "{lang:?} leaked a disabled header");
            assert!(
                !code.contains("nope"),
                "{lang:?} leaked a disabled param/value"
            );
        }
    }

    #[test]
    fn stream_kinds_export_websocat_and_curl_n() {
        let mut s = fresh();
        s.kind = RequestKind::WebSocket;
        s.url = "https://h.test/socket".into();
        s.headers = vec![("X-A".into(), "1".into(), true)];
        let ws = code_for(&CodeLang::Curl, &s);
        assert!(ws.contains("websocat"), "{ws}");
        assert!(ws.contains("-H 'X-A: 1'"), "{ws}");
        assert!(ws.contains("'wss://h.test/socket'"), "{ws}");
        assert!(code_for(&CodeLang::Python, &s).contains("cURL tab"));

        s.kind = RequestKind::Sse;
        let sse = code_for(&CodeLang::Curl, &s);
        assert!(sse.starts_with("curl -N"), "{sse}");
        assert!(sse.contains("Accept: text/event-stream"), "{sse}");
        assert!(sse.contains("'https://h.test/socket'"), "{sse}");
        assert!(code_for(&CodeLang::Go, &s).contains("cURL tab"));
    }

    #[test]
    fn binary_body_without_file_emits_note() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.method = HttpMethod::POST;
        s.body_type = HttpBodyType::BinaryFile;
        for lang in CodeLang::all() {
            let code = code_for(&lang, &s);
            assert!(
                code.contains("no file chosen"),
                "{lang:?} missing no-file note"
            );
        }
    }

    #[test]
    fn internal_token_becomes_header_in_every_lang() {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.auth_type = HttpAuthType::InternalToken;
        s.auth.internal_token = "svc-123".to_string();
        for lang in CodeLang::all() {
            let code = code_for(&lang, &s);
            assert!(code.contains("X-Internal-Token"), "{lang:?}: {code}");
            assert!(code.contains("svc-123"), "{lang:?}: {code}");
        }
    }

    const AUTH_KINDS: [HttpAuthType; 10] = [
        HttpAuthType::BearerToken,
        HttpAuthType::BasicAuth,
        HttpAuthType::ApiKey,
        HttpAuthType::DigestAuth,
        HttpAuthType::JwtBearer,
        HttpAuthType::InternalToken,
        HttpAuthType::OAuth1,
        HttpAuthType::OAuth2,
        HttpAuthType::AwsSignature,
        HttpAuthType::NtlmAuth,
    ];

    /// Request dengan isian auth lengkap untuk semua jenis.
    fn with_auth(kind: HttpAuthType) -> HttpClientState {
        let mut s = fresh();
        s.url = "https://api.example.com/x".to_string();
        s.auth_type = kind;
        s.bearer_token = "BEARER-SECRET".into();
        s.basic_user = "alice".into();
        s.basic_pass = "PASS-SECRET".into();
        s.api_key_name = "X-Key".into();
        s.api_key_value = "KEY-SECRET".into();
        s.api_key_in_header = true;
        let a = &mut s.auth;
        a.internal_token = "INTERNAL-SECRET".into();
        a.oauth2_access_token = "ACCESS-SECRET".into();
        a.jwt_secret = "JWT-SECRET".into();
        a.oauth1_consumer_key = "ck".into();
        a.oauth1_consumer_secret = "CS-SECRET".into();
        a.aws_access_key = "AKID".into();
        a.aws_secret_key = "AWS-SECRET".into();
        a.aws_region = "ap-southeast-1".into();
        a.aws_service = "execute-api".into();
        a.ntlm_domain = "CORP".into();
        s
    }

    #[test]
    fn every_auth_type_exports_in_every_language() {
        for kind in AUTH_KINDS {
            for lang in CodeLang::all() {
                for mode in [SecretMode::Placeholders, SecretMode::Inline] {
                    let code = generate(&lang, &with_auth(kind.clone()), mode);
                    assert!(!code.trim().is_empty(), "{kind:?} {lang:?}");
                    assert!(
                        !code.contains("not yet supported"),
                        "{kind:?} {lang:?}: {code}"
                    );
                }
            }
        }
    }

    #[test]
    fn placeholders_never_inline_secrets() {
        for kind in AUTH_KINDS {
            for lang in CodeLang::all() {
                let code = generate(&lang, &with_auth(kind.clone()), SecretMode::Placeholders);
                for secret in [
                    "BEARER-SECRET",
                    "PASS-SECRET",
                    "KEY-SECRET",
                    "INTERNAL-SECRET",
                    "JWT-SECRET",
                    "CS-SECRET",
                    "AWS-SECRET",
                    "ACCESS-SECRET",
                ] {
                    assert!(!code.contains(secret), "{kind:?} {lang:?}: {code}");
                }
                if kind == HttpAuthType::BearerToken {
                    assert!(code.contains("YOUR_BEARER_TOKEN"), "{lang:?}: {code}");
                }
                assert!(
                    code.contains("Include secrets"),
                    "{kind:?} {lang:?}: {code}"
                );
            }
        }
        let code = generate(
            &CodeLang::Curl,
            &with_auth(HttpAuthType::BearerToken),
            SecretMode::Inline,
        );
        assert!(code.contains("BEARER-SECRET"), "{code}");
        assert!(code.contains("secrets in plain text"), "{code}");
        // Tanpa rahasia, tanpa catatan.
        let mut plain = fresh();
        plain.url = "https://api.example.com/x".into();
        let code = generate(&CodeLang::Curl, &plain, SecretMode::Placeholders);
        assert!(!code.contains("Include secrets"), "{code}");
    }

    #[test]
    fn curl_digest_and_ntlm_flags() {
        let code = code_for(&CodeLang::Curl, &with_auth(HttpAuthType::DigestAuth));
        assert!(code.contains("--digest -u 'alice:PASS-SECRET'"), "{code}");
        let code = code_for(&CodeLang::Curl, &with_auth(HttpAuthType::NtlmAuth));
        assert!(
            code.contains("--ntlm -u 'CORP\\alice:PASS-SECRET'"),
            "{code}"
        );
    }

    #[test]
    fn python_digest_uses_requests_auth() {
        let code = code_for(&CodeLang::Python, &with_auth(HttpAuthType::DigestAuth));
        assert!(
            code.contains("from requests.auth import HTTPDigestAuth"),
            "{code}"
        );
        assert!(
            code.contains("auth=HTTPDigestAuth(\"alice\", \"PASS-SECRET\")"),
            "{code}"
        );
        let code = code_for(&CodeLang::Python, &with_auth(HttpAuthType::NtlmAuth));
        assert!(code.contains("HttpNtlmAuth(\"CORP\\\\alice\""), "{code}");
        for lang in [
            CodeLang::JavaScript,
            CodeLang::NodeJs,
            CodeLang::Go,
            CodeLang::Rust,
        ] {
            let code = code_for(&lang, &with_auth(HttpAuthType::DigestAuth));
            assert!(code.contains("needs a handshake"), "{lang:?}: {code}");
        }
        let go = code_for(&CodeLang::Go, &with_auth(HttpAuthType::DigestAuth));
        assert!(go.contains("github.com/icholy/digest"), "{go}");
        let rs = code_for(&CodeLang::Rust, &with_auth(HttpAuthType::NtlmAuth));
        assert!(rs.contains("curl --ntlm"), "{rs}");
    }

    #[test]
    fn php_ntlm_sets_curlauth() {
        let code = code_for(&CodeLang::Php, &with_auth(HttpAuthType::NtlmAuth));
        assert!(code.contains("CURLOPT_HTTPAUTH => CURLAUTH_NTLM"), "{code}");
        assert!(
            code.contains("CURLOPT_USERPWD => 'CORP\\\\alice:PASS-SECRET'"),
            "{code}"
        );
        let code = code_for(&CodeLang::Php, &with_auth(HttpAuthType::DigestAuth));
        assert!(code.contains("CURLAUTH_DIGEST"), "{code}");
    }

    #[test]
    fn aws_curl_uses_aws_sigv4_flag() {
        let mut s = with_auth(HttpAuthType::AwsSignature);
        s.auth.aws_session_token = "SESSION-SECRET".into();
        let code = code_for(&CodeLang::Curl, &s);
        assert!(
            code.contains("--aws-sigv4 'aws:amz:ap-southeast-1:execute-api'"),
            "{code}"
        );
        assert!(code.contains("--user 'AKID:AWS-SECRET'"), "{code}");
        assert!(
            code.contains("x-amz-security-token: SESSION-SECRET"),
            "{code}"
        );
        assert!(!code.contains("AWS4-HMAC-SHA256"), "{code}");
    }

    #[test]
    fn aws_python_has_signed_headers_and_expiry_comment() {
        let code = code_for(&CodeLang::Python, &with_auth(HttpAuthType::AwsSignature));
        assert!(code.contains("x-amz-date"), "{code}");
        assert!(code.contains("AWS4-HMAC-SHA256"), "{code}");
        assert!(code.contains("\"authorization\""), "{code}");
        assert!(code.contains("15 minutes"), "{code}");
        let oauth1 = code_for(&CodeLang::Go, &with_auth(HttpAuthType::OAuth1));
        assert!(oauth1.contains("OAuth oauth_consumer_key"), "{oauth1}");
        assert!(oauth1.contains("signature expires"), "{oauth1}");
    }

    #[test]
    fn oauth2_without_token_reads_env_everywhere() {
        let mut s = with_auth(HttpAuthType::OAuth2);
        s.auth.oauth2_access_token.clear();
        s.auth.oauth2_grant = crate::http_auth::OAuth2Grant::ClientCredentials;
        s.auth.oauth2_token_url = "https://auth.example.com/token".into();
        s.auth.oauth2_client_id = "cid".into();
        s.auth.oauth2_client_secret = "CLIENT-SECRET".into();
        let expect = [
            (CodeLang::Curl, "$ACCESS_TOKEN"),
            (CodeLang::Python, "os.environ[\"ACCESS_TOKEN\"]"),
            (CodeLang::JavaScript, "ACCESS_TOKEN"),
            (CodeLang::NodeJs, "process.env.ACCESS_TOKEN"),
            (CodeLang::Go, "os.Getenv(\"ACCESS_TOKEN\")"),
            (CodeLang::Php, "getenv('ACCESS_TOKEN')"),
            (CodeLang::Rust, "std::env::var(\"ACCESS_TOKEN\")"),
        ];
        for (lang, needle) in &expect {
            let code = generate(lang, &s, SecretMode::Placeholders);
            assert!(code.contains(needle), "{lang:?}: {code}");
            assert!(!code.contains("CLIENT-SECRET"), "{lang:?}: {code}");
        }
        let curl = generate(&CodeLang::Curl, &s, SecretMode::Placeholders);
        assert!(curl.contains("ACCESS_TOKEN=$(curl -s -X POST"), "{curl}");
        assert!(curl.contains("grant_type=client_credentials"), "{curl}");
        assert!(curl.contains("jq -r .access_token"), "{curl}");
        s.auth.oauth2_grant = crate::http_auth::OAuth2Grant::AuthorizationCode;
        let py = generate(&CodeLang::Python, &s, SecretMode::Placeholders);
        assert!(py.contains("Get New Access Token"), "{py}");
    }

    #[test]
    fn placeholders_mask_user_headers_params_form_and_url() {
        let mut s = fresh();
        s.method = HttpMethod::POST;
        s.url = "https://bob:hunter2@api.example.com/x?token=URL-SECRET&page=2".into();
        s.headers = vec![
            ("Authorization".into(), "Bearer HDR-SECRET".into(), true),
            ("Cookie".into(), "sid=COOKIE-SECRET".into(), true),
            ("X-Api-Key".into(), "KEY-SECRET".into(), true),
            ("X-Ref".into(), "{{API_TOKEN}}".into(), true),
            ("X-Trace".into(), "abc".into(), true),
        ];
        s.params = vec![("api_key".into(), "PARAM-SECRET".into(), true)];
        s.body_type = HttpBodyType::UrlEncoded;
        s.form_data = vec![
            ("username".into(), "alice".into(), true),
            ("password".into(), "FORM-SECRET".into(), true),
        ];
        for lang in [CodeLang::Curl, CodeLang::Python, CodeLang::Go] {
            let code = generate(&lang, &s, SecretMode::Placeholders);
            for leaked in [
                "HDR-SECRET",
                "COOKIE-SECRET",
                "KEY-SECRET",
                "PARAM-SECRET",
                "FORM-SECRET",
                "URL-SECRET",
                "hunter2",
            ] {
                assert!(!code.contains(leaked), "{lang:?} leaked {leaked}: {code}");
            }
            assert!(
                code.contains("Bearer YOUR_AUTHORIZATION"),
                "{lang:?}: {code}"
            );
            assert!(code.contains("YOUR_X_API_KEY"), "{lang:?}: {code}");
            assert!(code.contains("YOUR_COOKIE"), "{lang:?}: {code}");
            assert!(code.contains("api_key=YOUR_API_KEY"), "{lang:?}: {code}");
            assert!(code.contains("token=YOUR_TOKEN"), "{lang:?}: {code}");
            assert!(code.contains("YOUR_URL_CREDENTIALS@"), "{lang:?}: {code}");
            // Nilai biasa dan rujukan variabel tetap.
            assert!(code.contains("page=2"), "{lang:?}: {code}");
            assert!(code.contains("abc"), "{lang:?}: {code}");
            assert!(code.contains("alice"), "{lang:?}: {code}");
            assert!(code.contains("{{API_TOKEN}}"), "{lang:?}: {code}");
            assert!(code.contains("Include secrets"), "{lang:?}: {code}");
        }
        // Inline: nilai asli ditulis, dengan peringatan.
        let code = generate(&CodeLang::Curl, &s, SecretMode::Inline);
        for value in [
            "HDR-SECRET",
            "KEY-SECRET",
            "FORM-SECRET",
            "URL-SECRET",
            "hunter2",
        ] {
            assert!(code.contains(value), "{value}: {code}");
        }
        assert!(code.contains("secrets in plain text"), "{code}");
    }

    #[test]
    fn placeholders_do_not_substitute_secret_variables() {
        let mut s = fresh();
        s.url = "https://{{HOST}}/v1/{{API_KEY}}/{{region}}".into();
        s.env_vars.insert("HOST".into(), "api.example.com".into());
        s.env_vars.insert("API_KEY".into(), "ENV-SECRET".into());
        s.env_vars.insert("region".into(), "MARKED-SECRET".into());
        s.env_secret_keys.insert("region".into());
        let code = generate(&CodeLang::Curl, &s, SecretMode::Placeholders);
        assert!(
            code.contains("https://api.example.com/v1/{{API_KEY}}/{{region}}"),
            "{code}"
        );
        assert!(!code.contains("ENV-SECRET"), "{code}");
        assert!(!code.contains("MARKED-SECRET"), "{code}");
        assert!(code.contains("Include secrets"), "{code}");
        let code = generate(&CodeLang::Curl, &s, SecretMode::Inline);
        assert!(
            code.contains("https://api.example.com/v1/ENV-SECRET/MARKED-SECRET"),
            "{code}"
        );
    }
}
