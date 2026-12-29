//! Konversi indeks teks editor: byte (rope/editor) ↔ char (CCursor egui),
//! dan batas baris. Dulu closure lokal di `render_advanced_editor`.

/// Indeks byte → indeks char untuk `CCursor` egui (dijepit ke panjang teks).
pub(super) fn to_char_index(s: &str, byte_idx: usize) -> usize {
    let b = byte_idx.min(s.len());
    s[..b].chars().count()
}

/// Indeks char → indeks byte untuk rope/editor (lewat ujung = panjang teks).
pub(super) fn to_byte_index(s: &str, char_idx: usize) -> usize {
    match s.char_indices().nth(char_idx) {
        Some((b, _)) => b,
        None => s.len(),
    }
}

/// `(awal baris, akhir baris, nomor baris 0-based)` untuk posisi byte `pos`.
pub(super) fn line_bounds(s: &str, pos: usize) -> (usize, usize, usize) {
    let bytes = s.as_bytes();
    let mut start = pos.min(bytes.len());
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }
    let mut end = pos.min(bytes.len());
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    let ln = bytes[..start].iter().filter(|b| **b == b'\n').count();
    (start, end, ln)
}

/// Operasi baris Alt+↑/↓ (pindah) dan Shift+Alt+↑/↓ (duplikat).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LineOp {
    MoveUp,
    MoveDown,
    DuplicateUp,
    DuplicateDown,
}

/// Satu penggantian teks plus seleksi baru (byte) setelahnya.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct LineEdit {
    pub range: std::ops::Range<usize>,
    pub replacement: String,
    pub selection: (usize, usize),
}

/// Hitung `op` atas baris-baris yang disentuh seleksi byte `sel_start..sel_end`.
/// Baris ditukar/diduplikat utuh tanpa memindahkan `\n`, jadi baris terakhir
/// tanpa newline tetap benar; kursor tetap di posisi relatifnya dalam teks
/// yang dipindah. `None` bila tidak ada baris tetangga.
pub(super) fn line_edit(
    text: &str,
    sel_start: usize,
    sel_end: usize,
    op: LineOp,
) -> Option<LineEdit> {
    let len = text.len();
    let (s0, e0) = (sel_start.min(len), sel_end.min(len));
    let (a, b) = (s0.min(e0), s0.max(e0));
    // Seleksi yang berakhir tepat di awal baris tidak ikut membawa baris itu.
    let b = if b > a && text.as_bytes()[b - 1] == b'\n' {
        b - 1
    } else {
        b
    };
    let (ls, _, _) = line_bounds(text, a);
    let (_, le, _) = line_bounds(text, b);
    let block = &text[ls..le];
    let edit = match op {
        LineOp::MoveDown => {
            if le >= len {
                return None;
            }
            let (_, next_end, _) = line_bounds(text, le + 1);
            let next = &text[le + 1..next_end];
            let shift = next.len() + 1;
            LineEdit {
                range: ls..next_end,
                replacement: format!("{next}\n{block}"),
                selection: (s0 + shift, e0 + shift),
            }
        }
        LineOp::MoveUp => {
            if ls == 0 {
                return None;
            }
            let (prev_start, _, _) = line_bounds(text, ls - 1);
            let prev = &text[prev_start..ls - 1];
            let shift = prev.len() + 1;
            LineEdit {
                range: prev_start..le,
                replacement: format!("{block}\n{prev}"),
                selection: (s0 - shift, e0 - shift),
            }
        }
        LineOp::DuplicateDown => {
            let shift = block.len() + 1;
            LineEdit {
                range: le..le,
                replacement: format!("\n{block}"),
                selection: (s0 + shift, e0 + shift),
            }
        }
        LineOp::DuplicateUp => LineEdit {
            range: ls..ls,
            replacement: format!("{block}\n"),
            selection: (s0, e0),
        },
    };
    Some(edit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_and_byte_indices_round_trip_on_multibyte_text() {
        let s = "aé€b";
        assert_eq!(to_char_index(s, 0), 0);
        assert_eq!(to_char_index(s, 3), 2); // setelah 'a' (1) + 'é' (2)
        assert_eq!(to_char_index(s, 99), 4);
        assert_eq!(to_byte_index(s, 2), 3);
        assert_eq!(to_byte_index(s, 3), 6);
        assert_eq!(to_byte_index(s, 9), s.len());
    }

    #[test]
    fn line_bounds_finds_the_line_around_a_position() {
        let s = "select 1;\nselect 2;\n\nend";
        assert_eq!(line_bounds(s, 0), (0, 9, 0));
        assert_eq!(line_bounds(s, 12), (10, 19, 1));
        assert_eq!(line_bounds(s, 20), (20, 20, 2));
        assert_eq!(line_bounds(s, 99), (21, 24, 3));
    }

    fn apply(text: &str, sel: (usize, usize), op: LineOp) -> (String, (usize, usize)) {
        let e = line_edit(text, sel.0, sel.1, op).expect("edit");
        let mut out = text.to_string();
        out.replace_range(e.range, &e.replacement);
        (out, e.selection)
    }

    #[test]
    fn move_down_onto_a_last_line_without_newline() {
        assert_eq!(
            apply("first\nsecond", (2, 2), LineOp::MoveDown),
            ("second\nfirst".into(), (9, 9))
        );
        assert_eq!(
            apply("a\nb\n", (0, 0), LineOp::MoveDown),
            ("b\na\n".into(), (2, 2))
        );
        assert_eq!(line_edit("only", 1, 1, LineOp::MoveDown), None);
    }

    #[test]
    fn move_up_the_last_line_without_newline() {
        assert_eq!(
            apply("a\nb", (2, 3), LineOp::MoveUp),
            ("b\na".into(), (0, 1))
        );
        assert_eq!(line_edit("a\nb", 0, 0, LineOp::MoveUp), None);
    }

    #[test]
    fn multi_line_selection_moves_as_a_block() {
        // Seleksi "b\nc" (berakhir di awal baris "d" tidak ikut membawa "d").
        let text = "a\nb\nc\nd";
        assert_eq!(
            apply(text, (2, 6), LineOp::MoveUp),
            ("b\nc\na\nd".into(), (0, 4))
        );
        assert_eq!(
            apply(text, (2, 6), LineOp::MoveDown),
            ("a\nd\nb\nc".into(), (4, 8))
        );
    }

    #[test]
    fn duplicate_keeps_newlines_and_moves_the_caret_to_the_copy() {
        assert_eq!(
            apply("one\ntwo", (5, 5), LineOp::DuplicateDown),
            ("one\ntwo\ntwo".into(), (9, 9))
        );
        assert_eq!(
            apply("one\ntwo", (1, 1), LineOp::DuplicateUp),
            ("one\none\ntwo".into(), (1, 1))
        );
    }

    #[test]
    fn multibyte_lines_move_by_bytes() {
        let text = "é\n€";
        let (out, sel) = apply(text, (0, 0), LineOp::MoveDown);
        assert_eq!(out, "€\né");
        assert_eq!(sel, (4, 4));
        assert!(out.is_char_boundary(sel.0));
    }
}
