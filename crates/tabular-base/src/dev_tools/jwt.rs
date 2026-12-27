//! Dekode JWT (JWS) dan verifikasi tanda tangan HMAC (HS256/384/512).

use super::{ToolError, check_size};
use base64::Engine;

/// Hasil dekode token.
#[derive(Debug, Clone)]
pub struct JwtParts {
    pub header: serde_json::Value,
    pub payload: serde_json::Value,
    /// "HS256", "RS256", "none", ... ("" bila tidak ada)
    pub alg: String,
    /// exp, iat, nbf dalam urutan itu, bila ada
    pub claims: Vec<ClaimNote>,
}

/// Catatan satu klaim waktu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimNote {
    pub name: &'static str,
    pub unix: i64,
    pub utc: String,
    pub status: ClaimStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimStatus {
    Ok,
    Expired,
    NotYetValid,
    Info,
}

/// Hasil verifikasi tanda tangan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verify {
    Valid,
    Invalid,
    NotChecked(String),
}

/// Bandingkan HMAC secara constant-time (`verify_slice`).
macro_rules! hmac_ok {
    ($digest:ty, $key:expr, $data:expr, $sig:expr) => {{
        match <hmac::Hmac<$digest> as hmac::KeyInit>::new_from_slice($key) {
            Ok(mut mac) => {
                hmac::Mac::update(&mut mac, $data);
                hmac::Mac::verify_slice(mac, $sig).is_ok()
            }
            Err(_) => false,
        }
    }};
}

/// Buang spasi dan awalan `Bearer ` (tanpa peduli huruf besar/kecil).
fn strip_token(token: &str) -> &str {
    let t = token.trim();
    match t.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("bearer ") => t[7..].trim(),
        _ => t,
    }
}

/// Dekode satu segmen base64url (padding `=` dibuang dulu).
fn b64url(seg: &str) -> Result<Vec<u8>, ToolError> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(seg.trim_end_matches('='))
        .map_err(|e| ToolError::Invalid(format!("Segment is not base64url: {e}")))
}

fn json_segment(seg: &str, what: &str) -> Result<serde_json::Value, ToolError> {
    let bytes = b64url(seg)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ToolError::Invalid(format!("The {what} is not valid JSON: {e}")))
}

/// Pecah token menjadi segmen; tolak JWE dan bentuk lain.
fn segments(token: &str) -> Result<Vec<&str>, ToolError> {
    let parts: Vec<&str> = strip_token(token).split('.').collect();
    match parts.len() {
        2 | 3 => Ok(parts),
        5 => Err(ToolError::Unsupported(
            "Encrypted tokens (JWE) cannot be decoded without the key".into(),
        )),
        _ => Err(ToolError::Invalid(
            "A JWT has three parts separated by dots (header.payload.signature)".into(),
        )),
    }
}

pub fn decode(token: &str, now_unix: i64) -> Result<JwtParts, ToolError> {
    check_size(token)?;
    let parts = segments(token)?;
    let header = json_segment(parts[0], "header")?;
    let payload = json_segment(parts[1], "payload")?;
    let alg = header
        .get("alg")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let mut claims = Vec::new();
    for name in ["exp", "iat", "nbf"] {
        let Some(unix) = payload.get(name).and_then(claim_seconds) else {
            continue;
        };
        let status = match name {
            "exp" if unix < now_unix => ClaimStatus::Expired,
            "nbf" if unix > now_unix => ClaimStatus::NotYetValid,
            "iat" => ClaimStatus::Info,
            _ => ClaimStatus::Ok,
        };
        let utc = chrono::DateTime::from_timestamp(unix, 0)
            .map(|d| d.to_rfc3339())
            .unwrap_or_else(|| "out of range".into());
        claims.push(ClaimNote {
            name,
            unix,
            utc,
            status,
        });
    }
    Ok(JwtParts {
        header,
        payload,
        alg,
        claims,
    })
}

/// Klaim waktu boleh bilangan bulat atau pecahan (NumericDate).
fn claim_seconds(v: &serde_json::Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}

pub fn verify(token: &str, secret: &[u8]) -> Verify {
    let Ok(parts) = segments(token) else {
        return Verify::NotChecked("The token cannot be read".into());
    };
    let Ok(header) = json_segment(parts[0], "header") else {
        return Verify::NotChecked("The header cannot be read".into());
    };
    let alg = header
        .get("alg")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let Some(sig_b64) = parts.get(2).filter(|s| !s.is_empty()) else {
        return Verify::NotChecked("The token has no signature".into());
    };
    let Ok(sig) = b64url(sig_b64) else {
        return Verify::Invalid;
    };
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    let ok = match alg {
        "HS256" => hmac_ok!(sha2::Sha256, secret, signing_input.as_bytes(), &sig),
        "HS384" => hmac_ok!(sha2::Sha384, secret, signing_input.as_bytes(), &sig),
        "HS512" => hmac_ok!(sha2::Sha512, secret, signing_input.as_bytes(), &sig),
        "" | "none" => return Verify::NotChecked("The token is not signed".into()),
        other => {
            return Verify::NotChecked(format!(
                "Signature not checked: {other} needs the public key (not supported yet)"
            ));
        }
    };
    if ok { Verify::Valid } else { Verify::Invalid }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    fn seg(v: &serde_json::Value) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
    }

    #[test]
    fn decodes_hs256_sample() {
        let p = decode(SAMPLE, 1_600_000_000).expect("token valid");
        assert_eq!(p.alg, "HS256");
        assert_eq!(p.payload["name"], "John Doe");
        assert_eq!(p.claims.len(), 1);
        assert_eq!(p.claims[0].name, "iat");
        assert_eq!(p.claims[0].unix, 1516239022);
        assert_eq!(p.claims[0].status, ClaimStatus::Info);
    }

    #[test]
    fn verify_hs256_with_secret() {
        assert_eq!(verify(SAMPLE, b"your-256-bit-secret"), Verify::Valid);
        assert_eq!(verify(SAMPLE, b"wrong"), Verify::Invalid);
    }

    #[test]
    fn expired_and_not_yet_valid() {
        let now = 1_700_000_000;
        let h = seg(&serde_json::json!({"alg":"HS256"}));
        let p = seg(&serde_json::json!({"exp": now - 1, "nbf": now + 60}));
        let token = format!("{h}.{p}.sig");
        let parts = decode(&token, now).expect("decode");
        let exp = parts.claims.iter().find(|c| c.name == "exp").expect("exp");
        let nbf = parts.claims.iter().find(|c| c.name == "nbf").expect("nbf");
        assert_eq!(exp.status, ClaimStatus::Expired);
        assert_eq!(nbf.status, ClaimStatus::NotYetValid);
        assert_eq!(parts.claims[0].name, "exp");
    }

    #[test]
    fn bearer_prefix_and_bad_input() {
        let p = decode(&format!("  bearer {SAMPLE}\n"), 0).expect("bearer");
        assert_eq!(p.alg, "HS256");
        assert!(matches!(decode("abc", 0), Err(ToolError::Invalid(_))));
        assert!(matches!(
            decode("a.b.c.d.e", 0),
            Err(ToolError::Unsupported(_))
        ));
        // Dua segmen (JWS tanpa tanda tangan) diterima.
        let h = seg(&serde_json::json!({"alg":"none"}));
        let b = seg(&serde_json::json!({"x":1}));
        assert_eq!(
            decode(&format!("{h}.{b}"), 0).expect("unsigned").alg,
            "none"
        );
    }

    #[test]
    fn rs256_is_not_checked() {
        let h = seg(&serde_json::json!({"alg":"RS256"}));
        let b = seg(&serde_json::json!({"sub":"x"}));
        assert!(matches!(
            verify(&format!("{h}.{b}.c2ln"), b"k"),
            Verify::NotChecked(_)
        ));
    }
}
