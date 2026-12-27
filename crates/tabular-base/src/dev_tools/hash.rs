//! Hash (MD5, SHA-1, SHA-2) dan HMAC dalam bentuk hex.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Digest;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlg {
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    pub const ALL: [HashAlg; 5] = [
        HashAlg::Md5,
        HashAlg::Sha1,
        HashAlg::Sha256,
        HashAlg::Sha384,
        HashAlg::Sha512,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HashAlg::Md5 => "MD5",
            HashAlg::Sha1 => "SHA-1",
            HashAlg::Sha256 => "SHA-256",
            HashAlg::Sha384 => "SHA-384",
            HashAlg::Sha512 => "SHA-512",
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn digest_hex(alg: HashAlg, data: &[u8]) -> String {
    match alg {
        HashAlg::Md5 => hex(&md_5::Md5::digest(data)),
        HashAlg::Sha1 => hex(&sha1::Sha1::digest(data)),
        HashAlg::Sha256 => hex(&sha2::Sha256::digest(data)),
        HashAlg::Sha384 => hex(&sha2::Sha384::digest(data)),
        HashAlg::Sha512 => hex(&sha2::Sha512::digest(data)),
    }
}

/// HMAC menerima kunci sepanjang apa pun, jadi `new_from_slice` tidak gagal;
/// bila gagal juga, hasilnya string kosong (bukan panic).
macro_rules! hmac_hex_with {
    ($digest:ty, $key:expr, $data:expr) => {{
        match <Hmac<$digest> as KeyInit>::new_from_slice($key) {
            Ok(mut mac) => {
                mac.update($data);
                hex(&mac.finalize().into_bytes())
            }
            Err(_) => String::new(),
        }
    }};
}

pub fn hmac_hex(alg: HashAlg, key: &[u8], data: &[u8]) -> String {
    match alg {
        HashAlg::Md5 => hmac_hex_with!(md_5::Md5, key, data),
        HashAlg::Sha1 => hmac_hex_with!(sha1::Sha1, key, data),
        HashAlg::Sha256 => hmac_hex_with!(sha2::Sha256, key, data),
        HashAlg::Sha384 => hmac_hex_with!(sha2::Sha384, key, data),
        HashAlg::Sha512 => hmac_hex_with!(sha2::Sha512, key, data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digests() {
        assert_eq!(
            digest_hex(HashAlg::Sha256, b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            digest_hex(HashAlg::Md5, b""),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(
            digest_hex(HashAlg::Sha1, b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(digest_hex(HashAlg::Sha384, b"abc").len(), 96);
        assert_eq!(digest_hex(HashAlg::Sha512, b"abc").len(), 128);
    }

    #[test]
    fn hmac_rfc4231_case2() {
        assert_eq!(
            hmac_hex(HashAlg::Sha256, b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
