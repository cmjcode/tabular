//! Ekspor diagram ke PNG dan PDF dari penulis SVG yang sama (`diagram_svg`),
//! dirasterisasi dengan resvg lewat helper File Viewer. Headless: tanpa `Ui`.

use crate::diagram_svg::{SvgOptions, diagram_to_svg};
use crate::file_viewer::decode::{RgbaImage, clamp_scale, parse_svg, rasterize_svg, svg_size};
use crate::models::structs::DiagramState;
use crate::pdf_writer::{DocMeta, Op, Page, PdfImage, write_document_with_images};

/// Kegagalan ekspor gambar.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("The diagram is empty")]
    Empty,
    #[error("Could not render the diagram: {0}")]
    Render(String),
    #[error("Could not encode the image: {0}")]
    Encode(String),
}

/// Hasil ekspor: isi berkas plus ukuran raster.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub bytes: Vec<u8>,
    /// Skala efektif lebih kecil dari yang diminta (batas 8192 px).
    pub scaled_down: bool,
    pub width: u32,
    pub height: u32,
}

/// Raster diagram: (gambar, skala dipersempit?, lebar SVG, tinggi SVG).
fn rasterize(
    state: &DiagramState,
    opts: &SvgOptions,
    scale: f32,
) -> Result<(RgbaImage, bool, f32, f32), ExportError> {
    if state.nodes.is_empty() {
        return Err(ExportError::Empty);
    }
    let svg = diagram_to_svg(state, opts);
    let tree = parse_svg(svg.as_bytes(), None).map_err(|e| ExportError::Render(e.to_string()))?;
    let (w, h) = svg_size(&tree);
    let effective = clamp_scale(w, h, scale);
    let image = rasterize_svg(&tree, scale).map_err(|e| ExportError::Render(e.to_string()))?;
    Ok((image, effective + 1e-6 < scale, w, h))
}

/// `scale` 2.0 = dua piksel per unit diagram (tajam di layar retina).
pub fn diagram_png(
    state: &DiagramState,
    opts: &SvgOptions,
    scale: f32,
) -> Result<Rendered, ExportError> {
    let (image, scaled_down, _, _) = rasterize(state, opts, scale)?;
    let (width, height) = (image.width, image.height);
    let buffer = image::RgbaImage::from_raw(width, height, image.pixels)
        .ok_or_else(|| ExportError::Encode("pixel buffer has the wrong size".into()))?;
    let mut bytes = Vec::new();
    buffer
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .map_err(|e| ExportError::Encode(e.to_string()))?;
    Ok(Rendered {
        bytes,
        scaled_down,
        width,
        height,
    })
}

/// Komposit RGBA di atas putih menjadi RGB (gambar PDF tanpa SMask).
fn over_white(pixels: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(pixels.len() / 4 * 3);
    for px in pixels.chunks_exact(4) {
        let a = u32::from(px[3]);
        for c in &px[..3] {
            let v = (u32::from(*c) * a + 255 * (255 - a) + 127) / 255;
            rgb.push(v as u8);
        }
    }
    rgb
}

/// Raster diagram di atas putih sebagai gambar PDF (mis. untuk data dictionary).
pub fn diagram_rgb(
    state: &DiagramState,
    opts: &SvgOptions,
    scale: f32,
) -> Result<PdfImage, ExportError> {
    let (image, _, _, _) = rasterize(state, opts, scale)?;
    Ok(PdfImage {
        width: image.width,
        height: image.height,
        rgb: over_white(&image.pixels),
    })
}

/// Batas implementasi PDF 1.4 untuk ukuran halaman (unit pengguna / pt).
const MAX_PDF_PAGE_SIDE: f32 = 14_400.0;

/// Ukuran halaman untuk diagram `w` x `h`: 1 pt per unit diagram, diperkecil
/// proporsional bila sisi terpanjang melewati `MAX_PDF_PAGE_SIDE`.
fn pdf_page_size(w: f32, h: f32) -> (f32, f32) {
    let longest = w.max(h);
    if longest <= MAX_PDF_PAGE_SIDE {
        return (w, h);
    }
    let k = MAX_PDF_PAGE_SIDE / longest;
    // Pembulatan float tidak boleh membuat sisi melewati batas.
    (
        (w * k).min(MAX_PDF_PAGE_SIDE),
        (h * k).min(MAX_PDF_PAGE_SIDE),
    )
}

/// Satu halaman seukuran diagram (1 pt per unit diagram, paling besar 14.400
/// pt per sisi), raster `scale` di atas putih digambar memenuhi halaman.
pub fn diagram_pdf(
    state: &DiagramState,
    opts: &SvgOptions,
    scale: f32,
) -> Result<Rendered, ExportError> {
    let (image, scaled_down, w, h) = rasterize(state, opts, scale)?;
    let (width, height) = (image.width, image.height);
    let (pw, ph) = pdf_page_size(w, h);
    let page = Page {
        ops: vec![Op::Image {
            x: 0.0,
            y: 0.0,
            w: pw,
            h: ph,
            index: 0,
        }],
        // Tanpa header/footer: halaman hanya berisi diagram.
        cover: true,
        size: Some((pw, ph)),
    };
    let pdf_image = PdfImage {
        width,
        height,
        rgb: over_white(&image.pixels),
    };
    let meta = DocMeta {
        title: "Tabular diagram".to_string(),
    };
    let bytes = write_document_with_images(&[page], &[pdf_image], &meta, true);
    Ok(Rendered {
        bytes,
        scaled_down,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::DiagramNode;
    use eframe::egui;

    fn node(id: &str, x: f32, y: f32) -> DiagramNode {
        DiagramNode {
            id: id.into(),
            title: id.into(),
            pos: egui::pos2(x, y),
            size: egui::vec2(200.0, 120.0),
            columns: vec!["id".into(), "name".into()],
            ..Default::default()
        }
    }

    fn two_tables() -> DiagramState {
        DiagramState {
            nodes: vec![node("a", 0.0, 0.0), node("b", 300.0, 0.0)],
            ..Default::default()
        }
    }

    fn opts() -> SvgOptions {
        SvgOptions::default()
    }

    #[test]
    fn png_has_signature_and_size() {
        let state = two_tables();
        let r = diagram_png(&state, &opts(), 1.0).expect("png");
        assert!(r.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let svg = diagram_to_svg(&state, &opts());
        let tree = parse_svg(svg.as_bytes(), None).expect("svg");
        let (w, h) = svg_size(&tree);
        assert!((r.width as f32 - w).abs() <= 1.0, "{} vs {w}", r.width);
        assert!((r.height as f32 - h).abs() <= 1.0, "{} vs {h}", r.height);
        assert!(!r.scaled_down);
        let decoded = image::load_from_memory(&r.bytes).expect("decodes");
        assert_eq!(decoded.width(), r.width);
    }

    #[test]
    fn pdf_has_one_page_with_image() {
        let r = diagram_pdf(&two_tables(), &opts(), 1.0).expect("pdf");
        assert!(r.bytes.starts_with(b"%PDF-1.4"));
        let text = String::from_utf8_lossy(&r.bytes);
        assert!(text.contains("/Count 1"));
        assert!(text.contains("/Subtype /Image"));
        // Content stream dikompresi; cukup pastikan halaman memakai /Im0.
        assert!(text.contains("/XObject << /Im0 "));
        assert!(
            !text.contains("Page 1 of"),
            "no header or footer on the diagram page"
        );
    }

    #[test]
    fn pdf_page_of_huge_diagram_stays_within_limit() {
        assert_eq!(pdf_page_size(300.0, 200.0), (300.0, 200.0));
        let (pw, ph) = pdf_page_size(40_000.0, 10_000.0);
        assert!(pw <= MAX_PDF_PAGE_SIDE && ph <= MAX_PDF_PAGE_SIDE);
        assert!((pw / ph - 4.0).abs() < 0.01, "aspect ratio kept");
        // Diagram lebar > 14.400 unit; skala kecil supaya raster murah.
        let state = DiagramState {
            nodes: vec![node("a", 0.0, 0.0), node("b", 30_000.0, 0.0)],
            ..Default::default()
        };
        let r = diagram_pdf(&state, &opts(), 0.05).expect("pdf");
        let text = String::from_utf8_lossy(&r.bytes);
        let start = text.find("/MediaBox [0 0 ").expect("media box") + "/MediaBox [0 0 ".len();
        let end = start + text[start..].find(']').expect("end of media box");
        let sides: Vec<f32> = text[start..end]
            .split_whitespace()
            .map(|v| v.parse().expect("number"))
            .collect();
        assert_eq!(sides.len(), 2);
        assert!(sides.iter().all(|s| *s <= MAX_PDF_PAGE_SIDE), "{sides:?}");
        assert!(
            sides[0] > 14_000.0,
            "page still uses the full width: {sides:?}"
        );
    }

    #[test]
    fn empty_diagram_is_error() {
        let state = DiagramState::default();
        assert!(matches!(
            diagram_png(&state, &opts(), 1.0),
            Err(ExportError::Empty)
        ));
        assert!(matches!(
            diagram_pdf(&state, &opts(), 1.0),
            Err(ExportError::Empty)
        ));
    }

    /// 2.000 tabel (grid 40x50, jarak 300x200): skala dipersempit ke 8192 px.
    /// Lambat di debug, jadi `#[ignore]`; jalankan dengan `--include-ignored`.
    #[test]
    #[ignore]
    fn png_of_huge_diagram_is_clamped() {
        let mut state = DiagramState::default();
        for i in 0..2000 {
            let (col, row) = ((i % 40) as f32, (i / 40) as f32);
            state
                .nodes
                .push(node(&format!("t{i}"), col * 300.0, row * 200.0));
        }
        let r = diagram_png(&state, &opts(), 2.0).expect("png");
        assert!(r.scaled_down);
        assert!(r.width.max(r.height) <= crate::file_viewer::MAX_RASTER_SIDE);
        assert!(r.bytes.starts_with(b"\x89PNG"));
    }
}
