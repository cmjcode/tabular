//! OAuth 2.0 grant authorization code dengan PKCE (RFC 6749 §4.1, RFC 7636)
//! dan refresh token (headless).
//!
//! Token tidak pernah ditulis ke log; log hanya menyebut URL token.

use super::{DEFAULT_CALLBACK_URL, HttpAuthExtra};
use base64::Engine;
use sha2::{Digest, Sha256};

/// Pasangan verifier/challenge PKCE (metode S256).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

/// Challenge = base64url(sha256(verifier)) tanpa padding.
pub fn pkce_from_verifier(verifier: &str) -> Pkce {
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    Pkce {
        verifier: verifier.to_string(),
        challenge,
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    use rand::RngExt;
    let mut bytes = [0u8; N];
    rand::rng().fill(&mut bytes);
    bytes
}

/// PKCE baru: 32 byte acak menjadi verifier 43 karakter.
pub fn new_pkce() -> Pkce {
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>());
    pkce_from_verifier(&verifier)
}

/// Nilai `state` acak (16 byte, hex) untuk mencegah CSRF di callback.
pub fn new_state() -> String {
    super::sign::hex(&random_bytes::<16>())
}

/// Redirect URI yang dipakai; kosong berarti [`DEFAULT_CALLBACK_URL`].
pub fn callback_url(a: &HttpAuthExtra) -> &str {
    let u = a.oauth2_callback_url.trim();
    if u.is_empty() {
        DEFAULT_CALLBACK_URL
    } else {
        u
    }
}

/// Validasi URL callback: http, host loopback, path. Mengembalikan (host, port, path).
pub fn loopback_target(url: &str) -> Result<(String, u16, String), String> {
    let u = reqwest::Url::parse(url.trim())
        .map_err(|e| format!("The callback URL is not a valid URL: {e}"))?;
    if u.scheme() != "http" {
        return Err(
            "The callback URL must start with http:// and point to this computer (127.0.0.1, [::1] or localhost)"
                .into(),
        );
    }
    let host = match u.host() {
        Some(url::Host::Ipv4(ip)) if ip.is_loopback() => ip.to_string(),
        Some(url::Host::Ipv6(ip)) if ip.is_loopback() => ip.to_string(),
        Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => "localhost".into(),
        _ => {
            return Err(
                "The callback URL must point to this computer (127.0.0.1, [::1] or localhost)"
                    .into(),
            );
        }
    };
    let port = u.port().unwrap_or(80);
    let path = if u.path().is_empty() {
        "/".to_string()
    } else {
        u.path().to_string()
    };
    Ok((host, port, path))
}

/// URL halaman login provider. Query yang sudah ada di Auth URL dipertahankan.
pub fn authorize_url(
    a: &HttpAuthExtra,
    redirect_uri: &str,
    state: &str,
    pkce: Option<&Pkce>,
) -> Result<String, String> {
    let raw = a.oauth2_auth_url.trim();
    if raw.is_empty() {
        return Err("The authorization code grant needs an Auth URL".into());
    }
    let mut u =
        reqwest::Url::parse(raw).map_err(|e| format!("The Auth URL is not a valid URL: {e}"))?;
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("response_type", "code");
        q.append_pair("client_id", a.oauth2_client_id.trim());
        q.append_pair("redirect_uri", redirect_uri);
        if !a.oauth2_scope.trim().is_empty() {
            q.append_pair("scope", a.oauth2_scope.trim());
        }
        q.append_pair("state", state);
        if let Some(p) = pkce {
            q.append_pair("code_challenge", &p.challenge);
            q.append_pair("code_challenge_method", "S256");
        }
    }
    Ok(u.into())
}

/// Path dari baris request HTTP ("GET /callback?.. HTTP/1.1"), tanpa query.
fn request_target(request_line: &str) -> Option<(&str, &str)> {
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    Some((method, target))
}

/// true bila baris request menuju path callback (request lain, mis.
/// `/favicon.ico`, dijawab 404 dan listener tetap menunggu).
pub fn is_callback_request(request_line: &str, expected_path: &str) -> bool {
    request_target(request_line)
        .is_some_and(|(_, target)| target.split('?').next().unwrap_or("") == expected_path)
}

/// Baris request "GET /callback?code=..&state=.. HTTP/1.1" → code.
pub fn parse_callback(
    request_line: &str,
    expected_path: &str,
    expected_state: &str,
) -> Result<String, String> {
    let Some((method, target)) = request_target(request_line) else {
        return Err("The browser sent an incomplete request".into());
    };
    if !method.eq_ignore_ascii_case("GET") {
        return Err(format!("Unexpected {method} request on the callback"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != expected_path {
        return Err(format!(
            "Unexpected request to {path}; the callback path is {expected_path}"
        ));
    }
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    // State dicek lebih dulu: callback dari pihak lain tidak boleh dipercaya,
    // termasuk pesan galatnya.
    if get("state") != Some(expected_state) {
        return Err(
            "The sign-in response does not match this sign-in (state mismatch); try again".into(),
        );
    }
    if let Some(err) = get("error") {
        let detail = get("error_description").filter(|d| !d.trim().is_empty());
        return Err(match detail {
            Some(d) => format!("The provider refused the sign-in: {d} ({err})"),
            None => format!("The provider refused the sign-in: {err}"),
        });
    }
    match get("code").filter(|c| !c.is_empty()) {
        Some(code) => Ok(code.to_string()),
        None => Err("The sign-in response has no authorization code".into()),
    }
}

/// Token dari token endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: Option<i64>,
}

/// Baca access token, refresh token dan kedaluwarsa (`now + expires_in`).
pub fn parse_token_set(body: &str, now: i64) -> Result<TokenSet, String> {
    let (access_token, expires_in) = super::oauth2::parse_token_response(body)?;
    let refresh_token = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("refresh_token")
                .and_then(|t| t.as_str())
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        });
    Ok(TokenSet {
        access_token,
        refresh_token,
        expires_at: expires_in.map(|s| now.saturating_add(s.min(i64::MAX as u64) as i64)),
    })
}

/// Kredensial client di header Basic, bila client punya secret dan memilih
/// header. Client publik (PKCE tanpa secret) mengirim `client_id` di body.
pub(crate) fn client_basic_auth(a: &HttpAuthExtra) -> Option<(&str, &str)> {
    (!a.oauth2_client_auth_in_body
        && !a.oauth2_client_id.is_empty()
        && !a.oauth2_client_secret.is_empty())
    .then_some((a.oauth2_client_id.as_str(), a.oauth2_client_secret.as_str()))
}

fn push_client(a: &HttpAuthExtra, form: &mut Vec<(String, String)>) {
    if client_basic_auth(a).is_some() {
        return;
    }
    if !a.oauth2_client_id.is_empty() {
        form.push(("client_id".into(), a.oauth2_client_id.clone()));
    }
    if a.oauth2_client_auth_in_body && !a.oauth2_client_secret.is_empty() {
        form.push(("client_secret".into(), a.oauth2_client_secret.clone()));
    }
}

/// Form penukaran code ke token.
pub fn code_token_form(
    a: &HttpAuthExtra,
    code: &str,
    redirect_uri: &str,
    verifier: Option<&str>,
) -> Vec<(String, String)> {
    let mut form = vec![
        ("grant_type".to_string(), "authorization_code".to_string()),
        ("code".to_string(), code.to_string()),
        ("redirect_uri".to_string(), redirect_uri.to_string()),
    ];
    if let Some(v) = verifier {
        form.push(("code_verifier".into(), v.to_string()));
    }
    push_client(a, &mut form);
    form
}

/// Form refresh token; galat bila refresh token kosong.
pub fn refresh_token_form(a: &HttpAuthExtra) -> Result<Vec<(String, String)>, String> {
    let rt = a.oauth2_refresh_token.trim();
    if rt.is_empty() {
        return Err("No refresh token; sign in again".into());
    }
    let mut form = vec![
        ("grant_type".to_string(), "refresh_token".to_string()),
        ("refresh_token".to_string(), rt.to_string()),
    ];
    push_client(a, &mut form);
    Ok(form)
}

/// POST form ke token URL lalu baca [`TokenSet`].
pub(crate) async fn post_token_form(
    client: &reqwest::Client,
    a: &HttpAuthExtra,
    form: &[(String, String)],
    now: i64,
) -> Result<TokenSet, String> {
    let url = a.oauth2_token_url.trim();
    if url.is_empty() {
        return Err("OAuth 2.0 needs a Token URL".into());
    }
    let mut req = client
        .post(url)
        .header("Accept", "application/json")
        .form(form);
    if let Some((id, secret)) = client_basic_auth(a) {
        req = req.basic_auth(id, Some(secret));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Could not reach the token URL: {e}"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        // Body galat token endpoint bisa memuat apa saja; tampilkan hanya
        // error/error_description agar token tidak bocor ke UI atau log.
        let detail = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("error_description")
                    .or_else(|| v.get("error"))
                    .and_then(|e| e.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "no error description".into());
        return Err(format!(
            "Token endpoint returned {}: {detail}",
            status.as_u16()
        ));
    }
    let set = parse_token_set(&body, now)?;
    log::info!("[HTTP] received OAuth 2.0 tokens from {url}");
    Ok(set)
}

// ─── Refresh token (Task 5) ─────────────────────────────────────────────────

/// true bila access token perlu diperbarui sebelum kirim: ada refresh token
/// dan token URL, kedaluwarsa diketahui, dan tersisa ≤ 30 detik.
pub fn needs_refresh(a: &HttpAuthExtra, now: i64) -> bool {
    !a.oauth2_refresh_token.trim().is_empty()
        && !a.oauth2_token_url.trim().is_empty()
        && a.oauth2_expires_at > 0
        && now + 30 >= a.oauth2_expires_at
}

/// Tukar refresh token dengan access token baru.
pub async fn refresh(
    client: &reqwest::Client,
    a: &HttpAuthExtra,
    now: i64,
) -> Result<TokenSet, String> {
    let form = refresh_token_form(a)?;
    post_token_form(client, a, &form, now).await
}

/// [`refresh`] untuk thread latar (bukan thread UI): klien dibangun dari
/// pengaturan untuk token URL.
pub fn refresh_blocking(
    a: &HttpAuthExtra,
    settings: &crate::http_client_config::ClientSettings,
) -> Result<TokenSet, String> {
    let client = settings
        .builder_for(a.oauth2_token_url.trim())?
        .build()
        .map_err(|e| format!("Could not build the HTTP client: {e}"))?;
    let now = chrono::Utc::now().timestamp();
    crate::runtime::block_on(refresh(&client, a, now))
        .unwrap_or_else(|| Err("The async runtime is not available".into()))
}

// ─── Alur login loopback ────────────────────────────────────────────────────

/// Hasil satu koneksi ke listener callback.
#[cfg(not(target_os = "ios"))]
enum Callback {
    Code(String),
    /// Bukan request callback (mis. favicon, preconnect kosong): tunggu lagi.
    Ignored,
    Failed(String),
}

#[cfg(not(target_os = "ios"))]
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(not(target_os = "ios"))]
fn reply(stream: &mut std::net::TcpStream, status: &str, message: &str) {
    use std::io::Write;
    let body = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Tabular</title></head>\
         <body style=\"font-family:sans-serif;text-align:center;padding:40px\">\
         <p>{}</p></body></html>",
        html_escape(message)
    );
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

#[cfg(not(target_os = "ios"))]
fn handle_connection(
    mut stream: std::net::TcpStream,
    expected_path: &str,
    expected_state: &str,
) -> Callback {
    use std::io::{BufRead, Read};
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let mut line = String::new();
    {
        let Ok(clone) = stream.try_clone() else {
            return Callback::Ignored;
        };
        // Batasi baris request agar klien nakal tidak bisa mengirim tanpa akhir.
        let mut reader = std::io::BufReader::new(clone.take(8 * 1024));
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            return Callback::Ignored;
        }
    }
    if !is_callback_request(&line, expected_path) {
        reply(&mut stream, "404 Not Found", "Not found.");
        return Callback::Ignored;
    }
    match parse_callback(line.trim(), expected_path, expected_state) {
        Ok(code) => {
            reply(
                &mut stream,
                "200 OK",
                "Signed in. You can close this tab and return to Tabular.",
            );
            Callback::Code(code)
        }
        Err(e) => {
            reply(
                &mut stream,
                "400 Bad Request",
                &format!("Sign-in failed: {e}"),
            );
            Callback::Failed(e)
        }
    }
}

/// Login lewat browser: dengarkan callback loopback, buka halaman login,
/// tunggu satu callback valid, lalu tukar code menjadi token. Memblok thread
/// pemanggil (thread latar, bukan UI). Listener ditutup di setiap jalan keluar.
#[cfg(not(target_os = "ios"))]
pub fn run_code_flow(
    a: &HttpAuthExtra,
    settings: &crate::http_client_config::ClientSettings,
    cancel: &std::sync::atomic::AtomicBool,
    open_browser: &dyn Fn(&str) -> Result<(), String>,
    timeout: std::time::Duration,
) -> Result<TokenSet, String> {
    use std::sync::atomic::Ordering;
    let callback = callback_url(a).to_string();
    let (host, port, path) = loopback_target(&callback)?;
    let token_url = a.oauth2_token_url.trim().to_string();
    if token_url.is_empty() {
        return Err("OAuth 2.0 needs a Token URL".into());
    }
    let listener = std::net::TcpListener::bind((host.as_str(), port))
        .map_err(|e| format!("Could not listen for the callback on {host}:{port}: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Could not listen for the callback: {e}"))?;
    let bound = listener
        .local_addr()
        .map_err(|e| format!("Could not listen for the callback: {e}"))?
        .port();
    let redirect_uri = if port == 0 {
        let mut u = reqwest::Url::parse(callback.trim())
            .map_err(|e| format!("The callback URL is not a valid URL: {e}"))?;
        let _ = u.set_port(Some(bound));
        u.to_string()
    } else {
        callback.trim().to_string()
    };
    let state = new_state();
    let pkce = (!a.oauth2_disable_pkce).then(new_pkce);
    let url = authorize_url(a, &redirect_uri, &state, pkce.as_ref())?;
    open_browser(&url).map_err(|e| {
        format!("Could not open the browser: {e}. Open this address yourself: {url}")
    })?;

    let started = std::time::Instant::now();
    let code = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Sign-in cancelled".into());
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "Sign-in timed out after {} s",
                timeout.as_secs_f32().round() as u64
            ));
        }
        match listener.accept() {
            Ok((stream, _)) => match handle_connection(stream, &path, &state) {
                Callback::Code(code) => break code,
                Callback::Ignored => continue,
                Callback::Failed(e) => return Err(e),
            },
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => return Err(format!("The callback listener failed: {e}")),
        }
    };
    drop(listener);

    let form = code_token_form(
        a,
        &code,
        &redirect_uri,
        pkce.as_ref().map(|p| p.verifier.as_str()),
    );
    let client = settings
        .builder_for(&token_url)?
        .build()
        .map_err(|e| format!("Could not build the HTTP client: {e}"))?;
    let now = chrono::Utc::now().timestamp();
    crate::runtime::block_on(post_token_form(&client, a, &form, now))
        .unwrap_or_else(|| Err("The async runtime is not available".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_auth::OAuth2Grant;

    fn code_auth() -> HttpAuthExtra {
        HttpAuthExtra {
            oauth2_grant: OAuth2Grant::AuthorizationCode,
            oauth2_auth_url: "https://auth.test/authorize?audience=api".into(),
            oauth2_token_url: "https://auth.test/token".into(),
            oauth2_client_id: "cid".into(),
            oauth2_scope: "read write".into(),
            ..Default::default()
        }
    }

    fn query(url: &str) -> Vec<(String, String)> {
        reqwest::Url::parse(url)
            .unwrap()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    fn q<'a>(pairs: &'a [(String, String)], k: &str) -> Option<&'a str> {
        pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn pkce_matches_rfc7636_vector() {
        let p = pkce_from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(p.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let fresh = new_pkce();
        assert_eq!(fresh.verifier.len(), 43);
        assert_ne!(fresh.verifier, new_pkce().verifier);
        assert_eq!(new_state().len(), 32);
    }

    #[test]
    fn authorize_url_has_all_params_and_keeps_query() {
        let a = code_auth();
        let pkce = pkce_from_verifier("v");
        let url = authorize_url(&a, "http://127.0.0.1:8765/callback", "st", Some(&pkce)).unwrap();
        assert!(url.starts_with("https://auth.test/authorize?audience=api&"));
        let p = query(&url);
        assert_eq!(q(&p, "audience"), Some("api"));
        assert_eq!(q(&p, "response_type"), Some("code"));
        assert_eq!(q(&p, "client_id"), Some("cid"));
        assert_eq!(
            q(&p, "redirect_uri"),
            Some("http://127.0.0.1:8765/callback")
        );
        assert_eq!(q(&p, "scope"), Some("read write"));
        assert_eq!(q(&p, "state"), Some("st"));
        assert_eq!(q(&p, "code_challenge"), Some(pkce.challenge.as_str()));
        assert_eq!(q(&p, "code_challenge_method"), Some("S256"));
        let empty = HttpAuthExtra::default();
        assert!(authorize_url(&empty, "x", "s", None).is_err());
    }

    #[test]
    fn pkce_can_be_disabled() {
        let url = authorize_url(&code_auth(), "http://127.0.0.1/cb", "st", None).unwrap();
        let p = query(&url);
        assert!(q(&p, "code_challenge").is_none());
        assert!(q(&p, "code_challenge_method").is_none());
        let form = code_token_form(&code_auth(), "C", "http://127.0.0.1/cb", None);
        assert!(!form.iter().any(|(k, _)| k == "code_verifier"));
    }

    #[test]
    fn loopback_only() {
        assert_eq!(
            loopback_target("http://127.0.0.1:8765/cb").unwrap(),
            ("127.0.0.1".to_string(), 8765, "/cb".to_string())
        );
        assert_eq!(
            loopback_target("http://localhost:0/cb").unwrap(),
            ("localhost".to_string(), 0, "/cb".to_string())
        );
        assert_eq!(loopback_target("http://[::1]:9/x").unwrap().0, "::1");
        assert!(loopback_target("https://example.com/cb").is_err());
        assert!(loopback_target("http://10.0.0.5/cb").is_err());
        assert!(loopback_target("http://example.com/cb").is_err());
        assert!(loopback_target("not a url").is_err());
        assert_eq!(
            callback_url(&HttpAuthExtra::default()),
            DEFAULT_CALLBACK_URL
        );
    }

    #[test]
    fn callback_state_mismatch_is_rejected() {
        let e = parse_callback("GET /cb?code=C&state=evil HTTP/1.1", "/cb", "good").unwrap_err();
        assert!(e.contains("state mismatch"), "{e}");
        let e = parse_callback("GET /cb?code=C HTTP/1.1", "/cb", "good").unwrap_err();
        assert!(e.contains("state mismatch"), "{e}");
        assert_eq!(
            parse_callback("GET /cb?code=C%2B1&state=good HTTP/1.1", "/cb", "good").unwrap(),
            "C+1"
        );
    }

    #[test]
    fn callback_error_shows_description() {
        let e = parse_callback(
            "GET /cb?error=access_denied&error_description=User+denied&state=s HTTP/1.1",
            "/cb",
            "s",
        )
        .unwrap_err();
        assert!(e.contains("User denied"), "{e}");
        let e = parse_callback("GET /cb?state=s HTTP/1.1", "/cb", "s").unwrap_err();
        assert!(e.contains("no authorization code"), "{e}");
    }

    #[test]
    fn callback_wrong_path_is_ignored_error() {
        let line = "GET /favicon.ico HTTP/1.1";
        assert!(!is_callback_request(line, "/cb"));
        assert!(parse_callback(line, "/cb", "s").is_err());
        assert!(is_callback_request("GET /cb?code=1 HTTP/1.1", "/cb"));
        assert!(parse_callback("POST /cb?code=1&state=s HTTP/1.1", "/cb", "s").is_err());
    }

    #[test]
    fn token_set_reads_refresh_and_expiry() {
        let t = parse_token_set(
            r#"{"access_token":"A","refresh_token":"R","expires_in":3600}"#,
            1000,
        )
        .unwrap();
        assert_eq!(
            t,
            TokenSet {
                access_token: "A".into(),
                refresh_token: Some("R".into()),
                expires_at: Some(4600),
            }
        );
        let t = parse_token_set(r#"{"access_token":"A"}"#, 1000).unwrap();
        assert_eq!((t.refresh_token, t.expires_at), (None, None));
        let e = parse_token_set(r#"{"error":"invalid_grant"}"#, 0).unwrap_err();
        assert!(e.contains("invalid_grant"), "{e}");
    }

    #[test]
    fn token_forms_follow_client_auth() {
        let mut a = code_auth();
        let form = code_token_form(&a, "C", "http://127.0.0.1/cb", Some("V"));
        assert!(form.contains(&("grant_type".into(), "authorization_code".into())));
        assert!(form.contains(&("code_verifier".into(), "V".into())));
        // Client publik: client_id di body, tanpa header Basic.
        assert!(form.contains(&("client_id".into(), "cid".into())));
        assert!(client_basic_auth(&a).is_none());
        a.oauth2_client_secret = "sec".into();
        assert_eq!(client_basic_auth(&a), Some(("cid", "sec")));
        assert!(
            !code_token_form(&a, "C", "r", None)
                .iter()
                .any(|(k, _)| k == "client_secret")
        );
        a.oauth2_client_auth_in_body = true;
        assert!(
            code_token_form(&a, "C", "r", None).contains(&("client_secret".into(), "sec".into()))
        );
        assert_eq!(
            refresh_token_form(&a).unwrap_err(),
            "No refresh token; sign in again"
        );
        a.oauth2_refresh_token = "R".into();
        let f = refresh_token_form(&a).unwrap();
        assert!(f.contains(&("grant_type".into(), "refresh_token".into())));
        assert!(f.contains(&("refresh_token".into(), "R".into())));
    }

    // ── Alur loopback (Task 4) ──────────────────────────────────────────────

    /// Server token palsu: jawab satu POST dengan JSON tetap, kirim body form
    /// yang diterima lewat channel.
    #[cfg(not(target_os = "ios"))]
    fn fake_token_server(json: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/token", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else { return };
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = text.find("\r\n\r\n") {
                    let len = text[..i]
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        let _ = tx.send(text[i + 4..i + 4 + len].to_string());
                        break;
                    }
                }
            }
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                json.len()
            );
            let _ = s.write_all(resp.as_bytes());
        });
        (url, rx)
    }

    /// "Browser": baca redirect_uri dan state dari URL login, lalu GET callback.
    #[cfg(not(target_os = "ios"))]
    fn browser_callback(url: &str, code: &str) -> Result<(), String> {
        use std::io::{Read, Write};
        let p = query(url);
        let redirect = reqwest::Url::parse(q(&p, "redirect_uri").unwrap()).unwrap();
        let state = q(&p, "state").unwrap().to_string();
        let addr = format!(
            "{}:{}",
            redirect.host_str().unwrap(),
            redirect.port().unwrap()
        );
        let mut s = std::net::TcpStream::connect(addr).map_err(|e| e.to_string())?;
        write!(
            s,
            "GET {}?code={code}&state={state} HTTP/1.1\r\nHost: x\r\n\r\n",
            redirect.path()
        )
        .unwrap();
        let mut page = String::new();
        let _ = s.read_to_string(&mut page);
        assert!(page.contains("Signed in"), "{page}");
        Ok(())
    }

    #[cfg(not(target_os = "ios"))]
    fn flow_auth(token_url: &str) -> HttpAuthExtra {
        HttpAuthExtra {
            oauth2_token_url: token_url.into(),
            oauth2_callback_url: "http://127.0.0.1:0/cb".into(),
            ..code_auth()
        }
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn code_flow_exchanges_code_with_verifier() {
        let (token_url, rx) =
            fake_token_server(r#"{"access_token":"A","refresh_token":"R","expires_in":3600}"#);
        let a = flow_auth(&token_url);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let redirect = std::sync::Mutex::new(String::new());
        let before = chrono::Utc::now().timestamp();
        let t = run_code_flow(
            &a,
            &crate::http_client_config::ClientSettings::default(),
            &cancel,
            &|url: &str| {
                *redirect.lock().unwrap() = q(&query(url), "redirect_uri").unwrap().to_string();
                let url = url.to_string();
                // Callback dari thread lain, seperti browser sungguhan.
                std::thread::spawn(move || browser_callback(&url, "C"));
                Ok(())
            },
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(t.access_token, "A");
        assert_eq!(t.refresh_token.as_deref(), Some("R"));
        assert!(t.expires_at.unwrap() >= before + 3600);
        let form: Vec<(String, String)> =
            url::form_urlencoded::parse(rx.recv().unwrap().as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
        assert_eq!(q(&form, "grant_type"), Some("authorization_code"));
        assert_eq!(q(&form, "code"), Some("C"));
        assert_eq!(q(&form, "code_verifier").map(str::len), Some(43));
        let redirect = redirect.lock().unwrap().clone();
        assert!(!redirect.contains(":0/"), "{redirect}");
        assert_eq!(q(&form, "redirect_uri"), Some(redirect.as_str()));
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn cancel_stops_listener() {
        // Port tetap supaya bisa dicek bisa di-bind lagi setelah batal.
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let a = HttpAuthExtra {
            oauth2_callback_url: format!("http://127.0.0.1:{port}/cb"),
            ..flow_auth("http://127.0.0.1:9/token")
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let e = run_code_flow(
            &a,
            &crate::http_client_config::ClientSettings::default(),
            &cancel,
            &|_url: &str| {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            },
            std::time::Duration::from_secs(10),
        )
        .unwrap_err();
        assert_eq!(e, "Sign-in cancelled");
        std::net::TcpListener::bind(("127.0.0.1", port)).expect("listener was closed");
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn timeout_reports() {
        let a = flow_auth("http://127.0.0.1:9/token");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let e = run_code_flow(
            &a,
            &crate::http_client_config::ClientSettings::default(),
            &cancel,
            &|_url: &str| Ok(()),
            std::time::Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(e.contains("timed out"), "{e}");
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn browser_open_failure_includes_url() {
        let a = flow_auth("http://127.0.0.1:9/token");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let e = run_code_flow(
            &a,
            &crate::http_client_config::ClientSettings::default(),
            &cancel,
            &|_url: &str| Err("no browser".into()),
            std::time::Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(e.contains("Could not open the browser: no browser"), "{e}");
        assert!(e.contains("https://auth.test/authorize?"), "{e}");
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn state_mismatch_ends_flow() {
        use std::io::Write;
        let a = flow_auth("http://127.0.0.1:9/token");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let e = run_code_flow(
            &a,
            &crate::http_client_config::ClientSettings::default(),
            &cancel,
            &|url: &str| {
                let redirect =
                    reqwest::Url::parse(q(&query(url), "redirect_uri").unwrap()).unwrap();
                let addr = format!("127.0.0.1:{}", redirect.port().unwrap());
                std::thread::spawn(move || {
                    // Favicon dulu (diabaikan), lalu callback palsu.
                    if let Ok(mut s) = std::net::TcpStream::connect(&addr) {
                        let _ = write!(s, "GET /favicon.ico HTTP/1.1\r\n\r\n");
                    }
                    if let Ok(mut s) = std::net::TcpStream::connect(&addr) {
                        let _ = write!(s, "GET /cb?code=C&state=evil HTTP/1.1\r\n\r\n");
                    }
                });
                Ok(())
            },
            std::time::Duration::from_secs(10),
        )
        .unwrap_err();
        assert!(e.contains("state mismatch"), "{e}");
    }
}
