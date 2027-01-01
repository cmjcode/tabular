//! Pencarian teks di file MR (nama dan isi diff), tanpa membedakan huruf besar
//! kecil.

use std::ops::Range;

use super::types::ChangedFile;

/// Rentang byte tiap kemunculan `needle_lower` di `hay`. `needle_lower` harus
/// sudah huruf kecil; kosong = tanpa hasil. Dibandingkan per karakter di teks
/// asli, karena `to_lowercase` bisa mengubah panjang byte (mis. `İ`).
pub fn find_ci(hay: &str, needle_lower: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if needle_lower.is_empty() {
        return out;
    }
    if hay.is_ascii() && needle_lower.is_ascii() {
        let (h, n) = (hay.as_bytes(), needle_lower.as_bytes());
        let mut i = 0;
        while i + n.len() <= h.len() {
            if h[i..i + n.len()].eq_ignore_ascii_case(n) {
                out.push(i..i + n.len());
                i += n.len();
            } else {
                i += 1;
            }
        }
        return out;
    }
    let mut from = 0;
    while let Some(c) = hay[from..].chars().next() {
        match match_at(&hay[from..], needle_lower) {
            Some(len) => {
                out.push(from..from + len);
                from += len;
            }
            None => from += c.len_utf8(),
        }
    }
    out
}

/// Panjang byte awalan `hay` yang cocok dengan `needle_lower`.
fn match_at(hay: &str, needle_lower: &str) -> Option<usize> {
    let mut want = needle_lower.chars();
    for (i, c) in hay.char_indices() {
        for l in c.to_lowercase() {
            match want.next() {
                Some(w) if w == l => {}
                // Kecocokan berakhir di tengah ekspansi satu karakter.
                None => return Some(i + c.len_utf8()),
                Some(_) => return None,
            }
        }
        if want.as_str().is_empty() {
            return Some(i + c.len_utf8());
        }
    }
    None
}

/// `hay` memuat `needle_lower` (berhenti di temuan pertama).
fn contains_ci(hay: &str, needle_lower: &str) -> bool {
    if hay.is_ascii() && needle_lower.is_ascii() {
        let n = needle_lower.as_bytes();
        return n.is_empty()
            || hay
                .as_bytes()
                .windows(n.len())
                .any(|w| w.eq_ignore_ascii_case(n));
    }
    needle_lower.is_empty()
        || hay
            .char_indices()
            .any(|(i, _)| match_at(&hay[i..], needle_lower).is_some())
}

/// Nama (baru atau lama) atau isi patch file memuat kueri.
pub fn file_matches(file: &ChangedFile, needle_lower: &str) -> bool {
    contains_ci(&file.filename, needle_lower)
        || file
            .old_filename
            .as_deref()
            .is_some_and(|f| contains_ci(f, needle_lower))
        || file
            .patch
            .as_deref()
            .is_some_and(|p| contains_ci(p, needle_lower))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::review::types::FileStatus;

    fn hits<'a>(hay: &'a str, needle: &str) -> Vec<&'a str> {
        find_ci(hay, needle).into_iter().map(|r| &hay[r]).collect()
    }

    #[test]
    fn find_ci_ascii() {
        assert_eq!(hits("Foo foO xfoo", "foo"), vec!["Foo", "foO", "foo"]);
        assert_eq!(find_ci("aaaa", "aa"), vec![0..2, 2..4]);
        assert!(find_ci("abc", "").is_empty());
        assert!(find_ci("ab", "abc").is_empty());
    }

    #[test]
    fn find_ci_multibyte_boundaries() {
        assert_eq!(hits("é Éa 日本", "é"), vec!["é", "É"]);
        assert_eq!(hits("日本語 日本", "日本"), vec!["日本", "日本"]);
    }

    #[test]
    fn find_ci_length_changing_lowercase() {
        // `İ` (2 byte) menjadi `i` + titik (3 byte): offset harus dari teks asli.
        assert_eq!(hits("İİ foo", "foo"), vec!["foo"]);
        assert_eq!(hits("xİy", "i"), vec!["İ"]);
    }

    #[test]
    fn file_matches_name_or_patch() {
        let f = ChangedFile {
            filename: "src/Login.rs".into(),
            old_filename: Some("src/old_auth.rs".into()),
            status: FileStatus::Renamed,
            additions: 1,
            deletions: 0,
            patch: Some("+let Token = 1;".into()),
        };
        for q in ["login", "old_auth", "token", ""] {
            assert!(file_matches(&f, q), "{q}");
        }
        assert!(!file_matches(&f, "missing"));
    }
}
