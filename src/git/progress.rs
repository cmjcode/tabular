//! Progres operasi jaringan git dari stderr `--progress`, mis.
//! `Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s`.

/// Satu baris progres yang sudah dibaca.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub phase: String,
    pub percent: Option<u8>,
    pub done: Option<u64>,
    pub total: Option<u64>,
}

/// Baca angka desimal di awal `s`; kembalikan nilai dan sisa teks.
fn leading_number(s: &str) -> Option<(u64, &str)> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    s[..end].parse().ok().map(|n| (n, &s[end..]))
}

/// Baca `(a/b)` di awal `s`.
fn counts(s: &str) -> Option<(u64, u64)> {
    let s = s.trim_start().strip_prefix('(')?;
    let (a, rest) = leading_number(s)?;
    let (b, _) = leading_number(rest.strip_prefix('/')?)?;
    Some((a, b))
}

/// Baris progres git (`Phase: 45% (450/1000)` atau `Phase: 5, done.`),
/// awalan `remote: ` dibuang. Baris lain → `None`.
pub fn parse_line(line: &str) -> Option<Progress> {
    let line = line.trim();
    let line = line.strip_prefix("remote:").map_or(line, str::trim_start);
    let (phase, rest) = line.split_once(':')?;
    let phase = phase.trim();
    if phase.is_empty() || !phase.chars().all(|c| c.is_alphanumeric() || c == ' ') {
        return None;
    }
    let rest = rest.trim_start();
    let (n, after) = leading_number(rest)?;
    if let Some(after) = after.strip_prefix('%') {
        let (done, total) = counts(after).unzip();
        return Some(Progress {
            phase: phase.to_string(),
            percent: Some(n.min(100) as u8),
            done,
            total,
        });
    }
    if after.is_empty() || after.starts_with(',') {
        return Some(Progress {
            phase: phase.to_string(),
            percent: None,
            done: Some(n),
            total: None,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_receiving() {
        let p = parse_line("Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s")
            .expect("progres");
        assert_eq!(p.phase, "Receiving objects");
        assert_eq!(p.percent, Some(45));
        assert_eq!(p.done, Some(450));
        assert_eq!(p.total, Some(1000));
    }

    #[test]
    fn parse_remote_prefix() {
        let p = parse_line("remote: Counting objects: 100% (5/5), done.").expect("progres");
        assert_eq!(p.phase, "Counting objects");
        assert_eq!(p.percent, Some(100));
        let p = parse_line("remote: Enumerating objects: 5, done.").expect("hitungan");
        assert_eq!((p.percent, p.done), (None, Some(5)));
    }

    #[test]
    fn parse_plain_line_is_none() {
        assert_eq!(parse_line("From github.com:org/app"), None);
        assert_eq!(parse_line("To https://h/x.git"), None);
        assert_eq!(
            parse_line("fatal: Authentication failed for 'https://h/'"),
            None
        );
        assert_eq!(parse_line(""), None);
    }
}
