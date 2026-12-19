//! OAuth 2.0: ambil access token dari token endpoint (client credentials
//! atau password grant) dan simpan di memori sampai kedaluwarsa.

use super::{HttpAuthExtra, OAuth2Grant};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Token di memori proses; kuncinya hash konfigurasi (tanpa menyimpan secret
/// mentah sebagai kunci).
fn cache() -> &'static Mutex<HashMap<String, (String, Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(a: &HttpAuthExtra) -> String {
    let raw = format!(
        "{:?}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        a.oauth2_grant,
        a.oauth2_token_url.trim(),
        a.oauth2_client_id,
        a.oauth2_client_secret,
        a.oauth2_username,
        a.oauth2_password,
        a.oauth2_scope,
        a.oauth2_client_auth_in_body
    );
    super::sign::hex(&Sha256::digest(raw.as_bytes()))
}

/// Hapus semua token tersimpan (mis. setelah user mengganti kredensial).
pub fn clear_cache() {
    if let Ok(mut c) = cache().lock() {
        c.clear();
    }
}

/// Isi form token request sesuai grant.
pub fn token_form(a: &HttpAuthExtra) -> Result<Vec<(String, String)>, String> {
    let mut form: Vec<(String, String)> = match a.oauth2_grant {
        OAuth2Grant::Manual => {
            return Err("OAuth 2.0 needs an access token, or a grant type with a token URL".into());
        }
        OAuth2Grant::ClientCredentials => {
            vec![("grant_type".into(), "client_credentials".into())]
        }
        OAuth2Grant::Password => vec![
            ("grant_type".into(), "password".into()),
            ("username".into(), a.oauth2_username.clone()),
            ("password".into(), a.oauth2_password.clone()),
        ],
        OAuth2Grant::AuthorizationCode => {
            return Err(
                "Authorization code needs a browser sign-in: use Get New Access Token".into(),
            );
        }
    };
    if !a.oauth2_scope.trim().is_empty() {
        form.push(("scope".into(), a.oauth2_scope.trim().to_string()));
    }
    if a.oauth2_client_auth_in_body {
        form.push(("client_id".into(), a.oauth2_client_id.clone()));
        if !a.oauth2_client_secret.is_empty() {
            form.push(("client_secret".into(), a.oauth2_client_secret.clone()));
        }
    }
    Ok(form)
}

/// Baca `access_token` dan `expires_in` dari response token endpoint.
pub fn parse_token_response(body: &str) -> Result<(String, Option<u64>), String> {
    let v: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| format!("Token endpoint did not return JSON: {}", snippet(body)))?;
    let token = v
        .get("access_token")
        .and_then(|t| t.as_str())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            let err = v
                .get("error_description")
                .or_else(|| v.get("error"))
                .and_then(|e| e.as_str())
                .unwrap_or("no access_token in response");
            format!("Token endpoint error: {err}")
        })?;
    let expires = v.get("expires_in").and_then(|e| {
        e.as_u64()
            .or_else(|| e.as_str().and_then(|s| s.parse().ok()))
    });
    Ok((token.to_string(), expires))
}

fn snippet(s: &str) -> String {
    let s = s.trim();
    match s.char_indices().nth(200) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// Access token yang siap dipakai: dari cache bila masih berlaku, kalau
/// tidak diminta ke token endpoint.
pub async fn access_token(client: &reqwest::Client, a: &HttpAuthExtra) -> Result<String, String> {
    let url = a.oauth2_token_url.trim();
    if url.is_empty() {
        return Err("OAuth 2.0 needs an access token or a token URL".into());
    }
    let form = token_form(a)?;
    let key = cache_key(a);
    if let Ok(c) = cache().lock() {
        if let Some((tok, until)) = c.get(&key) {
            if Instant::now() < *until {
                return Ok(tok.clone());
            }
        }
    }

    let mut req = client
        .post(url)
        .header("Accept", "application/json")
        .form(&form);
    if !a.oauth2_client_auth_in_body && !a.oauth2_client_id.is_empty() {
        req = req.basic_auth(&a.oauth2_client_id, Some(&a.oauth2_client_secret));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Could not reach the token URL: {e}"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Token endpoint returned {}: {}",
            status.as_u16(),
            snippet(&body)
        ));
    }
    let (token, expires_in) = parse_token_response(&body)?;
    // Sisakan 30 detik agar token tidak kedaluwarsa di tengah jalan; tanpa
    // expires_in, token dipakai ulang 5 menit.
    let ttl = expires_in
        .map(|s| Duration::from_secs(s.saturating_sub(30)))
        .unwrap_or(Duration::from_secs(300));
    if let Ok(mut c) = cache().lock() {
        c.insert(key, (token.clone(), Instant::now() + ttl));
    }
    log::info!("[HTTP] fetched OAuth 2.0 access token from {url}");
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_per_grant() {
        let mut a = HttpAuthExtra {
            oauth2_grant: OAuth2Grant::ClientCredentials,
            oauth2_client_id: "id".into(),
            oauth2_client_secret: "sec".into(),
            oauth2_scope: " read ".into(),
            ..Default::default()
        };
        assert_eq!(
            token_form(&a).unwrap(),
            vec![
                ("grant_type".to_string(), "client_credentials".to_string()),
                ("scope".to_string(), "read".to_string()),
            ]
        );
        a.oauth2_client_auth_in_body = true;
        a.oauth2_grant = OAuth2Grant::Password;
        let f = token_form(&a).unwrap();
        assert!(f.contains(&("grant_type".into(), "password".into())));
        assert!(f.contains(&("client_secret".into(), "sec".into())));
        a.oauth2_grant = OAuth2Grant::Manual;
        assert!(token_form(&a).is_err());
        a.oauth2_grant = OAuth2Grant::AuthorizationCode;
        assert!(token_form(&a).unwrap_err().contains("Get New Access Token"));
    }

    #[test]
    fn parses_token_and_errors() {
        assert_eq!(
            parse_token_response(r#"{"access_token":"t","expires_in":"3600"}"#).unwrap(),
            ("t".to_string(), Some(3600))
        );
        let e = parse_token_response(r#"{"error":"invalid_client"}"#).unwrap_err();
        assert!(e.contains("invalid_client"));
        assert!(parse_token_response("<html>").is_err());
    }
}
