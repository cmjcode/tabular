//! Konflik merge di working tree: parse penanda `<<<<<<<`/`|||||||`/
//! `=======`/`>>>>>>>` menjadi teks biasa dan blok konflik, render hasil
//! dari pilihan per blok, lalu simpan dan tandai selesai lewat `git add`.

/// Satu blok konflik. Teks tiap sisi menyimpan akhir barisnya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictBlock {
    pub ours: String,
    /// Bagian `|||||||` (gaya diff3/zdiff3).
    pub base: Option<String>,
    pub theirs: String,
    pub ours_label: String,
    pub theirs_label: String,
    /// Baris `<<<<<<<` (mulai dari 1).
    pub start_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Conflict(ConflictBlock),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictDoc {
    pub segments: Vec<Segment>,
}

/// Pilihan pengguna untuk satu blok.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Unresolved,
    Ours,
    Theirs,
    OursThenTheirs,
    TheirsThenOurs,
    Base,
    Custom(String),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConflictParseError {
    #[error("Conflict at line {0} has no end marker")]
    Unterminated(usize),
    #[error("Unexpected conflict marker at line {0}")]
    Unexpected(usize),
}

/// Penanda konflik di awal baris: 7 karakter sama diikuti spasi, `\r`,
/// `\n` atau akhir teks. Mengembalikan karakter penanda dan labelnya.
fn marker(line: &str) -> Option<(u8, String)> {
    let b = line.as_bytes();
    let c = *b.first()?;
    if !matches!(c, b'<' | b'|' | b'=' | b'>') || b.len() < 7 || !b[..7].iter().all(|x| *x == c) {
        return None;
    }
    match b.get(7) {
        None | Some(b' ' | b'\r' | b'\n') => Some((c, line[7..].trim().to_string())),
        _ => None,
    }
}

/// Bagian blok yang sedang dibaca.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Ours,
    Base,
    Theirs,
}

impl ConflictDoc {
    pub fn parse(text: &str) -> Result<ConflictDoc, ConflictParseError> {
        let mut segments = Vec::new();
        let mut plain = String::new();
        let mut open: Option<(ConflictBlock, Part)> = None;
        for (idx, line) in text.split_inclusive('\n').enumerate() {
            let n = idx + 1;
            let mark = marker(line);
            let Some((block, part)) = open.as_mut() else {
                match mark {
                    Some((b'<', label)) => {
                        if !plain.is_empty() {
                            segments.push(Segment::Text(std::mem::take(&mut plain)));
                        }
                        open = Some((
                            ConflictBlock {
                                ours: String::new(),
                                base: None,
                                theirs: String::new(),
                                ours_label: label,
                                theirs_label: String::new(),
                                start_line: n,
                            },
                            Part::Ours,
                        ));
                    }
                    Some((b'>', _)) => return Err(ConflictParseError::Unexpected(n)),
                    // `=======`/`|||||||` di luar blok hanyalah teks biasa.
                    _ => plain.push_str(line),
                }
                continue;
            };
            match (mark, *part) {
                (Some((b'<', _)), _) => return Err(ConflictParseError::Unexpected(n)),
                (Some((b'|', _)), Part::Ours) => {
                    block.base = Some(String::new());
                    *part = Part::Base;
                }
                (Some((b'=', _)), Part::Ours | Part::Base) => *part = Part::Theirs,
                (Some((b'>', _)), Part::Ours | Part::Base) => {
                    return Err(ConflictParseError::Unexpected(n));
                }
                (Some((b'>', label)), Part::Theirs) => {
                    block.theirs_label = label;
                    if let Some((b, _)) = open.take() {
                        segments.push(Segment::Conflict(b));
                    }
                }
                (_, Part::Ours) => block.ours.push_str(line),
                (_, Part::Base) => {
                    if let Some(b) = block.base.as_mut() {
                        b.push_str(line);
                    }
                }
                (_, Part::Theirs) => block.theirs.push_str(line),
            }
        }
        if let Some((b, _)) = open {
            return Err(ConflictParseError::Unterminated(b.start_line));
        }
        if !plain.is_empty() {
            segments.push(Segment::Text(plain));
        }
        Ok(ConflictDoc { segments })
    }

    pub fn block_count(&self) -> usize {
        self.blocks().count()
    }

    /// Blok konflik berurutan.
    pub fn blocks(&self) -> impl Iterator<Item = &ConflictBlock> {
        self.segments.iter().filter_map(|s| match s {
            Segment::Conflict(b) => Some(b),
            Segment::Text(_) => None,
        })
    }

    /// `None` selama masih ada blok `Unresolved`. `choices.len()` harus sama
    /// dengan `block_count()`.
    pub fn render(&self, choices: &[Resolution]) -> Option<String> {
        if choices.len() != self.block_count() {
            return None;
        }
        let mut out = String::new();
        let mut i = 0;
        for seg in &self.segments {
            match seg {
                Segment::Text(t) => out.push_str(t),
                Segment::Conflict(b) => {
                    out.push_str(&resolve_block(b, &choices[i])?);
                    i += 1;
                }
            }
        }
        Some(out)
    }
}

/// Teks hasil satu blok; `None` untuk `Unresolved`.
pub fn resolve_block(b: &ConflictBlock, choice: &Resolution) -> Option<String> {
    Some(match choice {
        Resolution::Unresolved => return None,
        Resolution::Ours => b.ours.clone(),
        Resolution::Theirs => b.theirs.clone(),
        Resolution::OursThenTheirs => format!("{}{}", b.ours, b.theirs),
        Resolution::TheirsThenOurs => format!("{}{}", b.theirs, b.ours),
        Resolution::Base => b.base.clone().unwrap_or_default(),
        Resolution::Custom(s) => s.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MERGE: &str = "a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> feat\nb\n";

    #[test]
    fn parses_merge_style_block() {
        let doc = ConflictDoc::parse(MERGE).expect("parse");
        assert_eq!(doc.segments.len(), 3);
        let Segment::Conflict(b) = &doc.segments[1] else {
            panic!("bukan blok: {:?}", doc.segments[1]);
        };
        assert_eq!(b.ours, "x\n");
        assert_eq!(b.theirs, "y\n");
        assert_eq!(b.ours_label, "HEAD");
        assert_eq!(b.theirs_label, "feat");
        assert_eq!(b.start_line, 2);
        assert_eq!(b.base, None);
    }

    #[test]
    fn parses_diff3_base() {
        let doc = ConflictDoc::parse(
            "a\n<<<<<<< HEAD\nx\n||||||| base\nw\n=======\ny\n>>>>>>> feat\nb\n",
        )
        .expect("parse");
        let b = doc.blocks().next().expect("blok");
        assert_eq!(b.base.as_deref(), Some("w\n"));
        assert_eq!(b.ours, "x\n");
        assert_eq!(b.theirs, "y\n");
    }

    #[test]
    fn render_choices() {
        let doc = ConflictDoc::parse(MERGE).expect("parse");
        let r = |c: Resolution| doc.render(&[c]);
        assert_eq!(r(Resolution::Ours).as_deref(), Some("a\nx\nb\n"));
        assert_eq!(
            r(Resolution::OursThenTheirs).as_deref(),
            Some("a\nx\ny\nb\n")
        );
        assert_eq!(
            r(Resolution::TheirsThenOurs).as_deref(),
            Some("a\ny\nx\nb\n")
        );
        assert_eq!(
            r(Resolution::Custom("z\n".into())).as_deref(),
            Some("a\nz\nb\n")
        );
        assert_eq!(r(Resolution::Base).as_deref(), Some("a\nb\n"));
        assert_eq!(r(Resolution::Unresolved), None);
        assert_eq!(doc.render(&[]), None);
    }

    #[test]
    fn render_keeps_crlf_and_eof() {
        let doc = ConflictDoc::parse("a\r\n<<<<<<< HEAD\r\nx\r\n=======\r\ny\r\n>>>>>>> t\r\nb")
            .expect("parse");
        assert_eq!(
            doc.render(&[Resolution::Theirs]).as_deref(),
            Some("a\r\ny\r\nb")
        );
        assert_eq!(
            doc.blocks().next().map(|b| b.theirs_label.as_str()),
            Some("t")
        );
    }

    #[test]
    fn separator_outside_block_is_text() {
        let doc = ConflictDoc::parse("| a |\n=======\n").expect("parse");
        assert_eq!(doc.segments, vec![Segment::Text("| a |\n=======\n".into())]);
        // Delapan karakter atau tanpa spasi bukan penanda.
        let doc = ConflictDoc::parse("<<<<<<<< x\n<<<<<<<x\n").expect("parse");
        assert_eq!(doc.block_count(), 0);
    }

    #[test]
    fn unterminated_block_errors() {
        assert_eq!(
            ConflictDoc::parse("<<<<<<< HEAD\nx\n"),
            Err(ConflictParseError::Unterminated(1))
        );
        assert_eq!(
            ConflictDoc::parse("a\n>>>>>>> x\n"),
            Err(ConflictParseError::Unexpected(2))
        );
    }

    #[test]
    fn two_blocks_counted() {
        let doc = ConflictDoc::parse(&format!("{MERGE}{MERGE}")).expect("parse");
        assert_eq!(doc.block_count(), 2);
        assert_eq!(
            doc.render(&[Resolution::Ours, Resolution::Theirs])
                .as_deref(),
            Some("a\nx\nb\na\ny\nb\n")
        );
    }
}
