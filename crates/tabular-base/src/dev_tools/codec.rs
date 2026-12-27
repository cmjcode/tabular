//! Codec Base64, URL (percent-encoding), dan tampilan hex.

use super::{ToolError, check_size};
use base64::Engine;
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum B64Variant {
    Standard,
    UrlSafe,
}

/// Hasil dekode yang siap ditampilkan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decoded {
    Text(String),
    Binary { hex: String, len: usize },
}

/// Batas byte yang ditampilkan sebagai hex (64 KB).
const MAX_HEX_BYTES: usize = 64 * 1024;

/// encodeURIComponent: semua kecuali alfanumerik dan `-_.~`.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Mode URL penuh: hanya karakter yang tidak sah di URL, plus `%` agar
/// encode lalu decode kembali ke teks semula.
const FULL_URL: &AsciiSet = &CONTROLS
    .add(b'%')
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'|')
    .add(b'\\')
    .add(b'^');

pub fn base64_encode(data: &[u8], variant: B64Variant, pad: bool) -> String {
    use base64::engine::general_purpose as gp;
    match (variant, pad) {
        (B64Variant::Standard, true) => gp::STANDARD.encode(data),
        (B64Variant::Standard, false) => gp::STANDARD_NO_PAD.encode(data),
        (B64Variant::UrlSafe, true) => gp::URL_SAFE.encode(data),
        (B64Variant::UrlSafe, false) => gp::URL_SAFE_NO_PAD.encode(data),
    }
}

/// Dekode Base64 secara longgar: whitespace diabaikan, padding opsional,
/// alfabet URL-safe dikenali dari `-` atau `_`.
pub fn base64_decode(input: &str) -> Result<Vec<u8>, ToolError> {
    use base64::engine::general_purpose as gp;
    check_size(input)?;
    // Alfabet URL-safe dinormalkan ke standar, jadi campuran keduanya juga terbaca.
    let compact: String = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    let body = compact.trim_end_matches('=');
    gp::STANDARD_NO_PAD
        .decode(body)
        .map_err(|e| ToolError::Invalid(format!("Not valid Base64: {e}")))
}

pub fn url_encode(input: &str, component: bool) -> String {
    let set = if component { COMPONENT } else { FULL_URL };
    percent_encoding::utf8_percent_encode(input, set).to_string()
}

pub fn url_decode(input: &str, plus_as_space: bool) -> Result<String, ToolError> {
    check_size(input)?;
    let bytes = input.as_bytes();
    // Validasi dulu: setiap `%` harus diikuti dua digit hex.
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let ok = bytes
                .get(i + 1..i + 3)
                .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
            if !ok {
                return Err(ToolError::Invalid(format!(
                    "Invalid percent escape at position {}",
                    i + 1
                )));
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    let source = if plus_as_space {
        input.replace('+', " ")
    } else {
        input.to_string()
    };
    percent_encoding::percent_decode_str(&source)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| ToolError::Invalid("The decoded bytes are not valid UTF-8".into()))
}

/// UTF-8 sah → teks; selain itu hex dengan spasi tiap byte (maks 64 KB tampil).
pub fn show_bytes(bytes: Vec<u8>) -> Decoded {
    match String::from_utf8(bytes) {
        Ok(text) => Decoded::Text(text),
        Err(err) => {
            let bytes = err.into_bytes();
            let len = bytes.len();
            let hex = bytes
                .iter()
                .take(MAX_HEX_BYTES)
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" ");
            Decoded::Binary { hex, len }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip_both_alphabets() {
        let data = b"hello?>";
        for variant in [B64Variant::Standard, B64Variant::UrlSafe] {
            for pad in [true, false] {
                let enc = base64_encode(data, variant, pad);
                assert_eq!(base64_decode(&enc).expect("decode"), data.to_vec());
            }
        }
        let url = base64_encode(data, B64Variant::UrlSafe, true);
        assert!(!url.contains('+') && !url.contains('/'), "{url}");
        assert_eq!(
            base64_encode(data, B64Variant::Standard, true),
            "aGVsbG8/Pg=="
        );
    }

    #[test]
    fn base64_decode_is_lenient_and_binary_shows_hex() {
        assert_eq!(base64_decode("aGVs\nbG8").expect("ws"), b"hello".to_vec());
        assert_eq!(base64_decode("_-8").expect("url"), vec![0xff, 0xef]);
        assert!(matches!(base64_decode("a$b"), Err(ToolError::Invalid(_))));
        match show_bytes(vec![0xff, 0x00]) {
            Decoded::Binary { hex, len } => {
                assert_eq!(hex, "ff 00");
                assert_eq!(len, 2);
            }
            Decoded::Text(t) => panic!("expected binary, got {t}"),
        }
        assert_eq!(show_bytes(b"hi".to_vec()), Decoded::Text("hi".into()));
    }

    #[test]
    fn url_component_vs_full() {
        assert_eq!(url_encode("a b&c/d", true), "a%20b%26c%2Fd");
        assert_eq!(url_encode("a b&c/d", false), "a%20b&c/d");
        assert_eq!(url_encode("-_.~", true), "-_.~");
        assert_eq!(url_decode("a+b%20c", true).expect("decode"), "a b c");
        assert_eq!(url_decode("a+b", false).expect("decode"), "a+b");
        assert!(matches!(
            url_decode("%zz", false),
            Err(ToolError::Invalid(_))
        ));
    }

    #[test]
    fn base64_mixed_alphabet_decodes() {
        // "+/8" dan "-_8" sama; campuran keduanya juga diterima.
        let expected = base64_decode("+/8").expect("standard");
        assert_eq!(base64_decode("+_8").expect("mixed"), expected);
        assert_eq!(base64_decode("-/8").expect("mixed"), expected);
    }

    #[test]
    fn full_url_encode_round_trips_percent() {
        assert_eq!(url_encode("50% off", false), "50%25%20off");
        for s in ["100%25 a", "a%zz", "x/y?q=1&r=%"] {
            let enc = url_encode(s, false);
            assert_eq!(url_decode(&enc, false).expect("decode"), s, "{enc}");
        }
    }
}
