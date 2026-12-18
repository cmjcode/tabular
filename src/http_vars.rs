//! Variabel dinamis untuk request HTTP (`{{$uuid}}`, `{{$timestamp}}`, ...).
//!
//! Nilai dibuat baru setiap kali placeholder diganti, jadi dua `{{$uuid}}`
//! dalam satu request menghasilkan dua UUID berbeda. Variabel pengguna dengan
//! nama yang sama tetap menang (lihat `http_tests::substitute`).

use rand::RngExt;

/// Nama variabel dinamis yang dikenal (dengan `$`), untuk autocomplete dan dokumentasi.
pub const DYNAMIC_VARS: &[(&str, &str)] = &[
    ("$uuid", "Random UUID v4"),
    ("$guid", "Same as $uuid"),
    ("$randomUUID", "Same as $uuid"),
    ("$timestamp", "Unix time in seconds"),
    ("$timestampMs", "Unix time in milliseconds"),
    ("$isoTimestamp", "Current UTC time, ISO 8601"),
    ("$randomInt", "Random integer 0-1000"),
    ("$randomString", "16 random letters and digits"),
    ("$randomEmail", "Random address at example.com"),
];

/// Nilai baru untuk nama dinamis; None bila bukan nama dinamis yang dikenal.
pub fn dynamic_value(name: &str) -> Option<String> {
    let v = match name {
        "$uuid" | "$guid" | "$randomUUID" => uuid_v4(),
        "$timestamp" => chrono::Utc::now().timestamp().to_string(),
        "$timestampMs" => chrono::Utc::now().timestamp_millis().to_string(),
        "$isoTimestamp" => chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "$randomInt" => rand::rng().random_range(0..=1000u32).to_string(),
        "$randomString" => random_alnum(16),
        "$randomEmail" => format!("user_{}@example.com", random_alnum(8)),
        _ => return None,
    };
    Some(v)
}

/// Benar bila `name` adalah variabel dinamis yang dikenal.
pub fn is_dynamic(name: &str) -> bool {
    DYNAMIC_VARS.iter().any(|(n, _)| *n == name)
}

/// UUID versi 4 dari 16 byte acak, huruf kecil `8-4-4-4-12`.
fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    rand::rng().fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40; // versi 4
    b[8] = (b[8] & 0x3f) | 0x80; // varian RFC 4122
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// String acak huruf besar/kecil dan angka sepanjang `len`.
fn random_alnum(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..len)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_has_v4_shape() {
        let u = dynamic_value("$uuid").unwrap();
        let c: Vec<char> = u.chars().collect();
        assert_eq!(c.len(), 36);
        assert_eq!(c[14], '4');
        assert!("89ab".contains(c[19]), "{u}");
        assert_eq!(u, u.to_lowercase());
        for i in [8, 13, 18, 23] {
            assert_eq!(c[i], '-');
        }
    }

    #[test]
    fn every_listed_name_has_a_value() {
        for (name, _) in DYNAMIC_VARS {
            assert!(dynamic_value(name).is_some(), "{name}");
            assert!(is_dynamic(name));
        }
        assert!(dynamic_value("$nope").is_none());
        assert!(!is_dynamic("uuid"));
    }

    #[test]
    fn email_and_string_shapes() {
        let e = dynamic_value("$randomEmail").unwrap();
        assert!(e.starts_with("user_") && e.ends_with("@example.com"), "{e}");
        assert_eq!(e.len(), "user_".len() + 8 + "@example.com".len());
        let s = dynamic_value("$randomString").unwrap();
        assert_eq!(s.len(), 16);
        assert!(s.chars().all(|c| c.is_ascii_alphanumeric()));
        let n: u32 = dynamic_value("$randomInt").unwrap().parse().unwrap();
        assert!(n <= 1000);
        assert!(dynamic_value("$isoTimestamp").unwrap().ends_with('Z'));
    }
}
