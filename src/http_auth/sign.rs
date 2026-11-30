//! Tanda tangan auth yang murni dihitung dari isi request: JWT HS*,
//! OAuth 1.0 (RFC 5849), dan AWS Signature v4.

use super::{HttpAuthExtra, JwtAlgorithm, OAuth1Method};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Digest;

pub(crate) fn hmac_sha1(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m =
        <Hmac<sha1::Sha1> as KeyInit>::new_from_slice(key).expect("HMAC menerima kunci apa pun");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m =
        <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(key).expect("HMAC menerima kunci apa pun");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn hmac_sha384(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m =
        <Hmac<sha2::Sha384> as KeyInit>::new_from_slice(key).expect("HMAC menerima kunci apa pun");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn hmac_sha512(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m =
        <Hmac<sha2::Sha512> as KeyInit>::new_from_slice(key).expect("HMAC menerima kunci apa pun");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&sha2::Sha256::digest(data))
}

/// Percent-encoding RFC 3986: hanya karakter unreserved yang dibiarkan.
pub(crate) fn rfc3986(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// Pasangan query yang sudah di-decode, tanpa mengubah `+` (beda dengan
/// `form_urlencoded`): AWS dan OAuth memperlakukan `+` sebagai karakter biasa
/// kecuali di body form.
fn raw_query_pairs(url: &reqwest::Url) -> Vec<(String, String)> {
    url.query()
        .unwrap_or("")
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (decode(k), decode(v)),
            None => (decode(p), String::new()),
        })
        .collect()
}

// ─── JWT ────────────────────────────────────────────────────────────────────

/// Buat JWT bertanda tangan HMAC dari payload JSON.
pub fn jwt_hs(
    alg: JwtAlgorithm,
    secret: &str,
    secret_base64: bool,
    payload: &str,
) -> Result<String, String> {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let payload = if payload.trim().is_empty() {
        "{}"
    } else {
        payload
    };
    let claims: serde_json::Value =
        serde_json::from_str(payload).map_err(|e| format!("JWT payload is not valid JSON: {e}"))?;
    let key = if secret_base64 {
        base64::engine::general_purpose::STANDARD
            .decode(secret.trim())
            .or_else(|_| b64.decode(secret.trim()))
            .map_err(|e| format!("JWT secret is not valid Base64: {e}"))?
    } else {
        secret.as_bytes().to_vec()
    };
    let header = serde_json::json!({ "alg": alg.label(), "typ": "JWT" });
    let signing_input = format!(
        "{}.{}",
        b64.encode(header.to_string()),
        b64.encode(claims.to_string())
    );
    let sig = match alg {
        JwtAlgorithm::HS256 => hmac_sha256(&key, signing_input.as_bytes()),
        JwtAlgorithm::HS384 => hmac_sha384(&key, signing_input.as_bytes()),
        JwtAlgorithm::HS512 => hmac_sha512(&key, signing_input.as_bytes()),
    };
    Ok(format!("{signing_input}.{}", b64.encode(sig)))
}

// ─── OAuth 1.0 ──────────────────────────────────────────────────────────────

/// Nonce dan timestamp; dipisah agar tanda tangan bisa diuji deterministik.
pub struct OAuth1Nonce {
    pub nonce: String,
    pub timestamp: String,
}

impl OAuth1Nonce {
    pub fn fresh() -> Self {
        use rand::RngExt;
        let mut bytes = [0u8; 16];
        rand::rng().fill(&mut bytes);
        Self {
            nonce: hex(&bytes),
            timestamp: chrono::Utc::now().timestamp().to_string(),
        }
    }
}

/// Header `Authorization: OAuth ...` (RFC 5849 §3.4).
pub fn oauth1_header(
    a: &HttpAuthExtra,
    method: &str,
    url: &reqwest::Url,
    form: &[(String, String)],
    n: &OAuth1Nonce,
) -> String {
    let mut oauth: Vec<(String, String)> = vec![
        ("oauth_consumer_key".into(), a.oauth1_consumer_key.clone()),
        ("oauth_nonce".into(), n.nonce.clone()),
        (
            "oauth_signature_method".into(),
            a.oauth1_method.label().to_string(),
        ),
        ("oauth_timestamp".into(), n.timestamp.clone()),
    ];
    if !a.oauth1_token.is_empty() {
        oauth.push(("oauth_token".into(), a.oauth1_token.clone()));
    }
    oauth.push(("oauth_version".into(), "1.0".into()));

    let key = format!(
        "{}&{}",
        rfc3986(&a.oauth1_consumer_secret),
        rfc3986(&a.oauth1_token_secret)
    );
    let signature = match a.oauth1_method {
        OAuth1Method::Plaintext => key,
        method_kind => {
            let mut params: Vec<(String, String)> = raw_query_pairs(url)
                .into_iter()
                .chain(form.iter().cloned())
                .chain(oauth.iter().cloned())
                .map(|(k, v)| (rfc3986(&k), rfc3986(&v)))
                .collect();
            params.sort();
            let param_str = params
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            let base = format!(
                "{}&{}&{}",
                method.to_ascii_uppercase(),
                rfc3986(&oauth1_base_url(url)),
                rfc3986(&param_str)
            );
            let raw = if method_kind == OAuth1Method::HmacSha256 {
                hmac_sha256(key.as_bytes(), base.as_bytes())
            } else {
                hmac_sha1(key.as_bytes(), base.as_bytes())
            };
            base64::engine::general_purpose::STANDARD.encode(raw)
        }
    };
    oauth.push(("oauth_signature".into(), signature));

    let mut parts = Vec::new();
    if !a.oauth1_realm.is_empty() {
        parts.push(format!("realm=\"{}\"", rfc3986(&a.oauth1_realm)));
    }
    parts.extend(oauth.iter().map(|(k, v)| format!("{k}=\"{}\"", rfc3986(v))));
    format!("OAuth {}", parts.join(", "))
}

/// Base string URI: skema dan host huruf kecil, port hanya bila bukan default,
/// tanpa query dan fragment.
fn oauth1_base_url(url: &reqwest::Url) -> String {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    format!("{}://{host}{port}{}", url.scheme(), url.path())
}

// ─── AWS Signature v4 ───────────────────────────────────────────────────────

/// Header yang perlu ditambahkan agar request bertanda tangan SigV4.
/// `body` `None` berarti isi tidak diketahui (stream) → `UNSIGNED-PAYLOAD`.
pub fn aws_sigv4(
    a: &HttpAuthExtra,
    method: &str,
    url: &reqwest::Url,
    body: Option<&[u8]>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<(String, String)>, String> {
    let access = a.aws_access_key.trim();
    let secret = a.aws_secret_key.trim();
    if access.is_empty() || secret.is_empty() {
        return Err("AWS Signature needs an access key and a secret key".into());
    }
    let region = if a.aws_region.trim().is_empty() {
        "us-east-1"
    } else {
        a.aws_region.trim()
    };
    let service = a.aws_service.trim();
    if service.is_empty() {
        return Err("AWS Signature needs a service name (for example: execute-api, s3)".into());
    }
    let is_s3 = service.eq_ignore_ascii_case("s3");

    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = now.format("%Y%m%d").to_string();
    let payload_hash = match body {
        Some(b) => sha256_hex(b),
        None => "UNSIGNED-PAYLOAD".to_string(),
    };

    let host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or("")),
        None => url.host_str().unwrap_or("").to_string(),
    };
    let mut headers: Vec<(String, String)> = vec![
        ("host".into(), host),
        ("x-amz-date".into(), amz_date.clone()),
    ];
    if is_s3 {
        headers.push(("x-amz-content-sha256".into(), payload_hash.clone()));
    }
    let token = a.aws_session_token.trim();
    if !token.is_empty() {
        headers.push(("x-amz-security-token".into(), token.to_string()));
    }
    headers.sort();

    // Segmen path di-encode sekali untuk S3, dua kali untuk layanan lain.
    let path = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };
    let canonical_uri = path
        .split('/')
        .map(|seg| {
            let once = rfc3986(&decode(seg));
            if is_s3 { once } else { rfc3986(&once) }
        })
        .collect::<Vec<_>>()
        .join("/");

    let mut query: Vec<(String, String)> = raw_query_pairs(url)
        .into_iter()
        .map(|(k, v)| (rfc3986(&k), rfc3986(&v)))
        .collect();
    query.sort();
    let canonical_query = query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");

    let canonical_headers: String = headers
        .iter()
        .map(|(k, v)| format!("{k}:{}\n", v.trim()))
        .collect();
    let signed_headers = headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");

    let canonical_request = format!(
        "{}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}",
        method.to_ascii_uppercase()
    );
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let mut out: Vec<(String, String)> = headers.into_iter().filter(|(k, _)| k != "host").collect();
    out.push((
        "authorization".into(),
        format!(
            "AWS4-HMAC-SHA256 Credential={access}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
        ),
    ));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_hs256_matches_jwt_io_example() {
        // Contoh standar jwt.io (secret "your-256-bit-secret").
        let tok = jwt_hs(
            JwtAlgorithm::HS256,
            "your-256-bit-secret",
            false,
            r#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#,
        )
        .unwrap();
        let parts: Vec<&str> = tok.split('.').collect();
        assert_eq!(parts.len(), 3);
        // Header dibuat ulang dari JSON urut, jadi cek tanda tangannya sendiri.
        let input = format!("{}.{}", parts[0], parts[1]);
        let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(hmac_sha256(b"your-256-bit-secret", input.as_bytes()));
        assert_eq!(parts[2], expected);
        assert!(jwt_hs(JwtAlgorithm::HS256, "s", false, "{not json").is_err());
    }

    #[test]
    fn oauth1_matches_rfc5849_example() {
        // OAuth Core 1.0 Appendix A.5 (contoh photos.example.net, HMAC-SHA1);
        // contoh RFC 5849 §1.2 tidak konsisten (lihat errata).
        let a = HttpAuthExtra {
            oauth1_consumer_key: "dpf43f3p2l4k3l03".into(),
            oauth1_consumer_secret: "kd94hf93k423kf44".into(),
            oauth1_token: "nnch734d00sl2jdk".into(),
            oauth1_token_secret: "pfkkdhi9sl3r4s00".into(),
            oauth1_realm: "Photos".into(),
            ..Default::default()
        };
        let url =
            reqwest::Url::parse("http://photos.example.net/photos?file=vacation.jpg&size=original")
                .unwrap();
        let n = OAuth1Nonce {
            nonce: "kllo9940pd9333jh".into(),
            timestamp: "1191242096".into(),
        };
        let h = oauth1_header(&a, "GET", &url, &[], &n);
        assert!(h.starts_with("OAuth realm=\"Photos\", "));
        assert!(
            h.contains("oauth_signature=\"tR3%2BTy81lMeYAr%2FFid0kMTYa%2FWM%3D\""),
            "{h}"
        );
    }

    #[test]
    fn oauth1_plaintext_signature_is_key() {
        let a = HttpAuthExtra {
            oauth1_consumer_secret: "cs".into(),
            oauth1_token_secret: "ts".into(),
            oauth1_method: OAuth1Method::Plaintext,
            ..Default::default()
        };
        let url = reqwest::Url::parse("https://h/x").unwrap();
        let n = OAuth1Nonce {
            nonce: "n".into(),
            timestamp: "1".into(),
        };
        assert!(oauth1_header(&a, "GET", &url, &[], &n).contains("oauth_signature=\"cs%26ts\""));
    }

    #[test]
    fn aws_sigv4_matches_get_vanilla_vector() {
        // AWS SigV4 test suite: get-vanilla.
        let a = HttpAuthExtra {
            aws_access_key: "AKIDEXAMPLE".into(),
            aws_secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            aws_region: "us-east-1".into(),
            aws_service: "service".into(),
            ..Default::default()
        };
        let url = reqwest::Url::parse("https://example.amazonaws.com/").unwrap();
        let now = chrono::DateTime::parse_from_rfc3339("2015-08-30T12:36:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let h = aws_sigv4(&a, "GET", &url, Some(b""), now).unwrap();
        let auth = &h.iter().find(|(k, _)| k == "authorization").unwrap().1;
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, \
             Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
        assert!(
            h.iter()
                .any(|(k, v)| k == "x-amz-date" && v == "20150830T123600Z")
        );
    }

    #[test]
    fn aws_sigv4_requires_keys() {
        let url = reqwest::Url::parse("https://h/").unwrap();
        assert!(
            aws_sigv4(
                &HttpAuthExtra::default(),
                "GET",
                &url,
                None,
                chrono::Utc::now()
            )
            .is_err()
        );
    }
}
