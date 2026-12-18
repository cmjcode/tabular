//! HTTP Digest auth (RFC 7616, kompatibel RFC 2617): kirim sekali, baca
//! tantangan `WWW-Authenticate: Digest ...` dari 401, lalu kirim ulang.

use crate::http_send::{RequestSpec, build_request};
use md_5::Md5;
use sha2::{Digest as _, Sha256};

/// Parameter tantangan Digest dari server.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Challenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    pub algorithm: String,
    /// `auth` bila server menawarkannya; kosong berarti mode RFC 2069.
    pub qop: Option<String>,
}

/// Pecah `key=value, key="v, with comma"` menjadi pasangan.
pub(crate) fn parse_params(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        while matches!(chars.peek(), Some(c) if *c == ',' || c.is_whitespace()) {
            chars.next();
        }
        let mut key = String::new();
        while let Some(&c) = chars.peek() {
            if c == '=' || c == ',' {
                break;
            }
            key.push(c);
            chars.next();
        }
        if key.trim().is_empty() {
            break;
        }
        let mut value = String::new();
        if chars.peek() == Some(&'=') {
            chars.next();
            if chars.peek() == Some(&'"') {
                chars.next();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            if let Some(n) = chars.next() {
                                value.push(n);
                            }
                        }
                        '"' => break,
                        _ => value.push(c),
                    }
                }
            } else {
                while let Some(&c) = chars.peek() {
                    if c == ',' {
                        break;
                    }
                    value.push(c);
                    chars.next();
                }
            }
        }
        out.push((key.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    out
}

/// Ambil tantangan Digest pertama dari header `WWW-Authenticate`.
pub fn parse_challenge<'a>(headers: impl IntoIterator<Item = &'a str>) -> Option<Challenge> {
    for h in headers {
        let h = h.trim();
        let Some(rest) = h
            .get(..6)
            .filter(|p| p.eq_ignore_ascii_case("digest"))
            .map(|_| &h[6..])
        else {
            continue;
        };
        let mut c = Challenge {
            algorithm: "MD5".into(),
            ..Default::default()
        };
        for (k, v) in parse_params(rest) {
            match k.as_str() {
                "realm" => c.realm = v,
                "nonce" => c.nonce = v,
                "opaque" => c.opaque = Some(v),
                "algorithm" => c.algorithm = v,
                "qop" if v.split(',').any(|q| q.trim().eq_ignore_ascii_case("auth")) => {
                    c.qop = Some("auth".into());
                }
                _ => {}
            }
        }
        if !c.nonce.is_empty() {
            return Some(c);
        }
    }
    None
}

fn h(alg: &str, data: &str) -> Result<String, String> {
    let base = alg.trim_end_matches("-sess").trim_end_matches("-SESS");
    if base.eq_ignore_ascii_case("MD5") {
        Ok(super::sign::hex(&Md5::digest(data.as_bytes())))
    } else if base.eq_ignore_ascii_case("SHA-256") {
        Ok(super::sign::hex(&Sha256::digest(data.as_bytes())))
    } else {
        Err(format!("Digest algorithm '{alg}' is not supported"))
    }
}

/// Nilai header `Authorization: Digest ...`.
#[allow(clippy::too_many_arguments)]
pub fn authorization(
    c: &Challenge,
    user: &str,
    pass: &str,
    method: &str,
    uri: &str,
    cnonce: &str,
    nc: u32,
) -> Result<String, String> {
    let alg = c.algorithm.as_str();
    let mut ha1 = h(alg, &format!("{user}:{}:{pass}", c.realm))?;
    if alg.to_ascii_lowercase().ends_with("-sess") {
        ha1 = h(alg, &format!("{ha1}:{}:{cnonce}", c.nonce))?;
    }
    let ha2 = h(alg, &format!("{method}:{uri}"))?;
    let nc = format!("{nc:08x}");
    let response = match &c.qop {
        Some(qop) => h(alg, &format!("{ha1}:{}:{nc}:{cnonce}:{qop}:{ha2}", c.nonce))?,
        None => h(alg, &format!("{ha1}:{}:{ha2}", c.nonce))?,
    };
    let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={alg}, response=\"{response}\"",
        q(user),
        q(&c.realm),
        q(&c.nonce),
        q(uri)
    );
    if let Some(qop) = &c.qop {
        out.push_str(&format!(", qop={qop}, nc={nc}, cnonce=\"{cnonce}\""));
    }
    if let Some(o) = &c.opaque {
        out.push_str(&format!(", opaque=\"{}\"", q(o)));
    }
    Ok(out)
}

/// `map_err` memetakan galat reqwest (timeout, redirect) sesuai pengaturan klien.
pub async fn execute(
    client: &reqwest::Client,
    spec: &RequestSpec,
    map_err: &(dyn Fn(reqwest::Error) -> String + Sync),
) -> Result<reqwest::Response, String> {
    let first = build_request(client, spec, &[])?;
    let resp = client.execute(first).await.map_err(map_err)?;
    if resp.status() != reqwest::StatusCode::UNAUTHORIZED {
        return Ok(resp);
    }
    let challenge = parse_challenge(
        resp.headers()
            .get_all(reqwest::header::WWW_AUTHENTICATE)
            .iter()
            .filter_map(|v| v.to_str().ok()),
    );
    let Some(challenge) = challenge else {
        // Server tidak meminta Digest: tampilkan 401 apa adanya.
        return Ok(resp);
    };
    // Habiskan body agar koneksi bisa dipakai ulang.
    let _ = resp.bytes().await;

    let mut req = build_request(client, spec, &[])?;
    let uri = match req.url().query() {
        Some(q) => format!("{}?{q}", req.url().path()),
        None => req.url().path().to_string(),
    };
    let cnonce = super::sign::OAuth1Nonce::fresh().nonce;
    let header = authorization(
        &challenge,
        &spec.basic_user,
        &spec.basic_pass,
        req.method().as_str(),
        &uri,
        &cnonce,
        1,
    )?;
    super::insert_header(&mut req, "Authorization", &header)?;
    client.execute(req).await.map_err(map_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc2617_example() {
        let c = parse_challenge([
            "Basic realm=\"x\"",
            r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#,
        ])
        .unwrap();
        assert_eq!(c.realm, "testrealm@host.com");
        assert_eq!(c.qop.as_deref(), Some("auth"));
        let a = authorization(
            &c,
            "Mufasa",
            "Circle Of Life",
            "GET",
            "/dir/index.html",
            "0a4f113b",
            1,
        )
        .unwrap();
        assert!(
            a.contains("response=\"6629fae49393a05397450978507c4ef1\""),
            "{a}"
        );
        assert!(a.contains("nc=00000001"));
        assert!(a.contains("opaque=\"5ccc069c403ebaf9f0171e9517f40e41\""));
    }

    #[test]
    fn rejects_unknown_algorithm() {
        let c = Challenge {
            nonce: "n".into(),
            algorithm: "SHA-512-256".into(),
            ..Default::default()
        };
        assert!(authorization(&c, "u", "p", "GET", "/", "c", 1).is_err());
    }
}
