//! UUID v4/v7: buat baru dan periksa isi UUID yang ditempel.

use super::ToolError;

/// Ringkasan isi sebuah UUID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UuidInfo {
    pub canonical: String,
    pub version: Option<usize>,
    pub variant: String,
    /// Waktu pembuatan (ms sejak epoch) untuk UUID berbasis waktu (v1, v6, v7).
    pub unix_ms: Option<i64>,
}

pub fn uuid_v4() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn uuid_v7() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Terima bentuk tanpa tanda hubung, huruf besar, kurung kurawal, dan
/// awalan `urn:uuid:`.
pub fn inspect_uuid(input: &str) -> Result<UuidInfo, ToolError> {
    let trimmed = input.trim();
    let body = match trimmed.get(..9) {
        Some(p) if p.eq_ignore_ascii_case("urn:uuid:") => &trimmed[9..],
        _ => trimmed,
    };
    let id =
        uuid::Uuid::parse_str(body).map_err(|e| ToolError::Invalid(format!("Not a UUID: {e}")))?;
    let variant = match id.get_variant() {
        uuid::Variant::NCS => "NCS (reserved)",
        uuid::Variant::RFC4122 => "RFC 9562",
        uuid::Variant::Microsoft => "Microsoft (reserved)",
        uuid::Variant::Future => "Future (reserved)",
        _ => "Unknown",
    }
    .to_string();
    let unix_ms = id.get_timestamp().map(|ts| {
        let (secs, nanos) = ts.to_unix();
        (secs as i64) * 1000 + i64::from(nanos / 1_000_000)
    });
    Ok(UuidInfo {
        canonical: id.hyphenated().to_string(),
        version: Some(id.get_version_num()).filter(|v| *v != 0),
        variant,
        unix_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_versions_and_v7_time() {
        assert_eq!(inspect_uuid(&uuid_v4()).expect("v4").version, Some(4));
        let v7 = inspect_uuid(&uuid_v7()).expect("v7");
        assert_eq!(v7.version, Some(7));
        let now = chrono::Utc::now().timestamp_millis();
        let ms = v7.unix_ms.expect("v7 has time");
        assert!((ms - now).abs() < 5_000, "{ms} vs {now}");
        let v1 = inspect_uuid("{6BA7B810-9DAD-11D1-80B4-00C04FD430C8}").expect("braced");
        assert_eq!(v1.version, Some(1));
        assert_eq!(v1.canonical, "6ba7b810-9dad-11d1-80b4-00c04fd430c8");
        assert_eq!(
            inspect_uuid("urn:uuid:6ba7b8109dad11d180b400c04fd430c8")
                .expect("urn")
                .canonical,
            v1.canonical
        );
        assert!(matches!(inspect_uuid("nope"), Err(ToolError::Invalid(_))));
    }
}
