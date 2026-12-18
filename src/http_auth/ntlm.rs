//! NTLM (NTLMv2) lewat HTTP: Type 1 → tantangan Type 2 di 401 → Type 3,
//! semuanya di satu koneksi TCP (NTLM mengautentikasi koneksi, bukan request).
//! Kredensial memakai `basic_user`/`basic_pass`; domain dari field NTLM atau
//! dari username berbentuk `DOMAIN\user`.

use crate::http_send::{RequestSpec, build_request};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};

const SIGNATURE: &[u8; 8] = b"NTLMSSP\0";
const NEGOTIATE_UNICODE: u32 = 0x0000_0001;
const NEGOTIATE_OEM: u32 = 0x0000_0002;
const REQUEST_TARGET: u32 = 0x0000_0004;
const NEGOTIATE_NTLM: u32 = 0x0000_0200;
const NEGOTIATE_ALWAYS_SIGN: u32 = 0x0000_8000;
const NEGOTIATE_EXTENDED_SESSIONSECURITY: u32 = 0x0008_0000;
const NEGOTIATE_VERSION: u32 = 0x0200_0000;
const NEGOTIATE_128: u32 = 0x2000_0000;
const NEGOTIATE_KEY_EXCH: u32 = 0x4000_0000;
const NEGOTIATE_56: u32 = 0x8000_0000;

const TYPE1_FLAGS: u32 = NEGOTIATE_UNICODE
    | NEGOTIATE_OEM
    | REQUEST_TARGET
    | NEGOTIATE_NTLM
    | NEGOTIATE_ALWAYS_SIGN
    | NEGOTIATE_EXTENDED_SESSIONSECURITY
    | NEGOTIATE_128
    | NEGOTIATE_56;

/// MD4 (RFC 1320); hanya untuk NT hash, tidak ada crate MD4 di dependency tree.
pub(crate) fn md4(input: &[u8]) -> [u8; 16] {
    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let f = |x: u32, y: u32, z: u32| (x & y) | (!x & z);
    let g = |x: u32, y: u32, z: u32| (x & y) | (x & z) | (y & z);
    let h = |x: u32, y: u32, z: u32| x ^ y ^ z;
    let (mut a, mut b, mut c, mut d) = (
        0x6745_2301u32,
        0xefcd_ab89u32,
        0x98ba_dcfeu32,
        0x1032_5476u32,
    );
    for chunk in msg.chunks(64) {
        let mut x = [0u32; 16];
        for (i, w) in chunk.chunks(4).enumerate() {
            x[i] = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        }
        let (aa, bb, cc, dd) = (a, b, c, d);
        for i in [0usize, 4, 8, 12] {
            a = a.wrapping_add(f(b, c, d)).wrapping_add(x[i]).rotate_left(3);
            d = d
                .wrapping_add(f(a, b, c))
                .wrapping_add(x[i + 1])
                .rotate_left(7);
            c = c
                .wrapping_add(f(d, a, b))
                .wrapping_add(x[i + 2])
                .rotate_left(11);
            b = b
                .wrapping_add(f(c, d, a))
                .wrapping_add(x[i + 3])
                .rotate_left(19);
        }
        const K2: u32 = 0x5a82_7999;
        for i in 0..4 {
            a = a
                .wrapping_add(g(b, c, d))
                .wrapping_add(x[i])
                .wrapping_add(K2)
                .rotate_left(3);
            d = d
                .wrapping_add(g(a, b, c))
                .wrapping_add(x[i + 4])
                .wrapping_add(K2)
                .rotate_left(5);
            c = c
                .wrapping_add(g(d, a, b))
                .wrapping_add(x[i + 8])
                .wrapping_add(K2)
                .rotate_left(9);
            b = b
                .wrapping_add(g(c, d, a))
                .wrapping_add(x[i + 12])
                .wrapping_add(K2)
                .rotate_left(13);
        }
        const K3: u32 = 0x6ed9_eba1;
        for i in [0usize, 2, 1, 3] {
            a = a
                .wrapping_add(h(b, c, d))
                .wrapping_add(x[i])
                .wrapping_add(K3)
                .rotate_left(3);
            d = d
                .wrapping_add(h(a, b, c))
                .wrapping_add(x[i + 8])
                .wrapping_add(K3)
                .rotate_left(9);
            c = c
                .wrapping_add(h(d, a, b))
                .wrapping_add(x[i + 4])
                .wrapping_add(K3)
                .rotate_left(11);
            b = b
                .wrapping_add(h(c, d, a))
                .wrapping_add(x[i + 12])
                .wrapping_add(K3)
                .rotate_left(15);
        }
        a = a.wrapping_add(aa);
        b = b.wrapping_add(bb);
        c = c.wrapping_add(cc);
        d = d.wrapping_add(dd);
    }
    let mut out = [0u8; 16];
    for (i, v) in [a, b, c, d].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut m =
        <Hmac<md_5::Md5> as KeyInit>::new_from_slice(key).expect("HMAC menerima kunci apa pun");
    m.update(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&m.finalize().into_bytes());
    out
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// NTOWFv2 (MS-NLMP §3.3.2).
pub(crate) fn ntowf_v2(user: &str, domain: &str, pass: &str) -> [u8; 16] {
    let nt_hash = md4(&utf16le(pass));
    hmac_md5(
        &nt_hash,
        &utf16le(&format!("{}{domain}", user.to_uppercase())),
    )
}

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Pesan negotiate (Type 1), tanpa domain/workstation.
pub fn type1() -> Vec<u8> {
    let mut m = Vec::with_capacity(32);
    m.extend_from_slice(SIGNATURE);
    m.extend_from_slice(&1u32.to_le_bytes());
    m.extend_from_slice(&TYPE1_FLAGS.to_le_bytes());
    m.extend_from_slice(&[0u8; 16]); // domain + workstation kosong
    m
}

#[derive(Debug)]
pub struct Type2 {
    pub flags: u32,
    pub challenge: [u8; 8],
    pub target_info: Vec<u8>,
}

pub fn parse_type2(b: &[u8]) -> Result<Type2, String> {
    let bad = || "The server sent an invalid NTLM challenge".to_string();
    if b.len() < 32 || &b[..8] != SIGNATURE || u32le(b, 8) != Some(2) {
        return Err(bad());
    }
    let flags = u32le(b, 20).ok_or_else(bad)?;
    let mut challenge = [0u8; 8];
    challenge.copy_from_slice(&b[24..32]);
    let target_info = match (u16le(b, 40), u32le(b, 44)) {
        (Some(len), Some(off)) if len > 0 => b
            .get(off as usize..off as usize + len as usize)
            .ok_or_else(bad)?
            .to_vec(),
        _ => Vec::new(),
    };
    Ok(Type2 {
        flags,
        challenge,
        target_info,
    })
}

/// Nilai MsvAvTimestamp (AvId 7) dari target info, bila ada.
fn av_timestamp(ti: &[u8]) -> Option<[u8; 8]> {
    let mut at = 0;
    while let (Some(id), Some(len)) = (u16le(ti, at), u16le(ti, at + 2)) {
        let start = at + 4;
        let end = start + len as usize;
        match id {
            0 => return None,
            7 if len == 8 => return ti.get(start..end)?.try_into().ok(),
            _ => {}
        }
        at = end;
    }
    None
}

fn filetime_now() -> [u8; 8] {
    let unix = chrono::Utc::now();
    let ticks = (unix.timestamp() as u64 + 11_644_473_600) * 10_000_000
        + u64::from(unix.timestamp_subsec_nanos() / 100);
    ticks.to_le_bytes()
}

/// Pisahkan `DOMAIN\user` bila field domain kosong.
pub fn split_user<'a>(user: &'a str, domain: &'a str) -> (&'a str, &'a str) {
    if domain.trim().is_empty() {
        if let Some((d, u)) = user.split_once('\\') {
            return (u, d);
        }
    }
    (user, domain.trim())
}

/// Pesan authenticate (Type 3) dengan respons NTLMv2.
pub fn type3(
    user: &str,
    domain: &str,
    pass: &str,
    workstation: &str,
    t2: &Type2,
    client_nonce: [u8; 8],
    now: [u8; 8],
) -> Vec<u8> {
    let v2 = ntowf_v2(user, domain, pass);
    let server_ts = av_timestamp(&t2.target_info);
    let ts = server_ts.unwrap_or(now);

    let mut blob = vec![1u8, 1, 0, 0, 0, 0, 0, 0];
    blob.extend_from_slice(&ts);
    blob.extend_from_slice(&client_nonce);
    blob.extend_from_slice(&[0u8; 4]);
    blob.extend_from_slice(&t2.target_info);
    blob.extend_from_slice(&[0u8; 4]);

    let mut proof_input = t2.challenge.to_vec();
    proof_input.extend_from_slice(&blob);
    let mut nt = hmac_md5(&v2, &proof_input).to_vec();
    nt.extend_from_slice(&blob);

    // Dengan timestamp dari server, LMv2 wajib dikirim sebagai nol.
    let lm = if server_ts.is_some() {
        vec![0u8; 24]
    } else {
        let mut input = t2.challenge.to_vec();
        input.extend_from_slice(&client_nonce);
        let mut lm = hmac_md5(&v2, &input).to_vec();
        lm.extend_from_slice(&client_nonce);
        lm
    };

    let domain_b = utf16le(domain);
    let user_b = utf16le(user);
    let ws_b = utf16le(workstation);
    let flags =
        (t2.flags & !(NEGOTIATE_KEY_EXCH | NEGOTIATE_VERSION | NEGOTIATE_OEM)) | NEGOTIATE_UNICODE;

    let mut header = Vec::with_capacity(64);
    let mut payload = Vec::new();
    header.extend_from_slice(SIGNATURE);
    header.extend_from_slice(&3u32.to_le_bytes());
    let mut secbuf = |header: &mut Vec<u8>, data: &[u8]| {
        let off = 64 + payload.len();
        header.extend_from_slice(&(data.len() as u16).to_le_bytes());
        header.extend_from_slice(&(data.len() as u16).to_le_bytes());
        header.extend_from_slice(&(off as u32).to_le_bytes());
        payload.extend_from_slice(data);
    };
    secbuf(&mut header, &lm);
    secbuf(&mut header, &nt);
    secbuf(&mut header, &domain_b);
    secbuf(&mut header, &user_b);
    secbuf(&mut header, &ws_b);
    secbuf(&mut header, &[]); // session key
    header.extend_from_slice(&flags.to_le_bytes());
    header.extend_from_slice(&payload);
    header
}

/// Cari token tantangan `NTLM <b64>` / `Negotiate <b64>` di header 401.
fn challenge_token<'a>(values: impl IntoIterator<Item = &'a str>, scheme: &str) -> Option<Vec<u8>> {
    values.into_iter().find_map(|v| {
        let (s, tok) = v.trim().split_once(' ')?;
        if !s.eq_ignore_ascii_case(scheme) {
            return None;
        }
        base64::engine::general_purpose::STANDARD
            .decode(tok.trim())
            .ok()
    })
}

/// `builder` berasal dari pengaturan klien (timeout, proxy, TLS); `map_err`
/// memetakan galat reqwest sesuai pengaturan itu.
pub async fn execute(
    builder: reqwest::ClientBuilder,
    spec: &RequestSpec,
    map_err: &(dyn Fn(reqwest::Error) -> String + Sync),
) -> Result<reqwest::Response, String> {
    // Klien khusus: HTTP/1.1 dan satu koneksi per host agar handshake
    // berlangsung di koneksi yang sama.
    let client = builder
        .http1_only()
        .pool_max_idle_per_host(1)
        .build()
        .map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let (user, domain) = split_user(&spec.basic_user, &spec.auth.ntlm_domain);
    let workstation = spec.auth.ntlm_workstation.trim();

    let mut last = None;
    for scheme in ["NTLM", "Negotiate"] {
        let header = (
            "Authorization".to_string(),
            format!("{scheme} {}", b64.encode(type1())),
        );
        let req = build_request(&client, spec, &[header])?;
        let resp = client.execute(req).await.map_err(map_err)?;
        if resp.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(resp);
        }
        let token = challenge_token(
            resp.headers()
                .get_all(reqwest::header::WWW_AUTHENTICATE)
                .iter()
                .filter_map(|v| v.to_str().ok()),
            scheme,
        );
        let Some(token) = token else {
            last = Some(resp);
            continue;
        };
        // Body harus dibaca habis supaya koneksi kembali ke pool dan dipakai
        // ulang untuk pesan Type 3.
        let _ = resp.bytes().await;
        let t2 = parse_type2(&token)?;
        let mut nonce = [0u8; 8];
        {
            use rand::RngExt;
            rand::rng().fill(&mut nonce);
        }
        let msg = type3(
            user,
            domain,
            &spec.basic_pass,
            workstation,
            &t2,
            nonce,
            filetime_now(),
        );
        let header = (
            "Authorization".to_string(),
            format!("{scheme} {}", b64.encode(msg)),
        );
        let req = build_request(&client, spec, &[header])?;
        return client.execute(req).await.map_err(map_err);
    }
    last.ok_or_else(|| "NTLM handshake failed".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_auth::sign::hex;

    #[test]
    fn md4_rfc1320_vectors() {
        assert_eq!(hex(&md4(b"")), "31d6cfe0d16ae931b73c59d7e0c089c0");
        assert_eq!(hex(&md4(b"abc")), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(
            hex(&md4(
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
            )),
            "e33b4ddc9c38f2199c3e7b164fcc0536"
        );
    }

    #[test]
    fn ntlmv2_ms_nlmp_vectors() {
        // MS-NLMP §4.2.4.
        assert_eq!(
            hex(&ntowf_v2("User", "Domain", "Password")),
            "0c868a403bfd7a93a3001ef22ef02e3f"
        );
        let t2 = Type2 {
            flags: 0,
            challenge: [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef],
            target_info: Vec::new(),
        };
        let msg = type3(
            "User", "Domain", "Password", "COMPUTER", &t2, [0xaa; 8], [0; 8],
        );
        let lm_len = u16le(&msg, 12).unwrap() as usize;
        let lm_off = u32le(&msg, 16).unwrap() as usize;
        assert_eq!(
            hex(&msg[lm_off..lm_off + lm_len]),
            "86c35097ac9cec102554764a57cccc19aaaaaaaaaaaaaaaa"
        );
    }

    #[test]
    fn parses_type2_and_rejects_garbage() {
        let mut b = Vec::new();
        b.extend_from_slice(SIGNATURE);
        b.extend_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 8]); // target name
        b.extend_from_slice(&0x0000_8201u32.to_le_bytes());
        b.extend_from_slice(&[9u8; 8]);
        b.extend_from_slice(&[0u8; 8]);
        let ti = [7u8, 0, 8, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0];
        b.extend_from_slice(&(ti.len() as u16).to_le_bytes());
        b.extend_from_slice(&(ti.len() as u16).to_le_bytes());
        b.extend_from_slice(&48u32.to_le_bytes());
        b.extend_from_slice(&ti);
        let t2 = parse_type2(&b).unwrap();
        assert_eq!(t2.challenge, [9u8; 8]);
        assert_eq!(
            av_timestamp(&t2.target_info),
            Some([1, 2, 3, 4, 5, 6, 7, 8])
        );
        assert!(parse_type2(b"NTLMSSP\0garbage").is_err());
    }

    #[test]
    fn splits_domain_from_username() {
        assert_eq!(split_user("CORP\\alice", ""), ("alice", "CORP"));
        assert_eq!(split_user("CORP\\alice", "X"), ("CORP\\alice", "X"));
    }
}
