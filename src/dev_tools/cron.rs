//! Cron 5-field (menit jam tanggal bulan hari): parse, deskripsi, dan
//! jadwal berikutnya. Aturan hari mengikuti Vixie cron: bila tanggal dan
//! hari-dalam-minggu sama-sama dibatasi (bukan `*`), cukup salah satu cocok.

use super::{ToolError, check_size};
use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDateTime, TimeZone, Timelike};

/// Bitset per field. Bit `n` menyala bila nilai `n` diizinkan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSpec {
    minute: u64,
    hour: u32,
    dom: u32,
    month: u16,
    /// Bit 0 = Minggu ... bit 6 = Sabtu (7 dilipat ke 0).
    dow: u8,
    dom_star: bool,
    dow_star: bool,
    /// Lima field mentah (setelah makro `@daily` dsb. diuraikan), untuk deskripsi.
    raw: [String; 5],
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const DAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const DAY_NAMES: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Batas pencarian jadwal: 4 tahun dalam menit (mencakup 29 Februari).
const MAX_STEPS: i64 = 4 * 366 * 1440;

fn macro_expansion(expr: &str) -> Option<&'static str> {
    match expr.to_ascii_lowercase().as_str() {
        "@yearly" | "@annually" => Some("0 0 1 1 *"),
        "@monthly" => Some("0 0 1 * *"),
        "@weekly" => Some("0 0 * * 0"),
        "@daily" | "@midnight" => Some("0 0 * * *"),
        "@hourly" => Some("0 * * * *"),
        _ => None,
    }
}

pub fn parse_cron(expr: &str) -> Result<CronSpec, ToolError> {
    check_size(expr)?;
    let trimmed = expr.trim();
    let expanded = if trimmed.starts_with('@') {
        macro_expansion(trimmed).ok_or_else(|| {
            ToolError::Invalid(format!(
                "Unknown macro {trimmed}; use @yearly, @monthly, @weekly, @daily or @hourly"
            ))
        })?
    } else {
        trimmed
    };
    let fields: Vec<&str> = expanded.split_whitespace().collect();
    match fields.len() {
        5 => {}
        6 | 7 => {
            return Err(ToolError::Invalid(
                "Tabular reads 5-field cron (minute hour day month weekday); seconds and years are not supported"
                    .into(),
            ));
        }
        n => {
            return Err(ToolError::Invalid(format!(
                "Expected 5 fields (minute hour day month weekday), found {n}"
            )));
        }
    }
    let minute = parse_field(fields[0], 0, 59, None, "minute")?;
    let hour = parse_field(fields[1], 0, 23, None, "hour")?;
    let dom = parse_field(fields[2], 1, 31, None, "day of month")?;
    let month = parse_field(fields[3], 1, 12, Some((&MONTHS, 1)), "month")?;
    let dow_raw = parse_field(fields[4], 0, 7, Some((&DAYS, 0)), "weekday")?;
    // 7 = Minggu, sama dengan 0.
    let dow = ((dow_raw | (dow_raw >> 7)) & 0x7f) as u8;
    Ok(CronSpec {
        minute,
        hour: hour as u32,
        dom: dom as u32,
        month: month as u16,
        dow,
        dom_star: fields[2].starts_with('*'),
        dow_star: fields[4].starts_with('*'),
        raw: [
            fields[0].to_string(),
            fields[1].to_string(),
            fields[2].to_string(),
            fields[3].to_string(),
            fields[4].to_string(),
        ],
    })
}

/// Baca satu nilai: angka atau nama (JAN, MON, ...).
fn parse_value(
    s: &str,
    min: u32,
    max: u32,
    names: Option<(&[&str], u32)>,
    what: &str,
) -> Result<u32, ToolError> {
    let value = match s.parse::<u32>() {
        Ok(v) => v,
        Err(_) => names
            .and_then(|(list, base)| {
                list.iter()
                    .position(|n| n.eq_ignore_ascii_case(s))
                    .map(|i| i as u32 + base)
            })
            .ok_or_else(|| ToolError::Invalid(format!("'{s}' is not a valid {what}")))?,
    };
    if value < min || value > max {
        return Err(ToolError::Invalid(format!(
            "{what} {value} is out of range ({min}-{max})"
        )));
    }
    Ok(value)
}

/// Satu field: daftar `a,b`, rentang `a-b`, langkah `*/n` atau `a-b/n`.
fn parse_field(
    field: &str,
    min: u32,
    max: u32,
    names: Option<(&[&str], u32)>,
    what: &str,
) -> Result<u64, ToolError> {
    let mut bits = 0u64;
    for part in field.split(',') {
        let (base, step) = match part.split_once('/') {
            Some((b, s)) => {
                let step: u32 =
                    s.parse()
                        .ok()
                        .filter(|n| *n > 0 && *n <= max)
                        .ok_or_else(|| {
                            ToolError::Invalid(format!(
                                "'{s}' is not a valid step for {what} (1-{max})"
                            ))
                        })?;
                (b, step)
            }
            None => (part, 1),
        };
        let (lo, hi) = if base == "*" {
            (min, max)
        } else if let Some((a, b)) = base.split_once('-') {
            let lo = parse_value(a, min, max, names, what)?;
            let hi = parse_value(b, min, max, names, what)?;
            if lo > hi {
                return Err(ToolError::Invalid(format!(
                    "Range {base} in {what} goes backwards"
                )));
            }
            (lo, hi)
        } else {
            let v = parse_value(base, min, max, names, what)?;
            // `a/n` berarti dari a sampai batas atas, setiap n.
            if part.contains('/') { (v, max) } else { (v, v) }
        };
        let mut v = lo;
        while v <= hi {
            bits |= 1 << v;
            let Some(next) = v.checked_add(step) else {
                break;
            };
            v = next;
        }
    }
    Ok(bits)
}

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn day_name(s: &str) -> Option<&'static str> {
    parse_value(s, 0, 7, Some((&DAYS, 0)), "weekday")
        .ok()
        .map(|v| DAY_NAMES[(v % 7) as usize])
}

/// Deskripsi singkat dalam bahasa Inggris.
pub fn describe(spec: &CronSpec) -> String {
    let [m, h, dom, mon, dow] = &spec.raw;
    let all_star = |fields: &[&String]| fields.iter().all(|f| f.as_str() == "*");
    if all_star(&[m, h, dom, mon, dow]) {
        return "Every minute".into();
    }
    if let Some(n) = m.strip_prefix("*/").filter(|n| is_number(n)) {
        if all_star(&[h, dom, mon, dow]) {
            return format!("Every {n} minutes");
        }
    }
    if is_number(m) && is_number(h) && mon.as_str() == "*" {
        let at = format!(
            "At {:02}:{:02}",
            h.parse::<u32>().unwrap_or(0),
            m.parse::<u32>().unwrap_or(0)
        );
        if dom.as_str() == "*" {
            if dow.as_str() == "*" {
                return format!("{at}, every day");
            }
            if let Some((a, b)) = dow.split_once('-') {
                if let (Some(a), Some(b)) = (day_name(a), day_name(b)) {
                    return format!("{at}, {a} through {b}");
                }
            }
            if let Some(d) = day_name(dow) {
                return format!("{at}, on {d}");
            }
        } else if dow.as_str() == "*" && is_number(dom) {
            return format!("{at}, on day {dom} of the month");
        }
    }
    format!("At minute {m}, hour {h}, day {dom}, month {mon}, weekday {dow}")
}

impl CronSpec {
    fn day_matches(&self, t: &NaiveDateTime) -> bool {
        let dom_ok = self.dom & (1 << t.day()) != 0;
        let dow_ok = self.dow & (1 << t.weekday().num_days_from_sunday()) != 0;
        if self.dom_star || self.dow_star {
            dom_ok && dow_ok
        } else {
            dom_ok || dow_ok
        }
    }

    fn month_matches(&self, t: &NaiveDateTime) -> bool {
        self.month & (1 << t.month()) != 0
    }
}

/// `None` → menit lokal tidak ada (lompatan DST, dilewati);
/// `Ambiguous` → yang pertama (jam mundur, jalan sekali).
pub(crate) fn resolve_local<T: Clone>(r: LocalResult<T>) -> Option<T> {
    match r {
        LocalResult::Single(t) => Some(t),
        LocalResult::Ambiguous(first, _) => Some(first),
        LocalResult::None => None,
    }
}

/// `n` jadwal berikutnya setelah `after`, dihitung dalam waktu lokal zona `after`.
pub fn next_runs<Tz: TimeZone>(
    spec: &CronSpec,
    after: &DateTime<Tz>,
    n: usize,
) -> Vec<DateTime<Tz>> {
    let tz = after.timezone();
    let start = after.naive_local();
    let Some(mut t) = start
        .with_second(0)
        .and_then(|t| t.with_nanosecond(0))
        .map(|t| t + Duration::minutes(1))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut steps = 0i64;
    while out.len() < n && steps < MAX_STEPS {
        // Lompati satu hari penuh bila bulan atau hari tidak cocok.
        if !spec.month_matches(&t) || !spec.day_matches(&t) {
            let next_day = t.date().succ_opt().and_then(|d| d.and_hms_opt(0, 0, 0));
            let Some(next_day) = next_day else { break };
            steps += (next_day - t).num_minutes();
            t = next_day;
            continue;
        }
        if spec.hour & (1 << t.hour()) == 0 {
            let next_hour = t.with_minute(0).map(|x| x + Duration::hours(1));
            let Some(next_hour) = next_hour else { break };
            steps += (next_hour - t).num_minutes();
            t = next_hour;
            continue;
        }
        if spec.minute & (1 << t.minute()) != 0 {
            // Jam mundur: bila kejadian pertama menit ini sudah lewat (`after`
            // ada di jam yang berulang), pakai kejadian kedua. Tiap menit lokal
            // tetap jalan sekali, dan hasil selalu setelah `after`.
            let pick = match tz.from_local_datetime(&t) {
                LocalResult::Ambiguous(first, second) if first <= *after => Some(second),
                other => resolve_local(other),
            };
            if let Some(dt) = pick.filter(|dt| dt > after) {
                out.push(dt);
            }
        }
        t += Duration::minutes(1);
        steps += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn utc(s: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(s).expect("valid date")
    }

    fn runs(expr: &str, after: &str, n: usize) -> Vec<String> {
        let spec = parse_cron(expr).expect(expr);
        next_runs(&spec, &utc(after), n)
            .iter()
            .map(|d| d.to_rfc3339())
            .collect()
    }

    #[test]
    fn cron_parses_and_describes() {
        let d = |e: &str| describe(&parse_cron(e).expect(e));
        assert_eq!(d("*/15 * * * *"), "Every 15 minutes");
        assert_eq!(d("0 9 * * 1-5"), "At 09:00, Monday through Friday");
        assert_eq!(d("0 0 1 * *"), "At 00:00, on day 1 of the month");
        assert_eq!(
            d("5 4 * 2 1,3"),
            "At minute 5, hour 4, day *, month 2, weekday 1,3"
        );
        assert_eq!(
            parse_cron("@daily").expect("macro"),
            parse_cron("0 0 * * *").expect("plain")
        );
    }

    #[test]
    fn cron_dom_dow_or_rule_and_sunday_7() {
        assert_eq!(
            runs("0 9 1 * MON", "2024-01-31T00:00:00Z", 3),
            [
                "2024-02-01T09:00:00+00:00",
                "2024-02-05T09:00:00+00:00",
                "2024-02-12T09:00:00+00:00"
            ]
        );
        let seven = runs("0 9 * * 7", "2024-01-31T00:00:00Z", 3);
        assert_eq!(seven, runs("0 9 * * 0", "2024-01-31T00:00:00Z", 3));
        assert_eq!(seven[0], "2024-02-04T09:00:00+00:00");
    }

    #[test]
    fn next_runs_leap_day() {
        assert_eq!(
            runs("0 0 29 2 *", "2025-03-01T00:00:00Z", 1),
            ["2028-02-29T00:00:00+00:00"]
        );
        // Jadwal mulai menit setelah `after`, bukan pada `after` itu sendiri.
        assert_eq!(
            runs("*/15 * * * *", "2024-01-01T10:15:30Z", 2),
            ["2024-01-01T10:30:00+00:00", "2024-01-01T10:45:00+00:00"]
        );
    }

    #[test]
    fn next_runs_skip_nonexistent_local_times() {
        assert_eq!(resolve_local::<i32>(LocalResult::None), None);
        assert_eq!(resolve_local(LocalResult::Ambiguous(1, 2)), Some(1));
        assert_eq!(resolve_local(LocalResult::Single(3)), Some(3));
    }

    #[test]
    fn cron_rejects_bad_input() {
        for bad in [
            "60 * * * *",
            "* * * *",
            "0 0 * * * *",
            "*/0 * * * *",
            "5-1 * * * *",
            "@reboot",
        ] {
            assert!(
                matches!(parse_cron(bad), Err(ToolError::Invalid(_))),
                "{bad}"
            );
        }
        assert!(parse_cron("0 9 * JAN-MAR mon-fri").is_ok());
    }

    #[test]
    fn huge_step_is_rejected_without_overflow() {
        for bad in ["5/4294967295 * * * *", "*/60 * * * *", "0 */25 * * *"] {
            assert!(
                matches!(parse_cron(bad), Err(ToolError::Invalid(_))),
                "{bad}"
            );
        }
        assert!(parse_cron("5/59 * * * *").is_ok());
    }

    /// Zona uji: 2024-11-03 jam 06:00 UTC berganti dari -04:00 ke -05:00,
    /// jadi jam lokal 01:00-01:59 terjadi dua kali.
    #[derive(Clone, Copy, Debug)]
    struct FallBack;

    impl FallBack {
        fn switch() -> NaiveDateTime {
            chrono::NaiveDate::from_ymd_opt(2024, 11, 3)
                .and_then(|d| d.and_hms_opt(6, 0, 0))
                .expect("valid")
        }
        fn edt() -> FixedOffset {
            FixedOffset::west_opt(4 * 3600).expect("valid")
        }
        fn est() -> FixedOffset {
            FixedOffset::west_opt(5 * 3600).expect("valid")
        }
    }

    impl TimeZone for FallBack {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            FallBack
        }
        fn offset_from_local_date(&self, _: &chrono::NaiveDate) -> LocalResult<FixedOffset> {
            LocalResult::None
        }
        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
            let as_edt = *local + Duration::hours(4);
            let as_est = *local + Duration::hours(5);
            let edt_ok = as_edt < Self::switch();
            let est_ok = as_est >= Self::switch();
            match (edt_ok, est_ok) {
                (true, true) => LocalResult::Ambiguous(Self::edt(), Self::est()),
                (true, false) => LocalResult::Single(Self::edt()),
                (false, true) => LocalResult::Single(Self::est()),
                (false, false) => LocalResult::None,
            }
        }
        fn offset_from_utc_date(&self, _: &chrono::NaiveDate) -> FixedOffset {
            Self::edt()
        }
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            if *utc < Self::switch() {
                Self::edt()
            } else {
                Self::est()
            }
        }
    }

    #[test]
    fn next_runs_in_repeated_fall_back_hour_are_in_the_future() {
        let spec = parse_cron("* * * * *").expect("every minute");
        // 01:30 lokal yang kedua (-05:00) = 06:30 UTC.
        let after = FallBack.from_utc_datetime(&(FallBack::switch() + Duration::minutes(30)));
        let runs = next_runs(&spec, &after, 3);
        assert!(runs.iter().all(|r| *r > after), "{runs:?}");
        let shown: Vec<String> = runs.iter().map(|r| r.to_rfc3339()).collect();
        assert_eq!(
            shown,
            [
                "2024-11-03T01:31:00-05:00",
                "2024-11-03T01:32:00-05:00",
                "2024-11-03T01:33:00-05:00"
            ]
        );
        // Sebelum jam berulang: 01:59 (-04:00) lalu 01:00 (-05:00), sekali per menit lokal
        // yang pertama, jadi urutan selalu maju.
        let before = FallBack.from_utc_datetime(&(FallBack::switch() - Duration::minutes(2)));
        let runs = next_runs(&spec, &before, 2);
        assert!(runs.windows(2).all(|w| w[0] < w[1]), "{runs:?}");
        assert!(runs.iter().all(|r| *r > before), "{runs:?}");
    }
}
