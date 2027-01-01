pub use crate::config::UiModePreference;
use eframe::egui;

const TOUCH_FIRST: &str = "device_touch_first";

/// Jari adalah alat utama: OS mobile, atau pengguna memilih mode Touch. Berbeda dari
/// `is_touch`, nilainya tidak berkedip saat layar sentuh di laptop sesekali disentuh,
/// jadi aman untuk mengubah arti gestur (geser = gulir).
pub fn is_touch_first(preference: UiModePreference) -> bool {
    match preference {
        UiModePreference::Desktop => false,
        UiModePreference::TouchTablet => true,
        UiModePreference::Auto => {
            cfg!(any(target_os = "ios", target_os = "android"))
                || super::phone_sim::size().is_some()
        }
    }
}

/// Simpan hasil [`is_touch_first`] untuk widget yang tidak memegang `Tabular`.
pub fn publish_touch_first(ctx: &egui::Context, touch: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(TOUCH_FIRST), touch));
}

pub fn touch_first(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::new(TOUCH_FIRST)).unwrap_or(false))
}

/// Sense untuk sel, baris, dan tab yang bisa diseret dengan mouse. Dengan jari, seretan
/// harus sampai ke `ScrollArea`, jadi widget hanya menerima ketukan kecuali `drag`.
pub fn item_sense(ctx: &egui::Context, drag: bool) -> egui::Sense {
    if touch_first(ctx) && !drag {
        egui::Sense::click()
    } else {
        egui::Sense::click_and_drag()
    }
}

/// Di bawah lebar ini deretan menu dan alat tidak muat dengan target sentuh.
pub const COLLAPSED_WIDTH: f32 = 700.0;
/// Di bawah lebar ini activity bar pindah ke bawah (Slide Over, Split View 1/3).
pub const BOTTOM_BAR_WIDTH: f32 = 500.0;

/// Menu, switcher project, dan alat diringkas: jendela sempit di layar sentuh.
pub fn collapsed_chrome(ctx: &egui::Context) -> bool {
    phone(ctx) || (touch_first(ctx) && ctx.content_rect().width() < COLLAPSED_WIDTH)
}

/// Sisi pendek layar ponsel (pt); iPad mini pun 744.
const PHONE_SIDE: f32 = 500.0;

/// Ponsel, atau jendela iPad sekecil ponsel. Tinggi memakai layar penuh, bukan
/// `content_rect`, supaya keyboard layar tidak membuat iPad lanskap dianggap ponsel.
pub fn phone(ctx: &egui::Context) -> bool {
    let width = ctx.content_rect().width();
    touch_first(ctx) && width.min(ctx.viewport_rect().height()) < PHONE_SIDE
}

/// Layar terlalu sempit untuk dua panel berdampingan: sidebar dan panel AI menutupi isi
/// tab seperti halaman tersendiri, bukan menjepitnya. Ponsel lanskap termasuk: lebarnya
/// cukup, tetapi rail, sidebar, dan tab bar menyisakan terlalu sedikit untuk editor.
pub fn single_pane(ctx: &egui::Context) -> bool {
    collapsed_chrome(ctx)
}

/// Activity bar berada di bawah (bukan rail kiri).
pub fn bottom_bar(ctx: &egui::Context) -> bool {
    collapsed_chrome(ctx) && ctx.content_rect().width() < BOTTOM_BAR_WIDTH
}

/// Baris alat yang lebih lebar dari layar ponsel digulir menyamping; di layar lebar
/// digambar langsung. Kelompok kanannya memakai [`trailing_layout`].
pub fn scroll_row<R>(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if !collapsed_chrome(ui.ctx()) {
        return add(ui);
    }
    egui::ScrollArea::horizontal()
        .id_salt(id)
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, add)
        .inner
}

/// Layout kelompok di ujung kanan sebuah baris. Rata kanan di dalam baris yang digulir
/// akan menimpa isi di kirinya, jadi di sana kelompok itu menyambung dari kiri.
pub fn trailing_layout(ctx: &egui::Context) -> egui::Layout {
    if collapsed_chrome(ctx) {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::right_to_left(egui::Align::Center)
    }
}

/// Lebar tata letak tab alat (tes, audit, Git, DBA, …) yang dirancang berkolom.
const TOOL_TAB_WIDTH: f32 = 680.0;

/// Di ponsel tegak tab alat digambar selebar [`TOOL_TAB_WIDTH`] dan digeser menyamping,
/// daripada kolom dan tombolnya terpotong tanpa bisa dijangkau.
pub fn wide_body(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let size = ui.available_size();
    if !collapsed_chrome(ui.ctx()) || size.x >= TOOL_TAB_WIDTH {
        add(ui);
        return;
    }
    egui::ScrollArea::horizontal()
        .id_salt("wide_body")
        .auto_shrink(false)
        .show(ui, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(TOOL_TAB_WIDTH, size.y), egui::Sense::hover());
            let mut body = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            add(&mut body);
        });
}

/// iPad tegak: sidebar masih muat di samping editor, tetapi tidak bersama panel AI.
pub fn one_side_panel(ctx: &egui::Context) -> bool {
    touch_first(ctx) && ctx.content_rect().width() < 1000.0
}

/// Ponsel lanskap dengan keyboard layar terbuka: menu dan rail disembunyikan dulu.
pub fn typing_only(ctx: &egui::Context) -> bool {
    let screen = ctx.viewport_rect();
    phone(ctx) && screen.width() > screen.height() && crate::touch_input::keyboard_visible(ctx)
}

/// Ruang di tepi bawah yang dipakai activity bar; kartu yang melayang di sudut bawah
/// dinaikkan sebesar ini supaya tidak menutupinya.
pub fn bottom_inset(ctx: &egui::Context) -> f32 {
    if bottom_bar(ctx) && !crate::touch_input::keyboard_visible(ctx) {
        super::activity_bar::BOTTOM_BAR_HEIGHT
    } else {
        0.0
    }
}

const PANE_COVERED: &str = "device_pane_covered";

/// Sidebar atau panel AI sedang menutupi isi tab. Kartu melayang milik editor (toolbar,
/// picker koneksi) satu layer dengannya, jadi harus tidak digambar.
pub fn publish_pane_covered(ctx: &egui::Context, covered: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(PANE_COVERED), covered));
}

pub fn pane_covered(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::new(PANE_COVERED)).unwrap_or(false))
}

/// Gambar `add` di atas sisa area `root_ui`. Layer-nya di atas panel tetapi di bawah
/// jendela dan dialog; isi di bawahnya tetap digambar dengan lebar normal.
pub fn full_pane(id: &str, root_ui: &egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let rect = root_ui.available_rect_before_wrap();
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(root_ui.ctx(), |ui| {
            // Warna chrome bisa tembus (kaca); isi tab di bawahnya tidak boleh terlihat.
            ui.painter().rect_filled(
                rect,
                0.0,
                super::style::content_background(ui.ctx()).to_opaque(),
            );
            let mut pane = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            pane.set_clip_rect(rect);
            add(&mut pane);
            ui.allocate_rect(rect, egui::Sense::hover());
        });
}

/// `(sidebar, panel AI)` yang boleh terbuka bila hanya satu yang muat.
pub fn exclusive_panels(before: (bool, bool), now: (bool, bool)) -> (bool, bool) {
    match now {
        (true, true) if before.1 => (true, false),
        (true, true) => (false, true),
        _ => now,
    }
}

/// Tebal area seret pemisah yang digambar setebal `drawn`.
pub fn grab_width(ctx: &egui::Context, drawn: f32) -> f32 {
    if touch_first(ctx) {
        drawn.max(28.0)
    } else {
        drawn
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceUiMetrics {
    /// True when running in touch/tablet optimized mode
    pub is_touch: bool,
    /// True when screen width is constrained (e.g. tablet portrait or small window)
    pub is_compact_screen: bool,
    /// Screen width in logical points
    pub screen_width: f32,
    /// Screen height in logical points
    pub screen_height: f32,
    /// Minimum touch/interact target size (Apple HIG & Material minimum is 44pt for touch)
    pub min_touch_size: egui::Vec2,
    /// Button internal padding
    pub button_padding: egui::Vec2,
    /// Body font size
    pub font_body_size: f32,
    /// Monospace / editor font size
    pub font_monospace_size: f32,
    /// Heading font size
    pub font_heading_size: f32,
    /// Row height in data table / spreadsheet
    pub table_row_height: f32,
    /// Item height in sidebar trees (connections, tables, folders)
    pub sidebar_item_height: f32,
    /// Tab button height in top bars
    pub tab_button_height: f32,
    /// Scrollbar width
    pub scrollbar_width: f32,
    /// Extra margin/spacing around major panels
    pub panel_margin: egui::Margin,
}

impl Default for DeviceUiMetrics {
    fn default() -> Self {
        Self::desktop(1280.0, 800.0)
    }
}

impl DeviceUiMetrics {
    pub fn desktop(width: f32, height: f32) -> Self {
        Self {
            is_touch: false,
            is_compact_screen: width < 900.0,
            screen_width: width,
            screen_height: height,
            min_touch_size: egui::vec2(28.0, 26.0),
            button_padding: egui::vec2(12.0, 6.0),
            font_body_size: 14.0,
            font_monospace_size: 13.0,
            font_heading_size: 18.0,
            table_row_height: 28.0,
            sidebar_item_height: 28.0,
            tab_button_height: 32.0,
            scrollbar_width: 7.0,
            panel_margin: egui::Margin::same(6),
        }
    }

    pub fn touch_tablet(width: f32, height: f32) -> Self {
        Self {
            is_touch: true,
            is_compact_screen: width < 960.0,
            screen_width: width,
            screen_height: height,
            min_touch_size: egui::vec2(44.0, 40.0),
            button_padding: egui::vec2(12.0, 8.0),
            font_body_size: 14.5,
            font_monospace_size: 13.5,
            font_heading_size: 18.0,
            table_row_height: 36.0,
            sidebar_item_height: 36.0,
            tab_button_height: 40.0,
            scrollbar_width: 12.0,
            panel_margin: egui::Margin::same(8),
        }
    }

    /// Compute device metrics based on current context and user preference
    pub fn compute(ctx: &egui::Context, preference: UiModePreference) -> Self {
        let screen_rect = ctx
            .input(|i| i.raw.screen_rect)
            .unwrap_or(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1024.0, 768.0),
            ));
        let width = screen_rect.width();
        let height = screen_rect.height();

        let is_mobile_os = cfg!(target_os = "ios")
            || cfg!(target_os = "android")
            || super::phone_sim::size().is_some();

        let touch_detected = ctx.input(|i| {
            // Check if any touch events occurred or if raw touch inputs exist
            !i.events.is_empty()
                && i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Touch { .. }))
        });

        let is_touch = match preference {
            UiModePreference::Desktop => false,
            UiModePreference::TouchTablet => true,
            UiModePreference::Auto => {
                is_mobile_os || touch_detected || (width <= 820.0 && height >= 1000.0)
            }
        };

        if is_touch {
            Self::touch_tablet(width, height)
        } else {
            Self::desktop(width, height)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_first_follows_the_preference() {
        assert!(!is_touch_first(UiModePreference::Desktop));
        assert!(is_touch_first(UiModePreference::TouchTablet));
        assert_eq!(
            is_touch_first(UiModePreference::Auto),
            cfg!(any(target_os = "ios", target_os = "android"))
        );
    }

    /// Jalankan satu frame sentuh seukuran `size` dan nilai tata letaknya di dalamnya.
    fn on_screen<R>(size: egui::Vec2, check: impl Fn(&egui::Context) -> R) -> R {
        let ctx = egui::Context::default();
        publish_touch_first(&ctx, true);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut out = None;
        let mut full = ctx.run_ui(input, |ui| out = Some(check(ui.ctx())));
        full.textures_delta.clear();
        out.expect("one frame")
    }

    #[test]
    fn phones_and_narrow_windows_use_one_pane() {
        // (ukuran, ponsel, satu panel, activity bar di bawah)
        for (w, h, is_phone, single, bottom) in [
            (393.0, 852.0, true, true, true),
            (852.0, 393.0, true, true, false),
            (320.0, 1180.0, true, true, true),
            (600.0, 1180.0, false, true, false),
            (820.0, 1180.0, false, false, false),
            (1180.0, 820.0, false, false, false),
        ] {
            let got = on_screen(egui::vec2(w, h), |ctx| {
                (phone(ctx), single_pane(ctx), bottom_bar(ctx))
            });
            assert_eq!(got, (is_phone, single, bottom), "{w}x{h}");
        }
        let ctx = egui::Context::default();
        assert!(!single_pane(&ctx), "a mouse-first window never switches");
    }

    #[test]
    fn touch_leaves_drags_to_the_scroll_area() {
        let ctx = egui::Context::default();
        assert!(item_sense(&ctx, false).senses_drag());
        assert_eq!(grab_width(&ctx, 6.0), 6.0);
        publish_touch_first(&ctx, true);
        assert!(!item_sense(&ctx, false).senses_drag());
        assert!(item_sense(&ctx, true).senses_drag());
        assert_eq!(grab_width(&ctx, 6.0), 28.0);
    }

    #[test]
    fn the_panel_opened_last_wins() {
        assert_eq!(exclusive_panels((true, false), (true, true)), (false, true));
        assert_eq!(exclusive_panels((false, true), (true, true)), (true, false));
        assert_eq!(
            exclusive_panels((false, true), (false, true)),
            (false, true)
        );
        assert_eq!(
            exclusive_panels((true, false), (false, false)),
            (false, false)
        );
    }
}
