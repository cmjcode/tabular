//! Penulis PDF bersama tanpa crate PDF: PDF 1.4, tiga font standar
//! (Helvetica, Helvetica-Bold, Courier) dengan WinAnsiEncoding, content
//! stream terkompresi Flate dan tabel xref. Dipakai laporan Security Audit,
//! dokumentasi API dan ekspor diagram (gambar raster sebagai image XObject,
//! halaman seukuran diagram).
//!
//! Tata letak dua tahap: semua halaman disusun dulu sebagai daftar operasi
//! gambar (supaya "Page n of total" tahu totalnya), lalu ditulis.

use std::fmt::Write as _;
use std::io::Write as _;

/// Teks untuk daftar atau tabel kosong.
pub(crate) const NONE: &str = "None.";

/// Metadata dokumen untuk kamus Info.
#[derive(Debug, Clone, Default)]
pub struct DocMeta {
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Font {
    Regular,
    Bold,
    Mono,
}

impl Font {
    pub(crate) fn resource(self) -> &'static str {
        match self {
            Font::Regular => "F1",
            Font::Bold => "F2",
            Font::Mono => "F3",
        }
    }
}

/// A4 dalam point.
pub const PAGE: (f32, f32) = (595.0, 842.0);
pub const MARGIN: f32 = 56.0;

pub(crate) const CONTENT_W: f32 = PAGE.0 - 2.0 * MARGIN;
/// Batas atas isi (di bawah header) dan batas bawah (di atas footer).
pub(crate) const TOP: f32 = PAGE.1 - MARGIN - 6.0;
pub(crate) const BOTTOM: f32 = MARGIN + 6.0;

pub(crate) type Rgb = (f32, f32, f32);
pub(crate) const INK: Rgb = (0.13, 0.13, 0.13);
pub(crate) const WHITE: Rgb = (1.0, 1.0, 1.0);
pub(crate) const GREY: Rgb = (0.45, 0.47, 0.50);
pub(crate) const RULE: Rgb = (0.80, 0.82, 0.85);
pub(crate) const HEAD_FILL: Rgb = (0.90, 0.91, 0.93);
pub(crate) const MONO_FILL: Rgb = (0.95, 0.95, 0.96);
/// Lebar AFM Helvetica untuk karakter 32..=126.
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, // 32-47
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, // 48-63
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, // 64-79
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, // 80-95
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, // 96-111
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584, // 112-126
];

/// Lebar AFM Helvetica-Bold untuk karakter 32..=126.
const HELVETICA_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, // 32-47
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, // 48-63
    975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, // 64-79
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556, // 80-95
    333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, // 96-111
    611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584, // 112-126
];

fn char_width(c: char, font: Font) -> u16 {
    match font {
        Font::Mono => 600,
        Font::Regular | Font::Bold => {
            let table = if font == Font::Bold {
                &HELVETICA_BOLD
            } else {
                &HELVETICA
            };
            match c as u32 {
                n @ 32..=126 => table[(n - 32) as usize],
                _ => 556,
            }
        }
    }
}

/// Lebar teks dalam point menurut metrik AFM font standar.
pub fn text_width(text: &str, font: Font, size: f32) -> f32 {
    text.chars()
        .filter(|c| !c.is_control())
        .map(|c| char_width(c, font) as f32)
        .sum::<f32>()
        * size
        / 1000.0
}

/// Pecah teks agar muat di `max_width`; kata yang lebih panjang dari satu
/// baris dipotong per karakter. Pemisah baris di teks menjadi baris baru.
pub fn wrap(text: &str, font: Font, size: f32, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut current = String::new();
        for word in para.split([' ', '\t', '\r']).filter(|w| !w.is_empty()) {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if text_width(&candidate, font, size) <= max_width {
                current = candidate;
                continue;
            }
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            if text_width(word, font, size) <= max_width {
                current = word.to_string();
                continue;
            }
            // Token lebih panjang dari satu baris: potong per karakter.
            for c in word.chars() {
                let mut next = current.clone();
                next.push(c);
                if !current.is_empty() && text_width(&next, font, size) > max_width {
                    lines.push(std::mem::take(&mut current));
                    current.push(c);
                } else {
                    current = next;
                }
            }
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Teks ke WinAnsi: karakter di luar Latin-1 menjadi '?', kontrol dibuang.
/// Tanda baca tipografis umum dipetakan ke slot WinAnsi 0x80..0x9F.
pub fn to_win_ansi(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        let n = c as u32;
        let b = match c {
            '\u{20AC}' => 0x80,
            '\u{2026}' => 0x85,
            '\u{2018}' => 0x91,
            '\u{2019}' => 0x92,
            '\u{201C}' => 0x93,
            '\u{201D}' => 0x94,
            '\u{2022}' => 0x95,
            '\u{2013}' => 0x96,
            '\u{2014}' => 0x97,
            '\u{2122}' => 0x99,
            _ if c.is_control() => continue,
            _ if (32..=126).contains(&n) || (160..=255).contains(&n) => n as u8,
            _ => b'?',
        };
        out.push(b);
    }
    out
}

/// String literal PDF: `(`, `)`, `\` di-escape, byte non-ASCII sebagai oktal.
pub(crate) fn pdf_string(text: &str) -> String {
    let mut out = String::from("(");
    for b in to_win_ansi(text) {
        match b {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(b as char);
            }
            32..=126 => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:03o}");
            }
        }
    }
    out.push(')');
    out
}

// ─── Operasi gambar ─────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) enum Op {
    Text {
        x: f32,
        y: f32,
        font: Font,
        size: f32,
        color: Rgb,
        text: String,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Rgb,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: Rgb,
    },
    /// Gambar `images[index]` (lihat `write_document_with_images`) di kotak
    /// (x, y, w, h) dalam point, titik asal kiri bawah.
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        index: usize,
    },
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Page {
    pub ops: Vec<Op>,
    /// Sampul: tanpa header, footer dan nomor.
    pub cover: bool,
    /// Ukuran halaman dalam point; `None` = A4 (`PAGE`).
    pub size: Option<(f32, f32)>,
}

/// Gambar raster 8-bit DeviceRGB (`rgb.len() == width * height * 3`).
#[derive(Debug, Clone)]
pub(crate) struct PdfImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Potong satu baris agar muat; sisa diganti "...".
pub(crate) fn fit(text: &str, font: Font, size: f32, max: f32) -> String {
    if text_width(text, font, size) <= max {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        let mut next = out.clone();
        next.push(c);
        next.push_str("...");
        if text_width(&next, font, size) > max {
            break;
        }
        out.push(c);
    }
    out.push_str("...");
    out
}

pub(crate) struct Layout {
    pub(crate) pages: Vec<Page>,
    pub(crate) y: f32,
}

impl Layout {
    pub(crate) fn new() -> Self {
        Self {
            pages: Vec::new(),
            y: TOP,
        }
    }

    pub(crate) fn ops(&mut self) -> &mut Vec<Op> {
        if self.pages.is_empty() {
            self.pages.push(Page::default());
        }
        &mut self.pages.last_mut().expect("page exists").ops
    }

    pub(crate) fn new_page(&mut self) {
        self.pages.push(Page::default());
        self.y = TOP;
    }

    pub(crate) fn remaining(&self) -> f32 {
        self.y - BOTTOM
    }

    /// Pastikan ada ruang `h`; bila tidak, pindah halaman. true bila pindah.
    pub(crate) fn ensure(&mut self, h: f32) -> bool {
        if self.pages.is_empty() || self.y - h < BOTTOM {
            self.new_page();
            return true;
        }
        false
    }

    pub(crate) fn text(&mut self, x: f32, y: f32, font: Font, size: f32, color: Rgb, text: &str) {
        self.ops().push(Op::Text {
            x,
            y,
            font,
            size,
            color,
            text: text.to_string(),
        });
    }

    pub(crate) fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: Rgb) {
        self.ops().push(Op::Rect { x, y, w, h, fill });
    }

    pub(crate) fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgb) {
        self.ops().push(Op::Line {
            x1,
            y1,
            x2,
            y2,
            width,
            color,
        });
    }

    /// Paragraf terbungkus dengan indentasi `indent`.
    pub(crate) fn paragraph(
        &mut self,
        text: &str,
        font: Font,
        size: f32,
        leading: f32,
        indent: f32,
    ) {
        for l in wrap(text, font, size, CONTENT_W - indent) {
            self.ensure(leading);
            let y = self.y - size;
            self.text(MARGIN + indent, y, font, size, INK, &l);
            self.y -= leading;
        }
    }

    pub(crate) fn body(&mut self, text: &str) {
        self.paragraph(text, Font::Regular, 10.0, 14.0, 0.0);
    }

    pub(crate) fn gap(&mut self, h: f32) {
        self.y -= h;
    }

    pub(crate) fn bullets(&mut self, items: &[String]) {
        if items.is_empty() {
            self.body(NONE);
            return;
        }
        for item in items {
            let lines = wrap(item, Font::Regular, 10.0, CONTENT_W - 14.0);
            for (i, l) in lines.iter().enumerate() {
                self.ensure(14.0);
                let y = self.y - 10.0;
                if i == 0 {
                    self.text(MARGIN + 3.0, y, Font::Regular, 10.0, INK, "\u{2022}");
                }
                self.text(MARGIN + 14.0, y, Font::Regular, 10.0, INK, l);
                self.y -= 14.0;
            }
        }
    }

    pub(crate) fn subheading(&mut self, text: &str) {
        self.ensure(34.0);
        self.gap(6.0);
        let y = self.y - 11.0;
        self.text(MARGIN, y, Font::Bold, 11.0, INK, text);
        self.y -= 18.0;
    }

    pub(crate) fn heading(&mut self, text: &str, new_page: bool) {
        if new_page {
            self.new_page();
        } else {
            self.ensure(70.0);
            self.gap(10.0);
        }
        let y = self.y - 15.0;
        self.text(
            MARGIN,
            y,
            Font::Bold,
            15.0,
            INK,
            &fit(text, Font::Bold, 15.0, CONTENT_W),
        );
        let rule = self.y - 21.0;
        self.line(MARGIN, rule, MARGIN + CONTENT_W, rule, 0.8, INK);
        self.y -= 32.0;
    }

    /// Tabel dengan baris header yang diulang setelah pindah halaman.
    pub(crate) fn table(&mut self, widths: &[f32], head: &[&str], rows: &[Vec<String>]) {
        const PAD: f32 = 4.0;
        const SIZE: f32 = 9.0;
        const LEAD: f32 = 11.0;
        const MAX_LINES: usize = 30;
        if rows.is_empty() {
            self.body(NONE);
            return;
        }
        let head_lines: Vec<Vec<String>> = head
            .iter()
            .zip(widths)
            .map(|(h, w)| wrap(h, Font::Bold, SIZE, w - 2.0 * PAD))
            .collect();
        let head_h = head_lines.iter().map(Vec::len).max().unwrap_or(1) as f32 * LEAD + 2.0 * PAD;
        let draw_head = |l: &mut Layout| {
            let top = l.y;
            l.rect(MARGIN, top - head_h, CONTENT_W, head_h, HEAD_FILL);
            let mut x = MARGIN;
            for (lines, w) in head_lines.iter().zip(widths) {
                for (i, t) in lines.iter().enumerate() {
                    l.text(
                        x + PAD,
                        top - PAD - SIZE - i as f32 * LEAD + 1.0,
                        Font::Bold,
                        SIZE,
                        INK,
                        t,
                    );
                }
                x += w;
            }
            l.y -= head_h;
        };
        self.ensure(head_h + LEAD + 2.0 * PAD);
        draw_head(self);
        for row in rows {
            let cells: Vec<Vec<String>> = row
                .iter()
                .zip(widths)
                .map(|(c, w)| {
                    let mut lines = wrap(c, Font::Regular, SIZE, w - 2.0 * PAD);
                    if lines.len() > MAX_LINES {
                        lines.truncate(MAX_LINES);
                        let last = lines.pop().unwrap_or_default();
                        lines.push(fit(
                            &format!("{last} ..."),
                            Font::Regular,
                            SIZE,
                            w - 2.0 * PAD,
                        ));
                    }
                    lines
                })
                .collect();
            let h = cells.iter().map(Vec::len).max().unwrap_or(1) as f32 * LEAD + 2.0 * PAD;
            if self.ensure(h) {
                draw_head(self);
            }
            let top = self.y;
            let mut x = MARGIN;
            for (lines, w) in cells.iter().zip(widths) {
                for (i, t) in lines.iter().enumerate() {
                    self.text(
                        x + PAD,
                        top - PAD - SIZE - i as f32 * LEAD + 1.0,
                        Font::Regular,
                        SIZE,
                        INK,
                        t,
                    );
                }
                x += w;
            }
            self.y -= h;
            self.line(MARGIN, self.y, MARGIN + CONTENT_W, self.y, 0.4, RULE);
        }
        self.gap(10.0);
    }
}

// ─── Penulisan berkas ───────────────────────────────────────────────────────

/// Header (kiri, kanan), garis, footer kiri dan "Page n of total" di setiap
/// halaman selain sampul.
pub(crate) fn stamp_header_footer(pages: &mut [Page], left: &str, right: &str, footer_left: &str) {
    let total = pages.iter().filter(|p| !p.cover).count();
    let date_w = text_width(right, Font::Regular, 8.0);
    let header = fit(left, Font::Regular, 8.0, CONTENT_W - date_w - 20.0);
    let mut n = 0;
    for page in pages.iter_mut().filter(|p| !p.cover) {
        n += 1;
        let hy = PAGE.1 - MARGIN + 14.0;
        let number = format!("Page {n} of {total}");
        let nw = text_width(&number, Font::Regular, 8.0);
        page.ops.extend([
            Op::Text {
                x: MARGIN,
                y: hy,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: header.clone(),
            },
            Op::Text {
                x: PAGE.0 - MARGIN - date_w,
                y: hy,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: right.to_string(),
            },
            Op::Line {
                x1: MARGIN,
                y1: hy - 5.0,
                x2: PAGE.0 - MARGIN,
                y2: hy - 5.0,
                width: 0.4,
                color: RULE,
            },
            Op::Text {
                x: MARGIN,
                y: MARGIN - 24.0,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: footer_left.to_string(),
            },
            Op::Text {
                x: PAGE.0 - MARGIN - nw,
                y: MARGIN - 24.0,
                font: Font::Regular,
                size: 8.0,
                color: GREY,
                text: number,
            },
        ]);
    }
}

pub(crate) fn content_stream(page: &Page) -> String {
    let mut s = String::new();
    for op in &page.ops {
        match op {
            Op::Rect { x, y, w, h, fill } => {
                let _ = writeln!(
                    s,
                    "{:.3} {:.3} {:.3} rg {x:.2} {y:.2} {w:.2} {h:.2} re f",
                    fill.0, fill.1, fill.2
                );
            }
            Op::Line {
                x1,
                y1,
                x2,
                y2,
                width,
                color,
            } => {
                let _ = writeln!(
                    s,
                    "{:.3} {:.3} {:.3} RG {width:.2} w {x1:.2} {y1:.2} m {x2:.2} {y2:.2} l S",
                    color.0, color.1, color.2
                );
            }
            Op::Text {
                x,
                y,
                font,
                size,
                color,
                text,
            } => {
                let _ = writeln!(
                    s,
                    "BT /{} {size:.1} Tf {:.3} {:.3} {:.3} rg {x:.2} {y:.2} Td {} Tj ET",
                    font.resource(),
                    color.0,
                    color.1,
                    color.2,
                    pdf_string(text)
                );
            }
            Op::Image { x, y, w, h, index } => {
                let _ = writeln!(s, "q {w:.2} 0 0 {h:.2} {x:.2} {y:.2} cm /Im{index} Do Q");
            }
        }
    }
    s
}

pub(crate) fn deflate(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Menulis ke Vec di memori tidak gagal.
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

/// Tulis halaman menjadi berkas PDF 1.4 (objek, xref, trailer). Satu-satunya
/// tempat tanggal pembuatan dicap.
pub(crate) fn write_document(pages: &[Page], meta: &DocMeta, compress: bool) -> Vec<u8> {
    write_document_with_images(pages, &[], meta, compress)
}

/// Seperti `write_document`, plus gambar sebagai image XObject `/Im{n}`.
/// Penomoran objek: 1 Catalog, 2 Pages, 3-5 font, 6 Info, lalu gambar, lalu
/// (Page, Content) per halaman; tanpa gambar hasilnya sama byte demi byte
/// dengan `write_document` sebelum gambar ditambahkan.
pub(crate) fn write_document_with_images(
    pages: &[Page],
    images: &[PdfImage],
    meta: &DocMeta,
    compress: bool,
) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");

    let obj = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
        offsets.push(out.len());
        let n = offsets.len();
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };

    // 1 Catalog, 2 Pages, 3-5 font, 6 Info, gambar, lalu (Page, Content) per halaman.
    let first_image = 7;
    let first_page = first_image + images.len();
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", first_page + 2 * i))
        .collect();
    obj(&mut out, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(
        &mut out,
        &mut offsets,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .as_bytes(),
    );
    for base in ["Helvetica", "Helvetica-Bold", "Courier"] {
        obj(
            &mut out,
            &mut offsets,
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding >>"
            )
            .as_bytes(),
        );
    }
    let created = chrono::Utc::now().format("D:%Y%m%d%H%M%SZ").to_string();
    let mut info = String::from("<< /Title ");
    info.push_str(&pdf_string(&meta.title));
    info.push_str(" /Creator (Tabular) /Producer (Tabular) /CreationDate ");
    info.push_str(&pdf_string(&created));
    info.push_str(" >>");
    obj(&mut out, &mut offsets, info.as_bytes());

    for image in images {
        let (data, filter) = if compress {
            (deflate(&image.rgb), " /Filter /FlateDecode")
        } else {
            (image.rgb.clone(), "")
        };
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {}{filter} >>\nstream\n",
            image.width,
            image.height,
            data.len()
        )
        .into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        obj(&mut out, &mut offsets, &body);
    }

    for (i, page) in pages.iter().enumerate() {
        let content_id = first_page + 2 * i + 1;
        let (pw, ph) = page.size.unwrap_or(PAGE);
        // Hanya gambar yang dipakai halaman ini yang masuk Resources.
        let mut used: Vec<usize> = page
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Image { index, .. } if *index < images.len() => Some(*index),
                _ => None,
            })
            .collect();
        used.sort_unstable();
        used.dedup();
        let xobjects = if used.is_empty() {
            String::new()
        } else {
            let refs: Vec<String> = used
                .iter()
                .map(|i| format!("/Im{i} {} 0 R", first_image + i))
                .collect();
            format!(" /XObject << {} >>", refs.join(" "))
        };
        obj(
            &mut out,
            &mut offsets,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R >>{xobjects} >> /Contents {content_id} 0 R >>"
            )
            .as_bytes(),
        );
        let raw = content_stream(page).into_bytes();
        let (data, filter) = if compress {
            (deflate(&raw), " /Filter /FlateDecode")
        } else {
            (raw, "")
        };
        let mut body = format!("<< /Length {}{filter} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        obj(&mut out, &mut offsets, &body);
    }

    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for o in &offsets {
        let _ = writeln!(table, "{o:010} 00000 n ");
    }
    let _ = write!(
        table,
        "trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    );
    out.extend_from_slice(table.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(title: &str) -> DocMeta {
        DocMeta {
            title: title.into(),
        }
    }

    fn image_page() -> (Vec<Page>, Vec<PdfImage>) {
        let page = Page {
            ops: vec![Op::Image {
                x: 10.0,
                y: 20.0,
                w: 30.0,
                h: 15.0,
                index: 0,
            }],
            cover: false,
            size: Some((200.0, 100.0)),
        };
        let img = PdfImage {
            width: 2,
            height: 1,
            rgb: vec![255, 0, 0, 0, 0, 255],
        };
        (vec![page], vec![img])
    }

    /// startxref menunjuk ke tabel xref.
    fn assert_skeleton(bytes: &[u8]) {
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(bytes);
        let sx = text.rfind("startxref\n").expect("startxref");
        let offset: usize = text[sx + 10..]
            .lines()
            .next()
            .and_then(|l| l.trim().parse().ok())
            .expect("offset");
        assert_eq!(&bytes[offset..offset + 4], b"xref");
    }

    #[test]
    fn image_page_has_xobject_and_draw_op() {
        let (pages, images) = image_page();
        for compress in [false, true] {
            let bytes = write_document_with_images(&pages, &images, &meta("Diagram"), compress);
            assert_skeleton(&bytes);
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.contains("/Subtype /Image"), "{text}");
            assert!(text.contains("/Width 2"));
            assert!(text.contains("/Height 1"));
            assert!(text.contains("/ColorSpace /DeviceRGB /BitsPerComponent 8"));
            assert!(text.contains("/XObject << /Im0 "));
        }
        let bytes = write_document_with_images(&pages, &images, &meta("Diagram"), false);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("q 30.00 0 0 15.00 10.00 20.00 cm /Im0 Do Q"));
    }

    #[test]
    fn custom_page_size_in_mediabox() {
        let (pages, images) = image_page();
        let bytes = write_document_with_images(&pages, &images, &meta("Diagram"), false);
        assert!(String::from_utf8_lossy(&bytes).contains("/MediaBox [0 0 200 100]"));
    }

    #[test]
    fn page_without_images_has_no_xobject_resources() {
        let page = Page {
            ops: vec![Op::Text {
                x: 56.0,
                y: 700.0,
                font: Font::Regular,
                size: 10.0,
                color: INK,
                text: "Hello".into(),
            }],
            cover: false,
            size: None,
        };
        let bytes = write_document(&[page], &meta("Plain"), false);
        assert_skeleton(&bytes);
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("/XObject"));
        assert!(text.contains("/MediaBox [0 0 595 842]"));
    }
}
