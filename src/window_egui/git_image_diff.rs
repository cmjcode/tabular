//! Diff gambar: sisi lama dan baru berdampingan, atau onion skin (sisi baru
//! di atas sisi lama dengan opasitas yang bisa digeser).
//!
//! Blob dibaca dan didekode di job latar ([`load`]); render hanya
//! mengunggah tekstur sekali dari piksel yang sudah jadi (tanpa I/O).

use std::path::Path;
use std::sync::Arc;

use eframe::egui;

use super::style::{self, tokens};
use crate::file_viewer::decode::{ImageInfo, RgbaImage, decode_image, fit_within};
use crate::git::diff::{self, BlobRef, BlobSide};
use crate::git::history::DiffRange;

/// Sisi terpanjang gambar yang ditampilkan (piksel).
const MAX_PREVIEW_SIDE: u32 = 2048;

/// Keadaan satu sisi gambar.
#[derive(Clone)]
pub enum ImageState {
    Missing,
    TooLarge,
    Error(String),
    Ready {
        image: Arc<RgbaImage>,
        info: ImageInfo,
        tex: Option<egui::TextureHandle>,
    },
}

/// Satu sisi diff gambar beserta ukuran file aslinya (byte).
#[derive(Clone)]
pub struct ImageSide {
    pub state: ImageState,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageDiffMode {
    SideBySide,
    Onion,
}

/// Diff gambar satu file.
#[derive(Clone)]
pub struct ImageDiff {
    pub old: ImageSide,
    pub new: ImageSide,
    pub mode: ImageDiffMode,
    /// Onion skin: 0 = hanya lama, 1 = hanya baru.
    pub blend: f32,
}

impl std::fmt::Debug for ImageDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageDiff")
            .field("mode", &self.mode)
            .field("old_bytes", &self.old.bytes)
            .field("new_bytes", &self.new.bytes)
            .finish()
    }
}

/// Diff ini perlu tampilan gambar: diff-nya biner dan path-nya gambar.
pub fn wants_image(path: &str, binary: bool) -> bool {
    binary && diff::is_image_path(path)
}

/// Pasangan blob (lama, baru) untuk diff lokal. `None` = sisi itu tidak ada.
pub fn refs_for_source(
    source: super::git_jobs::DiffSource,
) -> Option<(Option<BlobRef>, Option<BlobRef>)> {
    use super::git_jobs::DiffSource;
    match source {
        DiffSource::Worktree => Some((Some(BlobRef::Index), Some(BlobRef::WorkingTree))),
        DiffSource::Staged => Some((Some(BlobRef::Rev("HEAD".into())), Some(BlobRef::Index))),
        DiffSource::Untracked => Some((None, Some(BlobRef::WorkingTree))),
        DiffSource::Conflict => None,
    }
}

/// Pasangan blob (lama, baru) untuk diff rentang revisi.
pub fn refs_for_range(range: &DiffRange) -> (Option<BlobRef>, Option<BlobRef>) {
    match range {
        DiffRange::Commit { hash, parent } => (
            parent.clone().map(BlobRef::Rev),
            Some(BlobRef::Rev(hash.clone())),
        ),
        DiffRange::Between { from, to } => (
            Some(BlobRef::Rev(from.clone())),
            Some(BlobRef::Rev(to.clone())),
        ),
        DiffRange::WorkingTree { from } => {
            (Some(BlobRef::Rev(from.clone())), Some(BlobRef::WorkingTree))
        }
    }
}

fn side(res: Result<BlobSide, crate::git::GitError>) -> ImageSide {
    match res {
        Ok(BlobSide::Missing) => ImageSide {
            state: ImageState::Missing,
            bytes: 0,
        },
        Ok(BlobSide::TooLarge(n)) => ImageSide {
            state: ImageState::TooLarge,
            bytes: n,
        },
        Ok(BlobSide::Bytes(b)) => {
            let bytes = b.len() as u64;
            let state = match decode_image(&b) {
                Ok((img, info)) => ImageState::Ready {
                    image: Arc::new(fit_within(img, MAX_PREVIEW_SIDE)),
                    info,
                    tex: None,
                },
                Err(e) => ImageState::Error(e.to_string()),
            };
            ImageSide { state, bytes }
        }
        Err(e) => ImageSide {
            state: ImageState::Error(super::git_jobs::describe(&e)),
            bytes: 0,
        },
    }
}

/// Baca dan dekode kedua sisi (dipanggil di job latar). `old_path` dipakai
/// untuk sisi lama bila file di-rename.
pub fn load(
    repo: &Path,
    refs: (Option<BlobRef>, Option<BlobRef>),
    path: &str,
    old_path: Option<&str>,
) -> ImageDiff {
    let read = |r: Option<BlobRef>, p: &str| match r {
        Some(r) => side(diff::blob(repo, &r, p)),
        None => side(Ok(BlobSide::Missing)),
    };
    ImageDiff {
        old: read(refs.0, old_path.unwrap_or(path)),
        new: read(refs.1, path),
        mode: ImageDiffMode::SideBySide,
        blend: 0.5,
    }
}

/// Unggah tekstur sisi yang belum punya (sekali per gambar).
fn ensure_texture(ctx: &egui::Context, s: &mut ImageSide, name: &str) {
    if let ImageState::Ready { image, tex, .. } = &mut s.state {
        if tex.is_none() {
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [image.width as usize, image.height as usize],
                &image.pixels,
            );
            *tex = Some(ctx.load_texture(name, color, egui::TextureOptions::LINEAR));
        }
    }
}

fn texture(s: &ImageSide) -> Option<(&egui::TextureHandle, &RgbaImage)> {
    match &s.state {
        ImageState::Ready {
            tex: Some(t),
            image,
            ..
        } => Some((t, image)),
        _ => None,
    }
}

/// Ukuran tampilan: muat di `max`, tidak diperbesar melebihi ukuran asli.
fn fit_size(w: u32, h: u32, max: egui::Vec2) -> egui::Vec2 {
    let size = egui::vec2(w as f32, h as f32);
    let scale = (max.x / size.x).min(max.y / size.y).min(1.0);
    if scale.is_finite() && scale > 0.0 {
        size * scale
    } else {
        size
    }
}

fn paint_checker(ui: &egui::Ui, rect: egui::Rect) {
    let checker = super::file_viewer_ui::checker_texture(ui.ctx());
    let uv = egui::Rect::from_min_max(
        egui::Pos2::ZERO,
        egui::pos2(rect.width() / 16.0, rect.height() / 16.0),
    );
    ui.painter()
        .image(checker.id(), rect, uv, egui::Color32::WHITE);
}

/// UV seluruh tekstur.
fn full_uv() -> egui::Rect {
    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0))
}

/// Keterangan sisi yang tidak bisa ditampilkan.
fn placeholder(s: &ImageSide, is_old: bool) -> Option<String> {
    match &s.state {
        ImageState::Missing => Some(if is_old { "Added" } else { "Deleted" }.to_string()),
        ImageState::TooLarge => Some(format!(
            "Image too large to preview ({} MB)",
            s.bytes.div_ceil(1024 * 1024)
        )),
        ImageState::Error(e) => Some(format!("Cannot show this image: {e}")),
        ImageState::Ready { .. } => None,
    }
}

fn info_line(s: &ImageSide) -> String {
    match &s.state {
        ImageState::Ready { info, .. } => format!(
            "{} × {} px · {}",
            info.width,
            info.height,
            crate::file_viewer::human_size(s.bytes)
        ),
        _ => String::new(),
    }
}

fn render_side(ui: &mut egui::Ui, s: &ImageSide, title: &str, is_old: bool, max: egui::Vec2) {
    let muted = style::theme_muted_text(ui.ctx());
    ui.label(egui::RichText::new(title).strong());
    let info = info_line(s);
    if !info.is_empty() {
        ui.label(
            egui::RichText::new(info)
                .size(tokens::TEXT_SMALL)
                .color(muted),
        );
    }
    ui.add_space(tokens::SPACE_XS);
    if let Some(text) = placeholder(s, is_old) {
        ui.label(egui::RichText::new(text).color(muted));
        return;
    }
    if let Some((tex, img)) = texture(s) {
        let size = fit_size(img.width, img.height, max);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        paint_checker(ui, rect);
        ui.painter()
            .image(tex.id(), rect, full_uv(), egui::Color32::WHITE);
    }
}

/// Render diff gambar.
pub fn render_image_diff(ui: &mut egui::Ui, d: &mut ImageDiff) {
    ensure_texture(ui.ctx(), &mut d.old, "git_image_diff_old");
    ensure_texture(ui.ctx(), &mut d.new, "git_image_diff_new");
    let both = texture(&d.old).is_some() && texture(&d.new).is_some();
    ui.horizontal(|ui| {
        ui.selectable_value(&mut d.mode, ImageDiffMode::SideBySide, "Side by side");
        ui.add_enabled_ui(both, |ui| {
            ui.selectable_value(&mut d.mode, ImageDiffMode::Onion, "Onion skin");
        });
        if d.mode == ImageDiffMode::Onion && both {
            ui.add_space(tokens::SPACE_MD);
            ui.label("Old");
            ui.add(egui::Slider::new(&mut d.blend, 0.0..=1.0).show_value(false));
            ui.label("New");
        }
    });
    ui.add_space(tokens::SPACE_SM);
    if d.mode == ImageDiffMode::Onion && both {
        let max = egui::vec2(
            ui.available_width(),
            (ui.available_height() - 40.0).max(80.0),
        );
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "Before: {}   After: {}",
                    info_line(&d.old),
                    info_line(&d.new)
                ))
                .size(tokens::TEXT_SMALL)
                .color(style::theme_muted_text(ui.ctx())),
            );
        });
        if let (Some((ot, oi)), Some((nt, ni))) = (texture(&d.old), texture(&d.new)) {
            // Bingkai mengikuti gambar terbesar; keduanya di tengah bingkai.
            let w = oi.width.max(ni.width);
            let h = oi.height.max(ni.height);
            let frame = fit_size(w, h, max);
            let scale = frame.x / w as f32;
            let (rect, _) = ui.allocate_exact_size(frame, egui::Sense::hover());
            paint_checker(ui, rect);
            let at = |img: &RgbaImage| {
                egui::Rect::from_center_size(
                    rect.center(),
                    egui::vec2(img.width as f32, img.height as f32) * scale,
                )
            };
            let a = d.blend.clamp(0.0, 1.0);
            let painter = ui.painter();
            painter.image(
                ot.id(),
                at(oi),
                full_uv(),
                egui::Color32::WHITE.gamma_multiply(1.0 - a),
            );
            painter.image(
                nt.id(),
                at(ni),
                full_uv(),
                egui::Color32::WHITE.gamma_multiply(a),
            );
        }
        return;
    }
    let half = (ui.available_width() - tokens::SPACE_MD) / 2.0;
    let max = egui::vec2(half.max(40.0), (ui.available_height() - 60.0).max(80.0));
    ui.columns(2, |cols| {
        render_side(&mut cols[0], &d.old, "Before", true, max);
        render_side(&mut cols[1], &d.new, "After", false, max);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_egui::git_jobs::DiffSource;

    #[test]
    fn image_job_only_for_images() {
        assert!(wants_image("assets/logo.png", true));
        assert!(wants_image("a/B.JPG", true));
        assert!(!wants_image("assets/logo.png", false));
        assert!(!wants_image("icon.svg", true));
        assert!(!wants_image("data.bin", true));
    }

    #[test]
    fn refs_per_view() {
        assert_eq!(
            refs_for_source(DiffSource::Untracked),
            Some((None, Some(BlobRef::WorkingTree)))
        );
        assert_eq!(refs_for_source(DiffSource::Conflict), None);
        let root = DiffRange::Commit {
            hash: "h".into(),
            parent: None,
        };
        assert_eq!(
            refs_for_range(&root),
            (None, Some(BlobRef::Rev("h".into())))
        );
    }

    #[test]
    fn placeholders_for_missing_and_large() {
        let missing = ImageSide {
            state: ImageState::Missing,
            bytes: 0,
        };
        assert_eq!(placeholder(&missing, true).as_deref(), Some("Added"));
        assert_eq!(placeholder(&missing, false).as_deref(), Some("Deleted"));
        let big = ImageSide {
            state: ImageState::TooLarge,
            bytes: 21 * 1024 * 1024,
        };
        assert_eq!(
            placeholder(&big, false).as_deref(),
            Some("Image too large to preview (21 MB)")
        );
    }
}
