//! Fakta TLS per origin HTTPS (API-TLS-001..003): apakah server masih
//! menerima TLS 1.0/1.1 (ClientHello mentah lewat TCP, karena rustls tidak
//! bisa menawarkan versi lama), dan sertifikatnya (dipercaya, untuk host
//! ini, sisa masa berlaku). Dua koneksi per origin. Kekuatan cipher tidak
//! dicek: rustls hanya menegosiasikan suite yang kuat.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Batas waktu satu koneksi TLS.
pub const TLS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TlsFacts {
    pub origin: String,
    /// Some(true) = server menerima ClientHello TLS 1.0/1.1; None = tidak bisa diuji.
    pub legacy_accepted: Option<bool>,
    /// Kegagalan verifikasi sertifikat (tidak dipercaya, kedaluwarsa, host lain).
    pub cert_error: Option<String>,
    /// Sisa hari sampai `notAfter`.
    pub expires_in_days: Option<i64>,
    /// Alasan bila sebagian tidak bisa dicek.
    pub note: Option<String>,
}

fn push_u16(out: &mut Vec<u8>, v: usize) {
    out.extend_from_slice(&(v as u16).to_be_bytes());
}

/// ClientHello TLS 1.0 (record 0x0301, versi maks 0x0302) dengan SNI dan
/// suite CBC umum.
pub fn client_hello_tls10(host: &str) -> Vec<u8> {
    // Random 32 byte: tidak perlu kuat, koneksi ditutup setelah ServerHello.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut random = [0u8; 32];
    for (i, b) in random.iter_mut().enumerate() {
        *b = ((seed >> ((i % 16) * 8)) as u8) ^ (i as u8).wrapping_mul(31);
    }
    const SUITES: &[u16] = &[
        0xc013, 0xc014, 0xc009, 0xc00a, 0x002f, 0x0035, 0x000a, 0x0033, 0x0039,
    ];
    let mut ext = Vec::new();
    // SNI hanya untuk nama host, bukan alamat IP.
    if host.parse::<std::net::IpAddr>().is_err() && !host.is_empty() {
        let name = host.as_bytes();
        ext.extend_from_slice(&[0x00, 0x00]);
        push_u16(&mut ext, name.len() + 5);
        push_u16(&mut ext, name.len() + 3);
        ext.push(0x00);
        push_u16(&mut ext, name.len());
        ext.extend_from_slice(name);
    }
    // supported_groups: secp256r1, secp384r1.
    ext.extend_from_slice(&[0x00, 0x0a, 0x00, 0x06, 0x00, 0x04, 0x00, 0x17, 0x00, 0x18]);
    // ec_point_formats: uncompressed.
    ext.extend_from_slice(&[0x00, 0x0b, 0x00, 0x02, 0x01, 0x00]);
    // renegotiation_info kosong.
    ext.extend_from_slice(&[0xff, 0x01, 0x00, 0x01, 0x00]);

    let mut body = vec![0x03, 0x02];
    body.extend_from_slice(&random);
    body.push(0x00); // session id kosong
    push_u16(&mut body, SUITES.len() * 2);
    for s in SUITES {
        body.extend_from_slice(&s.to_be_bytes());
    }
    body.extend_from_slice(&[0x01, 0x00]); // kompresi: null
    push_u16(&mut body, ext.len());
    body.extend_from_slice(&ext);

    let mut hs = vec![0x01];
    let n = body.len();
    hs.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
    hs.extend_from_slice(&body);

    let mut rec = vec![0x16, 0x03, 0x01];
    push_u16(&mut rec, hs.len());
    rec.extend_from_slice(&hs);
    rec
}

/// Kirim ClientHello TLS 1.0 lewat TcpStream, baca header record +
/// ServerHello. `Ok(true)` bila ServerHello dengan versi ≤ 0x0302,
/// `Ok(false)` bila alert, koneksi ditutup, bukan TLS, atau versi ≥ 0x0303.
pub fn legacy_probe(host: &str, port: u16, timeout: Duration) -> Result<bool, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve the host: {e}"))?
        .next()
        .ok_or_else(|| "cannot resolve the host".to_string())?;
    let mut s = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect: {e}"))?;
    s.set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    s.write_all(&client_hello_tls10(host))
        .map_err(|e| format!("write: {e}"))?;
    let mut head = [0u8; 5];
    match s.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => return Ok(false),
        Err(e) => return Err(format!("read: {e}")),
    }
    match head[0] {
        0x15 => return Ok(false),
        0x16 => {}
        _ => return Ok(false),
    }
    let mut hs = [0u8; 6];
    match s.read_exact(&mut hs) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(e) => return Err(format!("read: {e}")),
    }
    if hs[0] != 0x02 {
        return Ok(false);
    }
    let version = u16::from_be_bytes([hs[4], hs[5]]);
    Ok((0x0301..=0x0302).contains(&version))
}

/// Satu TLV DER: (tag, isi, sisa).
fn tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first & 0x80 == 0 {
        (first as usize, rest)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n].iter().fold(0usize, |a, &b| (a << 8) | b as usize);
        (len, &rest[n..])
    };
    if rest.len() < len {
        return None;
    }
    Some((tag, &rest[..len], &rest[len..]))
}

fn parse_time(tag: u8, v: &[u8]) -> Option<chrono::DateTime<chrono::Utc>> {
    let s = std::str::from_utf8(v).ok()?;
    let s = s.strip_suffix('Z')?;
    let full = match tag {
        0x17 if s.len() == 12 => {
            let yy: u32 = s[..2].parse().ok()?;
            let century = if yy >= 50 { "19" } else { "20" };
            format!("{century}{s}")
        }
        0x18 if s.len() == 14 => s.to_string(),
        _ => return None,
    };
    let naive = chrono::NaiveDateTime::parse_from_str(&full, "%Y%m%d%H%M%S").ok()?;
    Some(naive.and_utc())
}

/// `notAfter` dari sertifikat X.509 DER (UTCTime/GeneralizedTime) dengan
/// pembaca TLV kecil. Menerima Certificate utuh atau TBSCertificate saja.
pub fn der_not_after(der: &[u8]) -> Option<chrono::DateTime<chrono::Utc>> {
    let (tag, outer, _) = tlv(der)?;
    if tag != 0x30 {
        return None;
    }
    let (first_tag, first, _) = tlv(outer)?;
    let mut tbs = if first_tag == 0x30 {
        // Certificate: isi pertama adalah TBSCertificate.
        let (t, _, _) = tlv(first)?;
        if t == 0xa0 || t == 0x02 { first } else { outer }
    } else {
        outer
    };
    // [0] versi (opsional).
    let (t, _, rest) = tlv(tbs)?;
    if t == 0xa0 {
        tbs = rest;
    }
    // serial, algoritma, issuer.
    for want in [0x02u8, 0x30, 0x30] {
        let (t, _, rest) = tlv(tbs)?;
        if t != want {
            return None;
        }
        tbs = rest;
    }
    let (t, validity, _) = tlv(tbs)?;
    if t != 0x30 {
        return None;
    }
    let (_, _, rest) = tlv(validity)?; // notBefore
    let (t, v, _) = tlv(rest)?;
    parse_time(t, v)
}

/// Host dan port dari `https://host[:port]`.
fn host_port(origin: &str) -> Option<(String, u16)> {
    let rest = origin.strip_prefix("https://")?;
    let rest = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if let Some(v6) = rest.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse().ok())
            .unwrap_or(443);
        return Some((h.to_string(), port));
    }
    match rest.rsplit_once(':') {
        Some((h, p)) => Some((h.to_string(), p.parse().ok()?)),
        None => Some((rest.to_string(), 443)),
    }
}

/// Error verifikasi sertifikat dari rantai error reqwest; None bila error lain.
fn cert_problem(chain: &str) -> Option<String> {
    let l = chain.to_ascii_lowercase();
    let what = if l.contains("expired") || l.contains("notvalidyet") {
        "the certificate has expired or is not valid yet"
    } else if l.contains("notvalidforname") || l.contains("not valid for name") {
        "the certificate is for another host name"
    } else if l.contains("unknownissuer")
        || l.contains("unknown issuer")
        || l.contains("self-signed")
        || l.contains("self signed")
    {
        "the certificate is not issued by a trusted authority"
    } else if l.contains("certificate") {
        "the certificate could not be verified"
    } else {
        return None;
    };
    Some(what.to_string())
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut cur = e.source();
    while let Some(s) = cur {
        out.push_str(": ");
        out.push_str(&s.to_string());
        cur = s.source();
    }
    out
}

/// HEAD ke origin dengan `tls_info(true)`; sertifikat dari
/// `TlsInfo::peer_certificate()`. Error verifikasi → `cert_error`.
pub fn collect_tls(origin: &str) -> TlsFacts {
    let mut facts = TlsFacts {
        origin: origin.to_string(),
        ..Default::default()
    };
    let Some((host, port)) = host_port(origin) else {
        facts.note = Some("not an https origin".into());
        return facts;
    };
    let mut notes = Vec::new();
    match legacy_probe(&host, port, TLS_TIMEOUT) {
        Ok(v) => facts.legacy_accepted = Some(v),
        Err(e) => notes.push(format!("TLS 1.0/1.1 could not be tested ({e})")),
    }
    let client = reqwest::Client::builder()
        .tls_info(true)
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("tabular-audit")
        .build();
    let result = match client {
        Ok(c) => crate::runtime::block_on(async move {
            let resp = c.head(format!("{origin}/")).send().await?;
            Ok::<_, reqwest::Error>(
                resp.extensions()
                    .get::<reqwest::tls::TlsInfo>()
                    .and_then(|i| i.peer_certificate().map(<[u8]>::to_vec)),
            )
        })
        .unwrap_or_else(|| {
            log::warn!("[AUDIT] async runtime unavailable for the TLS check");
            Ok(None)
        }),
        Err(e) => Err(e),
    };
    match result {
        Ok(Some(der)) => match der_not_after(&der) {
            Some(at) => {
                facts.expires_in_days = Some((at - chrono::Utc::now()).num_days());
            }
            None => notes.push("the certificate expiry could not be read".into()),
        },
        Ok(None) => notes.push("the server certificate was not available".into()),
        Err(e) => {
            let chain = error_chain(&e);
            match cert_problem(&chain) {
                Some(p) => facts.cert_error = Some(p),
                None => notes.push("the HTTPS connection failed".into()),
            }
        }
    }
    if !notes.is_empty() {
        facts.note = Some(notes.join("; "));
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn client_hello_shape() {
        let h = client_hello_tls10("api.example.test");
        assert_eq!(h[0], 0x16);
        assert_eq!(&h[1..3], &[0x03, 0x01]);
        let rec_len = u16::from_be_bytes([h[3], h[4]]) as usize;
        assert_eq!(rec_len, h.len() - 5);
        assert_eq!(h[5], 0x01);
        let hs_len = ((h[6] as usize) << 16) | ((h[7] as usize) << 8) | h[8] as usize;
        assert_eq!(hs_len, rec_len - 4);
        assert_eq!(&h[9..11], &[0x03, 0x02]);
        let host = b"api.example.test";
        assert!(h.windows(host.len()).any(|w| w == host));
        // Panjang ekstensi konsisten dengan sisa pesan.
        let mut i = 9 + 2 + 32;
        let sid = h[i] as usize;
        i += 1 + sid;
        let suites = u16::from_be_bytes([h[i], h[i + 1]]) as usize;
        i += 2 + suites;
        let comp = h[i] as usize;
        i += 1 + comp;
        let ext_len = u16::from_be_bytes([h[i], h[i + 1]]) as usize;
        assert_eq!(i + 2 + ext_len, h.len());
        // Tanpa SNI untuk alamat IP.
        let ip = client_hello_tls10("10.0.0.1");
        assert!(ip.len() < h.len());
    }

    fn der(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if content.len() < 128 {
            out.push(content.len() as u8);
        } else {
            out.push(0x82);
            out.extend_from_slice(&(content.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(content);
        out
    }

    fn tbs(not_after: (u8, &str)) -> Vec<u8> {
        let mut body = der(0xa0, &der(0x02, &[2]));
        body.extend(der(0x02, &[0x01, 0x23]));
        body.extend(der(0x30, &der(0x06, &[0x2a, 0x86, 0x48])));
        body.extend(der(0x30, &der(0x31, &[])));
        let mut validity = der(0x17, b"240101000000Z");
        validity.extend(der(not_after.0, not_after.1.as_bytes()));
        body.extend(der(0x30, &validity));
        body.extend(der(0x30, &[]));
        der(0x30, &body)
    }

    #[test]
    fn der_not_after_reads_utc_and_generalized_time() {
        let utc = der_not_after(&tbs((0x17, "270315120000Z"))).unwrap();
        assert_eq!(utc.to_rfc3339(), "2027-03-15T12:00:00+00:00");
        let gen_time = der_not_after(&tbs((0x18, "20510101000000Z"))).unwrap();
        assert_eq!(gen_time.to_rfc3339(), "2051-01-01T00:00:00+00:00");
        // Certificate utuh: TBS di dalam SEQUENCE luar.
        let mut cert = tbs((0x17, "270315120000Z"));
        cert.extend(der(0x30, &der(0x06, &[0x2a])));
        cert.extend(der(0x03, &[0x00, 0x01]));
        let cert = der(0x30, &cert);
        assert_eq!(der_not_after(&cert), Some(utc));
        let full = tbs((0x17, "270315120000Z"));
        assert_eq!(der_not_after(&full[..full.len() - 6]), None);
        assert_eq!(der_not_after(&[]), None);
    }

    fn serve_once(reply: Option<Vec<u8>>) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 512];
                let _ = s.read(&mut buf);
                match reply {
                    Some(r) => {
                        let _ = s.write_all(&r);
                    }
                    None => std::thread::sleep(Duration::from_secs(3)),
                }
            }
        });
        port
    }

    #[test]
    fn legacy_probe_handles_non_tls_and_silence() {
        let t = Duration::from_secs(1);
        let http = serve_once(Some(b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec()));
        assert!(!matches!(legacy_probe("127.0.0.1", http, t), Ok(true)));

        let silent = serve_once(None);
        let start = std::time::Instant::now();
        assert!(legacy_probe("127.0.0.1", silent, t).is_err());
        assert!(start.elapsed() < Duration::from_millis(5_500));

        let mut hello = vec![
            0x16, 0x03, 0x01, 0x00, 0x2a, 0x02, 0x00, 0x00, 0x26, 0x03, 0x01,
        ];
        hello.extend_from_slice(&[0u8; 38]);
        let tls10 = serve_once(Some(hello));
        assert_eq!(legacy_probe("127.0.0.1", tls10, t), Ok(true));

        let alert = serve_once(Some(vec![0x15, 0x03, 0x01, 0x00, 0x02, 0x02, 0x46]));
        assert_eq!(legacy_probe("127.0.0.1", alert, t), Ok(false));
    }

    #[test]
    fn host_port_and_cert_problem() {
        assert_eq!(
            host_port("https://api.test"),
            Some(("api.test".into(), 443))
        );
        assert_eq!(
            host_port("https://api.test:8443"),
            Some(("api.test".into(), 8443))
        );
        assert_eq!(host_port("http://api.test"), None);
        assert!(cert_problem("invalid peer certificate: UnknownIssuer").is_some());
        assert!(cert_problem("connection refused").is_none());
    }
}
