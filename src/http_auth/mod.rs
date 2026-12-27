//! Autentikasi request HTTP client (headless).
//!
//! Field lama (`bearer_token`, `basic_user`, `basic_pass`, `api_key_*`) tetap
//! ada di `HttpClientState`/`SavedRequest`; field untuk jenis auth lain
//! dikumpulkan di [`HttpAuthExtra`] supaya cukup satu field baru yang ikut
//! disalin, disimpan, dan disinkronkan.
//!
//! Digest dan NTLM memakai ulang `basic_user`/`basic_pass` sebagai kredensial,
//! sehingga berpindah jenis auth tidak menghapus isian user.

pub mod digest;
pub mod ntlm;
pub mod oauth2;
pub mod oauth2_code;
pub mod oauth_job;
pub mod sign;

use crate::http_send::RequestSpec;
use crate::models::structs::HttpAuthType;
use base64::Engine;
use serde::{Deserialize, Serialize};

/// Nama header bawaan untuk auth X-Internal-Token.
pub const DEFAULT_INTERNAL_HEADER: &str = "X-Internal-Token";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum JwtAlgorithm {
    #[default]
    HS256,
    HS384,
    HS512,
    RS256,
    RS384,
    RS512,
    ES256,
    ES384,
}

impl JwtAlgorithm {
    pub const ALL: [JwtAlgorithm; 8] = [
        Self::HS256,
        Self::HS384,
        Self::HS512,
        Self::RS256,
        Self::RS384,
        Self::RS512,
        Self::ES256,
        Self::ES384,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::HS256 => "HS256",
            Self::HS384 => "HS384",
            Self::HS512 => "HS512",
            Self::RS256 => "RS256",
            Self::RS384 => "RS384",
            Self::RS512 => "RS512",
            Self::ES256 => "ES256",
            Self::ES384 => "ES384",
        }
    }

    /// Dari label ("RS256" dst.), untuk import koleksi.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|a| a.label().eq_ignore_ascii_case(label.trim()))
    }

    /// true untuk RS*/ES*: kuncinya private key PEM, bukan secret HMAC.
    pub fn is_asymmetric(self) -> bool {
        !matches!(self, Self::HS256 | Self::HS384 | Self::HS512)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OAuth1Method {
    #[default]
    HmacSha1,
    HmacSha256,
    Plaintext,
}

impl OAuth1Method {
    pub const ALL: [OAuth1Method; 3] = [Self::HmacSha1, Self::HmacSha256, Self::Plaintext];

    pub fn label(self) -> &'static str {
        match self {
            Self::HmacSha1 => "HMAC-SHA1",
            Self::HmacSha256 => "HMAC-SHA256",
            Self::Plaintext => "PLAINTEXT",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OAuth2Grant {
    /// Access token diisi manual (atau hasil "Get token" di tool lain).
    #[default]
    Manual,
    ClientCredentials,
    Password,
    /// Login lewat browser dengan callback loopback (PKCE S256 bawaan).
    AuthorizationCode,
}

impl OAuth2Grant {
    pub const ALL: [OAuth2Grant; 4] = [
        Self::Manual,
        Self::ClientCredentials,
        Self::Password,
        Self::AuthorizationCode,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Access token (manual)",
            Self::ClientCredentials => "Client Credentials",
            Self::Password => "Password Credentials",
            Self::AuthorizationCode => "Authorization Code (PKCE)",
        }
    }
}

/// Redirect URI bawaan untuk grant authorization code.
pub const DEFAULT_CALLBACK_URL: &str = "http://127.0.0.1:8765/callback";

/// Konfigurasi auth di luar Bearer/Basic/API Key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HttpAuthExtra {
    // ── X-Internal-Token ──────────────────────────────────────────────────
    /// Nama header; kosong berarti [`DEFAULT_INTERNAL_HEADER`].
    pub internal_header: String,
    pub internal_token: String,

    // ── JWT Bearer ────────────────────────────────────────────────────────
    pub jwt_algorithm: JwtAlgorithm,
    /// Secret HMAC (HS*) atau private key PEM (RS*/ES*). Kosong berarti
    /// `bearer_token` dikirim apa adanya.
    pub jwt_secret: String,
    pub jwt_secret_base64: bool,
    /// Payload JSON yang ditandatangani.
    pub jwt_payload: String,
    /// Prefix header Authorization; kosong berarti `Bearer`.
    pub jwt_prefix: String,
    /// Key ID di header JWT; kosong berarti tanpa `kid`.
    pub jwt_kid: String,

    // ── OAuth 1.0 ─────────────────────────────────────────────────────────
    pub oauth1_consumer_key: String,
    pub oauth1_consumer_secret: String,
    pub oauth1_token: String,
    pub oauth1_token_secret: String,
    pub oauth1_method: OAuth1Method,
    pub oauth1_realm: String,

    // ── OAuth 2.0 ─────────────────────────────────────────────────────────
    pub oauth2_grant: OAuth2Grant,
    pub oauth2_access_token: String,
    /// Prefix header Authorization; kosong berarti `Bearer`.
    pub oauth2_prefix: String,
    pub oauth2_token_url: String,
    pub oauth2_client_id: String,
    pub oauth2_client_secret: String,
    pub oauth2_username: String,
    pub oauth2_password: String,
    pub oauth2_scope: String,
    /// true = client id/secret dikirim di body, false = header Basic.
    pub oauth2_client_auth_in_body: bool,
    /// Halaman login provider (grant authorization code).
    pub oauth2_auth_url: String,
    /// Redirect URI loopback; kosong berarti [`DEFAULT_CALLBACK_URL`].
    pub oauth2_callback_url: String,
    /// false = PKCE S256 aktif (bawaan).
    pub oauth2_disable_pkce: bool,
    /// Refresh token dari provider; rahasia.
    pub oauth2_refresh_token: String,
    /// Waktu kedaluwarsa access token (unix detik); 0 = tidak diketahui.
    pub oauth2_expires_at: i64,

    // ── AWS Signature v4 ──────────────────────────────────────────────────
    pub aws_access_key: String,
    pub aws_secret_key: String,
    pub aws_session_token: String,
    pub aws_region: String,
    pub aws_service: String,

    // ── NTLM (user/password memakai basic_user/basic_pass) ────────────────
    pub ntlm_domain: String,
    pub ntlm_workstation: String,
}

impl HttpAuthExtra {
    /// Field rahasia beserta nama stabilnya untuk keychain.
    pub fn secret_fields_mut(&mut self) -> [(&'static str, &mut String); 10] {
        [
            ("internal_token", &mut self.internal_token),
            ("jwt_secret", &mut self.jwt_secret),
            ("oauth1_consumer_secret", &mut self.oauth1_consumer_secret),
            ("oauth1_token_secret", &mut self.oauth1_token_secret),
            ("oauth2_access_token", &mut self.oauth2_access_token),
            ("oauth2_client_secret", &mut self.oauth2_client_secret),
            ("oauth2_password", &mut self.oauth2_password),
            ("oauth2_refresh_token", &mut self.oauth2_refresh_token),
            ("aws_secret_key", &mut self.aws_secret_key),
            ("aws_session_token", &mut self.aws_session_token),
        ]
    }

    /// Nama field rahasia (untuk menghapus secret saat koneksi dihapus).
    pub const SECRET_FIELD_NAMES: [&'static str; 10] = [
        "internal_token",
        "jwt_secret",
        "oauth1_consumer_secret",
        "oauth1_token_secret",
        "oauth2_access_token",
        "oauth2_client_secret",
        "oauth2_password",
        "oauth2_refresh_token",
        "aws_secret_key",
        "aws_session_token",
    ];

    /// Terapkan `f` (substitusi `{{var}}`) ke semua field teks.
    pub fn map_text(&mut self, f: impl Fn(&str) -> String) {
        for s in [
            &mut self.internal_header,
            &mut self.internal_token,
            &mut self.jwt_secret,
            &mut self.jwt_payload,
            &mut self.jwt_prefix,
            &mut self.jwt_kid,
            &mut self.oauth1_consumer_key,
            &mut self.oauth1_consumer_secret,
            &mut self.oauth1_token,
            &mut self.oauth1_token_secret,
            &mut self.oauth1_realm,
            &mut self.oauth2_access_token,
            &mut self.oauth2_prefix,
            &mut self.oauth2_token_url,
            &mut self.oauth2_client_id,
            &mut self.oauth2_client_secret,
            &mut self.oauth2_username,
            &mut self.oauth2_password,
            &mut self.oauth2_scope,
            &mut self.oauth2_auth_url,
            &mut self.oauth2_callback_url,
            &mut self.aws_access_key,
            &mut self.aws_secret_key,
            &mut self.aws_session_token,
            &mut self.aws_region,
            &mut self.aws_service,
            &mut self.ntlm_domain,
            &mut self.ntlm_workstation,
        ] {
            *s = f(s);
        }
    }

    pub fn internal_header_name(&self) -> &str {
        let h = self.internal_header.trim();
        if h.is_empty() {
            DEFAULT_INTERNAL_HEADER
        } else {
            h
        }
    }
}

fn prefix_or_bearer(prefix: &str) -> &str {
    let p = prefix.trim();
    if p.is_empty() { "Bearer" } else { p }
}

/// Gabungkan prefix dan token; prefix kosong berarti `Bearer` (perilaku lama).
fn authorization(prefix: &str, token: &str) -> String {
    format!("{} {}", prefix_or_bearer(prefix), token.trim())
}

/// Header auth yang tidak butuh request lain atau isi request final:
/// Bearer, JWT, Basic, API Key (header), X-Internal-Token, dan OAuth 2.0
/// dengan access token yang sudah ada.
pub fn static_headers(spec: &RequestSpec) -> Result<Vec<(String, String)>, String> {
    let a = &spec.auth;
    let headers = match spec.auth_type {
        HttpAuthType::BearerToken => {
            vec![(
                "Authorization".into(),
                authorization("", &spec.bearer_token),
            )]
        }
        HttpAuthType::JwtBearer => {
            let token = if a.jwt_secret.is_empty() {
                spec.bearer_token.trim().to_string()
            } else {
                sign::jwt_sign(
                    a.jwt_algorithm,
                    &a.jwt_secret,
                    a.jwt_secret_base64,
                    &a.jwt_payload,
                    &a.jwt_kid,
                )?
            };
            vec![("Authorization".into(), authorization(&a.jwt_prefix, &token))]
        }
        HttpAuthType::BasicAuth => {
            let raw = format!("{}:{}", spec.basic_user, spec.basic_pass);
            let enc = base64::engine::general_purpose::STANDARD.encode(raw);
            vec![("Authorization".into(), format!("Basic {enc}"))]
        }
        HttpAuthType::ApiKey if spec.api_key_in_header && !spec.api_key_name.is_empty() => {
            vec![(spec.api_key_name.clone(), spec.api_key_value.clone())]
        }
        HttpAuthType::InternalToken => vec![(
            a.internal_header_name().to_string(),
            a.internal_token.trim().to_string(),
        )],
        HttpAuthType::OAuth2 if !a.oauth2_access_token.trim().is_empty() => vec![(
            "Authorization".into(),
            authorization(&a.oauth2_prefix, &a.oauth2_access_token),
        )],
        _ => Vec::new(),
    };
    Ok(headers)
}

/// Kirim request dengan auth yang dipilih. Jenis yang butuh handshake
/// (Digest, NTLM) atau token dari server (OAuth 2.0) ditangani di sini;
/// yang lain cukup header statis atau tanda tangan atas request final.
/// Galat reqwest dipetakan lewat `settings` (timeout, batas redirect).
/// Token OAuth 2.0 baru hasil refresh selama satu kirim; UI menuliskannya
/// kembali ke tab atau ke folder/collection sumber auth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthUpdate {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix detik; 0 = tidak diketahui.
    pub expires_at: i64,
}

/// Response beserta token baru bila ada refresh.
pub struct Executed {
    pub response: reqwest::Response,
    pub oauth_update: Option<OAuthUpdate>,
}

impl Executed {
    fn plain(response: reqwest::Response) -> Self {
        Self {
            response,
            oauth_update: None,
        }
    }
}

/// Pasang hasil refresh ke salinan auth; refresh token lama dipertahankan
/// bila provider tidak mengirim yang baru.
fn apply_token_set(a: &mut HttpAuthExtra, set: oauth2_code::TokenSet) -> OAuthUpdate {
    a.oauth2_access_token = set.access_token;
    if let Some(rt) = set.refresh_token {
        a.oauth2_refresh_token = rt;
    }
    a.oauth2_expires_at = set.expires_at.unwrap_or(0);
    OAuthUpdate {
        access_token: a.oauth2_access_token.clone(),
        refresh_token: a.oauth2_refresh_token.clone(),
        expires_at: a.oauth2_expires_at,
    }
}

/// Kirim request OAuth 2.0: refresh sebelum kirim bila token (hampir)
/// kedaluwarsa, ambil token client credentials/password bila kosong, dan
/// refresh sekali lalu kirim ulang bila server menjawab 401.
async fn execute_oauth2(
    client: &reqwest::Client,
    spec: &RequestSpec,
    settings: &crate::http_client_config::ClientSettings,
) -> Result<Executed, String> {
    use crate::http_send::build_request;
    let map_err = |e: reqwest::Error| crate::http_client_config::describe_send_error(&e, settings);
    // Token endpoint memakai aturan TLS/proxy milik host-nya sendiri.
    let token_client = || -> Result<reqwest::Client, String> {
        settings
            .builder_for(spec.auth.oauth2_token_url.trim())?
            .build()
            .map_err(|e| format!("Could not build the HTTP client: {e}"))
    };
    let refresh_failed =
        |e: String| format!("Refreshing the OAuth 2.0 token failed: {e}. Sign in again.");
    let now = chrono::Utc::now().timestamp();
    let mut spec = spec.clone();
    let mut update = None;
    let has_refresh = |a: &HttpAuthExtra| {
        !a.oauth2_refresh_token.trim().is_empty() && !a.oauth2_token_url.trim().is_empty()
    };

    let stale = oauth2_code::needs_refresh(&spec.auth, now)
        || (spec.auth.oauth2_access_token.trim().is_empty() && has_refresh(&spec.auth));
    if stale {
        let set = oauth2_code::refresh(&token_client()?, &spec.auth, now)
            .await
            .map_err(refresh_failed)?;
        update = Some(apply_token_set(&mut spec.auth, set));
    }
    if spec.auth.oauth2_access_token.trim().is_empty() {
        let token = oauth2::access_token(&token_client()?, &spec.auth).await?;
        spec.auth.oauth2_access_token = token;
    }

    let req = build_request(client, &spec, &[])?;
    let response = client.execute(req).await.map_err(map_err)?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED
        && update.is_none()
        && has_refresh(&spec.auth)
    {
        let set = oauth2_code::refresh(&token_client()?, &spec.auth, now)
            .await
            .map_err(refresh_failed)?;
        update = Some(apply_token_set(&mut spec.auth, set));
        // Spec disusun ulang, jadi body file dibuka lagi.
        let req = build_request(client, &spec, &[])?;
        let response = client.execute(req).await.map_err(map_err)?;
        return Ok(Executed {
            response,
            oauth_update: update,
        });
    }
    Ok(Executed {
        response,
        oauth_update: update,
    })
}

pub async fn execute(
    client: &reqwest::Client,
    spec: &RequestSpec,
    settings: &crate::http_client_config::ClientSettings,
) -> Result<Executed, String> {
    use crate::http_send::build_request;
    let map_err = |e: reqwest::Error| crate::http_client_config::describe_send_error(&e, settings);
    let response = match spec.auth_type {
        HttpAuthType::OAuth2 => return execute_oauth2(client, spec, settings).await,
        HttpAuthType::OAuth1 => {
            let mut req = build_request(client, spec, &[])?;
            let form = if matches!(
                spec.body_type,
                crate::models::structs::HttpBodyType::UrlEncoded
            ) {
                spec.form_data.clone()
            } else {
                Vec::new()
            };
            let header = sign::oauth1_header(
                &spec.auth,
                req.method().as_str(),
                req.url(),
                &form,
                &sign::OAuth1Nonce::fresh(),
            );
            insert_header(&mut req, "Authorization", &header)?;
            client.execute(req).await.map_err(map_err)
        }
        HttpAuthType::AwsSignature => {
            let mut req = build_request(client, spec, &[])?;
            let body = req.body().map(|b| b.as_bytes());
            let body = match body {
                Some(Some(bytes)) => Some(bytes.to_vec()),
                Some(None) => None, // stream (multipart): UNSIGNED-PAYLOAD
                None => Some(Vec::new()),
            };
            let headers = sign::aws_sigv4(
                &spec.auth,
                req.method().as_str(),
                req.url(),
                body.as_deref(),
                chrono::Utc::now(),
            )?;
            for (k, v) in headers {
                insert_header(&mut req, &k, &v)?;
            }
            client.execute(req).await.map_err(map_err)
        }
        HttpAuthType::DigestAuth => digest::execute(client, spec, &map_err).await,
        HttpAuthType::NtlmAuth => {
            ntlm::execute(settings.builder_for(&spec.full_url())?, spec, &map_err).await
        }
        _ => {
            let req = build_request(client, spec, &[])?;
            client.execute(req).await.map_err(map_err)
        }
    };
    response.map(Executed::plain)
}

pub(crate) fn insert_header(req: &mut reqwest::Request, k: &str, v: &str) -> Result<(), String> {
    let name = reqwest::header::HeaderName::from_bytes(k.as_bytes())
        .map_err(|e| format!("Invalid header name '{k}': {e}"))?;
    let value = reqwest::header::HeaderValue::from_str(v)
        .map_err(|e| format!("Invalid value for header '{k}': {e}"))?;
    req.headers_mut().insert(name, value);
    Ok(())
}

/// Ringkasan auth untuk teks yang keluar dari aplikasi (AI, daftar endpoint):
/// tidak pernah memuat nilai rahasia.
pub fn redacted_summary(
    auth_type: &HttpAuthType,
    extra: &HttpAuthExtra,
    redacted: &str,
) -> Option<String> {
    Some(match auth_type {
        HttpAuthType::InternalToken => {
            format!("Header `{}` ({redacted})", extra.internal_header_name())
        }
        HttpAuthType::DigestAuth => format!("Digest auth (user and password {redacted})"),
        HttpAuthType::JwtBearer if !extra.jwt_secret.is_empty() => format!(
            "JWT signed with {} ({redacted})",
            extra.jwt_algorithm.label()
        ),
        HttpAuthType::OAuth1 => format!("OAuth 1.0 {} ({redacted})", extra.oauth1_method.label()),
        HttpAuthType::OAuth2 => format!("OAuth 2.0 {} ({redacted})", extra.oauth2_grant.label()),
        HttpAuthType::AwsSignature => format!(
            "AWS Signature v4, region `{}`, service `{}` ({redacted})",
            extra.aws_region, extra.aws_service
        ),
        HttpAuthType::NtlmAuth => format!("NTLM (user and password {redacted})"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(auth_type: HttpAuthType) -> RequestSpec {
        RequestSpec {
            url: "http://h/x".into(),
            auth_type,
            ..Default::default()
        }
    }

    #[test]
    fn internal_token_uses_default_header() {
        let mut s = spec(HttpAuthType::InternalToken);
        s.auth.internal_token = " abc ".into();
        assert_eq!(
            static_headers(&s).unwrap(),
            vec![("X-Internal-Token".to_string(), "abc".to_string())]
        );
        s.auth.internal_header = "X-Service-Token".into();
        assert_eq!(static_headers(&s).unwrap()[0].0, "X-Service-Token");
    }

    #[test]
    fn jwt_without_secret_falls_back_to_token() {
        let mut s = spec(HttpAuthType::JwtBearer);
        s.bearer_token = "pre.made.jwt".into();
        assert_eq!(static_headers(&s).unwrap()[0].1, "Bearer pre.made.jwt");
    }

    #[test]
    fn oauth2_manual_token_uses_prefix() {
        let mut s = spec(HttpAuthType::OAuth2);
        s.auth.oauth2_access_token = "tok".into();
        s.auth.oauth2_prefix = "Token".into();
        assert_eq!(static_headers(&s).unwrap()[0].1, "Token tok");
    }

    #[test]
    fn basic_header_is_base64() {
        let mut s = spec(HttpAuthType::BasicAuth);
        s.basic_user = "Aladdin".into();
        s.basic_pass = "open sesame".into();
        assert_eq!(
            static_headers(&s).unwrap()[0].1,
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
    }

    /// Server HTTP mini: tiap koneksi dilayani `script` yang menerima header
    /// request mentah dan mengembalikan response; mengirim semua request yang
    /// diterima (beserta nomor koneksinya) lewat channel.
    fn serve(replies: Vec<&'static str>) -> (String, std::sync::mpsc::Receiver<(usize, String)>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/res?q=1", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            for (conn_no, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut head = String::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        if line == "\r\n" {
                            break;
                        }
                        head.push_str(&line);
                    }
                    if head.is_empty() {
                        break;
                    }
                    let _ = tx.send((conn_no, head));
                    let Some(reply) = replies.next() else { return };
                    let _ = stream.write_all(reply.as_bytes());
                }
            }
        });
        (url, rx)
    }

    fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

    #[test]
    fn sends_internal_token_header() {
        let (url, rx) = serve(vec![OK]);
        let mut s = spec(HttpAuthType::InternalToken);
        s.url = url;
        s.auth.internal_token = "svc-secret".into();
        let resp = crate::http_send::send_blocking_with(&Default::default(), s);
        assert_eq!(resp.status, 200, "{:?}", resp.error);
        let (_, head) = rx.recv().unwrap();
        assert_eq!(header(&head, "x-internal-token"), Some("svc-secret"));
    }

    #[test]
    fn digest_retries_with_challenge_response() {
        let challenge = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"r\", nonce=\"abc\", qop=\"auth\"\r\nContent-Length: 0\r\n\r\n";
        let (url, rx) = serve(vec![challenge, OK]);
        let mut s = spec(HttpAuthType::DigestAuth);
        s.url = url;
        s.basic_user = "u".into();
        s.basic_pass = "p".into();
        let resp = crate::http_send::send_blocking_with(&Default::default(), s);
        assert_eq!(resp.status, 200, "{:?}", resp.error);
        let (_, first) = rx.recv().unwrap();
        assert!(header(&first, "authorization").is_none());
        let (_, second) = rx.recv().unwrap();
        let auth = header(&second, "authorization").unwrap();
        assert!(
            auth.starts_with("Digest username=\"u\", realm=\"r\""),
            "{auth}"
        );
        assert!(auth.contains("uri=\"/res?q=1\""), "{auth}");
    }

    #[test]
    fn ntlm_handshake_stays_on_one_connection() {
        // Type 2 minimal: signature, type 2, target name kosong, flags, challenge.
        let mut t2 = Vec::new();
        t2.extend_from_slice(b"NTLMSSP\0");
        t2.extend_from_slice(&2u32.to_le_bytes());
        t2.extend_from_slice(&[0u8; 8]);
        t2.extend_from_slice(&0x0008_8205u32.to_le_bytes());
        t2.extend_from_slice(&[7u8; 8]);
        t2.extend_from_slice(&[0u8; 16]);
        let challenge = format!(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: NTLM {}\r\nContent-Length: 0\r\n\r\n",
            base64::engine::general_purpose::STANDARD.encode(&t2)
        );
        let (url, rx) = serve(vec![Box::leak(challenge.into_boxed_str()), OK]);
        let mut s = spec(HttpAuthType::NtlmAuth);
        s.url = url;
        s.basic_user = "CORP\\alice".into();
        s.basic_pass = "pw".into();
        let resp = crate::http_send::send_blocking_with(&Default::default(), s);
        assert_eq!(resp.status, 200, "{:?}", resp.error);
        let (c1, first) = rx.recv().unwrap();
        assert!(
            header(&first, "authorization")
                .unwrap()
                .starts_with("NTLM ")
        );
        let (c2, second) = rx.recv().unwrap();
        assert_eq!(c1, c2, "NTLM Type 3 must reuse the connection");
        let tok = header(&second, "authorization")
            .unwrap()
            .strip_prefix("NTLM ")
            .unwrap();
        let msg = base64::engine::general_purpose::STANDARD
            .decode(tok)
            .unwrap();
        assert_eq!(&msg[..12], b"NTLMSSP\0\x03\0\0\0");
    }

    #[test]
    fn old_json_without_extra_still_parses() {
        let extra: HttpAuthExtra = serde_json::from_str("{}").unwrap();
        assert_eq!(extra, HttpAuthExtra::default());
        // JSON lama tanpa field grant authorization code: default, PKCE aktif.
        let old: HttpAuthExtra = serde_json::from_str(
            r#"{"oauth2_grant":"ClientCredentials","oauth2_token_url":"https://t"}"#,
        )
        .unwrap();
        assert_eq!(old.oauth2_grant, OAuth2Grant::ClientCredentials);
        assert!(old.oauth2_auth_url.is_empty() && old.oauth2_callback_url.is_empty());
        assert!(!old.oauth2_disable_pkce);
        assert!(old.oauth2_refresh_token.is_empty());
        assert_eq!(old.oauth2_expires_at, 0);
        let mut e = HttpAuthExtra::default();
        assert_eq!(
            e.secret_fields_mut().map(|(n, _)| n),
            HttpAuthExtra::SECRET_FIELD_NAMES
        );
    }

    #[test]
    fn refresh_token_is_a_secret_field() {
        let mut e = HttpAuthExtra::default();
        let fields = e.secret_fields_mut();
        assert_eq!(fields.len(), 10);
        assert!(fields.iter().any(|(n, _)| *n == "oauth2_refresh_token"));
        assert!(HttpAuthExtra::SECRET_FIELD_NAMES.contains(&"oauth2_refresh_token"));
    }

    // ── Refresh OAuth 2.0 (Task 5) ──────────────────────────────────────────

    /// Satu hit ke server palsu: (method + path, header Authorization, body).
    type Hit = (String, String, String);

    /// Server palsu untuk token endpoint (`/token`) dan API (`/api`).
    /// `token` = (status, body) jawaban token; `api` = status API berurutan
    /// (status terakhir dipakai ulang).
    fn fake_oauth_server(
        token: (u16, &'static str),
        api: Vec<u16>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Hit>>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let hits = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Hit>::new()));
        let log = hits.clone();
        std::thread::spawn(move || {
            let mut api_i = 0usize;
            for stream in l.incoming() {
                let Ok(stream) = stream else { return };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                if reader.read_line(&mut first).unwrap_or(0) == 0 {
                    continue;
                }
                let mut auth = String::new();
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("authorization") {
                            auth = v.trim().to_string();
                        }
                        if k.eq_ignore_ascii_case("content-length") {
                            len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                let mut parts = first.split_whitespace();
                let target = format!(
                    "{} {}",
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or("")
                );
                let (status, text) = if target.ends_with("/token") {
                    (token.0, token.1.to_string())
                } else {
                    let s = api[api_i.min(api.len() - 1)];
                    api_i += 1;
                    (s, "{}".to_string())
                };
                log.lock().unwrap().push((
                    target,
                    auth,
                    String::from_utf8_lossy(&body).into_owned(),
                ));
                let _ = write!(
                    writer,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                let _ = writer.flush();
            }
        });
        (base, hits)
    }

    fn oauth_spec(base: &str, expires_at: i64) -> RequestSpec {
        let mut s = spec(HttpAuthType::OAuth2);
        s.url = format!("{base}/api");
        s.auth.oauth2_grant = OAuth2Grant::AuthorizationCode;
        s.auth.oauth2_token_url = format!("{base}/token");
        s.auth.oauth2_client_id = "cid".into();
        s.auth.oauth2_access_token = "OLD".into();
        s.auth.oauth2_refresh_token = "R1".into();
        s.auth.oauth2_expires_at = expires_at;
        s
    }

    fn send(s: RequestSpec) -> crate::models::structs::HttpClientResponse {
        crate::http_send::send_blocking_with(&crate::http_send::SendContext::default(), s)
    }

    fn now() -> i64 {
        chrono::Utc::now().timestamp()
    }

    #[test]
    fn expired_token_refreshes_before_send() {
        let (base, hits) = fake_oauth_server(
            (200, r#"{"access_token":"NEW","expires_in":3600}"#),
            vec![200],
        );
        let resp = send(oauth_spec(&base, now() - 10));
        assert_eq!(resp.error, None);
        assert_eq!(resp.status, 200);
        let hits = hits.lock().unwrap().clone();
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].0, "POST /token");
        assert!(
            hits[0].2.contains("grant_type=refresh_token"),
            "{}",
            hits[0].2
        );
        assert!(hits[0].2.contains("refresh_token=R1"), "{}", hits[0].2);
        assert_eq!(hits[1].0, "GET /api");
        assert_eq!(hits[1].1, "Bearer NEW");
        let up = resp.oauth_update.expect("update");
        assert_eq!(up.access_token, "NEW");
        // Provider tidak mengirim refresh token baru: yang lama dipertahankan.
        assert_eq!(up.refresh_token, "R1");
        assert!(up.expires_at > now());
    }

    #[test]
    fn failed_refresh_does_not_send() {
        let (base, hits) = fake_oauth_server((400, r#"{"error":"invalid_grant"}"#), vec![200]);
        let resp = send(oauth_spec(&base, now() - 10));
        let err = resp.error.expect("error");
        assert!(err.contains("Sign in again"), "{err}");
        assert!(err.contains("invalid_grant"), "{err}");
        let hits = hits.lock().unwrap().clone();
        assert!(hits.iter().all(|h| !h.0.contains("/api")), "{hits:?}");
        assert!(resp.oauth_update.is_none());
    }

    #[test]
    fn unauthorized_triggers_one_refresh_and_retry() {
        let (base, hits) = fake_oauth_server(
            (200, r#"{"access_token":"NEW","expires_in":3600}"#),
            vec![401, 200],
        );
        let resp = send(oauth_spec(&base, now() + 3600));
        assert_eq!(resp.status, 200);
        let hits = hits.lock().unwrap().clone();
        let token_hits = hits.iter().filter(|h| h.0.ends_with("/token")).count();
        let api_hits: Vec<&Hit> = hits.iter().filter(|h| h.0.ends_with("/api")).collect();
        assert_eq!(token_hits, 1, "{hits:?}");
        assert_eq!(api_hits.len(), 2, "{hits:?}");
        assert_eq!(api_hits[0].1, "Bearer OLD");
        assert_eq!(api_hits[1].1, "Bearer NEW");
        assert_eq!(resp.oauth_update.unwrap().access_token, "NEW");
    }

    #[test]
    fn rotated_refresh_token_is_returned() {
        let (base, _hits) = fake_oauth_server(
            (
                200,
                r#"{"access_token":"NEW","refresh_token":"R2","expires_in":60}"#,
            ),
            vec![200],
        );
        let resp = send(oauth_spec(&base, now() - 10));
        let up = resp.oauth_update.expect("update");
        assert_eq!(up.refresh_token, "R2");
        assert_eq!(up.access_token, "NEW");
    }

    #[test]
    fn valid_token_sends_without_refresh() {
        let (base, hits) = fake_oauth_server((500, "{}"), vec![200]);
        let resp = send(oauth_spec(&base, now() + 3600));
        assert_eq!(resp.status, 200);
        assert!(resp.oauth_update.is_none());
        let hits = hits.lock().unwrap().clone();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].1, "Bearer OLD");
        // Tanpa expiry yang diketahui, token tidak dianggap kedaluwarsa.
        assert!(!oauth2_code::needs_refresh(
            &oauth_spec(&base, 0).auth,
            now()
        ));
        assert!(oauth2_code::needs_refresh(
            &oauth_spec(&base, now() + 20).auth,
            now()
        ));
    }
}
