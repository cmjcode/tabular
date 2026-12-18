//! Mengubah layar `vt100` menjadi baris berisi potongan teks bergaya
//! (`Run`) yang siap dilukis UI, plus pemilihan teks.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Warna dasar terminal: teks, latar, dan 16 warna ANSI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub fg: Rgb,
    pub bg: Rgb,
    pub ansi: [Rgb; 16],
}

impl Palette {
    pub fn dark() -> Self {
        Palette {
            fg: Rgb(212, 212, 212),
            bg: Rgb(24, 24, 27),
            ansi: [
                Rgb(0, 0, 0),
                Rgb(205, 49, 49),
                Rgb(13, 188, 121),
                Rgb(229, 229, 16),
                Rgb(36, 114, 200),
                Rgb(188, 63, 188),
                Rgb(17, 168, 205),
                Rgb(229, 229, 229),
                Rgb(102, 102, 102),
                Rgb(241, 76, 76),
                Rgb(35, 209, 139),
                Rgb(245, 245, 67),
                Rgb(59, 142, 234),
                Rgb(214, 112, 214),
                Rgb(41, 184, 219),
                Rgb(255, 255, 255),
            ],
        }
    }

    pub fn light() -> Self {
        Palette {
            fg: Rgb(36, 36, 36),
            bg: Rgb(255, 255, 255),
            ansi: [
                Rgb(0, 0, 0),
                Rgb(205, 49, 49),
                Rgb(0, 128, 0),
                Rgb(148, 108, 0),
                Rgb(4, 81, 165),
                Rgb(188, 5, 188),
                Rgb(5, 152, 188),
                Rgb(85, 85, 85),
                Rgb(102, 102, 102),
                Rgb(205, 49, 49),
                Rgb(20, 160, 20),
                Rgb(181, 137, 0),
                Rgb(4, 81, 165),
                Rgb(188, 5, 188),
                Rgb(5, 152, 188),
                Rgb(165, 165, 165),
            ],
        }
    }
}

/// Potongan teks satu baris dengan gaya yang sama. Run ASCII bisa memuat
/// banyak sel; karakter non-ASCII (CJK, garis kotak, emoji) selalu satu run
/// sendiri supaya UI bisa menaruhnya tepat di kolomnya walau lebar glyph
/// font berbeda dari lebar sel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// Kolom sel pertama.
    pub col: u16,
    /// Lebar dalam sel (karakter lebar = 2).
    pub width: u16,
    pub text: String,
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowView {
    pub runs: Vec<Run>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenView {
    pub rows: Vec<RowView>,
    /// (baris, kolom) kursor; `None` bila disembunyikan program.
    pub cursor: Option<(u16, u16)>,
    pub title: String,
}

/// Langkah kubus warna 6x6x6 xterm.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// Warna sel: 0-15 dari palet, 16-231 kubus 6x6x6, 232-255 abu-abu.
pub fn color_of(c: vt100::Color, palette: &Palette, is_fg: bool) -> Rgb {
    match c {
        vt100::Color::Default => {
            if is_fg {
                palette.fg
            } else {
                palette.bg
            }
        }
        vt100::Color::Idx(i) => match i {
            0..=15 => palette.ansi[usize::from(i)],
            16..=231 => {
                let n = i - 16;
                Rgb(
                    CUBE[usize::from(n / 36)],
                    CUBE[usize::from((n / 6) % 6)],
                    CUBE[usize::from(n % 6)],
                )
            }
            _ => {
                let v = 8 + 10 * (i - 232);
                Rgb(v, v, v)
            }
        },
        vt100::Color::Rgb(r, g, b) => Rgb(r, g, b),
    }
}

/// Gaya satu sel setelah inverse dan bold-terang diterapkan.
fn cell_style(cell: &vt100::Cell, palette: &Palette) -> (Rgb, Option<Rgb>, bool, bool, bool) {
    let mut fg_color = cell.fgcolor();
    // Bold + warna dasar 0-7 tampil dengan varian terang 8-15.
    if cell.bold() {
        if let vt100::Color::Idx(i @ 0..=7) = fg_color {
            fg_color = vt100::Color::Idx(i + 8);
        }
    }
    let fg = color_of(fg_color, palette, true);
    let bg = match cell.bgcolor() {
        vt100::Color::Default => None,
        other => Some(color_of(other, palette, false)),
    };
    let (fg, bg) = if cell.inverse() {
        (bg.unwrap_or(palette.bg), Some(fg))
    } else {
        (fg, bg)
    };
    (fg, bg, cell.bold(), cell.italic(), cell.underline())
}

pub fn view(screen: &vt100::Screen, palette: &Palette) -> ScreenView {
    let (rows, cols) = screen.size();
    let mut out = ScreenView {
        rows: Vec::with_capacity(usize::from(rows)),
        cursor: (!screen.hide_cursor()).then(|| screen.cursor_position()),
        title: String::new(),
    };
    for r in 0..rows {
        // Sel kosong berlatar bawaan di ujung kanan tidak perlu dilukis.
        let mut last = 0;
        for c in 0..cols {
            if let Some(cell) = screen.cell(r, c) {
                if cell.has_contents() || cell.inverse() || cell.bgcolor() != vt100::Color::Default
                {
                    last = c + 1;
                }
            }
        }
        let mut row = RowView::default();
        for c in 0..last {
            let Some(cell) = screen.cell(r, c) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let (fg, bg, bold, italic, underline) = cell_style(cell, palette);
            let text = if cell.has_contents() {
                cell.contents()
            } else {
                " "
            };
            let width: u16 = if cell.is_wide() { 2 } else { 1 };
            let ascii = text.is_ascii() && width == 1;
            match row.runs.last_mut() {
                Some(run)
                    if ascii
                        && run.text.is_ascii()
                        && run.col + run.width == c
                        && run.fg == fg
                        && run.bg == bg
                        && run.bold == bold
                        && run.italic == italic
                        && run.underline == underline =>
                {
                    run.text.push_str(text);
                    run.width += 1;
                }
                _ => row.runs.push(Run {
                    col: c,
                    width,
                    text: text.to_string(),
                    fg,
                    bg,
                    bold,
                    italic,
                    underline,
                }),
            }
        }
        out.rows.push(row);
    }
    out
}

/// Pilihan teks di layar: (baris, kolom), inklusif, `start` <= `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub start: (u16, u16),
    pub end: (u16, u16),
}

impl Selection {
    /// Dari titik awal dan akhir seret mouse, ke arah mana pun.
    pub fn new(a: (u16, u16), b: (u16, u16)) -> Self {
        if a <= b {
            Selection { start: a, end: b }
        } else {
            Selection { start: b, end: a }
        }
    }

    pub fn contains(&self, row: u16, col: u16) -> bool {
        (row, col) >= self.start && (row, col) <= self.end
    }
}

/// Teks pilihan: spasi kanan tiap baris dipangkas, baris digabung `\n`,
/// kecuali baris yang terbungkus (wrap) ke baris berikutnya.
pub fn selected_text(screen: &vt100::Screen, sel: &Selection) -> String {
    let (rows, cols) = screen.size();
    let mut out = String::new();
    let last_row = sel.end.0.min(rows.saturating_sub(1));
    for r in sel.start.0..=last_row {
        let from = if r == sel.start.0 { sel.start.1 } else { 0 };
        let to = if r == sel.end.0 {
            sel.end.1.min(cols.saturating_sub(1))
        } else {
            cols.saturating_sub(1)
        };
        let mut line = String::new();
        for c in from..=to {
            if let Some(cell) = screen.cell(r, c) {
                if cell.is_wide_continuation() {
                    continue;
                }
                if cell.has_contents() {
                    line.push_str(cell.contents());
                } else {
                    line.push(' ');
                }
            }
        }
        let wrapped = screen.row_wrapped(r) && r != last_row;
        if wrapped {
            out.push_str(&line);
        } else {
            out.push_str(line.trim_end());
            if r != last_row {
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::SCROLLBACK_LINES;

    fn parser(rows: u16, cols: u16, bytes: &str) -> vt100::Parser {
        let mut p = vt100::Parser::new(rows, cols, SCROLLBACK_LINES);
        p.process(bytes.as_bytes());
        p
    }

    #[test]
    fn run_columns_follow_cells_for_wide_and_box_drawing() {
        let pal = Palette::dark();
        let mut p = vt100::Parser::new(2, 20, 0);
        p.process("ab─c中d│".as_bytes());
        let runs = &view(p.screen(), &pal).rows[0].runs;
        let cols: Vec<(u16, u16, &str)> = runs
            .iter()
            .map(|r| (r.col, r.width, r.text.as_str()))
            .collect();
        assert_eq!(
            cols,
            vec![
                (0, 2, "ab"),
                (2, 1, "─"),
                (3, 1, "c"),
                (4, 2, "中"),
                (6, 1, "d"),
                (7, 1, "│"),
            ]
        );
    }

    #[test]
    fn merges_runs_and_colours() {
        let pal = Palette::dark();
        let p = parser(5, 20, "ab\x1b[31mcd\x1b[0m");
        let v = view(p.screen(), &pal);
        assert_eq!(v.rows.len(), 5);
        let runs = &v.rows[0].runs;
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert_eq!(runs[0].text, "ab");
        assert_eq!(runs[0].fg, pal.fg);
        assert_eq!(runs[0].bg, None);
        assert_eq!(runs[1].text, "cd");
        assert_eq!(runs[1].fg, pal.ansi[1]);
        assert!(v.rows[1].runs.is_empty());
        assert_eq!(v.cursor, Some((0, 4)));
    }

    #[test]
    fn xterm_256_and_truecolor() {
        let pal = Palette::dark();
        assert_eq!(color_of(vt100::Color::Idx(196), &pal, true), Rgb(255, 0, 0));
        assert_eq!(color_of(vt100::Color::Idx(232), &pal, true), Rgb(8, 8, 8));
        assert_eq!(
            color_of(vt100::Color::Idx(255), &pal, true),
            Rgb(238, 238, 238)
        );
        assert_eq!(color_of(vt100::Color::Idx(16), &pal, true), Rgb(0, 0, 0));
        assert_eq!(color_of(vt100::Color::Idx(3), &pal, true), pal.ansi[3]);
        assert_eq!(
            color_of(vt100::Color::Rgb(1, 2, 3), &pal, true),
            Rgb(1, 2, 3)
        );
        assert_eq!(color_of(vt100::Color::Default, &pal, false), pal.bg);
        // Bold + warna dasar menjadi varian terang.
        let p = parser(2, 10, "\x1b[1;32mok");
        assert_eq!(view(p.screen(), &pal).rows[0].runs[0].fg, pal.ansi[10]);
    }

    #[test]
    fn inverse_swaps() {
        let pal = Palette::light();
        let p = parser(2, 10, "\x1b[7mx");
        let run = &view(p.screen(), &pal).rows[0].runs[0];
        assert_eq!(run.text, "x");
        assert_eq!(run.fg, pal.bg);
        assert_eq!(run.bg, Some(pal.fg));
    }

    #[test]
    fn scrollback_is_bounded() {
        let mut p = vt100::Parser::new(5, 20, SCROLLBACK_LINES);
        for i in 0..20_000 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        p.screen_mut().set_scrollback(usize::MAX);
        let n = p.screen().scrollback();
        assert!(n > 0 && n <= SCROLLBACK_LINES, "{n}");
    }

    #[test]
    fn selected_text_trims_and_joins_wrapped_rows() {
        let p = parser(4, 10, "0123456789abc\r\nxy");
        let sel = Selection::new((0, 0), (2, 9));
        assert_eq!(selected_text(p.screen(), &sel), "0123456789abc\nxy");
        // Sebagian baris.
        let part = Selection::new((0, 2), (0, 4));
        assert_eq!(selected_text(p.screen(), &part), "234");
    }

    #[test]
    fn selection_normalizes_reverse_drag() {
        let s = Selection::new((3, 1), (1, 7));
        assert_eq!(s.start, (1, 7));
        assert_eq!(s.end, (3, 1));
        assert!(s.contains(2, 0));
        assert!(!s.contains(1, 6));
        assert!(s.contains(3, 1));
        assert!(!s.contains(3, 2));
    }
}
