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
//!
//! Lisensi kode asal (`appkit.rs` sebagian besar salinan langsung):
//!
//! ```text
//! MIT License
//!
//! Copyright (c) 2026 Carmine Paolino
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.
//! ```

use std::sync::atomic::{AtomicU32, Ordering};

use eframe::egui;

#[cfg(target_os = "macos")]
mod appkit;
mod glass;

pub use glass::{sync as sync_glass, translucent as glass_translucent};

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
/// Tampilan gelap/terang sistem dibaca langsung dari OS (`None` bila tidak
/// tersedia di platform ini; pemanggil lalu memakai `ctx.system_theme()`).
pub fn os_prefers_dark() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        Some(appkit::os_prefers_dark())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub fn integrated_title_bar() -> bool {
    cfg!(target_os = "macos") && crate::window_egui::phone_sim::size().is_none()
}

/// Tambahkan opsi jendela untuk title bar terintegrasi. Di luar macOS
/// `viewport` dikembalikan apa adanya.
pub fn apply_viewport(viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
    if integrated_title_bar() {
        viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            // Selalu dibuat dengan alpha supaya Liquid Glass bisa dinyalakan
            // tanpa restart; `glass::sync` membuat jendela opak lagi saat mati.
            .with_transparent(true)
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

/// Id penyimpanan nomor jendela viewport di `ctx.data`.
#[cfg(target_os = "macos")]
fn window_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new("tabular-window-chrome").with(ctx.viewport_id())
}

/// Tengahkan traffic lights secara vertikal di header setinggi
/// `header_height` point egui (ikut zoom). Panggil setiap frame: AppKit
/// mengembalikan posisi tombol saat layout ulang (resize, zoom). Hanya untuk
/// viewport root; tidak melakukan apa pun saat layar penuh dan di luar macOS.
pub fn align_traffic_lights(frame: &eframe::Frame, ctx: &egui::Context, header_height: f32) {
    #[cfg(target_os = "macos")]
    {
        if ctx.viewport_id() != egui::ViewportId::ROOT {
            return;
        }
        if let Some(number) = appkit::window_number(frame) {
            // Di luar closure: closure memegang lock context.
            let id = window_id(ctx);
            ctx.data_mut(|data| data.insert_temp(id, number));
        }
        if !is_fullscreen(ctx) {
            appkit::align(
                frame,
                f64::from(header_height * ctx.zoom_factor()),
                BUTTON_LEFT,
            );
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (frame, ctx, header_height);
}

/// Jadikan `rect` area drag jendela: tekan lalu geser memindah jendela,
/// double-click mengikuti setelan sistem. Daftarkan sebelum widget lain di
/// header supaya klik pada widget tetap milik widget itu. Tidak melakukan apa
/// pun di luar macOS dan saat layar penuh.
pub fn drag_area(ui: &mut egui::Ui, rect: egui::Rect) {
    if !integrated_title_bar() || is_fullscreen(ui.ctx()) {
        return;
    }
    let response = ui.interact(
        rect,
        ui.id().with("tabular-titlebar-drag"),
        egui::Sense::click_and_drag(),
    );
    // Klik cepat bisa ditekan dan dilepas dalam satu pass.
    let (pressed, down) = ui.input(|input| {
        (
            input.pointer.primary_pressed(),
            input.pointer.primary_down(),
        )
    });
    // Widget klik-saja (tombol menu) di atas area drag tetap membuat egui
    // melaporkan area ini sebagai target drag; jangan memulai drag bila klik
    // milik widget lain.
    let other_widget = ui
        .ctx()
        .viewport(|vp| vp.hits.click.is_some_and(|w| w.id != response.id));
    if pressed
        && !other_widget
        && (response.is_pointer_button_down_on() || response.clicked())
        && title_bar_press(ui.ctx(), down)
    {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

/// Teruskan klik header ke AppKit; `true` bila pemanggil masih perlu `StartDrag`.
#[cfg(target_os = "macos")]
fn title_bar_press(ctx: &egui::Context, down: bool) -> bool {
    appkit::record_presses();
    let id = window_id(ctx);
    appkit::title_bar_press(ctx.data(|data| data.get_temp(id)), down)
}

#[cfg(not(target_os = "macos"))]
fn title_bar_press(_ctx: &egui::Context, down: bool) -> bool {
    down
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

    /// Dua pass egui di atas header berisi area drag dan satu tombol di
    /// atasnya; pass kedua menekan tombol mouse di `press`. `true` bila
    /// pass kedua mengirim `StartDrag`.
    fn press_starts_drag(press: egui::Pos2) -> bool {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 100.0));
        let header = |ui: &mut egui::Ui| {
            let rect = ui.max_rect();
            drag_area(ui, rect);
            ui.put(
                egui::Rect::from_min_size(egui::pos2(100.0, 10.0), egui::vec2(60.0, 20.0)),
                egui::Button::new("File"),
            );
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut first = ctx.run_ui(input(vec![egui::Event::PointerMoved(press)]), header);
        first.textures_delta.clear();
        let mut second = ctx.run_ui(
            input(vec![egui::Event::PointerButton {
                pos: press,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }]),
            header,
        );
        second.textures_delta.clear();
        second
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| {
                v.commands
                    .iter()
                    .any(|c| matches!(c, egui::ViewportCommand::StartDrag))
            })
    }

    #[test]
    fn pressing_a_button_in_the_header_does_not_drag_the_window() {
        assert!(!press_starts_drag(egui::pos2(130.0, 20.0)));
    }

    #[test]
    fn pressing_empty_header_space_drags_the_window_on_macos() {
        assert_eq!(
            press_starts_drag(egui::pos2(300.0, 20.0)),
            cfg!(target_os = "macos")
        );
    }

    #[test]
    fn drag_area_without_input_starts_no_drag() {
        let ctx = egui::Context::default();
        let output = ctx.run_ui(Default::default(), |ui| {
            let rect = ui.max_rect();
            drag_area(ui, rect);
        });
        let mut output = output;
        output.textures_delta.clear();
        let root = output.viewport_output.get(&egui::ViewportId::ROOT);
        // egui sendiri mengirim `SetTheme` di frame pertama; yang diuji hanya
        // bahwa tanpa klik tidak ada drag jendela.
        assert!(root.is_none_or(|v| {
            !v.commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::StartDrag))
        }));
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
        assert_eq!(v.transparent, expected.map(|b| !b));
    }
}
