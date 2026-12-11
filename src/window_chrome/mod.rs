//! Title bar terintegrasi macOS: tombol jendela (traffic lights) berada di
//! dalam baris menu Tabular, bukan di title bar abu-abu terpisah.
//!
//! Jendela dibuka dengan content view penuh dan title bar tersembunyi
//! ([`apply_viewport`]); setiap frame tombol bawaan AppKit dipindah ke tengah
//! header setinggi [`HEADER_HEIGHT`] point. Di luar macOS semua fungsi di sini
//! tidak mengubah apa pun.
//!
//! Diporting dari `fastframe-titlebar` v0.19.0
//! (<https://github.com/crmne/fastframe>), Copyright (c) Carmine Paolino,
//! lisensi MIT, dipangkas khusus macOS dan disesuaikan ke eframe 0.36.

use std::sync::atomic::{AtomicU32, Ordering};

use eframe::egui;

/// Tinggi header (baris menu) dalam point egui; ikut skala zoom egui.
pub const HEADER_HEIGHT: f32 = 38.0;

/// Lebar area traffic lights dalam point AppKit sebelum sempat diukur: tiga
/// tombol mulai 16 point dari tepi, berjarak 20, ditambah margin.
pub const TRAFFIC_LIGHTS_WIDTH: f32 = 84.0;

/// Tepi kiri tombol close dalam point AppKit.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const BUTTON_LEFT: f64 = 16.0;
/// Jarak antar tepi kiri tombol bila jarak AppKit tidak terbaca (macOS 26+
/// memakai 23).
const BUTTON_SPACING: f64 = 20.0;
/// Ruang antara tepi kanan tombol zoom dan isi header, dalam point AppKit.
const MARGIN: f64 = 14.0;
/// Tinggi tombol traffic lights AppKit dalam point.
const BUTTON_HEIGHT: f32 = 14.0;

/// Lebar traffic lights hasil pengukuran terakhir (bit `f32`); nol bila belum.
static MEASURED_WIDTH: AtomicU32 = AtomicU32::new(0);

/// `true` bila title bar terintegrasi dipakai (hanya macOS).
pub fn integrated_title_bar() -> bool {
    cfg!(target_os = "macos")
}

/// Tambahkan opsi jendela untuk title bar terintegrasi. Di luar macOS
/// `viewport` dikembalikan apa adanya.
pub fn apply_viewport(viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
    if integrated_title_bar() {
        viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
    } else {
        viewport
    }
}

/// Ruang di kiri header untuk traffic lights, dalam point egui. Nol di luar
/// macOS dan saat layar penuh (tombolnya hilang). Tidak ikut zoom egui.
pub fn traffic_light_inset(ctx: &egui::Context) -> f32 {
    let fullscreen = is_fullscreen(ctx);
    inset(
        integrated_title_bar(),
        fullscreen,
        ctx.zoom_factor(),
        width(),
    )
}

/// Tinggi header pada zoom saat ini, dibulatkan agar tombol jatuh di piksel utuh.
pub fn header_height(ctx: &egui::Context) -> f32 {
    snap_bar_height(HEADER_HEIGHT, ctx.zoom_factor())
}

fn is_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|input| input.viewport().fullscreen.unwrap_or(false))
}

fn inset(on_macos: bool, fullscreen: bool, zoom: f32, width: f32) -> f32 {
    if on_macos && !fullscreen {
        width / zoom
    } else {
        0.0
    }
}

/// Lebar traffic lights terakhir yang terukur, atau [`TRAFFIC_LIGHTS_WIDTH`].
fn width() -> f32 {
    match f32::from_bits(MEASURED_WIDTH.load(Ordering::Relaxed)) {
        measured if measured > 0.0 => measured,
        _ => TRAFFIC_LIGHTS_WIDTH,
    }
}

/// Simpan lebar traffic lights dari tepi kanan tombol zoom (`zoom_right`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn record_measured_width(zoom_right: f64) {
    let width = (zoom_right + MARGIN) as f32;
    MEASURED_WIDTH.store(width.to_bits(), Ordering::Relaxed);
}

/// `bar` disesuaikan supaya ruang di atas dan bawah tombol 14 point adalah
/// bilangan bulat point jendela pada `zoom`.
fn snap_bar_height(bar: f32, zoom: f32) -> f32 {
    let room = ((bar * zoom - BUTTON_HEIGHT) / 2.0).round().max(0.0);
    (2.0 * room + BUTTON_HEIGHT) / zoom
}

/// Posisi tombol ke-`index` (close, minimize, zoom) dalam bar setinggi `bar`,
/// dengan origin di bawah (koordinat AppKit).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn button_origin(
    index: usize,
    left: f64,
    bar: f64,
    button_height: f64,
    spacing: f64,
) -> (f64, f64) {
    (left + index as f64 * spacing, (bar - button_height) / 2.0)
}

/// Jarak tepi kiri tombol close dan minimize sebagaimana diatur AppKit, atau
/// [`BUTTON_SPACING`] bila tidak berdampingan.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn spacing(close: Option<f64>, minimize: Option<f64>) -> f64 {
    match (close, minimize) {
        (Some(close), Some(minimize)) if minimize > close => minimize - close,
        _ => BUTTON_SPACING,
    }
}

/// Aksi double-click title bar dari System Settings (Desktop & Dock).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DoubleClick {
    Zoom,
    Fill,
    Minimize,
    Nothing,
}

/// Baca `AppleActionOnDoubleClick` (Zoom disimpan sebagai `Maximize`), dengan
/// fallback ke `AppleMiniaturizeOnDoubleClick` lama bila belum diset. Nilai
/// yang tidak dikenal berarti tidak melakukan apa-apa.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_double_click(action: Option<&str>, legacy_minimize: bool) -> DoubleClick {
    match action {
        Some("Maximize") => DoubleClick::Zoom,
        Some("Fill") => DoubleClick::Fill,
        Some("Minimize") => DoubleClick::Minimize,
        Some(_) => DoubleClick::Nothing,
        None if legacy_minimize => DoubleClick::Minimize,
        None => DoubleClick::Zoom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inset_is_zero_in_full_screen() {
        assert_eq!(inset(true, true, 1.0, 84.0), 0.0);
        assert_eq!(inset(false, false, 1.0, 84.0), 0.0);
        assert_eq!(inset(true, false, 1.0, 90.0), 90.0);
    }

    #[test]
    fn inset_ignores_egui_zoom() {
        assert_eq!(inset(true, false, 2.0, 84.0), 42.0);
    }

    #[test]
    fn buttons_are_centred_in_the_header() {
        assert_eq!(button_origin(0, 16.0, 38.0, 14.0, 20.0), (16.0, 12.0));
        assert_eq!(button_origin(2, 16.0, 38.0, 14.0, 23.0), (62.0, 12.0));
    }

    #[test]
    fn spacing_follows_appkit() {
        assert_eq!(spacing(Some(9.0), Some(32.0)), 23.0);
        assert_eq!(spacing(Some(7.0), Some(27.0)), 20.0);
        assert_eq!(spacing(None, Some(27.0)), 20.0);
        assert_eq!(spacing(Some(27.0), Some(27.0)), 20.0);
    }

    #[test]
    fn bar_height_lands_on_whole_points() {
        assert_eq!(snap_bar_height(38.0, 1.0), 38.0);
        // ruang 11.5 dibulatkan menjadi 12
        assert_eq!(snap_bar_height(37.0, 1.0), 38.0);
        assert_eq!(snap_bar_height(38.0, 2.0) * 2.0, 76.0);
    }

    #[test]
    fn double_click_setting_parses() {
        assert_eq!(
            parse_double_click(Some("Maximize"), false),
            DoubleClick::Zoom
        );
        assert_eq!(parse_double_click(Some("Fill"), false), DoubleClick::Fill);
        assert_eq!(
            parse_double_click(Some("Minimize"), false),
            DoubleClick::Minimize
        );
        assert_eq!(
            parse_double_click(Some("Future"), false),
            DoubleClick::Nothing
        );
        assert_eq!(parse_double_click(None, true), DoubleClick::Minimize);
        assert_eq!(parse_double_click(None, false), DoubleClick::Zoom);
    }

    #[test]
    fn viewport_flags_only_on_macos() {
        let v = apply_viewport(egui::ViewportBuilder::default());
        let expected = if cfg!(target_os = "macos") {
            Some(false)
        } else {
            None
        };
        assert_eq!(v.titlebar_shown, expected);
        assert_eq!(v.title_shown, expected);
        assert_eq!(v.fullsize_content_view, expected.map(|b| !b));
    }
}
