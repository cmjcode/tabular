//! Diff tingkat kata untuk sepasang baris (dihapus/ditambah): rentang byte
//! yang berubah di tiap sisi, dipakai untuk menandai kata di tampilan diff.
//!
//! LCS atas token dengan batas ukuran matriks supaya baris panjang tidak
//! membuat frame macet. Semua rentang jatuh di batas karakter UTF-8.

use std::ops::Range;

/// Batas sel matriks LCS (token tengah lama × baru).
pub const MAX_TOKEN_CELLS: usize = 40_000;

/// Batas kemiripan: di bawah ini kedua baris dianggap tidak berhubungan.
const MIN_COMMON_RATIO: f32 = 0.3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Other,
}

fn class(c: char) -> Class {
    if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else if c.is_whitespace() {
        Class::Space
    } else {
        Class::Other
    }
}

/// Token: deret huruf/angka/_ , deret spasi, atau satu karakter lain.
pub fn tokenize(s: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut cur: Option<(usize, Class)> = None;
    for (i, c) in s.char_indices() {
        let k = class(c);
        match cur {
            Some((_, prev)) if prev == k && k != Class::Other => {}
            Some((start, _)) => {
                out.push(start..i);
                cur = Some((i, k));
            }
            None => cur = Some((i, k)),
        }
    }
    if let Some((start, _)) = cur {
        out.push(start..s.len());
    }
    out
}

/// Rentang byte yang berubah di sisi lama dan baru.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordSpans {
    pub old: Vec<Range<usize>>,
    pub new: Vec<Range<usize>>,
}

/// None bila terlalu besar (n*m > MAX_TOKEN_CELLS) atau kedua baris hampir
/// tak sama (token sama < 30%).
pub fn word_spans(old: &str, new: &str) -> Option<WordSpans> {
    let ta = tokenize(old);
    let tb = tokenize(new);
    let a: Vec<&str> = ta.iter().map(|r| &old[r.clone()]).collect();
    let b: Vec<&str> = tb.iter().map(|r| &new[r.clone()]).collect();

    // Buang prefix & suffix yang sama supaya matriks kecil.
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let max_suffix = a.len().min(b.len()) - prefix;
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suffix)
        .take_while(|(x, y)| x == y)
        .count();
    let ma = &a[prefix..a.len() - suffix];
    let mb = &b[prefix..b.len() - suffix];
    if ma.is_empty() && mb.is_empty() {
        return Some(WordSpans::default());
    }
    let (n, m) = (ma.len(), mb.len());
    if n.saturating_mul(m) > MAX_TOKEN_CELLS {
        return None;
    }

    // LCS klasik: dp[i][j] = panjang LCS ma[i..] dan mb[j..].
    let w = m + 1;
    let mut dp = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * w + j] = if ma[i] == mb[j] {
                dp[(i + 1) * w + j + 1] + 1
            } else {
                dp[(i + 1) * w + j].max(dp[i * w + j + 1])
            };
        }
    }
    let mut changed_a = vec![true; n];
    let mut changed_b = vec![true; m];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if ma[i] == mb[j] {
            changed_a[i] = false;
            changed_b[j] = false;
            i += 1;
            j += 1;
        } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }

    let common = prefix + suffix + dp[0] as usize;
    let total = a.len().max(b.len()).max(1);
    if (common as f32) / (total as f32) < MIN_COMMON_RATIO {
        return None;
    }

    Some(WordSpans {
        old: ranges(old, &ta[prefix..ta.len() - suffix], &changed_a),
        new: ranges(new, &tb[prefix..tb.len() - suffix], &changed_b),
    })
}

/// Gabungkan token berubah yang bersebelahan; spasi di antara dua rentang
/// berubah ikut digabung.
fn ranges(s: &str, tokens: &[Range<usize>], changed: &[bool]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (t, &c) in tokens.iter().zip(changed) {
        if !c {
            continue;
        }
        if let Some(last) = out.last_mut() {
            let gap = &s[last.end..t.start];
            if gap.chars().all(char::is_whitespace) {
                last.end = t.end;
                continue;
            }
        }
        out.push(t.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_changed_word() {
        let s = word_spans("let total = a + b;", "let sum = a + b;").expect("spans");
        assert_eq!(s.old, vec![4..9]);
        assert_eq!(s.new, vec![4..7]);
    }

    #[test]
    fn identical_lines_have_no_spans() {
        assert_eq!(
            word_spans("same line", "same line"),
            Some(WordSpans::default())
        );
        assert_eq!(word_spans("", ""), Some(WordSpans::default()));
    }

    #[test]
    fn unrelated_lines_none() {
        assert_eq!(word_spans("abc def", "xyz 123 ;;"), None);
    }

    #[test]
    fn utf8_ranges_on_char_boundaries() {
        let (old, new) = ("nama = 'Budi Santoso'", "nama = 'Budi Sántoso'");
        let s = word_spans(old, new).expect("spans");
        assert!(!s.old.is_empty() && !s.new.is_empty());
        for r in &s.old {
            assert!(old.is_char_boundary(r.start) && old.is_char_boundary(r.end));
        }
        for r in &s.new {
            assert!(new.is_char_boundary(r.start) && new.is_char_boundary(r.end));
        }
        assert_eq!(&new[s.new[0].clone()], "Sántoso");
    }

    #[test]
    fn huge_input_none() {
        let old = "!".repeat(300);
        let new = "?".repeat(300);
        assert_eq!(tokenize(&old).len(), 300);
        assert_eq!(word_spans(&old, &new), None);
    }

    #[test]
    fn whitespace_between_changes_merges() {
        let s = word_spans("x = foo bar;", "x = baz qux;").expect("spans");
        assert_eq!(s.old, vec![4..11]);
        assert_eq!(s.new, vec![4..11]);
    }
}
