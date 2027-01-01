//! Format Markdown pada teks terpilih di editor komentar (port tombol `.md-btn`
//! dari ekstensi GitMerge Review). Fungsi murni tanpa egui.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdKind {
    Bold,
    Italic,
    Code,
    CodeBlock,
    List,
    Link,
}

/// Terapkan `kind` pada pilihan `sel` (offset **karakter**, seperti `CCursor`
/// egui). Pilihan kosong diisi teks contoh. Mengembalikan teks baru dan pilihan
/// baru, juga dalam karakter.
pub fn apply(text: &str, sel: Range<usize>, kind: MdKind) -> (String, Range<usize>) {
    let byte = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    let (from, to) = (sel.start.min(sel.end), sel.start.max(sel.end));
    let (b0, b1) = (byte(from), byte(to));
    let from = text[..b0].chars().count();
    let picked = &text[b0..b1];
    let or = |placeholder: &'static str| {
        if picked.is_empty() {
            placeholder
        } else {
            picked
        }
    };
    let wrap = |mark: &str, body: &str, end: &str| {
        let start = mark.chars().count();
        (
            format!("{mark}{body}{end}"),
            start..start + body.chars().count(),
        )
    };
    let (insert, inner) = match kind {
        MdKind::Bold => wrap("**", or("bold text"), "**"),
        MdKind::Italic => wrap("*", or("italic text"), "*"),
        MdKind::Code => wrap("`", or("code"), "`"),
        MdKind::CodeBlock => wrap("```\n", or("code"), "\n```"),
        MdKind::List => {
            let body = or("list item")
                .split('\n')
                .map(|l| format!("- {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            wrap("", &body, "")
        }
        MdKind::Link => wrap(&format!("[{}](", or("link text")), "url", ")"),
    };
    (
        format!("{}{insert}{}", &text[..b0], &text[b1..]),
        from + inner.start..from + inner.end,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Teks baru dan isi pilihan barunya.
    fn run(text: &str, sel: Range<usize>, kind: MdKind) -> (String, String) {
        let (t, s) = apply(text, sel, kind);
        let picked = t.chars().skip(s.start).take(s.len()).collect();
        (t, picked)
    }

    #[test]
    fn empty_selection_uses_placeholder() {
        for (kind, want, picked) in [
            (MdKind::Bold, "a **bold text**", "bold text"),
            (MdKind::Italic, "a *italic text*", "italic text"),
            (MdKind::Code, "a `code`", "code"),
            (MdKind::CodeBlock, "a ```\ncode\n```", "code"),
            (MdKind::List, "a - list item", "- list item"),
            (MdKind::Link, "a [link text](url)", "url"),
        ] {
            assert_eq!(run("a ", 2..2, kind), (want.into(), picked.into()));
        }
    }

    #[test]
    fn selection_is_wrapped() {
        for (kind, want, picked) in [
            (MdKind::Bold, "a **b** c", "b"),
            (MdKind::Italic, "a *b* c", "b"),
            (MdKind::Code, "a `b` c", "b"),
            (MdKind::CodeBlock, "a ```\nb\n``` c", "b"),
            (MdKind::List, "a - b c", "- b"),
            (MdKind::Link, "a [b](url) c", "url"),
        ] {
            assert_eq!(run("a b c", 2..3, kind), (want.into(), picked.into()));
        }
    }

    #[test]
    fn list_prefixes_every_line() {
        assert_eq!(run("x\ny", 0..3, MdKind::List).0, "- x\n- y");
    }

    #[test]
    fn offsets_are_chars_not_bytes() {
        assert_eq!(
            run("é日本 x", 1..3, MdKind::Bold),
            ("é**日本** x".into(), "日本".into())
        );
    }

    #[test]
    fn reversed_and_out_of_range_selection() {
        #[allow(clippy::reversed_empty_ranges)]
        let got = run("abc", 2..1, MdKind::Code);
        assert_eq!(got, ("a`b`c".into(), "b".into()));
        assert_eq!(run("ab", 9..9, MdKind::Code).0, "ab`code`");
    }
}
