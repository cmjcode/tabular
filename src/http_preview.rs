//! Pratinjau body respons HTTP (headless): deteksi jenis (gambar, SVG,
//! HTML), dekode gambar untuk thread latar, dan teks terbaca dari HTML.
//!
//! HTML tidak dirender di dalam aplikasi (egui tidak punya mesin HTML):
//! aplikasi menampilkan teksnya saja, dan tombol eksplisit membuka berkas
//! sementara di browser sistem.

use std::path::PathBuf;

use eframe::egui;

use crate::file_viewer::decode::{self, RgbaImage};

/// Jenis pratinjau yang tersedia untuk sebuah respons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Svg,
    Html,
    #[default]
    None,
}

/// Status pratinjau satu tab (transient, tidak disimpan). Dikosongkan saat
/// respons baru tiba sehingga tekstur lama ikut dilepas.
#[derive(Clone, Default)]
pub struct PreviewState {
    /// Jenis pratinjau respons terakhir (dihitung saat respons tiba).
    pub kind: PreviewKind,
    /// Job dekode/konversi sudah dimulai untuk respons ini.
    pub requested: bool,
    /// Gambar hasil dekode yang belum diunggah sebagai tekstur.
    pub image: Option<std::sync::Arc<egui::ColorImage>>,
    pub texture: Option<egui::TextureHandle>,
    /// Ukuran asli gambar (sebelum diperkecil).
    pub size: Option<(u32, u32)>,
    /// Pesan error dekode.
    pub error: Option<String>,
    /// Teks terbaca dari HTML.
    pub html_text: Option<String>,
    /// true = ukuran 100%, false = muat ke panel.
    pub actual_size: bool,
    /// Diminta membuka HTML di browser (diproses pemanggil).
    pub open_browser: bool,
    /// Penanda respons; hasil job untuk respons lama diabaikan.
    pub token: u64,
}

/// Penanda baru untuk satu respons.
pub fn next_token() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl std::fmt::Debug for PreviewState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewState")
            .field("kind", &self.kind)
            .field("requested", &self.requested)
            .field("size", &self.size)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// Sisi terpanjang gambar pratinjau (batas tekstur).
pub const MAX_PREVIEW_SIDE: u32 = 4096;

fn content_type(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
}

/// Tentukan jenis pratinjau: content type dulu, lalu magic bytes.
pub fn preview_kind(headers: &[(String, String)], bytes: Option<&[u8]>, body: &str) -> PreviewKind {
    if let Some(ct) = content_type(headers) {
        if ct == "image/svg+xml" {
            return PreviewKind::Svg;
        }
        if ct.starts_with("image/") {
            return PreviewKind::Image;
        }
        if ct == "text/html" || ct == "application/xhtml+xml" {
            return PreviewKind::Html;
        }
    }
    if let Some(b) = bytes
        && crate::data_table::detect_image_format_magic(b).is_some()
    {
        return PreviewKind::Image;
    }
    let head = body.trim_start();
    let head_lower = head
        .get(..head.len().min(256))
        .unwrap_or("")
        .to_ascii_lowercase();
    if head_lower.starts_with("<svg")
        || (head_lower.starts_with("<?xml") && head_lower.contains("<svg"))
    {
        return PreviewKind::Svg;
    }
    if head_lower.starts_with("<!doctype html") || head_lower.starts_with("<html") {
        return PreviewKind::Html;
    }
    PreviewKind::None
}

/// Gambar hasil dekode pratinjau, siap diunggah sebagai tekstur.
#[derive(Clone, Debug)]
pub struct DecodedPreview {
    pub image: RgbaImage,
    /// Ukuran asli sebelum diperkecil.
    pub width: u32,
    pub height: u32,
}

/// Dekode body untuk pratinjau (dipanggil dari thread latar). Body rusak
/// menghasilkan pesan error, tidak pernah panic.
pub fn decode_preview(kind: PreviewKind, bytes: &[u8]) -> Result<DecodedPreview, String> {
    let image = match kind {
        PreviewKind::Image => decode::decode_image(bytes).map_err(|e| e.to_string())?.0,
        PreviewKind::Svg => {
            let tree = decode::parse_svg_untrusted(bytes).map_err(|e| e.to_string())?;
            decode::rasterize_svg(&tree, 1.0).map_err(|e| e.to_string())?
        }
        PreviewKind::Html | PreviewKind::None => {
            return Err("This response is not an image".to_string());
        }
    };
    let (width, height) = (image.width, image.height);
    Ok(DecodedPreview {
        image: decode::fit_within(image, MAX_PREVIEW_SIDE),
        width,
        height,
    })
}

fn decode_entity(name: &str) -> Option<String> {
    let s = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" | "#39" => "'",
        "nbsp" => " ",
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse::<u32>().ok()?,
            };
            return char::from_u32(code).map(|c| c.to_string());
        }
    };
    Some(s.to_string())
}

/// Tag yang memisahkan blok teks (jadi baris baru).
const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "tr",
    "table",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "section",
    "article",
    "header",
    "footer",
    "title",
    "pre",
    "blockquote",
    "hr",
    "form",
];

/// Teks yang terbaca dari HTML: tag dibuang, script/style dibuang, entitas
/// dasar diurai, spasi dirapikan (baris kosong berderet dipadatkan).
pub fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map(|e| e + 3).unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with('<') {
            let end = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
            let tag = rest[1..end]
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            i += end;
            if (tag == "script" || tag == "style") && !rest.starts_with("</") {
                let close = format!("</{tag}");
                i = lower[i..].find(&close).map(|p| i + p).unwrap_or(html.len());
                continue;
            }
            if BLOCK_TAGS.contains(&tag.as_str()) {
                out.push('\n');
            }
            continue;
        }
        // Entitas hanya dicari di 12 byte berikutnya (bukan sisa teks):
        // deretan `&&&&…` tidak boleh membuat pemindaian kuadratik.
        if rest.starts_with('&')
            && let Some(semi) = rest.as_bytes()[1..rest.len().min(13)]
                .iter()
                .position(|b| *b == b';')
            && let Some(dec) = decode_entity(&rest[1..1 + semi])
        {
            out.push_str(&dec);
            i += semi + 2;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        out.push(c);
        i += c.len_utf8();
    }

    // Rapikan spasi per baris dan padatkan baris kosong.
    let mut lines: Vec<String> = Vec::new();
    for line in out.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() && lines.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Folder berkas pratinjau HTML: di data dir user (bukan `/tmp` bersama).
pub fn preview_dir() -> PathBuf {
    crate::directory::get_app_data_dir().join("http_preview")
}

/// Berkas sementara untuk membuka respons HTML di browser:
/// `<data dir>/http_preview/<tab id>.html`.
pub fn preview_file_path(tab_id: usize) -> PathBuf {
    preview_dir().join(format!("{tab_id}.html"))
}

/// Tulis body HTML ke berkas pratinjau (mode 0600) dan kembalikan URL
/// `file://` yang benar untuk path tersebut.
pub fn write_preview_file(path: &std::path::Path, bytes: &[u8]) -> Result<String, String> {
    crate::directory::write_file_atomically_with_mode(path, bytes, Some(0o600))
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    url::Url::from_file_path(path)
        .map(|u| u.to_string())
        .map_err(|_| format!("Cannot build a file URL for {}", path.display()))
}

/// Hapus berkas pratinjau lama (startup). Folder yang tidak ada bukan error.
pub fn clear_preview_dir() {
    let _ = std::fs::remove_dir_all(preview_dir());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(ct: &str) -> Vec<(String, String)> {
        vec![("Content-Type".to_string(), ct.to_string())]
    }

    #[test]
    fn preview_kind_from_content_type_and_magic() {
        assert_eq!(preview_kind(&h("image/png"), None, ""), PreviewKind::Image);
        assert_eq!(
            preview_kind(&h("image/svg+xml; charset=utf-8"), None, "<svg/>"),
            PreviewKind::Svg
        );
        assert_eq!(
            preview_kind(&h("text/html; charset=utf-8"), None, "<p>x</p>"),
            PreviewKind::Html
        );
        assert_eq!(
            preview_kind(&h("application/json"), None, "{}"),
            PreviewKind::None
        );
        // Tanpa content type: magic bytes PNG.
        let png = b"\x89PNG\r\n\x1a\n....";
        assert_eq!(preview_kind(&[], Some(png), ""), PreviewKind::Image);
        assert_eq!(
            preview_kind(&h("application/octet-stream"), Some(png), ""),
            PreviewKind::Image
        );
        assert_eq!(
            preview_kind(&[], None, "  <!DOCTYPE html><html></html>"),
            PreviewKind::Html
        );
        assert_eq!(
            preview_kind(&[], None, "<svg xmlns='x'/>"),
            PreviewKind::Svg
        );
        assert_eq!(preview_kind(&[], None, "plain"), PreviewKind::None);
    }

    #[test]
    fn html_to_text_strips_scripts_and_decodes_entities() {
        assert_eq!(
            html_to_text("<p>a &amp; b</p><script>x()</script>"),
            "a & b"
        );
        let page = "<html><head><title>T</title><style>p{color:red}</style></head>\
                    <body><!-- c --><h1>Hi&nbsp;there</h1>\n\n\n<p>x &lt; y &#65;</p></body></html>";
        // Blok dipisah satu baris kosong; baris kosong berderet dipadatkan.
        assert_eq!(html_to_text(page), "T\n\nHi there\n\nx < y A");
        // Tag tak tertutup dengan karakter multi-byte tidak panic.
        assert_eq!(html_to_text("a <é"), "a");
    }

    #[test]
    fn broken_image_reports_error() {
        let bytes = b"\x89PNG\r\n\x1a\ngarbage garbage garbage";
        assert!(decode::decode_image(bytes).is_err());
        let err = decode_preview(PreviewKind::Image, bytes).unwrap_err();
        assert!(!err.is_empty());
        assert!(decode_preview(PreviewKind::Svg, b"<svg broken").is_err());
        assert!(decode_preview(PreviewKind::Html, b"<p>").is_err());
    }

    #[test]
    fn preview_file_is_private_with_file_url() {
        let p = preview_file_path(7);
        assert!(p.ends_with("http_preview/7.html"));
        let dir = std::env::temp_dir().join(crate::http_collection::unique_id("tabular-preview"));
        let path = dir.join("a b.html");
        let url = write_preview_file(&path, b"<p>x</p>").unwrap();
        assert!(url.starts_with("file://"), "{url}");
        assert!(url.ends_with("a%20b.html"), "{url}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn many_ampersands_are_linear() {
        let text = "&".repeat(400_000);
        let start = std::time::Instant::now();
        assert_eq!(html_to_text(&text).len(), 400_000);
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn svg_image_href_does_not_read_local_files() {
        // PNG merah 4x4 di disk; SVG merujuknya lewat path absolut.
        let dir = std::env::temp_dir().join(crate::http_collection::unique_id("tabular-svg"));
        std::fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("red.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .save(&png_path)
            .unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="{}" width="4" height="4"/></svg>"#,
            png_path.display()
        );
        // Kontrol: parser File Viewer (tepercaya) memang membaca berkas itu.
        let trusted = decode::parse_svg(svg.as_bytes(), None).unwrap();
        let px = decode::rasterize_svg(&trusted, 1.0)
            .unwrap()
            .pixel(1, 1)
            .unwrap();
        assert_eq!(px[3], 255, "control render should draw the file");
        // Pratinjau respons: berkas tidak dibaca, piksel tetap transparan.
        let d = decode_preview(PreviewKind::Svg, svg.as_bytes()).unwrap();
        assert_eq!(d.image.pixel(1, 1).unwrap()[3], 0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
