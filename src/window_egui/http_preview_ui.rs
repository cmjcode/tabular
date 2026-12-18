//! Pratinjau body respons REST client: gambar/SVG (dekode di thread latar,
//! tekstur diunggah di thread UI) dan HTML (teks terbaca, plus tombol
//! eksplisit untuk membuka di browser sistem).

use std::sync::Arc;

use eframe::egui;

use super::Tabular;
use super::style::{self, tokens};
use crate::http_preview::{self, PreviewKind};
use crate::models::structs::HttpClientState;

/// Hasil job pratinjau.
enum PreviewResult {
    Image {
        image: egui::ColorImage,
        size: (u32, u32),
    },
    Html(String),
    Error(String),
}

/// Kerjakan pratinjau (thread latar): dekode gambar atau ubah HTML ke teks.
fn build_preview(kind: PreviewKind, bytes: &[u8]) -> PreviewResult {
    match kind {
        PreviewKind::Html => {
            PreviewResult::Html(http_preview::html_to_text(&String::from_utf8_lossy(bytes)))
        }
        _ => match http_preview::decode_preview(kind, bytes) {
            Ok(d) => PreviewResult::Image {
                image: egui::ColorImage::from_rgba_unmultiplied(
                    [d.image.width as usize, d.image.height as usize],
                    &d.image.pixels,
                ),
                size: (d.width, d.height),
            },
            Err(e) => PreviewResult::Error(e),
        },
    }
}

/// Byte body respons untuk pratinjau: byte mentah bila ada, selain itu teks.
fn body_bytes(state: &HttpClientState) -> Arc<Vec<u8>> {
    match &state.response_bytes {
        Some(b) => b.clone(),
        None => Arc::new(state.response_body.as_bytes().to_vec()),
    }
}

/// Dipanggil di akhir `render_http_tab`: mulai job pratinjau saat tampilan
/// Preview pertama kali dibuka, dan tangani "Open in Browser".
pub(crate) fn tick(t: &mut Tabular, idx: usize) {
    let Some(tab) = t.query_tabs.get_mut(idx) else {
        return;
    };
    let tab_id = tab.id;
    let Some(state) = tab.http_client_state.as_mut() else {
        return;
    };
    let token = state.preview.token;
    let kind = state.preview.kind;
    let open_browser = std::mem::take(&mut state.preview.open_browser);
    let start = state.response_view == crate::data_table::json_tree::ResponseView::Preview
        && kind != PreviewKind::None
        && !state.preview.requested
        && state.viewing_history.is_none();
    if !start && !open_browser {
        return;
    }
    let bytes = body_bytes(state);
    if start {
        state.preview.requested = true;
        let job_bytes = bytes.clone();
        t.spawn_then(
            async move {
                tokio::task::spawn_blocking(move || build_preview(kind, &job_bytes))
                    .await
                    .unwrap_or_else(|e| PreviewResult::Error(e.to_string()))
            },
            move |t, result| {
                let Some(state) = t
                    .query_tabs
                    .iter_mut()
                    .find(|tab| tab.id == tab_id)
                    .and_then(|tab| tab.http_client_state.as_mut())
                else {
                    return;
                };
                if state.preview.token != token {
                    return;
                }
                match result {
                    PreviewResult::Image { image, size } => {
                        state.preview.image = Some(Arc::new(image));
                        state.preview.size = Some(size);
                    }
                    PreviewResult::Html(text) => state.preview.html_text = Some(text),
                    PreviewResult::Error(e) => state.preview.error = Some(e),
                }
            },
        );
    }
    if open_browser {
        t.spawn_then(
            async move {
                tokio::task::spawn_blocking(move || {
                    let path = http_preview::preview_file_path(tab_id);
                    crate::directory::write_file_atomically(&path, &bytes)
                        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
                    crate::url_opener::open_url(&format!("file://{}", path.display()))
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            },
            |t, result: Result<(), String>| {
                if let Err(e) = result {
                    t.toasts
                        .error(format!("Could not open the response in the browser: {e}"));
                }
            },
        );
    }
}

/// Render tampilan Preview di tab Body. Tidak ada I/O: hanya membaca hasil
/// job dan mengunggah tekstur yang sudah didekode.
pub(crate) fn render_preview(ui: &mut egui::Ui, state: &mut HttpClientState) {
    match state.preview.kind {
        PreviewKind::Image | PreviewKind::Svg => render_image(ui, state),
        PreviewKind::Html => render_html(ui, state),
        PreviewKind::None => {}
    }
}

fn loading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(tokens::SPACE_XL);
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(text);
    });
}

fn render_image(ui: &mut egui::Ui, state: &mut HttpClientState) {
    if let Some(err) = &state.preview.error {
        ui.add_space(tokens::SPACE_XL);
        style::empty_state(
            ui,
            egui_icons::icons::ICON_IMAGE.codepoint,
            "Cannot show this image",
            err,
        );
        return;
    }
    if let Some(image) = state.preview.image.take() {
        let image = Arc::try_unwrap(image).unwrap_or_else(|a| (*a).clone());
        state.preview.texture = Some(ui.ctx().load_texture(
            format!("http_preview:{}", state.preview.token),
            image,
            egui::TextureOptions::LINEAR,
        ));
    }
    let Some(texture) = state.preview.texture.clone() else {
        loading(ui, "Decoding image…");
        return;
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_SM;
        if let Some((w, h)) = state.preview.size {
            ui.label(
                egui::RichText::new(format!("{w} x {h} px"))
                    .size(tokens::TEXT_SMALL)
                    .color(style::theme_muted_text(ui.ctx())),
            );
        }
        if ui
            .selectable_label(!state.preview.actual_size, "Fit")
            .on_hover_text("Fit the image to the panel")
            .clicked()
        {
            state.preview.actual_size = false;
        }
        if ui
            .selectable_label(state.preview.actual_size, "100%")
            .on_hover_text("Show the image at its actual size")
            .clicked()
        {
            state.preview.actual_size = true;
        }
    });
    ui.add_space(tokens::SPACE_SM);
    let tex_size = texture.size_vec2();
    egui::ScrollArea::both()
        .id_salt("http_preview_image_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let size = if state.preview.actual_size {
                tex_size
            } else {
                let avail = ui.available_size();
                let scale = (avail.x / tex_size.x)
                    .min(avail.y / tex_size.y)
                    .clamp(0.01, 1.0);
                tex_size * scale
            };
            ui.add(egui::Image::new((texture.id(), size)));
        });
}

fn render_html(ui: &mut egui::Ui, state: &mut HttpClientState) {
    ui.horizontal(|ui| {
        if ui
            .button(format!(
                "{}  Open in Browser",
                egui_icons::icons::ICON_OPEN_IN_NEW.codepoint
            ))
            .on_hover_text(
                "Opens the response in your default browser; scripts in the page will run there.",
            )
            .clicked()
        {
            state.preview.open_browser = true;
        }
        ui.label(
            egui::RichText::new("Text content of the page")
                .size(tokens::TEXT_SMALL)
                .color(style::theme_muted_text(ui.ctx())),
        );
    });
    ui.add_space(tokens::SPACE_SM);
    let Some(text) = &state.preview.html_text else {
        loading(ui, "Reading page text…");
        return;
    };
    let mut view: &str = text.as_str();
    crate::http_client_widgets::render_code_view(
        ui,
        &mut view,
        crate::http_client_widgets::CodeView {
            id_salt: "http_preview_html_text",
            syntax: crate::http_client_widgets::Syntax::Plain,
            wrap: true,
            hint: "",
            search: "",
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pengganti cek visual manual: PNG asli didekode lewat job, lalu
    /// `render_preview` mengunggah teksturnya dan menampilkan ukuran.
    #[test]
    fn png_preview_uploads_texture() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut state = HttpClientState::default();
        state.preview.kind = http_preview::preview_kind(&[], Some(&png), "");
        assert_eq!(state.preview.kind, PreviewKind::Image);
        match build_preview(state.preview.kind, &png) {
            PreviewResult::Image { image, size } => {
                assert_eq!(size, (3, 2));
                state.preview.image = Some(Arc::new(image));
                state.preview.size = Some(size);
            }
            _ => panic!("expected an image"),
        }
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            render_preview(ui, &mut state);
        });
        assert!(state.preview.image.is_none());
        assert!(state.preview.texture.is_some());
        assert!(!out.textures_delta.set.is_empty());
        out.textures_delta.clear();
    }

    #[test]
    fn html_preview_requests_browser_only_on_click() {
        let mut state = HttpClientState::default();
        state.preview.kind = PreviewKind::Html;
        state.preview.html_text = Some("Hello".into());
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            render_preview(ui, &mut state);
        });
        out.textures_delta.clear();
        assert!(!state.preview.open_browser);
    }

    #[test]
    fn broken_image_job_maps_to_message() {
        match build_preview(PreviewKind::Image, b"\x89PNG\r\n\x1a\ngarbage") {
            PreviewResult::Error(e) => assert!(!e.is_empty()),
            _ => panic!("expected an error"),
        }
        match build_preview(PreviewKind::Html, b"<p>a &amp; b</p>") {
            PreviewResult::Html(t) => assert_eq!(t, "a & b"),
            _ => panic!("expected text"),
        }
    }
}
