//! Operasi Redis headless: tokenizer perintah (aturan `redis-cli`), render
//! argv kembali menjadi teks, dan format `redis::Value` menjadi tabel.
//!
//! Teks hasil [`render_command`] adalah yang dinilai
//! `connection_safety::assess`, jadi editor dan browser memakai aturan
//! Safety yang sama.

use crate::models::structs::NULL_CELL;

/// Pecah satu baris perintah menjadi argumen seperti `redis-cli`:
/// - `"…"` mengenal escape `\n \r \t \b \a \" \\ \xHH`;
/// - `'…'` hanya mengenal `''`/`\'` sebagai kutip tunggal;
/// - kata tanpa kutip dipisah spasi.
///
/// Kutip yang tidak ditutup → `Err`.
pub fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        // Satu argumen bisa gabungan bagian berkutip dan tidak (`a"b c"`).
        let mut arg = String::new();
        let mut bytes: Vec<u8> = Vec::new();
        let flush = |bytes: &mut Vec<u8>, arg: &mut String| {
            if !bytes.is_empty() {
                arg.push_str(&String::from_utf8_lossy(bytes));
                bytes.clear();
            }
        };
        while i < chars.len() && !chars[i].is_whitespace() {
            match chars[i] {
                '"' => {
                    i += 1;
                    let mut closed = false;
                    while i < chars.len() {
                        let c = chars[i];
                        if c == '"' {
                            closed = true;
                            i += 1;
                            break;
                        }
                        if c == '\\' && i + 1 < chars.len() {
                            let n = chars[i + 1];
                            let hex = |c: char| c.to_digit(16);
                            if n == 'x'
                                && i + 3 < chars.len()
                                && let (Some(h), Some(l)) = (hex(chars[i + 2]), hex(chars[i + 3]))
                            {
                                bytes.push((h * 16 + l) as u8);
                                i += 4;
                                continue;
                            }
                            flush(&mut bytes, &mut arg);
                            arg.push(match n {
                                'n' => '\n',
                                'r' => '\r',
                                't' => '\t',
                                'b' => '\u{8}',
                                'a' => '\u{7}',
                                other => other,
                            });
                            i += 2;
                            continue;
                        }
                        flush(&mut bytes, &mut arg);
                        arg.push(c);
                        i += 1;
                    }
                    if !closed {
                        return Err("Unclosed double quote".to_string());
                    }
                    flush(&mut bytes, &mut arg);
                }
                '\'' => {
                    i += 1;
                    let mut closed = false;
                    while i < chars.len() {
                        let c = chars[i];
                        if c == '\'' {
                            // `''` di dalam kutip tunggal = satu kutip.
                            if chars.get(i + 1) == Some(&'\'') {
                                arg.push('\'');
                                i += 2;
                                continue;
                            }
                            closed = true;
                            i += 1;
                            break;
                        }
                        if c == '\\' && chars.get(i + 1) == Some(&'\'') {
                            arg.push('\'');
                            i += 2;
                            continue;
                        }
                        arg.push(c);
                        i += 1;
                    }
                    if !closed {
                        return Err("Unclosed single quote".to_string());
                    }
                }
                c => {
                    arg.push(c);
                    i += 1;
                }
            }
        }
        out.push(arg);
    }
    Ok(out)
}

/// Argumen perlu dikutip bila kosong atau berisi spasi, kutip, backslash,
/// atau karakter tak tercetak.
fn needs_quotes(arg: &str) -> bool {
    arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\'' || c == '\\' || c.is_control())
}

/// Kebalikan [`tokenize`]: satu baris perintah yang menghasilkan argv yang sama.
pub fn render_command(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if !needs_quotes(arg) {
                return arg.clone();
            }
            let mut s = String::with_capacity(arg.len() + 2);
            s.push('"');
            for c in arg.chars() {
                match c {
                    '"' => s.push_str("\\\""),
                    '\\' => s.push_str("\\\\"),
                    '\n' => s.push_str("\\n"),
                    '\r' => s.push_str("\\r"),
                    '\t' => s.push_str("\\t"),
                    c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                        s.push_str(&format!("\\x{:02x}", c as u32));
                    }
                    c => s.push(c),
                }
            }
            s.push('"');
            s
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Byte bulk sebagai teks: UTF-8 apa adanya, selain itu `\xHH` per byte
/// yang bukan bagian dari UTF-8 valid.
pub fn bulk_to_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let mut out = String::new();
            let mut rest = bytes;
            while !rest.is_empty() {
                match std::str::from_utf8(rest) {
                    Ok(s) => {
                        out.push_str(s);
                        break;
                    }
                    Err(e) => {
                        let valid = e.valid_up_to();
                        out.push_str(std::str::from_utf8(&rest[..valid]).unwrap_or_default());
                        let bad = e.error_len().unwrap_or(rest.len() - valid);
                        for b in &rest[valid..valid + bad] {
                            out.push_str(&format!("\\x{b:02x}"));
                        }
                        rest = &rest[valid + bad..];
                    }
                }
            }
            out
        }
    }
}

/// Nilai skalar sebagai teks satu sel; nilai bersarang menjadi JSON longgar.
fn cell(value: &redis::Value) -> String {
    use redis::Value as V;
    match value {
        V::Nil => NULL_CELL.to_string(),
        V::Int(n) => n.to_string(),
        V::BulkString(b) => bulk_to_text(b),
        V::SimpleString(s) => s.clone(),
        V::Okay => "OK".to_string(),
        V::Double(d) => d.to_string(),
        V::Boolean(b) => b.to_string(),
        V::VerbatimString { text, .. } => text.clone(),
        V::ServerError(e) => format!("(error) {e:?}"),
        other => relaxed_json(other),
    }
}

/// JSON longgar untuk nilai bersarang (kunci map tidak harus string).
fn relaxed_json(value: &redis::Value) -> String {
    use redis::Value as V;
    let quote = |s: &str| serde_json::Value::String(s.to_string()).to_string();
    match value {
        V::Nil => "null".to_string(),
        V::Int(n) => n.to_string(),
        V::Double(d) => d.to_string(),
        V::Boolean(b) => b.to_string(),
        V::BulkString(b) => quote(&bulk_to_text(b)),
        V::SimpleString(s) => quote(s),
        V::Okay => quote("OK"),
        V::VerbatimString { text, .. } => quote(text),
        V::Array(items) | V::Set(items) => format!(
            "[{}]",
            items.iter().map(relaxed_json).collect::<Vec<_>>().join(",")
        ),
        V::Map(pairs) => format!(
            "{{{}}}",
            pairs
                .iter()
                .map(|(k, v)| format!("{}:{}", relaxed_json(k), relaxed_json(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        V::Attribute { data, .. } => relaxed_json(data),
        other => quote(&format!("{other:?}")),
    }
}

/// Bentuk tabel hasil perintah Redis:
/// - skalar → kolom `Value`, satu baris;
/// - Array/Set → `#`, `Value`;
/// - Map → `Field`, `Value`.
pub fn value_to_table(value: &redis::Value) -> (Vec<String>, Vec<Vec<String>>) {
    use redis::Value as V;
    match value {
        V::Array(items) | V::Set(items) => (
            vec!["#".to_string(), "Value".to_string()],
            items
                .iter()
                .enumerate()
                .map(|(i, v)| vec![(i + 1).to_string(), cell(v)])
                .collect(),
        ),
        V::Map(pairs) => (
            vec!["Field".to_string(), "Value".to_string()],
            pairs.iter().map(|(k, v)| vec![cell(k), cell(v)]).collect(),
        ),
        V::Attribute { data, .. } => value_to_table(data),
        other => (vec!["Value".to_string()], vec![vec![cell(other)]]),
    }
}

/// Baris yang dilewati editor: kosong atau komentar (`#`, `//`, `--`).
pub fn is_comment_line(line: &str) -> bool {
    let t = line.trim_start();
    t.is_empty() || t.starts_with('#') || t.starts_with("//") || t.starts_with("--")
}

/// Pecah teks editor menjadi argv per baris (baris kosong/komentar
/// dilewati). Error menyebut nomor baris (mulai dari 1).
pub fn parse_lines(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if is_comment_line(line) {
            continue;
        }
        let argv = tokenize(line).map_err(|e| format!("Line {}: {e}", i + 1))?;
        if !argv.is_empty() {
            out.push(argv);
        }
    }
    Ok(out)
}

/// Perintah yang tidak dijalankan editor karena memblokir koneksi tanpa
/// batas: langganan Pub/Sub, `MONITOR`, dan perintah blocking dengan timeout 0.
pub fn refuse_blocking(argv: &[String]) -> Option<&'static str> {
    const PUBSUB: &str = "Use Database > Redis Pub/Sub Monitor for subscriptions";
    const NEEDS_TIMEOUT: &str = "Blocking commands need a timeout";
    let cmd = argv.first()?.to_ascii_uppercase();
    let is_zero = |s: Option<&String>| s.and_then(|v| v.parse::<f64>().ok()) == Some(0.0);
    match cmd.as_str() {
        "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "MONITOR" => Some(PUBSUB),
        // Timeout di argumen terakhir.
        "BLPOP" | "BRPOP" | "BRPOPLPUSH" | "BLMOVE" | "BZPOPMIN" | "BZPOPMAX" | "WAIT"
            if argv.len() > 1 && is_zero(argv.last()) =>
        {
            Some(NEEDS_TIMEOUT)
        }
        // Timeout di argumen pertama.
        "BLMPOP" | "BZMPOP" if is_zero(argv.get(1)) => Some(NEEDS_TIMEOUT),
        "XREAD" | "XREADGROUP" => {
            let block = argv
                .iter()
                .position(|a| a.eq_ignore_ascii_case("BLOCK"))
                .map(|i| argv.get(i + 1));
            match block {
                Some(value) if is_zero(value) => Some(NEEDS_TIMEOUT),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Satu perubahan pada key Redis dari browser. Setiap varian menjadi satu
/// command (`argv`) yang dinilai `connection_safety::assess` lewat teksnya
/// (`render_command`), sama seperti command yang diketik di editor.
#[derive(Clone, Debug, PartialEq)]
pub enum RedisEdit {
    /// `SET key value [KEEPTTL]`
    SetString {
        key: String,
        value: String,
        keep_ttl: bool,
    },
    /// `HSET key field value`
    HashSet {
        key: String,
        field: String,
        value: String,
    },
    /// `HDEL key field`
    HashDelete { key: String, field: String },
    /// `LSET key index value`
    ListSet {
        key: String,
        index: i64,
        value: String,
    },
    /// `LPUSH` / `RPUSH key value`
    ListPush {
        key: String,
        value: String,
        left: bool,
    },
    /// `LREM key count value`
    ListRemove {
        key: String,
        value: String,
        count: i64,
    },
    /// `SADD key member`
    SetAdd { key: String, member: String },
    /// `SREM key member`
    SetRemove { key: String, member: String },
    /// `ZADD key score member`
    ZAdd {
        key: String,
        member: String,
        score: f64,
    },
    /// `ZREM key member`
    ZRemove { key: String, member: String },
    /// `XADD key * field value …`
    StreamAdd {
        key: String,
        fields: Vec<(String, String)>,
    },
    /// `XDEL key id`
    StreamDelete { key: String, id: String },
    /// `EXPIRE key seconds`
    Expire { key: String, seconds: i64 },
    /// `PERSIST key`
    Persist { key: String },
    /// `UNLINK key` (hapus tanpa memblokir server)
    Delete { key: String },
    /// `RENAMENX key new_key` (tidak pernah menimpa key lain)
    Rename { key: String, new_key: String },
}

/// Skor sorted set dalam bentuk yang diterima Redis (`1`, `1.5`, `inf`, `-inf`).
pub fn format_score(score: f64) -> String {
    if score.is_infinite() {
        if score > 0.0 { "+inf" } else { "-inf" }.to_string()
    } else {
        format!("{score}")
    }
}

impl RedisEdit {
    /// Argumen command yang dikirim ke server, persis apa adanya.
    pub fn argv(&self) -> Vec<String> {
        let v = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        match self {
            RedisEdit::SetString {
                key,
                value,
                keep_ttl,
            } => {
                let mut argv = v(&["SET", key, value]);
                if *keep_ttl {
                    argv.push("KEEPTTL".to_string());
                }
                argv
            }
            RedisEdit::HashSet { key, field, value } => v(&["HSET", key, field, value]),
            RedisEdit::HashDelete { key, field } => v(&["HDEL", key, field]),
            RedisEdit::ListSet { key, index, value } => {
                v(&["LSET", key, &index.to_string(), value])
            }
            RedisEdit::ListPush { key, value, left } => {
                v(&[if *left { "LPUSH" } else { "RPUSH" }, key, value])
            }
            RedisEdit::ListRemove { key, value, count } => {
                v(&["LREM", key, &count.to_string(), value])
            }
            RedisEdit::SetAdd { key, member } => v(&["SADD", key, member]),
            RedisEdit::SetRemove { key, member } => v(&["SREM", key, member]),
            RedisEdit::ZAdd { key, member, score } => {
                v(&["ZADD", key, &format_score(*score), member])
            }
            RedisEdit::ZRemove { key, member } => v(&["ZREM", key, member]),
            RedisEdit::StreamAdd { key, fields } => {
                let mut argv = v(&["XADD", key, "*"]);
                for (f, val) in fields {
                    argv.push(f.clone());
                    argv.push(val.clone());
                }
                argv
            }
            RedisEdit::StreamDelete { key, id } => v(&["XDEL", key, id]),
            RedisEdit::Expire { key, seconds } => v(&["EXPIRE", key, &seconds.to_string()]),
            RedisEdit::Persist { key } => v(&["PERSIST", key]),
            RedisEdit::Delete { key } => v(&["UNLINK", key]),
            RedisEdit::Rename { key, new_key } => v(&["RENAMENX", key, new_key]),
        }
    }

    /// Key yang diubah (untuk routing cluster dan refresh preview).
    pub fn key(&self) -> &str {
        match self {
            RedisEdit::SetString { key, .. }
            | RedisEdit::HashSet { key, .. }
            | RedisEdit::HashDelete { key, .. }
            | RedisEdit::ListSet { key, .. }
            | RedisEdit::ListPush { key, .. }
            | RedisEdit::ListRemove { key, .. }
            | RedisEdit::SetAdd { key, .. }
            | RedisEdit::SetRemove { key, .. }
            | RedisEdit::ZAdd { key, .. }
            | RedisEdit::ZRemove { key, .. }
            | RedisEdit::StreamAdd { key, .. }
            | RedisEdit::StreamDelete { key, .. }
            | RedisEdit::Expire { key, .. }
            | RedisEdit::Persist { key }
            | RedisEdit::Delete { key }
            | RedisEdit::Rename { key, .. } => key,
        }
    }

    /// Perubahan yang selalu dikonfirmasi lewat `style::confirm_dialog`:
    /// menghapus key, atau `LREM` dengan count 0 (semua kemunculan).
    pub fn is_destructive(&self) -> bool {
        matches!(
            self,
            RedisEdit::Delete { .. } | RedisEdit::ListRemove { count: 0, .. }
        )
    }
}

/// Hasil `apply_redis_edit` yang berhasil sampai ke server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditOutcome {
    Done,
    /// `RENAMENX` mengembalikan 0: key tujuan sudah ada, tidak ada yang diubah.
    RenameTargetExists,
    /// Key sudah tidak ada (dihapus/kedaluwarsa sejak preview dimuat).
    KeyMissing,
}

/// Error `apply_redis_edit` saat Safety mode meminta konfirmasi dan
/// pemanggil belum mengonfirmasi.
pub const NEEDS_CONFIRMATION: &str = "needs confirmation";

/// Jumlah elemen per halaman preview browser.
pub const PREVIEW_PAGE: usize = 200;

/// Satu halaman nilai key untuk preview browser (koleksi besar tidak pernah
/// dimuat utuh).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RedisValuePage {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Kursor halaman berikutnya: kursor SCAN, indeks awal berikutnya, atau
    /// ID stream terakhir. `None` = tidak ada lagi.
    pub cursor: Option<String>,
    /// Jumlah elemen keseluruhan bila diketahui (LLEN, HLEN, XLEN, …).
    pub total: Option<u64>,
}

impl RedisValuePage {
    /// Tambahkan halaman berikutnya ("Load more").
    pub fn append(&mut self, next: RedisValuePage) {
        self.rows.extend(next.rows);
        self.cursor = next.cursor;
        if next.total.is_some() {
            self.total = next.total;
        }
    }
}

/// Teks satu nilai Redis untuk sel tabel.
pub fn value_text(value: &redis::Value) -> String {
    cell(value)
}

/// Pasangan dari Map (RESP3) atau array datar `k, v, …` (RESP2).
pub fn value_pairs(value: &redis::Value) -> Vec<(redis::Value, redis::Value)> {
    use redis::Value as V;
    match value {
        V::Map(pairs) => pairs.clone(),
        V::Attribute { data, .. } => value_pairs(data),
        V::Array(items) => items
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| (c[0].clone(), c[1].clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Balasan `HSCAN`/`SSCAN`/`SCAN`: `[cursor, [item, …]]`.
pub fn parse_scan_reply(value: &redis::Value) -> Result<(String, Vec<redis::Value>), String> {
    use redis::Value as V;
    let V::Array(parts) = value else {
        return Err("Unexpected SCAN reply".to_string());
    };
    let (Some(cursor), Some(items)) = (parts.first(), parts.get(1)) else {
        return Err("Unexpected SCAN reply".to_string());
    };
    let items = match items {
        V::Array(items) | V::Set(items) => items.clone(),
        V::Map(pairs) => pairs
            .iter()
            .flat_map(|(k, v)| [k.clone(), v.clone()])
            .collect(),
        _ => return Err("Unexpected SCAN reply".to_string()),
    };
    Ok((cell(cursor), items))
}

/// Balasan `HSCAN` menjadi halaman `Field, Value`.
pub fn parse_hscan_reply(value: &redis::Value) -> Result<RedisValuePage, String> {
    let (cursor, items) = parse_scan_reply(value)?;
    Ok(RedisValuePage {
        columns: vec!["Field".to_string(), "Value".to_string()],
        rows: items
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| vec![cell(&c[0]), cell(&c[1])])
            .collect(),
        cursor: (cursor != "0").then_some(cursor),
        total: None,
    })
}

/// Balasan `SSCAN` menjadi halaman `Member`.
pub fn parse_sscan_reply(value: &redis::Value) -> Result<RedisValuePage, String> {
    let (cursor, items) = parse_scan_reply(value)?;
    Ok(RedisValuePage {
        columns: vec!["Member".to_string()],
        rows: items.iter().map(|v| vec![cell(v)]).collect(),
        cursor: (cursor != "0").then_some(cursor),
        total: None,
    })
}

/// Balasan `ZRANGE … WITHSCORES`: datar (RESP2) atau pasangan (RESP3).
pub fn parse_zrange_reply(value: &redis::Value) -> Vec<(String, String)> {
    use redis::Value as V;
    let V::Array(items) = value else {
        return Vec::new();
    };
    let nested = !items.is_empty()
        && items
            .iter()
            .all(|v| matches!(v, V::Array(p) if p.len() == 2));
    if nested {
        items
            .iter()
            .filter_map(|v| match v {
                V::Array(p) => Some((cell(&p[0]), cell(&p[1]))),
                _ => None,
            })
            .collect()
    } else {
        items
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| (cell(&c[0]), cell(&c[1])))
            .collect()
    }
}

/// Satu entri stream: ID dan pasangan field/nilai.
pub type StreamEntry = (String, Vec<(String, String)>);

/// Balasan `XRANGE`: `[[id, [f, v, …]], …]`.
pub fn parse_xrange_reply(value: &redis::Value) -> Result<Vec<StreamEntry>, String> {
    use redis::Value as V;
    let V::Array(entries) = value else {
        return Err("Unexpected XRANGE reply".to_string());
    };
    entries
        .iter()
        .map(|entry| match entry {
            V::Array(parts) if parts.len() == 2 => Ok((
                cell(&parts[0]),
                value_pairs(&parts[1])
                    .iter()
                    .map(|(f, v)| (cell(f), cell(v)))
                    .collect(),
            )),
            _ => Err("Unexpected XRANGE entry".to_string()),
        })
        .collect()
}

/// Field entri stream sebagai objek JSON ringkas (urutan field dipertahankan).
pub fn stream_fields_json(fields: &[(String, String)]) -> String {
    let quote = |s: &str| serde_json::Value::String(s.to_string()).to_string();
    format!(
        "{{{}}}",
        fields
            .iter()
            .map(|(f, v)| format!("{}:{}", quote(f), quote(v)))
            .collect::<Vec<_>>()
            .join(",")
    )
}

/// Halaman stream dari balasan `XRANGE … COUNT PREVIEW_PAGE`; kursor = ID
/// terakhir bila halaman penuh.
pub fn stream_page(entries: Vec<StreamEntry>) -> RedisValuePage {
    let cursor = (entries.len() >= PREVIEW_PAGE)
        .then(|| entries.last().map(|(id, _)| id.clone()))
        .flatten();
    RedisValuePage {
        columns: vec!["ID".to_string(), "Fields".to_string()],
        rows: entries
            .iter()
            .map(|(id, fields)| vec![id.clone(), stream_fields_json(fields)])
            .collect(),
        cursor,
        total: None,
    }
}

/// Ringkasan `XINFO STREAM` untuk label panjang di preview.
pub fn stream_info_label(value: &redis::Value) -> Option<String> {
    let pairs = value_pairs(value);
    let get = |name: &str| {
        pairs
            .iter()
            .find(|(k, _)| cell(k).eq_ignore_ascii_case(name))
            .map(|(_, v)| cell(v))
    };
    let length = get("length")?;
    let mut label = format!("{length} entries");
    if let Some(groups) = get("groups") {
        label.push_str(&format!(", {groups} groups"));
    }
    if let Some(last) = get("last-generated-id") {
        label.push_str(&format!(", last ID {last}"));
    }
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use redis::Value as V;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn tokenize_handles_quotes_and_escapes() {
        assert_eq!(
            tokenize(r#"SET k "a b\"c""#).unwrap(),
            s(&["SET", "k", "a b\"c"])
        );
        assert_eq!(
            tokenize("HSET h f 'it''s'").unwrap(),
            s(&["HSET", "h", "f", "it's"])
        );
        assert_eq!(tokenize(r#"SET k "\x41""#).unwrap(), s(&["SET", "k", "A"]));
        assert_eq!(
            tokenize(r#"SET k "a\nb""#).unwrap(),
            s(&["SET", "k", "a\nb"])
        );
        assert_eq!(tokenize("  GET   k  ").unwrap(), s(&["GET", "k"]));
        assert_eq!(tokenize(r#"SET k """#).unwrap(), s(&["SET", "k", ""]));
        assert!(tokenize(r#"SET k "open"#).is_err());
        assert!(tokenize("SET k 'open").is_err());
    }

    #[test]
    fn render_command_round_trips_through_tokenize() {
        let tricky = [
            "plain",
            "",
            "hello world",
            "a\"b",
            "it's",
            "back\\slash",
            "tab\there",
            "line\nbreak",
            "\u{1}control",
            "ünïcödé spaces",
            "'",
            "\"",
            "x y \"z\" 'w'",
        ];
        for value in tricky {
            let argv = s(&["SET", "my key", value]);
            let line = render_command(&argv);
            assert_eq!(tokenize(&line).unwrap(), argv, "line: {line}");
        }
        assert_eq!(render_command(&s(&["GET", "k"])), "GET k");
    }

    #[test]
    fn value_to_table_shapes() {
        let one = |v: &V| value_to_table(v);
        assert_eq!(
            one(&V::Nil),
            (s(&["Value"]), vec![vec![NULL_CELL.to_string()]])
        );
        assert_eq!(one(&V::Int(5)), (s(&["Value"]), vec![s(&["5"])]));
        assert_eq!(one(&V::Okay), (s(&["Value"]), vec![s(&["OK"])]));
        assert_eq!(
            one(&V::SimpleString("PONG".into())),
            (s(&["Value"]), vec![s(&["PONG"])])
        );
        assert_eq!(
            one(&V::BulkString(b"hi".to_vec())),
            (s(&["Value"]), vec![s(&["hi"])])
        );
        assert_eq!(
            one(&V::Array(vec![V::BulkString(b"a".to_vec()), V::Int(2)])),
            (s(&["#", "Value"]), vec![s(&["1", "a"]), s(&["2", "2"])])
        );
        assert_eq!(
            one(&V::Map(vec![(
                V::BulkString(b"f".to_vec()),
                V::BulkString(b"v".to_vec())
            )])),
            (s(&["Field", "Value"]), vec![s(&["f", "v"])])
        );
        let (_, rows) = one(&V::Array(vec![V::Array(vec![
            V::BulkString(b"x".to_vec()),
            V::Int(1),
        ])]));
        assert_eq!(rows[0][1], r#"["x",1]"#);
    }

    #[test]
    fn binary_bulk_is_escaped() {
        assert_eq!(bulk_to_text(&[0x61, 0xff, 0x62]), "a\\xffb");
        let (_, rows) = value_to_table(&V::BulkString(vec![0xc3, 0x28]));
        assert_eq!(rows[0][0], "\\xc3(");
    }

    #[test]
    fn refuse_blocking_commands() {
        let r = |line: &str| refuse_blocking(&tokenize(line).unwrap());
        assert_eq!(
            r("SUBSCRIBE news"),
            Some("Use Database > Redis Pub/Sub Monitor for subscriptions")
        );
        assert_eq!(
            r("psubscribe n*"),
            Some("Use Database > Redis Pub/Sub Monitor for subscriptions")
        );
        assert_eq!(
            r("MONITOR"),
            Some("Use Database > Redis Pub/Sub Monitor for subscriptions")
        );
        assert_eq!(r("BLPOP q 0"), Some("Blocking commands need a timeout"));
        assert_eq!(r("BRPOP a b 0"), Some("Blocking commands need a timeout"));
        assert_eq!(
            r("XREAD BLOCK 0 STREAMS s $"),
            Some("Blocking commands need a timeout")
        );
        assert_eq!(
            r("BLMPOP 0 1 q LEFT"),
            Some("Blocking commands need a timeout")
        );
        assert_eq!(r("BLPOP q 5"), None);
        assert_eq!(r("XREAD BLOCK 100 STREAMS s $"), None);
        assert_eq!(r("XREAD COUNT 1 STREAMS s 0"), None);
        assert_eq!(r("GET k"), None);
    }

    #[test]
    fn parse_lines_skips_comments_and_reports_line() {
        let lines = parse_lines("# note\nSET \"a b\" \"x y\"\n\nGET \"a b\"").unwrap();
        assert_eq!(lines, vec![s(&["SET", "a b", "x y"]), s(&["GET", "a b"])]);
        assert_eq!(
            parse_lines("GET a\nSET b \"open").unwrap_err(),
            "Line 2: Unclosed double quote"
        );
    }

    #[test]
    fn argv_per_edit() {
        let k = || "k".to_string();
        let cases: Vec<(RedisEdit, Vec<&str>)> = vec![
            (
                RedisEdit::SetString {
                    key: k(),
                    value: "a b".into(),
                    keep_ttl: true,
                },
                vec!["SET", "k", "a b", "KEEPTTL"],
            ),
            (
                RedisEdit::SetString {
                    key: k(),
                    value: "v".into(),
                    keep_ttl: false,
                },
                vec!["SET", "k", "v"],
            ),
            (
                RedisEdit::HashSet {
                    key: k(),
                    field: "f".into(),
                    value: "v".into(),
                },
                vec!["HSET", "k", "f", "v"],
            ),
            (
                RedisEdit::HashDelete {
                    key: k(),
                    field: "f".into(),
                },
                vec!["HDEL", "k", "f"],
            ),
            (
                RedisEdit::ListSet {
                    key: k(),
                    index: -1,
                    value: "v".into(),
                },
                vec!["LSET", "k", "-1", "v"],
            ),
            (
                RedisEdit::ListPush {
                    key: k(),
                    value: "v".into(),
                    left: true,
                },
                vec!["LPUSH", "k", "v"],
            ),
            (
                RedisEdit::ListPush {
                    key: k(),
                    value: "v".into(),
                    left: false,
                },
                vec!["RPUSH", "k", "v"],
            ),
            (
                RedisEdit::ListRemove {
                    key: k(),
                    value: "v".into(),
                    count: 0,
                },
                vec!["LREM", "k", "0", "v"],
            ),
            (
                RedisEdit::SetAdd {
                    key: k(),
                    member: "m".into(),
                },
                vec!["SADD", "k", "m"],
            ),
            (
                RedisEdit::SetRemove {
                    key: k(),
                    member: "m".into(),
                },
                vec!["SREM", "k", "m"],
            ),
            (
                RedisEdit::ZAdd {
                    key: k(),
                    member: "m".into(),
                    score: 1.5,
                },
                vec!["ZADD", "k", "1.5", "m"],
            ),
            (
                RedisEdit::ZAdd {
                    key: k(),
                    member: "m".into(),
                    score: 2.0,
                },
                vec!["ZADD", "k", "2", "m"],
            ),
            (
                RedisEdit::ZRemove {
                    key: k(),
                    member: "m".into(),
                },
                vec!["ZREM", "k", "m"],
            ),
            (
                RedisEdit::StreamAdd {
                    key: k(),
                    fields: vec![("a".into(), "1".into()), ("b".into(), "2".into())],
                },
                vec!["XADD", "k", "*", "a", "1", "b", "2"],
            ),
            (
                RedisEdit::StreamDelete {
                    key: k(),
                    id: "1-0".into(),
                },
                vec!["XDEL", "k", "1-0"],
            ),
            (
                RedisEdit::Expire {
                    key: k(),
                    seconds: 60,
                },
                vec!["EXPIRE", "k", "60"],
            ),
            (RedisEdit::Persist { key: k() }, vec!["PERSIST", "k"]),
            (RedisEdit::Delete { key: k() }, vec!["UNLINK", "k"]),
            (
                RedisEdit::Rename {
                    key: k(),
                    new_key: "n".into(),
                },
                vec!["RENAMENX", "k", "n"],
            ),
        ];
        for (edit, expected) in cases {
            assert_eq!(edit.argv(), s(&expected), "{edit:?}");
            assert_eq!(edit.key(), "k");
            // Teks yang dinilai Safety mode terbaca kembali menjadi argv yang sama.
            assert_eq!(
                tokenize(&render_command(&edit.argv())).unwrap(),
                edit.argv()
            );
        }
        assert!(RedisEdit::Delete { key: k() }.is_destructive());
        assert!(
            !RedisEdit::ListRemove {
                key: k(),
                value: "v".into(),
                count: 1
            }
            .is_destructive()
        );
        assert_eq!(format_score(f64::INFINITY), "+inf");
    }

    fn bulk(s: &str) -> redis::Value {
        redis::Value::BulkString(s.as_bytes().to_vec())
    }

    #[test]
    fn parse_xrange_reply() {
        use redis::Value as V;
        let reply = V::Array(vec![
            V::Array(vec![
                bulk("1-0"),
                V::Array(vec![bulk("a"), bulk("1"), bulk("b"), bulk("x y")]),
            ]),
            V::Array(vec![bulk("2-0"), V::Array(vec![bulk("a"), bulk("2")])]),
        ]);
        let entries = super::parse_xrange_reply(&reply).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "1-0");
        assert_eq!(
            entries[0].1,
            vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "x y".to_string())
            ]
        );
        let page = stream_page(entries);
        assert_eq!(page.columns, s(&["ID", "Fields"]));
        assert_eq!(page.rows[0][1], r#"{"a":"1","b":"x y"}"#);
        // Halaman tidak penuh: tidak ada halaman berikutnya.
        assert_eq!(page.cursor, None);
        assert!(super::parse_xrange_reply(&V::Int(1)).is_err());

        let full: Vec<StreamEntry> = (0..PREVIEW_PAGE)
            .map(|i| (format!("{i}-0"), Vec::new()))
            .collect();
        assert_eq!(
            stream_page(full).cursor,
            Some(format!("{}-0", PREVIEW_PAGE - 1))
        );

        let info = V::Array(vec![
            bulk("length"),
            V::Int(3),
            bulk("groups"),
            V::Int(1),
            bulk("last-generated-id"),
            bulk("3-0"),
        ]);
        assert_eq!(
            stream_info_label(&info).as_deref(),
            Some("3 entries, 1 groups, last ID 3-0")
        );
    }

    #[test]
    fn parse_hscan_reply() {
        use redis::Value as V;
        let reply = V::Array(vec![
            bulk("17"),
            V::Array(vec![bulk("f1"), bulk("v1"), bulk("f2"), bulk("v 2")]),
        ]);
        let page = super::parse_hscan_reply(&reply).unwrap();
        assert_eq!(page.columns, s(&["Field", "Value"]));
        assert_eq!(page.rows, vec![s(&["f1", "v1"]), s(&["f2", "v 2"])]);
        assert_eq!(page.cursor.as_deref(), Some("17"));
        let last = V::Array(vec![bulk("0"), V::Array(vec![bulk("f"), bulk("v")])]);
        assert_eq!(super::parse_hscan_reply(&last).unwrap().cursor, None);
        let set = V::Array(vec![bulk("0"), V::Array(vec![bulk("m")])]);
        assert_eq!(parse_sscan_reply(&set).unwrap().rows, vec![s(&["m"])]);
        // ZRANGE WITHSCORES RESP2 (datar) dan RESP3 (pasangan).
        let flat = V::Array(vec![bulk("a"), bulk("1"), bulk("b"), bulk("2.5")]);
        let nested = V::Array(vec![
            V::Array(vec![bulk("a"), V::Double(1.0)]),
            V::Array(vec![bulk("b"), V::Double(2.5)]),
        ]);
        assert_eq!(parse_zrange_reply(&flat)[1], ("b".into(), "2.5".into()));
        assert_eq!(parse_zrange_reply(&nested)[1], ("b".into(), "2.5".into()));
        let mut page = RedisValuePage {
            rows: vec![s(&["x"])],
            cursor: Some("5".into()),
            total: Some(2),
            ..Default::default()
        };
        page.append(RedisValuePage {
            rows: vec![s(&["y"])],
            cursor: None,
            total: None,
            ..Default::default()
        });
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.cursor, None);
        assert_eq!(page.total, Some(2));
    }
}
