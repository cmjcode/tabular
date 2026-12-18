//! Konversi timestamp Unix (detik/ms/µs/ns) dan teks tanggal.

use super::{ToolError, check_size};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TsUnit {
    Seconds,
    Millis,
    Micros,
    Nanos,
}

impl TsUnit {
    pub fn label(self) -> &'static str {
        match self {
            TsUnit::Seconds => "seconds",
            TsUnit::Millis => "milliseconds",
            TsUnit::Micros => "microseconds",
            TsUnit::Nanos => "nanoseconds",
        }
    }

    /// Jumlah satuan per detik.
    fn per_second(self) -> i64 {
        match self {
            TsUnit::Seconds => 1,
            TsUnit::Millis => 1_000,
            TsUnit::Micros => 1_000_000,
            TsUnit::Nanos => 1_000_000_000,
        }
    }
}

/// Satu waktu dalam beberapa bentuk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeView {
    /// `None` bila input berupa teks tanggal.
    pub unit: Option<TsUnit>,
    pub unix_s: i64,
    pub unix_ms: i64,
    pub utc_rfc3339: String,
    /// Format "%Y-%m-%d %H:%M:%S %:z" di zona lokal.
    pub local: String,
    /// "3 hours ago" / "in 2 days" terhadap `now`.
    pub relative: String,
}

/// Satuan ditebak dari jumlah digit: ≤ 11 detik, 12-14 ms, 15-17 µs, ≥ 18 ns.
fn unit_for_digits(digits: usize) -> TsUnit {
    match digits {
        0..=11 => TsUnit::Seconds,
        12..=14 => TsUnit::Millis,
        15..=17 => TsUnit::Micros,
        _ => TsUnit::Nanos,
    }
}

pub fn parse_time(input: &str, now: DateTime<Utc>) -> Result<TimeView, ToolError> {
    check_size(input)?;
    let text = input.trim();
    if text.is_empty() {
        return Err(ToolError::Invalid(
            "Enter a Unix timestamp or a date".into(),
        ));
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (unit, at) = if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        let value: i64 = text
            .parse()
            .map_err(|_| ToolError::Invalid("The number is too large".into()))?;
        let unit = unit_for_digits(digits.len());
        let per = unit.per_second();
        let secs = value.div_euclid(per);
        let nanos = (value.rem_euclid(per) * (1_000_000_000 / per)) as u32;
        let at = DateTime::from_timestamp(secs, nanos)
            .ok_or_else(|| ToolError::Invalid("The timestamp is out of range".into()))?;
        (Some(unit), at)
    } else {
        (None, parse_text(text)?)
    };
    Ok(TimeView {
        unit,
        unix_s: at.timestamp(),
        unix_ms: at.timestamp_millis(),
        utc_rfc3339: at.to_rfc3339(),
        local: at
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S %:z")
            .to_string(),
        relative: relative(at.timestamp(), now.timestamp()),
    })
}

/// RFC 3339, RFC 2822, `YYYY-MM-DD HH:MM:SS` (lokal), `YYYY-MM-DD` (tengah malam lokal).
fn parse_text(text: &str) -> Result<DateTime<Utc>, ToolError> {
    if let Ok(d) = DateTime::parse_from_rfc3339(text) {
        return Ok(d.with_timezone(&Utc));
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(text) {
        return Ok(d.with_timezone(&Utc));
    }
    let naive = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        });
    if let Some(naive) = naive {
        return Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|d| d.with_timezone(&Utc))
            .ok_or_else(|| ToolError::Invalid("That local time does not exist".into()));
    }
    Err(ToolError::Invalid(
        "Use a Unix timestamp, RFC 3339 (2023-11-14T22:13:20Z), RFC 2822, or YYYY-MM-DD [HH:MM:SS]"
            .into(),
    ))
}

/// Selisih waktu dalam kata-kata: "1 hour ago", "in 2 hours", "now".
pub fn relative(from: i64, now: i64) -> String {
    let diff = now.saturating_sub(from);
    if diff == 0 {
        return "now".into();
    }
    let abs = diff.unsigned_abs();
    let (n, unit) = match abs {
        0..60 => (abs, "second"),
        60..3_600 => (abs / 60, "minute"),
        3_600..86_400 => (abs / 3_600, "hour"),
        86_400..2_592_000 => (abs / 86_400, "day"),
        2_592_000..31_536_000 => (abs / 2_592_000, "month"),
        _ => (abs / 31_536_000, "year"),
    };
    let plural = if n == 1 { "" } else { "s" };
    if diff > 0 {
        format!("{n} {unit}{plural} ago")
    } else {
        format!("in {n} {unit}{plural}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).expect("valid")
    }

    #[test]
    fn timestamp_units_by_magnitude() {
        let cases = [
            ("1700000000", TsUnit::Seconds),
            ("1700000000000", TsUnit::Millis),
            ("1700000000000000", TsUnit::Micros),
            ("1700000000000000000", TsUnit::Nanos),
        ];
        for (input, unit) in cases {
            let v = parse_time(input, now()).expect(input);
            assert_eq!(v.unit, Some(unit), "{input}");
            assert_eq!(v.utc_rfc3339, "2023-11-14T22:13:20+00:00", "{input}");
            assert_eq!(v.unix_s, 1_700_000_000);
            assert_eq!(v.unix_ms, 1_700_000_000_000);
        }
        let neg = parse_time("-86400", now()).expect("negative");
        assert_eq!(neg.utc_rfc3339, "1969-12-31T00:00:00+00:00");
        assert_eq!(neg.unix_s, -86_400);
        let neg_ms = parse_time("-1500", now()).expect("negative ms");
        assert_eq!(neg_ms.unit, Some(TsUnit::Seconds));
    }

    #[test]
    fn parses_text_dates() {
        let a = parse_time("2023-11-14T22:13:20Z", now()).expect("rfc3339");
        assert_eq!(a.unix_s, 1_700_000_000);
        assert_eq!(a.unit, None);
        assert_eq!(a.relative, "now");
        let b = parse_time("Tue, 14 Nov 2023 22:13:20 +0000", now()).expect("rfc2822");
        assert_eq!(b.unix_s, 1_700_000_000);
        assert!(parse_time("2023-11-14 22:13:20", now()).is_ok());
        assert!(parse_time("2023-11-14", now()).is_ok());
        assert!(matches!(
            parse_time("yesterday", now()),
            Err(ToolError::Invalid(_))
        ));
    }

    #[test]
    fn relative_wording() {
        assert_eq!(relative(0, 3600), "1 hour ago");
        assert_eq!(relative(7200, 0), "in 2 hours");
        assert_eq!(relative(5, 5), "now");
        assert_eq!(relative(0, 59), "59 seconds ago");
        assert_eq!(relative(0, 3 * 86_400), "3 days ago");
    }
}
