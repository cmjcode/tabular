//! Bookmark baris di editor SQL (murni, tanpa egui). Bookmark adalah nomor
//! baris 0-based yang digeser oleh setiap edit teks; fungsi geser yang sama
//! dipakai untuk baris awal lipatan (`editor_folding::FoldState::folded`).

use std::collections::BTreeSet;
use std::ops::Range;

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    starts
}

fn line_of(starts: &[usize], byte: usize) -> usize {
    match starts.binary_search(&byte) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
}

/// Pasang/lepas bookmark di `line`. Mengembalikan true bila sekarang terpasang.
pub fn toggle(bookmarks: &mut BTreeSet<usize>, line: usize) -> bool {
    if bookmarks.remove(&line) {
        false
    } else {
        bookmarks.insert(line);
        true
    }
}

/// Geser bookmark menurut satu edit teks: byte range lama yang diganti dan teks penggantinya.
///
/// Baris yang seluruhnya (termasuk newline-nya) berada di dalam `replaced`
/// dihapus. Sisa baris terakhir yang tergabung ke baris pertama edit pindah ke
/// baris akhir teks sisipan. Baris setelah edit bergeser sebanyak
/// `baris_sisipan - baris_terhapus`.
pub fn shift_for_edit(
    bookmarks: &mut BTreeSet<usize>,
    old_text: &str,
    replaced: Range<usize>,
    inserted: &str,
) {
    if bookmarks.is_empty() {
        return;
    }
    let start = replaced.start.min(old_text.len());
    let end = replaced.end.clamp(start, old_text.len());
    let starts = line_starts(old_text);
    let first = line_of(&starts, start);
    let last = line_of(&starts, end);
    let removed = last - first;
    let added = inserted.matches('\n').count();
    let fully_deleted = |l: usize| {
        let ls = starts[l];
        let next = starts.get(l + 1).copied().unwrap_or(old_text.len());
        start <= ls && end >= next && (next > ls || start < ls) && end > start
    };
    let shifted: BTreeSet<usize> = bookmarks
        .iter()
        .filter_map(|&b| {
            if b < first {
                Some(b)
            } else if b > last {
                Some(b + added - removed)
            } else if fully_deleted(b) {
                None
            } else if b == first {
                Some(b)
            } else {
                // Sisa baris terakhir menempel di akhir teks sisipan.
                Some(first + added)
            }
        })
        .collect();
    *bookmarks = shifted;
}

/// Bookmark berikutnya setelah `line`; kembali ke yang pertama di akhir.
pub fn next_after(bookmarks: &BTreeSet<usize>, line: usize) -> Option<usize> {
    bookmarks
        .range(line + 1..)
        .next()
        .or_else(|| bookmarks.iter().next())
        .copied()
}

/// Bookmark sebelum `line`; kembali ke yang terakhir di awal.
pub fn prev_before(bookmarks: &BTreeSet<usize>, line: usize) -> Option<usize> {
    bookmarks
        .range(..line)
        .next_back()
        .or_else(|| bookmarks.iter().next_back())
        .copied()
}

/// Perubahan minimal antara dua teks (prefix dan suffix bersama), dipakai bila
/// yang diketahui hanya teks sebelum dan sesudah. Mengembalikan (range lama,
/// range baru), keduanya di batas karakter.
pub fn edit_between(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let max_suffix = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    (prefix..old.len() - suffix, prefix..new.len() - suffix)
}

/// Geser bookmark dan baris lipatan bila teks berubah dari `old` ke `new`.
pub fn shift_for_text_change(lines: &mut BTreeSet<usize>, old: &str, new: &str) {
    if lines.is_empty() || old == new {
        return;
    }
    let (o, n) = edit_between(old, new);
    shift_for_edit(lines, old, o, &new[n]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: usize) -> String {
        (0..lines).map(|i| format!("line{i}\n")).collect()
    }

    #[test]
    fn bookmarks_shift_with_edits() {
        let old = text(20);
        let mut marks: BTreeSet<usize> = [2, 10].into_iter().collect();
        let at = old.find("line5").unwrap_or(0);
        shift_for_edit(&mut marks, &old, at..at, "a\nb\nc\n");
        assert_eq!(marks.into_iter().collect::<Vec<_>>(), vec![2, 13]);
    }

    #[test]
    fn bookmark_on_deleted_line_is_removed() {
        let old = text(20);
        let mut marks: BTreeSet<usize> = [9, 10, 11].into_iter().collect();
        let a = old.find("line10").unwrap_or(0);
        let b = old.find("line11").unwrap_or(0);
        shift_for_edit(&mut marks, &old, a..b, "");
        assert_eq!(marks.into_iter().collect::<Vec<_>>(), vec![9, 10]);

        // Backspace di awal baris menggabungkan dua baris.
        let mut joined: BTreeSet<usize> = [11].into_iter().collect();
        let nl = old.find("line11").unwrap_or(1) - 1;
        shift_for_edit(&mut joined, &old, nl..nl + 1, "");
        assert_eq!(joined.into_iter().collect::<Vec<_>>(), vec![10]);
    }

    #[test]
    fn next_and_prev_wrap() {
        let marks: BTreeSet<usize> = [3, 8].into_iter().collect();
        assert_eq!(next_after(&marks, 3), Some(8));
        assert_eq!(next_after(&marks, 8), Some(3));
        assert_eq!(prev_before(&marks, 8), Some(3));
        assert_eq!(prev_before(&marks, 3), Some(8));
        assert_eq!(next_after(&BTreeSet::new(), 0), None);
    }

    #[test]
    fn edit_between_finds_minimal_change() {
        assert_eq!(edit_between("abcdef", "abXYef"), (2..4, 2..4));
        assert_eq!(edit_between("abc", "abc\nd"), (3..3, 3..5));
        assert_eq!(edit_between("aaa", "aa"), (2..3, 2..2));
        // Batas karakter multibyte.
        let (o, n) = edit_between("é", "è");
        assert_eq!((o, n), (0..2, 0..2));
    }

    #[test]
    fn text_change_shifts_lines() {
        let old = text(5);
        let new = format!("new\n{old}");
        let mut marks: BTreeSet<usize> = [1].into_iter().collect();
        shift_for_text_change(&mut marks, &old, &new);
        assert!(marks.contains(&2));
    }
}
