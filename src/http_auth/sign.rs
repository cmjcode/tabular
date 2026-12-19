//! Tanda tangan auth yang murni dihitung dari isi request: JWT HS*/RS*/ES*,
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

/// Pesan untuk kunci EC format SEC1 yang tidak bisa dibaca `ring`.
const SEC1_HINT: &str = "EC PRIVATE KEY (SEC1) keys are not supported. Convert the key to PKCS#8: openssl pkcs8 -topk8 -nocrypt -in key.pem";
const ENCRYPTED_HINT: &str = "Encrypted private keys are not supported. Decrypt the key first: openssl pkcs8 -topk8 -nocrypt -in key.pem";

/// Tanda tangani payload JSON menjadi JWT.
///
/// HS*: `key` adalah secret HMAC (opsional Base64). RS*/ES*: `key` adalah
/// private key PEM (PKCS#8, atau PKCS#1 untuk RSA); `key_base64` diabaikan.
/// `kid` yang tidak kosong ikut di header.
pub fn jwt_sign(
    alg: JwtAlgorithm,
    key: &str,
    key_base64: bool,
    payload: &str,
    kid: &str,
) -> Result<String, String> {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let payload = if payload.trim().is_empty() {
        "{}"
    } else {
        payload
    };
    let claims: serde_json::Value =
        serde_json::from_str(payload).map_err(|e| format!("JWT payload is not valid JSON: {e}"))?;
    let mut header = serde_json::json!({ "alg": alg.label(), "typ": "JWT" });
    if !kid.trim().is_empty() {
        header["kid"] = serde_json::Value::String(kid.trim().to_string());
    }
    let signing_input = format!(
        "{}.{}",
        b64.encode(header.to_string()),
        b64.encode(claims.to_string())
    );
    let sig = if alg.is_asymmetric() {
        sign_asymmetric(alg, key, signing_input.as_bytes())?
    } else {
        jwt_hs(alg, key, key_base64, signing_input.as_bytes())?
    };
    Ok(format!("{signing_input}.{}", b64.encode(sig)))
}

/// Tanda tangan HMAC atas `signing_input`.
fn jwt_hs(
    alg: JwtAlgorithm,
    secret: &str,
    secret_base64: bool,
    signing_input: &[u8],
) -> Result<Vec<u8>, String> {
    let key = if secret_base64 {
        base64::engine::general_purpose::STANDARD
            .decode(secret.trim())
            .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(secret.trim()))
            .map_err(|e| format!("JWT secret is not valid Base64: {e}"))?
    } else {
        secret.as_bytes().to_vec()
    };
    Ok(match alg {
        JwtAlgorithm::HS384 => hmac_sha384(&key, signing_input),
        JwtAlgorithm::HS512 => hmac_sha512(&key, signing_input),
        _ => hmac_sha256(&key, signing_input),
    })
}

/// Ambil blok PEM pertama: (label, DER). Teks di luar penanda diabaikan.
pub(crate) fn pem_blocks(pem: &str) -> Result<(String, Vec<u8>), String> {
    const BEGIN: &str = "-----BEGIN ";
    let Some(start) = pem.find(BEGIN) else {
        return Err(
            "The private key is not in PEM format (expected a -----BEGIN PRIVATE KEY----- line)"
                .into(),
        );
    };
    let rest = &pem[start + BEGIN.len()..];
    let Some(label_end) = rest.find("-----") else {
        return Err("The PEM BEGIN line is incomplete".into());
    };
    let label = rest[..label_end].trim().to_string();
    let body_and_end = &rest[label_end + 5..];
    let end_marker = format!("-----END {label}-----");
    let Some(body_end) = body_and_end.find(&end_marker) else {
        return Err(format!("The PEM block has no \"{end_marker}\" line"));
    };
    let body = &body_and_end[..body_end];
    // PKCS#1 terenkripsi (format OpenSSL lama) memakai header Proc-Type.
    if label.contains("ENCRYPTED") || body.contains("ENCRYPTED") {
        return Err(ENCRYPTED_HINT.into());
    }
    let b64: String = body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains(':'))
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("The PEM block is not valid Base64: {e}"))?;
    Ok((label, der))
}

/// Tanda tangan RS*/ES* dengan `ring` dari private key PEM.
fn sign_asymmetric(alg: JwtAlgorithm, pem: &str, msg: &[u8]) -> Result<Vec<u8>, String> {
    use ring::signature::{self, EcdsaKeyPair, RsaKeyPair};
    let (label, der) = pem_blocks(pem)?;
    let pkcs8 = match label.as_str() {
        "PRIVATE KEY" => true,
        "RSA PRIVATE KEY" => false,
        "EC PRIVATE KEY" => return Err(SEC1_HINT.into()),
        l if l.contains("PUBLIC KEY") || l == "CERTIFICATE" => {
            return Err(format!(
                "This is a {} block; {} needs the private key",
                l.to_ascii_lowercase(),
                alg.label()
            ));
        }
        other => {
            return Err(format!(
                "Unsupported PEM block \"{other}\"; expected PRIVATE KEY"
            ));
        }
    };
    let rng = ring::rand::SystemRandom::new();
    match alg {
        JwtAlgorithm::RS256 | JwtAlgorithm::RS384 | JwtAlgorithm::RS512 => {
            let kp = if pkcs8 {
                RsaKeyPair::from_pkcs8(&der)
            } else {
                RsaKeyPair::from_der(&der)
            }
            .map_err(|e| {
                format!(
                    "{} needs an RSA private key; this key was rejected ({e})",
                    alg.label()
                )
            })?;
            let padding: &'static dyn signature::RsaEncoding = match alg {
                JwtAlgorithm::RS384 => &signature::RSA_PKCS1_SHA384,
                JwtAlgorithm::RS512 => &signature::RSA_PKCS1_SHA512,
                _ => &signature::RSA_PKCS1_SHA256,
            };
            let mut sig = vec![0u8; kp.public().modulus_len()];
            kp.sign(padding, &rng, msg, &mut sig)
                .map_err(|_| format!("Signing with {} failed", alg.label()))?;
            Ok(sig)
        }
        JwtAlgorithm::ES256 | JwtAlgorithm::ES384 => {
            let (ring_alg, curve) = if alg == JwtAlgorithm::ES384 {
                (&signature::ECDSA_P384_SHA384_FIXED_SIGNING, "P-384")
            } else {
                (&signature::ECDSA_P256_SHA256_FIXED_SIGNING, "P-256")
            };
            if !pkcs8 {
                return Err(format!(
                    "{} needs a {curve} EC private key in PKCS#8 format; this is an RSA key",
                    alg.label()
                ));
            }
            let kp = EcdsaKeyPair::from_pkcs8(ring_alg, &der, &rng).map_err(|e| {
                format!(
                    "{} needs a {curve} EC private key; the key is a different type or curve ({e})",
                    alg.label()
                )
            })?;
            let sig = kp
                .sign(&rng, msg)
                .map_err(|_| format!("Signing with {} failed", alg.label()))?;
            Ok(sig.as_ref().to_vec())
        }
        _ => Err(format!("{} is not an asymmetric algorithm", alg.label())),
    }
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
    fn hs256_matches_jwt_io_example() {
        // Contoh standar jwt.io (secret "your-256-bit-secret").
        let tok = jwt_sign(
            JwtAlgorithm::HS256,
            "your-256-bit-secret",
            false,
            r#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#,
            "",
        )
        .unwrap();
        let parts: Vec<&str> = tok.split('.').collect();
        assert_eq!(parts.len(), 3);
        // Header dibuat ulang dari JSON urut, jadi cek tanda tangannya sendiri.
        let input = format!("{}.{}", parts[0], parts[1]);
        let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(hmac_sha256(b"your-256-bit-secret", input.as_bytes()));
        assert_eq!(parts[2], expected);
        assert!(jwt_sign(JwtAlgorithm::HS256, "s", false, "{not json", "").is_err());
    }

    const TEST_RSA_PEM: &str = include_str!("testdata/jwt_test_rsa.pem");

    fn b64d(s: &str) -> Vec<u8> {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(s)
            .unwrap()
    }

    fn to_pem(label: &str, der: &[u8]) -> String {
        let b = base64::engine::general_purpose::STANDARD.encode(der);
        let lines: Vec<&str> = b
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        format!(
            "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
            lines.join("\n")
        )
    }

    fn p256_pkcs8() -> Vec<u8> {
        let rng = ring::rand::SystemRandom::new();
        ring::signature::EcdsaKeyPair::generate_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .unwrap()
        .as_ref()
        .to_vec()
    }

    #[test]
    fn es256_signature_verifies() {
        use ring::signature::KeyPair;
        let der = p256_pkcs8();
        let pem = to_pem("PRIVATE KEY", &der);
        let tok = jwt_sign(JwtAlgorithm::ES256, &pem, false, r#"{"sub":"1"}"#, "").unwrap();
        let parts: Vec<&str> = tok.split('.').collect();
        let sig = b64d(parts[2]);
        assert_eq!(sig.len(), 64);
        let rng = ring::rand::SystemRandom::new();
        let kp = ring::signature::EcdsaKeyPair::from_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &der,
            &rng,
        )
        .unwrap();
        let pk = ring::signature::UnparsedPublicKey::new(
            &ring::signature::ECDSA_P256_SHA256_FIXED,
            kp.public_key().as_ref(),
        );
        let input = format!("{}.{}", parts[0], parts[1]);
        pk.verify(input.as_bytes(), &sig).unwrap();
        let header: serde_json::Value = serde_json::from_slice(&b64d(parts[0])).unwrap();
        assert_eq!(header["alg"], "ES256");
    }

    #[test]
    fn rs256_signature_verifies() {
        use ring::signature::KeyPair;
        let tok = jwt_sign(
            JwtAlgorithm::RS256,
            TEST_RSA_PEM,
            false,
            r#"{"sub":"1"}"#,
            "",
        )
        .unwrap();
        let parts: Vec<&str> = tok.split('.').collect();
        let (_, der) = pem_blocks(TEST_RSA_PEM).unwrap();
        let kp = ring::signature::RsaKeyPair::from_pkcs8(&der).unwrap();
        let pk = ring::signature::UnparsedPublicKey::new(
            &ring::signature::RSA_PKCS1_2048_8192_SHA256,
            kp.public_key().as_ref(),
        );
        let input = format!("{}.{}", parts[0], parts[1]);
        pk.verify(input.as_bytes(), &b64d(parts[2])).unwrap();
        // RS512 juga jalan dengan kunci yang sama.
        assert!(jwt_sign(JwtAlgorithm::RS512, TEST_RSA_PEM, false, "{}", "").is_ok());
    }

    #[test]
    fn kid_is_in_header() {
        let tok = jwt_sign(JwtAlgorithm::HS256, "s", false, "{}", " key-1 ").unwrap();
        let header: serde_json::Value =
            serde_json::from_slice(&b64d(tok.split('.').next().unwrap())).unwrap();
        assert_eq!(header["kid"], "key-1");
        assert_eq!(header["typ"], "JWT");
        let tok = jwt_sign(JwtAlgorithm::HS256, "s", false, "{}", "").unwrap();
        let header: serde_json::Value =
            serde_json::from_slice(&b64d(tok.split('.').next().unwrap())).unwrap();
        assert!(header.get("kid").is_none());
    }

    #[test]
    fn jwt_key_errors_are_actionable() {
        let sec1 = to_pem("EC PRIVATE KEY", b"whatever");
        let e = jwt_sign(JwtAlgorithm::ES256, &sec1, false, "{}", "").unwrap_err();
        assert!(e.contains("openssl pkcs8 -topk8 -nocrypt"), "{e}");
        let enc = to_pem("ENCRYPTED PRIVATE KEY", b"whatever");
        let e = jwt_sign(JwtAlgorithm::RS256, &enc, false, "{}", "").unwrap_err();
        assert!(
            e.contains("Encrypted private keys are not supported"),
            "{e}"
        );
        let legacy = "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\nAAAA\n-----END RSA PRIVATE KEY-----\n";
        let e = jwt_sign(JwtAlgorithm::RS256, legacy, false, "{}", "").unwrap_err();
        assert!(
            e.contains("Encrypted private keys are not supported"),
            "{e}"
        );
        let e = jwt_sign(JwtAlgorithm::RS256, "not a key", false, "{}", "").unwrap_err();
        assert!(e.contains("PEM"), "{e}");
        let e = jwt_sign(
            JwtAlgorithm::RS256,
            "-----BEGIN PRIVATE KEY-----\n!!!\n-----END PRIVATE KEY-----",
            false,
            "{}",
            "",
        )
        .unwrap_err();
        assert!(e.contains("Base64"), "{e}");
        let p256 = to_pem("PRIVATE KEY", &p256_pkcs8());
        let e = jwt_sign(JwtAlgorithm::ES384, &p256, false, "{}", "").unwrap_err();
        assert!(e.contains("P-384"), "{e}");
        let e = jwt_sign(JwtAlgorithm::RS256, &p256, false, "{}", "").unwrap_err();
        assert!(e.contains("RSA private key"), "{e}");
        let e = jwt_sign(JwtAlgorithm::ES256, TEST_RSA_PEM, false, "{}", "").unwrap_err();
        assert!(e.contains("P-256"), "{e}");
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
