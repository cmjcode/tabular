//! Parsing baris log: level (`ERROR/WARN/INFO/DEBUG/TRACE`) dalam bentuk
//! teks biasa, berkurung, `level=..` (logfmt), dan JSON (`{"level":..}`),
//! serta pembuangan kode warna ANSI.

use std::borrow::Cow;

/// Level log, urut dari paling ringan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub const ALL: [Level; 5] = [
        Level::Error,
        Level::Warn,
        Level::Info,
        Level::Debug,
        Level::Trace,
    ];

    /// Bit untuk mask filter level.
    pub fn bit(self) -> u8 {
        match self {
            Level::Trace => 1,
            Level::Debug => 2,
            Level::Info => 4,
            Level::Warn => 8,
            Level::Error => 16,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Trace => "TRACE",
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }

    /// Nama level (huruf apa pun) ke [`Level`]; alias umum ikut dikenali.
    pub fn from_name(name: &str) -> Option<Level> {
        let upper = name.trim().to_ascii_uppercase();
        Some(match upper.as_str() {
            "TRACE" | "TRC" | "FINEST" | "FINER" | "VERBOSE" => Level::Trace,
            "DEBUG" | "DBG" | "FINE" => Level::Debug,
            "INFO" | "INF" | "NOTICE" | "INFORMATION" | "CONFIG" => Level::Info,
            "WARN" | "WARNING" | "WRN" => Level::Warn,
            "ERROR" | "ERR" | "FATAL" | "CRITICAL" | "CRIT" | "SEVERE" | "PANIC" | "ALERT"
            | "EMERGENCY" | "EMERG" => Level::Error,
            _ => return None,
        })
    }

    /// Level numerik pino/bunyan (10 trace .. 60 fatal).
    fn from_number(n: i64) -> Option<Level> {
        Some(match n {
            i64::MIN..=10 => Level::Trace,
            11..=20 => Level::Debug,
            21..=30 => Level::Info,
            31..=40 => Level::Warn,
            _ => Level::Error,
        })
    }
}

/// Mask semua level.
pub const ALL_LEVELS: u8 = 0b1_1111;

/// Hanya bagian awal baris yang dipindai untuk teks level, agar kata "ERROR"
/// di dalam pesan tidak salah dianggap level.
const SCAN_PREFIX_BYTES: usize = 160;

/// Kunci JSON yang lazim menyimpan level.
const JSON_LEVEL_KEYS: &[&str] = &["level", "lvl", "severity", "log.level", "levelname", "@l"];

/// Buang escape ANSI (CSI `ESC [ ... huruf`, OSC `ESC ] ... BEL/ST`) dan
/// karakter kontrol lain kecuali tab.
pub fn strip_ansi(s: &str) -> Cow<'_, str> {
    if !s.contains('\u{1b}') && !s.chars().any(|c| c.is_control() && c != '\t') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    // Parameter sampai byte akhir 0x40..=0x7E.
                    for n in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if c.is_control() && c != '\t' {
            continue;
        }
        out.push(c);
    }
    Cow::Owned(out)
}

/// Level baris log, atau `None` bila tidak terdeteksi (baris lanjutan stack
/// trace, teks biasa).
pub fn level_of(line: &str) -> Option<Level> {
    let clean = strip_ansi(line);
    let text = clean.trim_start();
    if text.starts_with('{') {
        if let Some(level) = json_level(text) {
            return Some(level);
        }
    }
    text_level(text)
}

/// Level dari baris JSON (pino, bunyan, zap, logstash, serilog compact).
fn json_level(text: &str) -> Option<Level> {
    let value: serde_json::Value = serde_json::from_str(text.trim_end()).ok()?;
    let obj = value.as_object()?;
    for key in JSON_LEVEL_KEYS {
        let v = obj
            .get(*key)
            .or_else(|| key.split_once('.').and_then(|(a, b)| obj.get(a)?.get(b)));
        match v {
            Some(serde_json::Value::String(s)) => {
                if let Some(level) = Level::from_name(s) {
                    return Some(level);
                }
            }
            Some(serde_json::Value::Number(n)) => {
                if let Some(level) = n.as_i64().and_then(Level::from_number) {
                    return Some(level);
                }
            }
            _ => {}
        }
    }
    None
}

/// Level dari teks biasa. Kata ditulis huruf besar semua (`ERROR`, `WARNING`)
/// diterima di mana pun dalam awalan baris; kata huruf kecil hanya bila
/// berkurung (`[info]`), diikuti `:` di awal (`warning: ...`), atau ditulis
/// `level=..`.
fn text_level(text: &str) -> Option<Level> {
    let mut end = text.len().min(SCAN_PREFIX_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &text[..end];
    let bytes = prefix.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let word = &prefix[start..i];
        let Some(level) = Level::from_name(word) else {
            continue;
        };
        let before = start.checked_sub(1).map(|b| bytes[b]);
        let after = bytes.get(i).copied();
        // Kata yang menempel ke huruf/angka/garis bawah bukan level ("ERRORS").
        if before.is_some_and(|b| b == b'_') || after.is_some_and(|a| a == b'_') {
            continue;
        }
        let all_upper = word.bytes().all(|b| !b.is_ascii_lowercase());
        // Singkatan tiga huruf hanya berkurung, agar "ERR" di kata lain aman.
        let short = word.len() <= 3;
        let bracketed = matches!(before, Some(b'[' | b'<' | b'(' | b'|'))
            && matches!(after, Some(b']' | b'>' | b')' | b'|'));
        let key_value = prefix[..start].ends_with("level=")
            || prefix[..start].ends_with("lvl=")
            || prefix[..start].ends_with("level\":\"");
        let lead_colon = start == 0 && after == Some(b':');
        if bracketed || key_value || (all_upper && !short) || (lead_colon && !short) {
            return Some(level);
        }
    }
    None
}

/// Baris tanpa level yang dimulai dengan stempel waktu (`2024-..`, `[2024-..`)
/// adalah entri baru, bukan lanjutan entri sebelumnya.
pub fn starts_new_entry(line: &str) -> bool {
    let text = strip_ansi(line);
    let t = text.trim_start_matches('[');
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    !text.starts_with(char::is_whitespace) && digits >= 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_logger_lines() {
        assert_eq!(
            level_of("[2024-01-01T10:00:00Z ERROR my_app::db] connection refused"),
            Some(Level::Error)
        );
        assert_eq!(
            level_of("[2024-01-01T10:00:00Z WARN  my_app] slow query"),
            Some(Level::Warn)
        );
        assert_eq!(
            level_of("[2024-01-01T10:00:00Z TRACE hyper::proto] read 12 bytes"),
            Some(Level::Trace)
        );
    }

    #[test]
    fn laravel_lines() {
        assert_eq!(
            level_of(
                "[2024-01-01 10:00:00] local.ERROR: Undefined variable $x {\"exception\":\"[object]\"}"
            ),
            Some(Level::Error)
        );
        assert_eq!(
            level_of("[2024-01-01 10:00:00] production.INFO: User logged in"),
            Some(Level::Info)
        );
        assert_eq!(
            level_of("[2024-01-01 10:00:00] local.CRITICAL: down"),
            Some(Level::Error)
        );
    }

    #[test]
    fn spring_boot_lines() {
        assert_eq!(
            level_of(
                "2024-01-01 10:00:00.123  WARN 12345 --- [main] o.s.b.SpringApplication : slow"
            ),
            Some(Level::Warn)
        );
        assert_eq!(
            level_of(
                "2024-01-01T10:00:00.123+07:00 DEBUG 1 --- [nio-8080-exec-1] c.s.OrderService : got order"
            ),
            Some(Level::Debug)
        );
    }

    #[test]
    fn pino_and_json_lines() {
        assert_eq!(
            level_of(r#"{"level":30,"time":1700000000000,"pid":1,"msg":"hello"}"#),
            Some(Level::Info)
        );
        assert_eq!(level_of(r#"{"level":50,"msg":"boom"}"#), Some(Level::Error));
        assert_eq!(
            level_of(r#"{"level":"warn","msg":"careful"}"#),
            Some(Level::Warn)
        );
        assert_eq!(
            level_of(r#"{"log":{"level":"debug"},"message":"x"}"#),
            Some(Level::Debug)
        );
        assert_eq!(
            level_of(r#"{"severity":"ERROR","message":"gcp"}"#),
            Some(Level::Error)
        );
    }

    #[test]
    fn python_logging_lines() {
        assert_eq!(
            level_of("2024-01-01 10:00:00,123 - app.db - WARNING - disk low"),
            Some(Level::Warn)
        );
        assert_eq!(level_of("ERROR:root:boom"), Some(Level::Error));
        assert_eq!(level_of("warning: deprecated call"), Some(Level::Warn));
    }

    #[test]
    fn logfmt_and_brackets() {
        assert_eq!(
            level_of("time=2024-01-01T10:00:00Z level=info msg=started"),
            Some(Level::Info)
        );
        assert_eq!(level_of("[warn] cache miss"), Some(Level::Warn));
        assert_eq!(level_of("<err> short form"), Some(Level::Error));
    }

    #[test]
    fn continuations_and_plain_text_have_no_level() {
        assert_eq!(level_of("    at com.shop.Order.place(Order.java:42)"), None);
        assert_eq!(level_of("  File \"app.py\", line 7, in <module>"), None);
        assert_eq!(level_of("the error was handled"), None);
        assert_eq!(level_of("ERRORS_TOTAL=3"), None);
        assert_eq!(level_of(""), None);
    }

    #[test]
    fn ansi_codes_are_stripped() {
        let line = "\u{1b}[2m2024-01-01\u{1b}[0m \u{1b}[31mERROR\u{1b}[0m failed";
        assert_eq!(strip_ansi(line), "2024-01-01 ERROR failed");
        assert_eq!(level_of(line), Some(Level::Error));
        assert!(matches!(strip_ansi("plain"), Cow::Borrowed(_)));
    }

    #[test]
    fn timestamps_start_new_entries() {
        assert!(starts_new_entry("2024-01-01 10:00:00 something"));
        assert!(starts_new_entry("[2024-01-01] something"));
        assert!(!starts_new_entry("    at x"));
        assert!(!starts_new_entry("ValueError: bad"));
    }
}
