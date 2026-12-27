//! Diagnostik command Redis di Query Editor: kutip yang tidak ditutup,
//! command tidak dikenal, command yang ditolak editor (langganan Pub/Sub dan
//! perintah blocking tanpa timeout), dan jumlah argumen yang salah.
//!
//! Aturannya mengikuti `connection::execute::execute_redis_query_job`: editor
//! menjalankan semua command, satu per baris, dengan aturan kutip
//! `redis-cli` (`redis_ops::tokenize`), kecuali yang ditolak
//! `redis_ops::refuse_blocking`.

use super::words;
use super::{DiagCode, DiagSource, diag};
use crate::query_tools::{LintMessage, LintSeverity};

/// Command Redis yang mengubah data/server (selain daftar baca di
/// `agent::classify::REDIS_READ_COMMANDS`), untuk mengenali salah ketik.
const OTHER_COMMANDS: &[&str] = &[
    "SET",
    "SETEX",
    "SETNX",
    "PSETEX",
    "MSET",
    "MSETNX",
    "GETSET",
    "GETDEL",
    "GETEX",
    "APPEND",
    "INCR",
    "INCRBY",
    "INCRBYFLOAT",
    "DECR",
    "DECRBY",
    "DEL",
    "UNLINK",
    "EXPIRE",
    "PEXPIRE",
    "EXPIREAT",
    "PEXPIREAT",
    "PERSIST",
    "RENAME",
    "RENAMENX",
    "COPY",
    "MOVE",
    "HSET",
    "HMSET",
    "HSETNX",
    "HDEL",
    "HINCRBY",
    "HINCRBYFLOAT",
    "LPUSH",
    "RPUSH",
    "LPUSHX",
    "RPUSHX",
    "LPOP",
    "RPOP",
    "LSET",
    "LREM",
    "LTRIM",
    "LINSERT",
    "LMOVE",
    "BLPOP",
    "BRPOP",
    "SADD",
    "SREM",
    "SPOP",
    "SMOVE",
    "ZADD",
    "ZREM",
    "ZINCRBY",
    "ZPOPMIN",
    "ZPOPMAX",
    "XADD",
    "XDEL",
    "XTRIM",
    "XGROUP",
    "XREAD",
    "XREADGROUP",
    "XACK",
    "PFADD",
    "PFMERGE",
    "GEOADD",
    "FLUSHDB",
    "FLUSHALL",
    "SELECT",
    "CONFIG",
    "PING",
    "ECHO",
    "MULTI",
    "EXEC",
    "DISCARD",
    "WATCH",
    "UNWATCH",
    "PUBLISH",
    "SUBSCRIBE",
    "PSUBSCRIBE",
    "EVAL",
    "EVALSHA",
    "SCRIPT",
    "FUNCTION",
    "FCALL",
    "CLIENT",
    "MONITOR",
    "SAVE",
    "BGSAVE",
    "BGREWRITEAOF",
    "OBJECT",
    "MEMORY",
    "TIME",
    "LASTSAVE",
    "SLOWLOG",
    "COMMAND",
    "ACL",
    "AUTH",
    "DUMP",
    "RESTORE",
    "SORT",
    "WAIT",
    "SWAPDB",
    "SSUBSCRIBE",
    "UNSUBSCRIBE",
    "PUNSUBSCRIBE",
    "BRPOPLPUSH",
    "BLMOVE",
    "BLMPOP",
    "BZPOPMIN",
    "BZPOPMAX",
    "BZMPOP",
    "LMPOP",
    "ZMPOP",
    "XCLAIM",
    "XAUTOCLAIM",
    "XSETID",
    "HEXPIRE",
    "HPERSIST",
    "SETRANGE",
    "SETBIT",
    "BITOP",
    "BITFIELD",
    "SINTERSTORE",
    "SUNIONSTORE",
    "SDIFFSTORE",
    "ZINTERSTORE",
    "ZUNIONSTORE",
    "ZDIFFSTORE",
    "ZRANGESTORE",
    "ZREMRANGEBYSCORE",
    "ZREMRANGEBYRANK",
    "ZREMRANGEBYLEX",
    "GEORADIUS",
    "RESET",
    "QUIT",
    "HELLO",
];

fn known(cmd: &str) -> bool {
    let is = |list: &[&str]| list.iter().any(|c| c.eq_ignore_ascii_case(cmd));
    is(crate::agent::classify::REDIS_READ_COMMANDS) || is(OTHER_COMMANDS)
}

/// Semua nama command yang dikenal, untuk saran salah ketik.
fn known_commands() -> Vec<String> {
    crate::agent::classify::REDIS_READ_COMMANDS
        .iter()
        .chain(OTHER_COMMANDS.iter())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Periksa setiap baris (satu command per baris).
pub fn check(text: &str) -> Vec<LintMessage> {
    let mut out = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        check_line(line, offset, &mut out);
        offset += line.len();
    }
    out
}

fn check_line(line: &str, offset: usize, out: &mut Vec<LintMessage>) {
    let trimmed = line.trim_start();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("//")
        || trimmed.starts_with("--")
    {
        return;
    }
    let line_end = offset + line.trim_end().len();
    let start = offset + (line.len() - trimmed.len());
    // Kutip yang tidak ditutup: editor menolak baris ini sebelum dikirim.
    let argv = match crate::redis_ops::tokenize(line.trim_end()) {
        Ok(argv) => argv,
        Err(e) => {
            let mut m = diag(
                LintSeverity::Error,
                DiagCode::UnclosedQuote,
                DiagSource::Syntax,
                start..line_end,
                e,
            );
            m.hint = Some(
                "Close the quote. Inside \"...\" use \\\" for a quote; inside '...' use ''."
                    .to_string(),
            );
            out.push(m);
            return;
        }
    };
    // Kata beserta posisinya di teks; hanya akurat bila tidak ada kutip,
    // jadi span per argumen dipakai hanya bila jumlahnya cocok dengan argv.
    let mut parts: Vec<(usize, &str)> = Vec::new();
    let mut pos = 0;
    for word in line.split_whitespace() {
        let at = line[pos..].find(word).map_or(pos, |p| pos + p);
        parts.push((offset + at, word));
        pos = at + word.len();
    }
    let Some(cmd) = argv.first() else {
        return;
    };
    let cmd_at = start;
    let cmd_len = parts.first().map_or(cmd.len(), |(_, w)| w.len());
    let cmd_span = cmd_at..cmd_at + cmd_len;
    let line_span = cmd_at..line_end;
    let exact_parts = parts.len() == argv.len() && !trimmed.contains(['"', '\'']);
    let up = cmd.to_ascii_uppercase();
    if !known(&up) {
        let mut m = diag(
            LintSeverity::Error,
            DiagCode::UnknownCommand,
            DiagSource::Syntax,
            cmd_span,
            format!("Unknown Redis command \"{cmd}\""),
        );
        m.suggestions = words::suggest(&up, &known_commands(), 1);
        out.push(m);
        return;
    }
    if let Some(reason) = crate::redis_ops::refuse_blocking(&argv) {
        let mut m = diag(
            LintSeverity::Error,
            DiagCode::UnsupportedCommand,
            DiagSource::Syntax,
            line_span,
            format!("{up} is not run by the query editor"),
        );
        m.hint = Some(reason.to_string());
        out.push(m);
        return;
    }
    // Span argumen ke-`i` (1 = argumen pertama), atau seluruh baris bila
    // posisi argumen tidak pasti karena kutip.
    let arg_span = |i: usize| {
        if exact_parts {
            parts
                .get(i)
                .map_or(line_span.clone(), |(at, w)| *at..*at + w.len())
        } else {
            line_span.clone()
        }
    };
    let args = argv.len() - 1;
    let arity_error = |msg: &str| {
        let mut m = diag(
            LintSeverity::Error,
            DiagCode::WrongArgCount,
            DiagSource::Syntax,
            line_span.clone(),
            msg.to_string(),
        );
        m.hint = Some(usage(&up).to_string());
        m
    };
    match up.as_str() {
        "GET" if args != 1 => out.push(arity_error("GET takes exactly one key")),
        "HGETALL" if args != 1 => out.push(arity_error("HGETALL takes exactly one key")),
        "KEYS" if args != 1 => out.push(arity_error("KEYS takes exactly one pattern")),
        "SCAN" if args == 0 => out.push(arity_error("SCAN needs a cursor")),
        "SCAN" => {
            if argv[1].parse::<u64>().is_err() {
                let mut m = diag(
                    LintSeverity::Error,
                    DiagCode::WrongArgCount,
                    DiagSource::Syntax,
                    arg_span(1),
                    "SCAN cursor must be a number (start with 0)",
                );
                m.hint = Some(usage("SCAN").to_string());
                out.push(m);
                return;
            }
            let mut k = 2;
            while k < argv.len() {
                let w = &argv[k];
                let opt = w.to_ascii_uppercase();
                let value = argv.get(k + 1);
                let problem = match opt.as_str() {
                    "MATCH" | "TYPE" if value.is_none() => Some(format!("{opt} needs a value")),
                    "COUNT" => match value {
                        None => Some("COUNT needs a number".to_string()),
                        Some(v) if v.parse::<i64>().is_err() => {
                            Some("COUNT must be a number".to_string())
                        }
                        _ => None,
                    },
                    "MATCH" | "TYPE" => None,
                    _ => Some(format!("Unknown SCAN option \"{w}\"")),
                };
                if let Some(problem) = problem {
                    let mut m = diag(
                        LintSeverity::Error,
                        DiagCode::WrongArgCount,
                        DiagSource::Syntax,
                        arg_span(k),
                        problem,
                    );
                    m.hint = Some(usage("SCAN").to_string());
                    out.push(m);
                    return;
                }
                k += 2;
            }
        }
        _ => {}
    }
}

fn usage(cmd: &str) -> &'static str {
    match cmd {
        "GET" => "Usage: GET key",
        "HGETALL" => "Usage: HGETALL key",
        "KEYS" => "Usage: KEYS pattern",
        "SCAN" => "Usage: SCAN cursor [MATCH pattern] [COUNT n] [TYPE type]",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(text: &str) -> Vec<DiagCode> {
        check(text).into_iter().filter_map(|m| m.code).collect()
    }

    #[test]
    fn supported_commands_pass() {
        assert!(
            codes(
                "GET user:1\nKEYS user:*\nSCAN 0 MATCH a* COUNT 100\nINFO memory\nHGETALL h\n# note"
            )
            .is_empty()
        );
    }

    #[test]
    fn unknown_unsupported_and_arity() {
        let out = check("GTE user:1");
        assert_eq!(out[0].code, Some(DiagCode::UnknownCommand));
        assert_eq!(out[0].suggestions, vec!["GET".to_string()]);
        assert!(codes("SET a 1").is_empty());
        assert!(codes("HSET h f 'it''s'").is_empty());
        assert_eq!(codes("SUBSCRIBE news"), vec![DiagCode::UnsupportedCommand]);
        assert_eq!(codes("BLPOP q 0"), vec![DiagCode::UnsupportedCommand]);
        assert!(codes("BLPOP q 5").is_empty());
        assert_eq!(codes("GET a b"), vec![DiagCode::WrongArgCount]);
        assert_eq!(codes("SCAN 0 COUNT x"), vec![DiagCode::WrongArgCount]);
        assert_eq!(codes("SCAN abc"), vec![DiagCode::WrongArgCount]);
    }

    #[test]
    fn diagnostic_for_unclosed_quote() {
        let text = "GET a\nSET b \"open";
        let out = check(text);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].code, Some(DiagCode::UnclosedQuote));
        assert_eq!(&text[out[0].span.clone().unwrap()], "SET b \"open");
        assert_eq!(codes("SET k 'x"), vec![DiagCode::UnclosedQuote]);
        assert!(codes("SET k \"a \\\"b\\\" c\"").is_empty());
    }

    #[test]
    fn spans_are_absolute() {
        let text = "GET a\nGTE b";
        let out = check(text);
        assert_eq!(&text[out[0].span.clone().unwrap()], "GTE");
    }
}
