use crate::config::AppTheme;
use eframe::egui;

pub fn dark_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    let panel = egui::Color32::from_rgb(24, 25, 32);
    let bg = egui::Color32::from_rgb(18, 19, 24);
    let text = egui::Color32::from_rgb(226, 232, 240);
    let widget_bg = egui::Color32::from_rgb(38, 41, 52);
    let widget_bg_hovered = egui::Color32::from_rgb(52, 56, 70);
    let widget_bg_active = egui::Color32::from_rgb(67, 72, 90);
    let border_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(55, 59, 74));

    v.override_text_color = Some(text);
    v.window_fill = bg;
    v.panel_fill = panel;
    v.faint_bg_color = egui::Color32::from_rgb(30, 32, 42);
    v.extreme_bg_color = egui::Color32::from_rgb(15, 16, 20);
    // Latar semua text box; sedikit lebih terang dari panel agar terbaca sebagai field.
    v.text_edit_bg_color = Some(egui::Color32::from_rgb(30, 31, 36));

    v.widgets.noninteractive.bg_fill = panel;
    v.widgets.noninteractive.weak_bg_fill = panel;
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, text);

    v.widgets.inactive.bg_fill = widget_bg;
    v.widgets.inactive.weak_bg_fill = widget_bg;
    v.widgets.inactive.bg_stroke = border_stroke;
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, text);

    v.widgets.hovered.bg_fill = widget_bg_hovered;
    v.widgets.hovered.weak_bg_fill = widget_bg_hovered;
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(82, 86, 110));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);

    v.widgets.active.bg_fill = widget_bg_active;
    v.widgets.active.weak_bg_fill = widget_bg_active;
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(98, 103, 130));
    v.widgets.active.fg_stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);

    v.widgets.open.bg_fill = widget_bg_active;
    v.widgets.open.weak_bg_fill = widget_bg_active;
    v.widgets.open.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(98, 103, 130));
    v.widgets.open.fg_stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);

    v.selection.bg_fill = egui::Color32::from_rgb(255, 0, 0);
    v.selection.stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
    v
}

pub fn light_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::light();
    let panel = egui::Color32::from_rgb(248, 250, 252);
    let bg = egui::Color32::from_rgb(255, 255, 255);
    let text = egui::Color32::from_rgb(15, 23, 42);
    let widget_bg = egui::Color32::from_rgb(241, 245, 249);
    let widget_bg_hovered = egui::Color32::from_rgb(226, 232, 240);
    let widget_bg_active = egui::Color32::from_rgb(203, 213, 225);
    let border_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(203, 213, 225));

    v.override_text_color = Some(text);
    v.window_fill = bg;
    v.panel_fill = panel;
    v.faint_bg_color = egui::Color32::from_rgb(241, 245, 249);
    v.extreme_bg_color = egui::Color32::from_rgb(255, 255, 255);
    v.text_edit_bg_color = Some(egui::Color32::from_rgb(255, 255, 255));

    v.widgets.noninteractive.bg_fill = panel;
    v.widgets.noninteractive.weak_bg_fill = panel;
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, text);

    v.widgets.inactive.bg_fill = widget_bg;
    v.widgets.inactive.weak_bg_fill = widget_bg;
    v.widgets.inactive.bg_stroke = border_stroke;
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, text);

    v.widgets.hovered.bg_fill = widget_bg_hovered;
    v.widgets.hovered.weak_bg_fill = widget_bg_hovered;
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(148, 163, 184));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, text);

    v.widgets.active.bg_fill = widget_bg_active;
    v.widgets.active.weak_bg_fill = widget_bg_active;
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(100, 116, 139));
    v.widgets.active.fg_stroke = egui::Stroke::new(1.0, text);

    v.widgets.open.bg_fill = widget_bg_active;
    v.widgets.open.weak_bg_fill = widget_bg_active;
    v.widgets.open.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(100, 116, 139));
    v.widgets.open.fg_stroke = egui::Stroke::new(1.0, text);

    v.selection.bg_fill = egui::Color32::from_rgb(255, 0, 0);
    v.selection.stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
    v
}

pub fn light_soft_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::light();
    let bg = egui::Color32::from_rgb(245, 242, 238);
    let panel = egui::Color32::from_rgb(237, 233, 227);
    let text = egui::Color32::from_rgb(55, 50, 45);
    let widget_bg = egui::Color32::from_rgb(230, 226, 219);
    let widget_bg_hovered = egui::Color32::from_rgb(218, 213, 205);
    let widget_bg_open = egui::Color32::from_rgb(210, 205, 197);

    v.override_text_color = Some(text);
    v.window_fill = bg;
    v.panel_fill = panel;
    v.faint_bg_color = egui::Color32::from_rgb(240, 237, 232);
    v.extreme_bg_color = egui::Color32::from_rgb(255, 252, 248);
    v.text_edit_bg_color = Some(egui::Color32::from_rgb(255, 252, 248));

    v.widgets.noninteractive.bg_fill = panel;
    v.widgets.noninteractive.weak_bg_fill = panel;
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, text);

    v.widgets.inactive.bg_fill = widget_bg;
    v.widgets.inactive.weak_bg_fill = widget_bg;

    v.widgets.hovered.bg_fill = widget_bg_hovered;
    v.widgets.hovered.weak_bg_fill = widget_bg_hovered;

    v.widgets.active.bg_fill = widget_bg_open;
    v.widgets.active.weak_bg_fill = widget_bg_open;

    v.widgets.open.bg_fill = widget_bg_open;
    v.widgets.open.weak_bg_fill = widget_bg_open;

    v.selection.bg_fill = egui::Color32::from_rgb(255, 0, 0);
    v.window_stroke = egui::Stroke::NONE;
    v
}

fn theme_visuals(theme: AppTheme) -> egui::Visuals {
    if let Some(user) = user_theme() {
        return user_theme_visuals(&user);
    }
    match theme {
        AppTheme::Dark => dark_visuals(),
        AppTheme::Light => light_visuals(),
        AppTheme::LightSoft => light_soft_visuals(),
    }
}

// ── Tema buatan user ─────────────────────────────────────────────────────────
// Satu tema aktif per proses (seperti status Liquid Glass), dipasang
// `user_theme_ui` setelah file-nya dimuat di latar. Saat terpasang, tema ini
// menggantikan Dark/Light/Light Soft dan menentukan warna aksen.

/// Aksen bawaan Tabular.
const DEFAULT_ACCENT: egui::Color32 = egui::Color32::from_rgb(255, 0, 0);

static USER_THEME: std::sync::RwLock<Option<crate::user_theme::UserTheme>> =
    std::sync::RwLock::new(None);

/// Pasang (atau lepas, `None`) tema buatan user.
pub fn set_user_theme(theme: Option<crate::user_theme::UserTheme>) {
    *USER_THEME
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = theme;
}

/// Tema buatan user yang sedang terpasang.
pub fn user_theme() -> Option<crate::user_theme::UserTheme> {
    USER_THEME
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Satu warna dari tema user tanpa menyalin seluruh tema (dipanggil tiap frame).
pub fn user_theme_color(
    pick: impl FnOnce(&crate::user_theme::UserTheme) -> Option<egui::Color32>,
) -> Option<egui::Color32> {
    USER_THEME
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(pick)
}

/// Latar area konten (panel tengah): warna `background` tema user bila ada.
pub fn content_background(ctx: &egui::Context) -> egui::Color32 {
    user_theme_color(|u| u.background).unwrap_or(if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(20, 20, 20)
    } else {
        egui::Color32::from_rgb(250, 250, 250)
    })
}

/// Gelap atau terang yang benar-benar tampil (tema user menang).
pub fn effective_dark(theme: AppTheme) -> bool {
    match user_theme() {
        Some(u) => u.base == crate::user_theme::ThemeBase::Dark,
        None => theme.is_dark(),
    }
}

/// Visuals tema dasar ditimpa warna dari tema user.
pub fn user_theme_visuals(user: &crate::user_theme::UserTheme) -> egui::Visuals {
    let mut v = match user.base {
        crate::user_theme::ThemeBase::Dark => dark_visuals(),
        crate::user_theme::ThemeBase::Light => light_visuals(),
    };
    let accent = user.accent.unwrap_or(DEFAULT_ACCENT);
    if let Some(bg) = user.background {
        v.window_fill = bg;
        v.extreme_bg_color = bg;
        v.text_edit_bg_color = Some(bg);
        v.faint_bg_color = bg.lerp_to_gamma(v.panel_fill, 0.5);
    }
    if let Some(panel) = user.panel {
        v.panel_fill = panel;
        v.widgets.noninteractive.bg_fill = panel;
        v.widgets.noninteractive.weak_bg_fill = panel;
    }
    if let Some(text) = user.text {
        v.override_text_color = Some(text);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.fg_stroke.color = text;
        }
    }
    if let Some(border) = user.border {
        v.widgets.noninteractive.bg_stroke.color = border;
        v.widgets.inactive.bg_stroke.color = border;
        v.window_stroke = egui::Stroke::new(1.0, border);
    }
    if let Some(widget) = user.widget {
        v.widgets.inactive.bg_fill = widget;
        v.widgets.inactive.weak_bg_fill = widget;
    }
    if let Some(hover) = user.widget_hover {
        for w in [
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.bg_fill = hover;
            w.weak_bg_fill = hover;
        }
    }
    v.selection.bg_fill = user.selection.unwrap_or(accent);
    v.hyperlink_color = accent;
    v
}

use crate::window_egui::device_profile::DeviceUiMetrics;

// ── Liquid Glass ─────────────────────────────────────────────────────────────
// Satu status per proses (hanya jendela root yang memakai latar kaca OS), diisi
// `apply_theme` tiap frame. Disimpan atomik supaya helper tanpa `ctx`
// (mis. `btn_secondary`) ikut membaca bentuk kaca.

/// Tingkat tampilan Liquid Glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Glass {
    /// Tampilan lama: permukaan buram, radius standar.
    #[default]
    Off,
    /// Bentuk kaca (radius besar, kapsul, highlight tepi, bayangan lembut)
    /// tanpa latar OS: platform lain, renderer glow, Reduce transparency.
    Styled,
    /// Bentuk kaca dan chrome tembus ke latar blur macOS.
    Translucent,
}

static GLASS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Tingkat kaca dari preferensi pengguna dan status latar OS.
pub fn glass_level(preference: bool, os_translucent: bool) -> Glass {
    match (preference, os_translucent) {
        (false, _) => Glass::Off,
        (true, false) => Glass::Styled,
        (true, true) => Glass::Translucent,
    }
}

/// Tingkat kaca yang sedang berlaku.
pub fn glass() -> Glass {
    match GLASS.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Glass::Styled,
        2 => Glass::Translucent,
        _ => Glass::Off,
    }
}

fn set_glass(level: Glass) {
    let raw = match level {
        Glass::Off => 0,
        Glass::Styled => 1,
        Glass::Translucent => 2,
    };
    GLASS.store(raw, std::sync::atomic::Ordering::Relaxed);
}

/// `true` bila bentuk kaca dipakai (dengan atau tanpa latar OS).
pub fn glass_on() -> bool {
    glass() != Glass::Off
}

/// `true` bila chrome boleh tembus ke latar blur OS.
pub fn glass_translucent() -> bool {
    glass() == Glass::Translucent
}

/// Garis highlight kaca: putih tipis di gelap, gelap tipis di terang.
fn glass_highlight(dark: bool, alpha: u8) -> egui::Color32 {
    if dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, alpha)
    } else {
        egui::Color32::from_rgba_unmultiplied(0, 0, 0, alpha)
    }
}

/// Timpa `v` dengan bentuk Liquid Glass. Warna teks, aksen, dan seleksi tidak
/// diubah; hanya bentuk, isi widget, jendela, dan bayangan.
pub fn apply_glass_visuals(v: &mut egui::Visuals, is_touch: bool) {
    let dark = v.dark_mode;
    let radius = egui::CornerRadius::same(if is_touch {
        tokens::RADIUS_GLASS + 4
    } else {
        tokens::RADIUS_GLASS - 2
    });
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
    }

    // Widget tembus tipis: terbaca di atas chrome kaca maupun konten solid.
    let fill = |a: u8| {
        if dark {
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, a)
        } else {
            egui::Color32::from_rgba_unmultiplied(0, 0, 0, a)
        }
    };
    let (inactive, hovered, active) = if dark { (20, 32, 46) } else { (12, 20, 30) };
    v.widgets.inactive.bg_fill = fill(inactive);
    v.widgets.inactive.weak_bg_fill = fill(inactive);
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, glass_highlight(dark, 22));
    v.widgets.hovered.bg_fill = fill(hovered);
    v.widgets.hovered.weak_bg_fill = fill(hovered);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, glass_highlight(dark, 40));
    v.widgets.active.bg_fill = fill(active);
    v.widgets.active.weak_bg_fill = fill(active);
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0, glass_highlight(dark, 56));
    v.widgets.open.bg_fill = fill(active);
    v.widgets.open.weak_bg_fill = fill(active);
    v.widgets.open.bg_stroke = egui::Stroke::new(1.0, glass_highlight(dark, 56));

    // Jendela, menu, dan tooltip: kaca beku. egui tidak bisa mem-blur isi di
    // belakangnya, jadi alpha dibuat tinggi supaya teks tetap terbaca.
    v.window_fill = if dark {
        egui::Color32::from_rgba_unmultiplied(30, 30, 34, 242)
    } else {
        egui::Color32::from_rgba_unmultiplied(252, 252, 253, 242)
    };
    v.window_stroke = egui::Stroke::new(1.0, glass_highlight(dark, if dark { 30 } else { 22 }));
    v.window_corner_radius = egui::CornerRadius::same(tokens::RADIUS_GLASS + 4);
    v.menu_corner_radius = egui::CornerRadius::same(tokens::RADIUS_GLASS);
    v.window_shadow = egui::Shadow {
        offset: [0, 14],
        blur: 44,
        spread: 0,
        color: egui::Color32::from_black_alpha(if dark { 150 } else { 60 }),
    };
    v.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 22,
        spread: 0,
        color: egui::Color32::from_black_alpha(if dark { 110 } else { 40 }),
    };
}

/// Tema jendela OS: `SystemDefault` saat mengikuti sistem supaya macOS tetap
/// melaporkan tampilan sistem yang sebenarnya (tema paksa akan dilaporkan
/// balik sebagai tema "sistem" dan aplikasi tidak pernah berganti lagi).
pub fn window_theme(theme: AppTheme, follow_system: bool) -> egui::SystemTheme {
    if follow_system {
        return egui::SystemTheme::SystemDefault;
    }
    if let Some(user) = user_theme() {
        return match user.base {
            crate::user_theme::ThemeBase::Dark => egui::SystemTheme::Dark,
            crate::user_theme::ThemeBase::Light => egui::SystemTheme::Light,
        };
    }
    match theme {
        AppTheme::Dark => egui::SystemTheme::Dark,
        AppTheme::Light | AppTheme::LightSoft => egui::SystemTheme::Light,
    }
}

pub fn apply_theme(
    ctx: &egui::Context,
    theme: AppTheme,
    metrics: &DeviceUiMetrics,
    follow_system: bool,
    liquid_glass: bool,
) {
    let level = glass_level(liquid_glass, crate::window_chrome::glass_translucent());
    set_glass(level);
    let visuals = theme_visuals(theme);

    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();

        // Global spacing and padding for a modern, touch-friendly or compact desktop layout.
        style.spacing.item_spacing = if metrics.is_touch {
            egui::vec2(9.0, 7.0)
        } else {
            egui::vec2(8.0, 6.0)
        };
        style.spacing.window_margin = metrics.panel_margin;
        style.spacing.button_padding = metrics.button_padding;
        style.spacing.menu_margin = if metrics.is_touch {
            egui::Margin::same(10)
        } else {
            egui::Margin::same(8)
        };
        style.spacing.indent = if metrics.is_touch { 18.0 } else { 16.0 };
        style.spacing.interact_size = metrics.min_touch_size;
        // Jari tidak setepat pointer: widget kecil (tutup tab, panah pohon) tetap digambar
        // kecil tetapi menerima ketukan di sekitarnya; egui memilih yang terdekat.
        let defaults = egui::style::Interaction::default();
        let (near, side, corner) = if metrics.is_touch {
            (12.0, 14.0, 18.0)
        } else {
            (
                defaults.interact_radius,
                defaults.resize_grab_radius_side,
                defaults.resize_grab_radius_corner,
            )
        };
        style.interaction.interact_radius = near;
        style.interaction.resize_grab_radius_side = side;
        style.interaction.resize_grab_radius_corner = corner;
        style.spacing.scroll.bar_width = metrics.scrollbar_width;

        // Rounded widgets across the app.
        let radius = if metrics.is_touch { 10.0 } else { 6.0 };
        style.visuals.widgets.inactive.corner_radius = radius.into();
        style.visuals.widgets.hovered.corner_radius = radius.into();
        style.visuals.widgets.active.corner_radius = radius.into();
        style.visuals.widgets.open.corner_radius = radius.into();
        if level != Glass::Off {
            apply_glass_visuals(&mut style.visuals, metrics.is_touch);
        }

        // Typography dynamically sized for desktop or touch tablet.
        style.override_font_id = Some(egui::FontId::new(
            metrics.font_body_size,
            egui::FontFamily::Proportional,
        ));
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(metrics.font_body_size, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::new(metrics.font_monospace_size, egui::FontFamily::Monospace),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(metrics.font_body_size, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(metrics.font_heading_size, egui::FontFamily::Proportional),
        );
    });

    // Synchronize OS-level window titlebar and frame theme with application theme
    let sys_theme = window_theme(theme, follow_system);
    let theme_id = egui::Id::new("tabular_applied_viewport_theme");
    let prev_theme = ctx.data(|d| d.get_temp::<egui::SystemTheme>(theme_id));
    if prev_theme != Some(sys_theme) {
        ctx.data_mut(|d| d.insert_temp(theme_id, sys_theme));
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(sys_theme));
    }
}

pub fn theme_accent(_ctx: &egui::Context) -> egui::Color32 {
    user_theme_color(|u| u.accent).unwrap_or(DEFAULT_ACCENT)
}

/// Radius tombol standar: kapsul saat Liquid Glass, `RADIUS_MD` bila tidak.
pub fn button_radius() -> egui::CornerRadius {
    if glass_on() {
        egui::CornerRadius::same(tokens::RADIUS_CAPSULE)
    } else {
        egui::CornerRadius::same(tokens::RADIUS_MD)
    }
}

// Standardized Button Builders for Professional UI Theme Consistency
pub fn btn_primary_ctx<'a>(ctx: &egui::Context, text: impl Into<String>) -> egui::Button<'a> {
    let accent = theme_accent(ctx);
    egui::Button::new(
        egui::RichText::new(text.into())
            .color(egui::Color32::WHITE)
            .strong(),
    )
    .fill(accent)
    .corner_radius(button_radius())
}

pub fn btn_secondary<'a>(text: impl Into<String>) -> egui::Button<'a> {
    egui::Button::new(text.into()).corner_radius(button_radius())
}

/// Tombol aksi pendamping text field (mis. Apply, Detect, Default, Browse).
/// Tingginya disesuaikan persis dengan `render_text_field` (30.0 desktop, 40.0 touch).
pub fn btn_field_action<'a>(ui: &egui::Ui, text: impl Into<String>) -> egui::Button<'a> {
    let is_touch = ui.spacing().interact_size.y >= 30.0;
    let height = if is_touch { 40.0 } else { 30.0 };
    let font_size = if is_touch { 14.5 } else { 12.5 };
    egui::Button::new(egui::RichText::new(text.into()).size(font_size))
        .min_size(egui::vec2(0.0, height))
        .corner_radius(button_radius())
}

/// Tombol aksi utama pendamping text field dengan warna aksen (primary).
pub fn btn_field_action_primary<'a>(ui: &egui::Ui, text: impl Into<String>) -> egui::Button<'a> {
    let accent = theme_accent(ui.ctx());
    let is_touch = ui.spacing().interact_size.y >= 30.0;
    let height = if is_touch { 40.0 } else { 30.0 };
    let font_size = if is_touch { 14.5 } else { 12.5 };
    egui::Button::new(
        egui::RichText::new(text.into())
            .color(egui::Color32::WHITE)
            .strong()
            .size(font_size),
    )
    .fill(accent)
    .min_size(egui::vec2(0.0, height))
    .corner_radius(button_radius())
}

pub fn btn_danger_ctx<'a>(ctx: &egui::Context, text: impl Into<String>) -> egui::Button<'a> {
    let danger = theme_danger(ctx);
    egui::Button::new(
        egui::RichText::new(text.into())
            .color(egui::Color32::WHITE)
            .strong(),
    )
    .fill(danger)
    .corner_radius(button_radius())
}

pub fn btn_success_ctx<'a>(ctx: &egui::Context, text: impl Into<String>) -> egui::Button<'a> {
    let success = theme_success(ctx);
    egui::Button::new(
        egui::RichText::new(text.into())
            .color(egui::Color32::WHITE)
            .strong(),
    )
    .fill(success)
    .corner_radius(button_radius())
}

// ── Token warna navigasi sidebar ─────────────────────────────────────────────
// Satu palet abu netral (tanpa campuran abu kebiruan) supaya sidebar, tab,
// segmented control, dan search box terasa satu keluarga dengan editor.

/// Permukaan dasar sidebar dan activity bar.
pub fn nav_surface(ctx: &egui::Context) -> egui::Color32 {
    let solid = user_theme_color(|u| u.panel).unwrap_or(if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(20, 20, 20)
    } else {
        egui::Color32::from_rgb(245, 245, 245)
    });
    chrome_fill(ctx, solid)
}

/// Isi permukaan chrome (sidebar, activity bar, menu bar, status bar): tint
/// tembus di atas latar blur OS saat kaca aktif, `solid` bila tidak. Jangan
/// dipakai untuk area konten (editor, grid, diagram); area itu tetap solid.
pub fn chrome_fill(ctx: &egui::Context, solid: egui::Color32) -> egui::Color32 {
    chrome_fill_for(glass(), ctx.global_style().visuals.dark_mode, solid)
}

fn chrome_fill_for(level: Glass, dark: bool, solid: egui::Color32) -> egui::Color32 {
    if level != Glass::Translucent {
        return solid;
    }
    if dark {
        egui::Color32::from_rgba_unmultiplied(16, 16, 20, 120)
    } else {
        egui::Color32::from_rgba_unmultiplied(250, 250, 252, 110)
    }
}

/// Garis specular 1 px di tepi atas `rect`, pantulan cahaya khas kaca.
/// Tidak menggambar apa pun bila kaca mati.
pub fn paint_glass_edge(painter: &egui::Painter, rect: egui::Rect, dark: bool) {
    if !glass_on() {
        return;
    }
    let color = if dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 26)
    } else {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 160)
    };
    painter.hline(
        rect.x_range(),
        rect.top() + 0.5,
        egui::Stroke::new(1.0, color),
    );
}

/// Sudut panel konten utama: kiri membulat saat kaca tembus, siku bila tidak.
pub fn content_sheet_radius() -> egui::CornerRadius {
    if glass_translucent() {
        egui::CornerRadius {
            nw: tokens::RADIUS_GLASS,
            sw: tokens::RADIUS_GLASS,
            ne: 0,
            se: 0,
        }
    } else {
        egui::CornerRadius::ZERO
    }
}

/// Isi segmen/tab aktif yang "terangkat" di atas kaca.
fn glass_raised(dark: bool) -> egui::Color32 {
    if dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 30)
    } else {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 235)
    }
}

/// Permukaan cekung: track segmented control & field pencarian.
pub fn nav_track(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(30, 30, 30)
    } else {
        egui::Color32::from_rgb(233, 233, 235)
    }
}

/// Permukaan terangkat: segmen aktif.
pub fn nav_raised(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(52, 52, 54)
    } else {
        egui::Color32::from_rgb(255, 255, 255)
    }
}

/// Garis pemisah / border tipis.
pub fn nav_border(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(44, 44, 46)
    } else {
        egui::Color32::from_rgb(218, 218, 222)
    }
}

/// Teks/ikon utama (aktif).
pub fn nav_text_strong(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(236, 236, 238)
    } else {
        egui::Color32::from_rgb(24, 24, 27)
    }
}

/// Teks/ikon sekunder (non-aktif, hint).
pub fn nav_text_muted(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(140, 140, 146)
    } else {
        egui::Color32::from_rgb(113, 113, 122)
    }
}

/// Tab level-1 (Sidebar, header Data/Structure/Query, sub-view Structure).
/// Gaya underline murni: tanpa fill/border, hanya warna teks + garis aksen 2px
/// pada tab aktif. Ini satu-satunya tempat aksen merah dipakai di navigasi.
pub fn render_custom_tab(
    ui: &mut egui::Ui,
    title: &str,
    is_active: bool,
    size: egui::Vec2,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx().clone();
        let text_color = if is_active || response.hovered() {
            nav_text_strong(&ctx)
        } else {
            nav_text_muted(&ctx)
        };

        let dark = ctx.global_style().visuals.dark_mode;
        if glass_on() && (is_active || response.hovered()) {
            // Kaca: tab aktif berupa kapsul terangkat, bukan garis bawah.
            let capsule = rect.shrink2(egui::vec2(2.0, (rect.height() * 0.16).max(3.0)));
            let fill = if is_active {
                glass_raised(dark)
            } else {
                glass_highlight(dark, 10)
            };
            ui.painter()
                .rect_filled(capsule, tokens::RADIUS_CAPSULE, fill);
            if is_active {
                ui.painter().rect_stroke(
                    capsule,
                    tokens::RADIUS_CAPSULE,
                    egui::Stroke::new(1.0, glass_highlight(dark, 24)),
                    egui::StrokeKind::Inside,
                );
            }
        }

        let font_size = (size.y * 0.30).clamp(13.0, 15.0);
        let font_id = egui::FontId::new(font_size, egui::FontFamily::Proportional);
        let galley = ui
            .painter()
            .layout_no_wrap(title.to_string(), font_id, text_color);
        let text_pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(text_pos, galley, text_color);

        if is_active && !glass_on() {
            let line_height = 2.0;
            let accent_rect = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 6.0, rect.bottom() - line_height),
                egui::pos2(rect.right() - 6.0, rect.bottom()),
            );
            ui.painter()
                .rect_filled(accent_rect, 1.0, theme_accent(&ctx));
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Text box standar untuk seluruh aplikasi (form, preferences, dialog).
/// Frame digambar manual supaya tinggi, padding, radius, dan border fokus
/// konsisten — `TextEdit` bawaan egui meng-hardcode margin (4,2) dan memakai
/// `selection.stroke` (putih) sebagai border fokus.
///
/// `edit` diteruskan apa adanya, jadi `.password()`, `.hint_text()`, dll tetap
/// bisa dipakai pemanggil. `width`: `f32::INFINITY` = isi seluruh lebar tersedia.
/// `icon`: ikon opsional di sisi kiri (mis. ikon search).
pub fn render_text_field(
    ui: &mut egui::Ui,
    edit: egui::TextEdit<'_>,
    width: f32,
    icon: Option<&str>,
) -> egui::Response {
    render_text_field_shaped(ui, edit, width, icon, false)
}

/// `render_text_field` dengan pilihan bentuk kapsul (field pencarian kaca).
fn render_text_field_shaped(
    ui: &mut egui::Ui,
    edit: egui::TextEdit<'_>,
    width: f32,
    icon: Option<&str>,
    capsule: bool,
) -> egui::Response {
    let visuals = ui.visuals().clone();
    // Mode touch memakai interact_size yang lebih besar (lihat DeviceUiMetrics).
    let is_touch = ui.spacing().interact_size.y >= 30.0;
    let height = if is_touch { 40.0 } else { 30.0 };
    let font_size = if is_touch { 15.5 } else { 13.0 };
    let width = width.min(ui.available_width()).max(40.0);
    let radius = if capsule {
        egui::CornerRadius::same(tokens::RADIUS_CAPSULE)
    } else {
        visuals.widgets.inactive.corner_radius
    };
    let muted = nav_text_muted(ui.ctx());
    // Kapsul: teks digeser menjauhi lengkungan ujung kiri dan kanan.
    let end_pad = if capsule { height * 0.25 } else { 0.0 };

    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, radius, visuals.text_edit_bg_color());

    let mut text_left = 9.0 + end_pad;
    if let Some(icon) = icon {
        let icon_galley = ui.painter().layout_no_wrap(
            icon.to_string(),
            egui::FontId::proportional(font_size + 3.0),
            muted,
        );
        let icon_w = icon_galley.size().x;
        ui.painter().galley(
            egui::pos2(
                rect.left() + text_left,
                rect.center().y - icon_galley.size().y / 2.0,
            ),
            icon_galley,
            muted,
        );
        text_left += icon_w + 6.0;
    }

    let edit_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + text_left, rect.top()),
        egui::pos2(rect.right() - 8.0 - end_pad, rect.bottom()),
    );
    let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect).layout(
        egui::Layout::centered_and_justified(egui::Direction::TopDown),
    ));
    let response = child_ui.add(
        edit.frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(f32::INFINITY)
            .vertical_align(egui::Align::Center)
            .font(egui::FontId::proportional(font_size)),
    );

    let is_hovered = response.hovered() || ui.rect_contains_pointer(rect);
    let border = if response.has_focus() {
        visuals.widgets.active.bg_stroke.color
    } else if is_hovered {
        visuals.widgets.hovered.bg_stroke.color
    } else {
        visuals.widgets.inactive.bg_stroke.color
    };
    ui.painter().rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    response
}

/// Draft search bar yang belum di-commit, disimpan di memory egui per field.
#[derive(Clone, Default)]
struct SearchDraft {
    draft: String,
    /// Nilai `text` terakhir yang dilihat; beda berarti `text` diubah dari luar.
    last_seen: String,
    /// Pass tempat commit terakhir terjadi (lihat `search_draft_pending`).
    committed_pass: u64,
}

fn search_draft_key(id: egui::Id) -> egui::Id {
    id.with("search_draft")
}

/// Membungkus sebuah TextEdit search agar pencarian hanya diterapkan saat Enter.
///
/// Ketikan disimpan di draft dan `text` baru diperbarui saat Enter ditekan, atau saat
/// field dikosongkan. `changed()` pada response hanya true ketika `text` benar-benar
/// berubah, sehingga pemanggil tidak memicu pencarian berat per huruf. `add` menerima
/// buffer draft dan wajib memasang `.id(id)` pada TextEdit-nya.
pub fn commit_search_on_enter(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    add: impl FnOnce(&mut egui::Ui, &mut String) -> egui::Response,
) -> egui::Response {
    let key = search_draft_key(id);
    let mut state = ui
        .data(|d| d.get_temp::<SearchDraft>(key))
        .unwrap_or_else(|| SearchDraft {
            draft: text.clone(),
            last_seen: text.clone(),
            committed_pass: 0,
        });
    // `text` diubah dari luar (mis. tombol clear) → draft ikut disinkronkan.
    if *text != state.last_seen {
        state.draft = text.clone();
    }

    let mut response = add(ui, &mut state.draft);

    let enter_pressed = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let cleared = response.changed() && state.draft.is_empty();
    response.flags.remove(egui::response::Flags::CHANGED);
    if (enter_pressed || cleared) && state.draft != *text {
        *text = state.draft.clone();
        state.committed_pass = ui.ctx().cumulative_pass_nr();
        response.mark_changed();
    }
    if enter_pressed {
        // Biarkan kursor tetap di field agar query bisa langsung diperhalus.
        response.request_focus();
    }

    state.last_seen = text.clone();
    ui.data_mut(|d| d.insert_temp(key, state));
    response
}

/// True bila field search `id` masih punya ketikan yang belum dicari, atau baru saja
/// di-commit pada pass ini. Dipakai daftar yang memakai Enter untuk memilih item
/// (Quick Open, command palette, picker): Enter pertama menjalankan pencarian, Enter
/// berikutnya baru memilih. Aman dipanggil sebelum maupun sesudah field digambar.
pub fn search_draft_pending(ctx: &egui::Context, id: egui::Id, committed: &str) -> bool {
    ctx.data(|d| d.get_temp::<SearchDraft>(search_draft_key(id)))
        .is_some_and(|s| {
            s.committed_pass == ctx.cumulative_pass_nr()
                || (s.last_seen == committed && s.draft != committed)
        })
}

/// Field pencarian/filter standar: `render_text_field` + ikon search. Pencarian hanya
/// diterapkan saat Enter (lihat `commit_search_on_enter`).
pub fn render_search_field(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    let id = ui.next_auto_id().with("search_field");
    render_search_field_with_id(ui, id, text, hint, width)
}

/// Seperti `render_search_field` dengan id eksplisit, untuk pemanggil yang perlu
/// `search_draft_pending` atau `request_focus` pada field yang sama.
pub fn render_search_field_with_id(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    let muted = nav_text_muted(ui.ctx());
    commit_search_on_enter(ui, id, text, |ui, draft| {
        render_text_field_shaped(
            ui,
            egui::TextEdit::singleline(draft)
                .id(id)
                .hint_text(egui::RichText::new(hint).color(muted)),
            width,
            Some(egui_icons::icons::ICON_SEARCH.codepoint),
            glass_on(),
        )
    })
}

/// Satu item segmented control: (key, ikon, label).
pub struct NavSegment<'a> {
    pub key: &'a str,
    pub icon: &'a str,
    pub label: &'a str,
}

/// Segmented control untuk navigasi level-2 (mis. Connections/Queries/History).
/// Sengaja netral (tanpa aksen merah) agar hierarkinya jelas di bawah tab level-1.
///
/// Label ditampilkan adaptif: bila lebar cukup semua segmen berlabel; bila sempit,
/// hanya segmen aktif yang berlabel dan sisanya ikon saja (dengan tooltip).
/// Mengembalikan key segmen yang diklik pada frame ini.
pub fn render_segmented_nav<'a>(
    ui: &mut egui::Ui,
    id_salt: &str,
    segments: &[NavSegment<'a>],
    selected: &str,
    height: f32,
) -> Option<&'a str> {
    let n = segments.len();
    if n == 0 {
        return None;
    }
    let ctx = ui.ctx().clone();
    let width = ui.available_width().max(40.0);
    let (track_rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());

    let track_pad = 3.0;
    let seg_gap = 2.0;
    let inner = track_rect.shrink(track_pad);
    let inner_w = inner.width() - seg_gap * (n as f32 - 1.0);

    let icon_font = egui::FontId::proportional((height * 0.46).clamp(15.0, 19.0));
    let label_font = egui::FontId::proportional(if height >= 36.0 { 14.0 } else { 12.5 });
    let icon_label_gap = 6.0;
    let h_pad = 10.0;

    // Ukur kebutuhan lebar tiap segmen jika memakai label.
    let painter = ui.painter().clone();
    let measure = |text: &str, font: &egui::FontId| {
        painter
            .layout_no_wrap(text.to_string(), font.clone(), egui::Color32::WHITE)
            .size()
            .x
    };
    let icon_w: Vec<f32> = segments
        .iter()
        .map(|s| measure(s.icon, &icon_font))
        .collect();
    let full_w: Vec<f32> = segments
        .iter()
        .zip(&icon_w)
        .map(|(s, iw)| iw + icon_label_gap + measure(s.label, &label_font) + h_pad * 2.0)
        .collect();
    let max_full = full_w.iter().cloned().fold(0.0, f32::max);
    let sum_full: f32 = full_w.iter().sum();

    let active_idx = segments.iter().position(|s| s.key == selected);
    let compact_min = 34.0;

    // Tentukan lebar & visibilitas label per segmen.
    let (widths, show_label): (Vec<f32>, Vec<bool>) = if max_full * n as f32 <= inner_w {
        (vec![inner_w / n as f32; n], vec![true; n])
    } else if sum_full <= inner_w {
        let extra = (inner_w - sum_full) / n as f32;
        (full_w.iter().map(|w| w + extra).collect(), vec![true; n])
    } else if let Some(ai) =
        active_idx.filter(|&ai| n > 1 && full_w[ai] + compact_min * (n as f32 - 1.0) <= inner_w)
    {
        let rest = (inner_w - full_w[ai]) / (n as f32 - 1.0);
        (
            (0..n)
                .map(|i| if i == ai { full_w[ai] } else { rest })
                .collect(),
            (0..n).map(|i| i == ai).collect(),
        )
    } else {
        (vec![inner_w / n as f32; n], vec![false; n])
    };

    // Track: kapsul saat kaca, segmen aktif berupa kapsul terangkat.
    let glass = glass_on();
    let dark = ctx.global_style().visuals.dark_mode;
    let (track_radius, seg_radius) = if glass {
        (
            egui::CornerRadius::same(tokens::RADIUS_CAPSULE),
            egui::CornerRadius::same(tokens::RADIUS_CAPSULE),
        )
    } else {
        (egui::CornerRadius::same(6), egui::CornerRadius::same(4))
    };
    painter.rect_filled(track_rect, track_radius, nav_track(&ctx));

    let mut clicked = None;
    let mut x = inner.left();
    for (i, seg) in segments.iter().enumerate() {
        let seg_rect = egui::Rect::from_min_size(
            egui::pos2(x, inner.top()),
            egui::vec2(widths[i], inner.height()),
        );
        x += widths[i] + seg_gap;

        let mut resp = ui
            .interact(
                seg_rect,
                egui::Id::new((id_salt, seg.key)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if !show_label[i] {
            resp = resp.on_hover_text(seg.label);
        }
        if resp.clicked() {
            clicked = Some(seg.key);
        }

        let is_active = seg.key == selected;
        if is_active {
            let (fill, stroke) = if glass {
                (glass_raised(dark), glass_highlight(dark, 24))
            } else {
                (nav_raised(&ctx), nav_border(&ctx))
            };
            painter.rect_filled(seg_rect, seg_radius, fill);
            painter.rect_stroke(
                seg_rect,
                seg_radius,
                egui::Stroke::new(1.0, stroke),
                egui::StrokeKind::Inside,
            );
        } else if resp.hovered() {
            let hover = if ctx.global_style().visuals.dark_mode {
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 10)
            } else {
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 8)
            };
            painter.rect_filled(seg_rect, seg_radius, hover);
        }

        let color = if is_active || resp.hovered() {
            nav_text_strong(&ctx)
        } else {
            nav_text_muted(&ctx)
        };

        let icon_galley = painter.layout_no_wrap(seg.icon.to_string(), icon_font.clone(), color);
        if show_label[i] {
            let label_galley =
                painter.layout_no_wrap(seg.label.to_string(), label_font.clone(), color);
            let content_w = icon_galley.size().x + icon_label_gap + label_galley.size().x;
            let left = seg_rect.center().x - content_w / 2.0;
            let cy = seg_rect.center().y;
            painter.galley(
                egui::pos2(left, cy - icon_galley.size().y / 2.0),
                icon_galley.clone(),
                color,
            );
            painter.galley(
                egui::pos2(
                    left + icon_galley.size().x + icon_label_gap,
                    cy - label_galley.size().y / 2.0,
                ),
                label_galley,
                color,
            );
        } else {
            painter.galley(
                seg_rect.center() - icon_galley.size() / 2.0,
                icon_galley,
                color,
            );
        }
    }
    clicked
}

/// Token desain bersama. Nilai diambil dari literal yang paling sering dipakai
/// di kode UI; kode UI baru memakai konstanta ini, bukan angka lepas.
pub mod tokens {
    pub const SPACE_2XS: f32 = 2.0;
    pub const SPACE_XS: f32 = 4.0;
    pub const SPACE_SM: f32 = 6.0;
    pub const SPACE_MD: f32 = 8.0;
    pub const SPACE_LG: f32 = 12.0;
    pub const SPACE_XL: f32 = 16.0;
    pub const SPACE_2XL: f32 = 24.0;
    pub const TEXT_CAPTION: f32 = 11.0;
    pub const TEXT_SMALL: f32 = 12.0;
    pub const TEXT_BODY: f32 = 13.0;
    pub const TEXT_TITLE: f32 = 14.0;
    pub const TEXT_HEADING: f32 = 16.0;
    /// Ukuran ikon `ai_icon_button` / `icon_toggle`.
    pub const ICON_INLINE: f32 = 15.0;
    pub const ICON_EMPTY_STATE: f32 = 36.0;
    /// Badge, shortcut badge.
    pub const RADIUS_SM: u8 = 4;
    pub const RADIUS_MD: u8 = 6;
    /// Kartu, toast.
    pub const RADIUS_LG: u8 = 8;
    pub const RADIUS_PILL: u8 = 10;
    /// Radius dasar Liquid Glass (kartu, menu); jendela memakai +4.
    pub const RADIUS_GLASS: u8 = 12;
    /// Kapsul penuh: epaint memotong radius ke setengah sisi terpendek.
    pub const RADIUS_CAPSULE: u8 = 255;
}

/// Nada status bersama (teks status, callout, toast).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Success,
    Danger,
    Warning,
    Info,
    Muted,
}

/// Warna tema untuk sebuah nada status.
pub fn tone_color(ctx: &egui::Context, tone: Tone) -> egui::Color32 {
    match tone {
        Tone::Success => theme_success(ctx),
        Tone::Danger => theme_danger(ctx),
        Tone::Warning => theme_warning(ctx),
        Tone::Info => theme_info(ctx),
        Tone::Muted => theme_muted_text(ctx),
    }
}

pub fn theme_danger(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(220, 70, 70) // Soft ergonomic red
    } else {
        egui::Color32::from_rgb(220, 38, 38)
    }
}

pub fn theme_success(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(34, 197, 94) // Solid green
    } else {
        egui::Color32::from_rgb(22, 163, 74)
    }
}

pub fn theme_warning(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(234, 179, 8) // Solid warm amber
    } else {
        egui::Color32::from_rgb(202, 138, 4)
    }
}

pub fn theme_info(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(96, 165, 250)
    } else {
        egui::Color32::from_rgb(37, 99, 235)
    }
}

/// Warna khas per HTTP method (konvensi umum Postman/Insomnia): GET hijau,
/// POST amber, PUT biru, PATCH ungu, DELETE merah, HEAD/OPTIONS netral/teal.
pub fn http_method_color(
    ctx: &egui::Context,
    method: &crate::models::structs::HttpMethod,
) -> egui::Color32 {
    use crate::models::structs::HttpMethod;
    let dark = ctx.global_style().visuals.dark_mode;
    match method {
        HttpMethod::GET => theme_success(ctx),
        HttpMethod::POST => theme_warning(ctx),
        HttpMethod::PUT => theme_info(ctx),
        HttpMethod::DELETE => theme_danger(ctx),
        HttpMethod::PATCH => {
            if dark {
                egui::Color32::from_rgb(192, 132, 252)
            } else {
                egui::Color32::from_rgb(147, 51, 234)
            }
        }
        HttpMethod::OPTIONS => {
            if dark {
                egui::Color32::from_rgb(45, 212, 191)
            } else {
                egui::Color32::from_rgb(13, 148, 136)
            }
        }
        HttpMethod::HEAD => theme_muted_text(ctx),
    }
}

pub fn theme_muted_text(ctx: &egui::Context) -> egui::Color32 {
    if let Some(muted) = user_theme_color(|u| u.muted_text) {
        return muted;
    }
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(160, 165, 175)
    } else {
        egui::Color32::from_rgb(110, 115, 125)
    }
}

pub fn theme_card_frame(ctx: &egui::Context) -> egui::Frame {
    if glass_on() {
        return glass_card_frame(ctx).inner_margin(egui::Margin::same(10));
    }
    let visuals = &ctx.global_style().visuals;
    let bg = if visuals.dark_mode {
        egui::Color32::from_rgb(32, 34, 40)
    } else {
        egui::Color32::from_rgb(250, 250, 252)
    };
    let stroke_col = if visuals.dark_mode {
        egui::Color32::from_rgb(50, 54, 64)
    } else {
        egui::Color32::from_rgb(220, 224, 230)
    };
    egui::Frame::group(&ctx.global_style())
        .fill(bg)
        .stroke(egui::Stroke::new(1.0, stroke_col))
        .corner_radius(tokens::RADIUS_LG)
        .inner_margin(egui::Margin::same(10))
}

pub fn theme_alert_frame(ctx: &egui::Context, is_danger: bool) -> egui::Frame {
    let visuals = &ctx.global_style().visuals;
    let (bg, stroke_col) = if is_danger {
        if visuals.dark_mode {
            (
                egui::Color32::from_rgb(60, 25, 28),
                egui::Color32::from_rgb(180, 60, 60),
            )
        } else {
            (
                egui::Color32::from_rgb(255, 235, 238),
                egui::Color32::from_rgb(230, 100, 100),
            )
        }
    } else {
        if visuals.dark_mode {
            (
                egui::Color32::from_rgb(25, 45, 30),
                egui::Color32::from_rgb(60, 150, 80),
            )
        } else {
            (
                egui::Color32::from_rgb(235, 248, 238),
                egui::Color32::from_rgb(100, 200, 120),
            )
        }
    };
    egui::Frame::group(&ctx.global_style())
        .fill(bg)
        .stroke(egui::Stroke::new(1.0, stroke_col))
        .corner_radius(tokens::RADIUS_MD)
        .inner_margin(egui::Margin::same(8))
}

// ─── Palet panel AI Assistant ───────────────────────────────────────────────

/// Latar panel AI Assistant (dipakai juga oleh frame `Panel::right`).
pub fn ai_panel_bg(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(24, 26, 32)
    } else {
        egui::Color32::from_rgb(247, 248, 250)
    }
}

/// Permukaan terangkat di panel AI: composer, kartu edit, blok status.
pub fn ai_surface(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(33, 35, 43)
    } else {
        egui::Color32::WHITE
    }
}

/// Garis tepi halus untuk elemen di panel AI.
pub fn ai_border(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(52, 56, 66)
    } else {
        egui::Color32::from_rgb(218, 222, 230)
    }
}

/// Latar gelembung pesan pengguna.
pub fn ai_user_bubble(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(45, 49, 62)
    } else {
        egui::Color32::from_rgb(232, 236, 246)
    }
}

/// Chip kecil (konteks tab, jumlah tabel, nama tool). Pakai `Sense::hover()`
/// untuk chip informasi dan `Sense::click()` untuk chip yang bisa diklik,
/// sehingga keduanya punya tinggi dan bentuk yang sama.
pub fn ai_chip(ui: &mut egui::Ui, text: egui::RichText, sense: egui::Sense) -> egui::Response {
    let ctx = ui.ctx().clone();
    ui.add(
        egui::Button::new(text.size(11.0))
            .fill(ai_surface(&ctx))
            .stroke(egui::Stroke::new(1.0, ai_border(&ctx)))
            .corner_radius(tokens::RADIUS_PILL)
            .min_size(egui::vec2(0.0, 20.0))
            .sense(sense),
    )
}

/// Warna judul markdown di jawaban AI per level (1 = paling besar).
pub fn ai_heading_color(ctx: &egui::Context, level: u8) -> egui::Color32 {
    let dark = ctx.global_style().visuals.dark_mode;
    let (d, l) = match level {
        1 => ((96, 165, 250), (37, 99, 235)),   // biru
        2 => ((129, 140, 248), (79, 70, 229)),  // indigo
        3 => ((192, 132, 252), (147, 51, 234)), // ungu
        _ => ((45, 212, 191), (13, 148, 136)),  // teal
    };
    let (r, g, b) = if dark { d } else { l };
    egui::Color32::from_rgb(r, g, b)
}

/// Latar isi code block di jawaban AI (sedikit lebih gelap dari panel).
pub fn ai_code_bg(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(18, 20, 26)
    } else {
        egui::Color32::from_rgb(246, 248, 250)
    }
}

/// Latar bilah judul code block (label bahasa + tombol Copy).
pub fn ai_code_header_bg(ctx: &egui::Context) -> egui::Color32 {
    if ctx.global_style().visuals.dark_mode {
        egui::Color32::from_rgb(30, 33, 42)
    } else {
        egui::Color32::from_rgb(234, 237, 243)
    }
}

/// Frame pemberitahuan berwarna (peringatan/error) dengan latar tipis dari `color`.
pub fn ai_notice_frame(color: egui::Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(tokens::RADIUS_MD)
        .inner_margin(egui::Margin::symmetric(8, 6))
}

/// Field password satu baris dengan tombol mata untuk menampilkan/menyembunyikan isinya.
///
/// Status tampil disimpan di memori sementara egui dengan kunci `reveal_id`;
/// panggil [`reset_password_reveal`] saat form ditutup agar dibuka lagi dalam
/// keadaan tersembunyi. Lebar total sama dengan `text_edit_singleline` biasa
/// sehingga kolom grid tetap rata.
pub fn password_field_with_reveal(
    ui: &mut egui::Ui,
    value: &mut String,
    reveal_id: egui::Id,
) -> egui::Response {
    let revealed = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(reveal_id))
        .unwrap_or(false);
    ui.horizontal(|ui| {
        let button_w = 26.0 + ui.spacing().item_spacing.x;
        let width = (ui.spacing().text_edit_width - button_w).max(60.0);
        let resp = ui.add(
            egui::TextEdit::singleline(value)
                .id_salt(reveal_id)
                .desired_width(width)
                .password(!revealed),
        );
        let icon = if revealed {
            egui_icons::icons::ICON_VISIBILITY_OFF
        } else {
            egui_icons::icons::ICON_VISIBILITY
        };
        let tip = if revealed {
            "Hide password"
        } else {
            "Show password"
        };
        if ai_icon_button(ui, icon.codepoint, tip).clicked() {
            ui.ctx().data_mut(|d| d.insert_temp(reveal_id, !revealed));
        }
        resp
    })
    .inner
}

/// Kembalikan field dari [`password_field_with_reveal`] ke keadaan tersembunyi.
pub fn reset_password_reveal(ctx: &egui::Context, reveal_id: egui::Id) {
    ctx.data_mut(|d| d.remove_temp::<bool>(reveal_id));
}

/// Tombol ikon tanpa bingkai (bingkai hanya muncul saat hover), ukuran seragam.
/// `desired`, atau selebar jendela bila lebih sempit (Split View, Slide Over). Untuk
/// lebar minimum dialog: egui sudah membatasi lebar bawaannya sendiri.
pub fn fit_width(ctx: &egui::Context, desired: f32) -> f32 {
    desired.min((ctx.content_rect().width() - 4.0 * tokens::SPACE_LG).max(200.0))
}

/// Posisi atas dan tinggi daftar palet perintah / quick open. Di ponsel (apalagi dengan
/// keyboard layar) palet menempel ke atas dan daftarnya dipendekkan agar tetap terlihat.
pub fn spotlight_metrics(ctx: &egui::Context, top: f32) -> (f32, f32) {
    let screen = ctx.content_rect();
    if !super::device_profile::collapsed_chrome(ctx) {
        return (screen.top() + top, 340.0);
    }
    // Kolom cari dan footer memakan sekitar 120 pt.
    let y = tokens::SPACE_LG;
    (
        screen.top() + y,
        (screen.height() - y - 120.0).clamp(80.0, 340.0),
    )
}

/// Baris tombol rata kanan di bawah isi dialog. Tingginya satu baris; `with_layout`
/// langsung di dalam jendela mengambil seluruh sisa tinggi layar di ponsel.
pub fn trailing_row<R>(
    ui: &mut egui::Ui,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
            .inner
    })
}

/// Ganti `.show` pada semua `egui::Window`: di layar sempit isi yang tidak muat bisa
/// digulir, sehingga judul dan tombol bawah tidak pernah keluar layar. Di layar lebar
/// sama persis dengan `.show`.
pub trait WindowFit {
    fn show_fit<R>(
        self,
        ctx: &egui::Context,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> Option<egui::InnerResponse<Option<R>>>;
}

impl WindowFit for egui::Window<'_> {
    fn show_fit<R>(
        self,
        ctx: &egui::Context,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> Option<egui::InnerResponse<Option<R>>> {
        if !super::device_profile::collapsed_chrome(ctx) {
            return self.show(ctx, add_contents);
        }
        let screen = ctx.content_rect().size();
        // Ponsel tegak: selebar layar, apa pun lebar bawaan dialognya.
        let window = if screen.x < super::device_profile::BOTTOM_BAR_WIDTH {
            self.default_width(screen.x)
        } else {
            self
        };
        // Tinggi bawaan egui memotong viewport gulir; jendela tetap menyusut ke isinya.
        window
            .min_size(egui::Vec2::ZERO)
            .max_size(screen)
            .default_height(screen.y)
            .show(ctx, |ui| {
                // Ruang bingkai jendela (`modal_window_frame` dan judul bawaan egui).
                let max = (screen - egui::vec2(48.0, 56.0)).max(egui::vec2(120.0, 120.0));
                // Kolom teks bawaan 280 pt tidak muat di samping label form.
                let spacing = ui.spacing_mut();
                spacing.text_edit_width = spacing.text_edit_width.min((max.x - 176.0).max(120.0));
                egui::ScrollArea::both()
                    .id_salt("window_fit")
                    .max_width(max.x)
                    .max_height(max.y)
                    .show(ui, add_contents)
                    .inner
            })
    }
}

/// Ukuran minimum tombol ikon-saja.
pub fn icon_button_size(ctx: &egui::Context) -> egui::Vec2 {
    if super::device_profile::touch_first(ctx) {
        egui::vec2(36.0, 36.0)
    } else {
        egui::vec2(26.0, 24.0)
    }
}

pub fn ai_icon_button(ui: &mut egui::Ui, icon: &str, tooltip: &str) -> egui::Response {
    let muted = theme_muted_text(ui.ctx());
    ui.add(
        egui::Button::new(egui::RichText::new(icon).size(15.0).color(muted))
            .frame_when_inactive(false)
            .corner_radius(5.0)
            .min_size(icon_button_size(ui.ctx())),
    )
    .on_hover_text(tooltip)
}

/// Tebal area seret [`splitter_x`] dan [`splitter_y`].
pub const SPLITTER_SIZE: f32 = 9.0;

/// Pemisah kolom yang bisa diseret; mengembalikan pergeseran horizontal.
pub fn splitter_x(ui: &mut egui::Ui, height: f32) -> f32 {
    splitter(ui, egui::vec2(SPLITTER_SIZE, height)).x
}

/// Pemisah baris yang bisa diseret; mengembalikan pergeseran vertikal.
pub fn splitter_y(ui: &mut egui::Ui, width: f32) -> f32 {
    splitter(ui, egui::vec2(width, SPLITTER_SIZE)).y
}

fn splitter(ui: &mut egui::Ui, size: egui::Vec2) -> egui::Vec2 {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::drag());
    let columns = size.x < size.y;
    let resp = resp.on_hover_cursor(if columns {
        egui::CursorIcon::ResizeHorizontal
    } else {
        egui::CursorIcon::ResizeVertical
    });
    let active = resp.hovered() || resp.dragged();
    let stroke = if active {
        egui::Stroke::new(2.0, theme_info(ui.ctx()))
    } else {
        egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
    };
    if columns {
        ui.painter().vline(rect.center().x, rect.y_range(), stroke);
    } else {
        ui.painter().hline(rect.x_range(), rect.center().y, stroke);
    }
    if resp.dragged() {
        resp.drag_delta()
    } else {
        egui::Vec2::ZERO
    }
}

/// Latar untuk teks yang cocok dengan pencarian.
pub fn search_hit_bg(ctx: &egui::Context) -> egui::Color32 {
    tone_color(ctx, Tone::Warning).gamma_multiply(0.35)
}

pub fn render_badge(
    ui: &mut egui::Ui,
    text: &str,
    bg_color: egui::Color32,
    fg_color: egui::Color32,
) {
    egui::Frame::new()
        .fill(bg_color)
        .corner_radius(tokens::RADIUS_SM)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(11.0)
                    .color(fg_color)
                    .strong(),
            );
        });
}

// ─── Widget kit bersama: pill, tombol ikon toggle, empty state, header section ───

/// Pill informasi berwarna tipis (status HTTP, waktu, ukuran).
pub fn pill(
    ui: &mut egui::Ui,
    icon: Option<&str>,
    text: &str,
    color: egui::Color32,
) -> egui::Response {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(tokens::RADIUS_PILL)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(tokens::SPACE_XS, 0.0);
                if let Some(icon) = icon {
                    ui.label(egui::RichText::new(icon).size(12.5).color(color));
                }
                ui.label(egui::RichText::new(text).size(11.5).strong().color(color));
            });
        })
        .response
}

/// Tombol ikon kecil dengan status aktif (toggle), ukuran sama dengan
/// `ai_icon_button` supaya bisa dicampur dalam satu toolbar.
pub fn icon_toggle(ui: &mut egui::Ui, icon: &str, tooltip: &str, active: bool) -> egui::Response {
    let ctx = ui.ctx().clone();
    let color = if active {
        nav_text_strong(&ctx)
    } else {
        theme_muted_text(&ctx)
    };
    let mut btn = egui::Button::new(
        egui::RichText::new(icon)
            .size(tokens::ICON_INLINE)
            .color(color),
    )
    .frame_when_inactive(active)
    .corner_radius(5.0)
    .min_size(icon_button_size(&ctx));
    if active {
        btn = btn
            .fill(nav_raised(&ctx))
            .stroke(egui::Stroke::new(1.0, nav_border(&ctx)));
    }
    ui.add(btn).on_hover_text(tooltip)
}

/// Empty state terpusat: ikon besar redup, judul, dan keterangan.
pub fn empty_state(ui: &mut egui::Ui, icon: &str, title: &str, subtitle: &str) {
    let ctx = ui.ctx().clone();
    ui.vertical_centered(|ui| {
        ui.label(
            egui::RichText::new(icon)
                .size(tokens::ICON_EMPTY_STATE)
                .color(nav_text_muted(&ctx).gamma_multiply(0.6)),
        );
        ui.add_space(tokens::SPACE_MD);
        ui.label(
            egui::RichText::new(title)
                .size(tokens::TEXT_TITLE)
                .strong()
                .color(nav_text_strong(&ctx)),
        );
        if !subtitle.is_empty() {
            ui.add_space(tokens::SPACE_XS);
            ui.label(
                egui::RichText::new(subtitle)
                    .size(tokens::TEXT_SMALL)
                    .color(nav_text_muted(&ctx)),
            );
        }
    });
}

/// Judul section dengan ikon, keterangan opsional, dan garis pemisah.
pub fn section_header(ui: &mut egui::Ui, icon: &str, title: &str, hint: Option<&str>) {
    ui.add_space(tokens::SPACE_LG);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(icon)
                .size(tokens::ICON_INLINE)
                .color(theme_muted_text(ui.ctx())),
        );
        ui.label(egui::RichText::new(title).strong().size(13.5));
    });
    if let Some(h) = hint {
        ui.label(
            egui::RichText::new(h)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    }
    ui.add_space(3.0);
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y,
        egui::Stroke::new(1.0, nav_border(ui.ctx())),
    );
    ui.add_space(tokens::SPACE_SM);
}

pub fn render_close_icon_button(ui: &mut egui::Ui) -> egui::Response {
    let size = egui::vec2(20.0, 20.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());

    if ui.is_rect_visible(rect) {
        let hover = response.hovered();
        let bg_color = if hover {
            if ui.visuals().dark_mode {
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 30)
            } else {
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 25)
            }
        } else {
            egui::Color32::TRANSPARENT
        };

        if hover {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(10u8), bg_color);
        }

        let icon_color = if hover {
            ui.visuals().widgets.hovered.fg_stroke.color
        } else {
            ui.visuals().text_color().linear_multiply(0.6)
        };

        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            egui_icons::icons::ICON_CLOSE.codepoint,
            egui::FontId::proportional(tokens::ICON_INLINE),
            icon_color,
        );
    }

    response.on_hover_text("Close")
}

/// Smooth cubic easing out for fluid UI transitions
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Helper to get an animated 0.0 -> 1.0 modal presentation factor
pub fn animate_modal_progress(
    ctx: &egui::Context,
    id_source: &str,
    open: bool,
    duration_secs: f32,
) -> f32 {
    let raw = ctx.animate_value_with_time(
        egui::Id::new(id_source),
        if open { 1.0 } else { 0.0 },
        duration_secs,
    );
    ease_out_cubic(raw)
}

/// Render a smooth dimming backdrop overlay behind modals and spotlights
pub fn render_modal_backdrop(ctx: &egui::Context, id_source: &str, open: bool) -> f32 {
    let progress = animate_modal_progress(ctx, id_source, open, 0.18);
    if progress > 0.01 {
        let is_dark = ctx.global_style().visuals.dark_mode;
        // Kaca: latar diredupkan lebih ringan supaya lapisan di belakang tetap terasa.
        let max_alpha = match (glass_on(), is_dark) {
            (false, true) => 200,
            (false, false) => 130,
            (true, true) => 140,
            (true, false) => 70,
        };
        let alpha = (max_alpha as f32 * progress) as u8;
        let screen_rect = ctx.content_rect();
        let fill_color = if is_dark {
            egui::Color32::from_rgba_unmultiplied(10, 12, 18, alpha)
        } else {
            egui::Color32::from_rgba_unmultiplied(15, 23, 42, alpha)
        };

        egui::Area::new(egui::Id::new(format!("{}_backdrop_area", id_source)))
            .order(egui::Order::Middle)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                ui.painter().rect_filled(screen_rect, 0.0, fill_color);
            });
    }
    progress
}

/// Frame standar untuk seluruh modal/popup window di Tabular.
/// Polos tanpa bar atas bawaan, sudut 12px, border tipis elegan, dan bayangan mendalam.
pub fn modal_window_frame(ctx: &egui::Context) -> egui::Frame {
    let dark = ctx.global_style().visuals.dark_mode;
    if glass_on() {
        // Visuals kaca sudah membawa isi, highlight tepi, dan bayangan lembut.
        return egui::Frame::window(&ctx.global_style()).inner_margin(egui::Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 18,
        });
    }
    egui::Frame::window(&ctx.global_style())
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 18,
        })
        .shadow(egui::Shadow {
            offset: [0, 16],
            blur: 48,
            spread: 4,
            color: egui::Color32::from_black_alpha(200),
        })
        .stroke(egui::Stroke::new(
            1.0,
            if dark {
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 25)
            } else {
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 30)
            },
        ))
}

/// Frame kontainer (card) untuk mengelompokkan elemen/data berkategori sama di dalam modal.
pub fn modal_card_frame(ctx: &egui::Context) -> egui::Frame {
    if glass_on() {
        return glass_card_frame(ctx).inner_margin(egui::Margin::same(14));
    }
    let dark = ctx.global_style().visuals.dark_mode;
    let card_bg = if dark {
        egui::Color32::from_rgb(28, 31, 40)
    } else {
        egui::Color32::from_rgb(248, 250, 253)
    };
    let card_stroke = if dark {
        egui::Color32::from_rgb(46, 50, 64)
    } else {
        egui::Color32::from_rgb(222, 226, 235)
    };
    egui::Frame::new()
        .fill(card_bg)
        .stroke(egui::Stroke::new(1.0, card_stroke))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
}

/// Kartu kaca: lapisan tembus tipis dengan highlight tepi, untuk mengelompokkan
/// isi di dalam modal atau panel. Tanpa margin dalam; pemanggil menambahkannya.
pub fn glass_card_frame(ctx: &egui::Context) -> egui::Frame {
    let dark = ctx.global_style().visuals.dark_mode;
    let fill = if dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 10)
    } else {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 190)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, glass_highlight(dark, 20)))
        .corner_radius(tokens::RADIUS_GLASS)
}

/// Hasil [`confirm_dialog`] pada frame ini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmChoice {
    /// Dialog masih terbuka.
    Pending,
    Confirmed,
    Cancelled,
}

/// Nada dialog konfirmasi: menentukan warna tombol aksi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmTone {
    /// Menghapus atau menimpa: tombol aksi merah.
    Destructive,
    /// Tindakan biasa (mis. checkout): tombol aksi utama.
    Neutral,
}

/// Isi [`confirm_dialog_with`].
pub struct ConfirmSpec<'a> {
    /// Pertanyaan, mis. "Delete suite?".
    pub title: &'a str,
    pub body: &'a str,
    pub action_label: &'a str,
    pub tone: ConfirmTone,
    /// Tampilkan "This cannot be undone." di bawah isi.
    pub irreversible: bool,
}

/// Catatan di bawah isi dialog (hanya untuk tindakan yang tidak bisa dibatalkan).
pub fn confirm_note(spec: &ConfirmSpec) -> Option<&'static str> {
    spec.irreversible.then_some("This cannot be undone.")
}

/// Tombol aksi merah hanya untuk tindakan destruktif.
pub fn confirm_is_danger(tone: ConfirmTone) -> bool {
    tone == ConfirmTone::Destructive
}

/// Dialog konfirmasi bersama: judul berbentuk pertanyaan, isi satu-dua
/// kalimat, lalu tombol "Cancel" (sekunder) di kiri tombol aksi. Esc dan tombol
/// tutup di header berarti `Cancelled`.
pub fn confirm_dialog_with(
    ctx: &egui::Context,
    id_salt: &str,
    spec: &ConfirmSpec,
) -> ConfirmChoice {
    let mut choice = ConfirmChoice::Pending;
    let mut close = false;
    render_modal_backdrop(ctx, id_salt, true);
    egui::Window::new(spec.title)
        .id(egui::Id::new(("confirm_dialog", id_salt)))
        .title_bar(false)
        .frame(modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(380.0)
        .show_fit(ctx, |ui| {
            render_modal_header(ui, spec.title, &mut close);
            modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(spec.body);
                if let Some(note) = confirm_note(spec) {
                    ui.add_space(tokens::SPACE_XS);
                    ui.label(egui::RichText::new(note).small().weak());
                }
            });
            ui.add_space(tokens::SPACE_MD);
            trailing_row(ui, |ui| {
                let action = if confirm_is_danger(spec.tone) {
                    btn_danger_ctx(ctx, spec.action_label)
                } else {
                    btn_primary_ctx(ctx, spec.action_label)
                };
                if ui.add(action).clicked() {
                    choice = ConfirmChoice::Confirmed;
                }
                if ui.add(btn_secondary("Cancel")).clicked() {
                    close = true;
                }
            });
        });
    if (close || ctx.input(|i| i.key_pressed(egui::Key::Escape)))
        && choice == ConfirmChoice::Pending
    {
        choice = ConfirmChoice::Cancelled;
    }
    choice
}

/// Konfirmasi destruktif yang tidak bisa dibatalkan (pembungkus
/// [`confirm_dialog_with`]).
pub fn confirm_dialog(
    ctx: &egui::Context,
    id_salt: &str,
    title: &str,
    body: &str,
    danger_label: &str,
) -> ConfirmChoice {
    confirm_dialog_with(
        ctx,
        id_salt,
        &ConfirmSpec {
            title,
            body,
            action_label: danger_label,
            tone: ConfirmTone::Destructive,
            irreversible: true,
        },
    )
}

/// Isi [`sql_confirm_dialog`]: konfirmasi destruktif yang menampilkan perintah
/// yang akan dijalankan.
pub struct SqlConfirmSpec<'a> {
    /// Pertanyaan, mis. "Drop table?".
    pub title: &'a str,
    /// Nama objek yang terdampak, ditampilkan menonjol (mis. "foxlogger._audit").
    pub object: &'a str,
    /// Satu-dua kalimat tentang akibatnya.
    pub body: &'a str,
    /// Perintah yang akan dijalankan (SQL atau perintah Mongo).
    pub command: &'a str,
    pub action_label: &'a str,
}

/// Dialog konfirmasi destruktif dengan pratinjau perintah: ikon peringatan,
/// nama objek, akibat, blok kode monospace yang bisa diseleksi, catatan
/// "tidak bisa dibatalkan", lalu Cancel + tombol aksi merah. Esc, tombol tutup
/// dan Cancel berarti `Cancelled`.
pub fn sql_confirm_dialog(
    ctx: &egui::Context,
    id_salt: &str,
    spec: &SqlConfirmSpec,
) -> ConfirmChoice {
    const WIDTH: f32 = 440.0;
    let mut choice = ConfirmChoice::Pending;
    let mut close = false;
    let danger = theme_danger(ctx);
    render_modal_backdrop(ctx, id_salt, true);
    egui::Window::new(spec.title)
        .id(egui::Id::new(("sql_confirm_dialog", id_salt)))
        .title_bar(false)
        .frame(modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(WIDTH)
        .show_fit(ctx, |ui| {
            ui.set_width(WIDTH);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                close = true;
            }

            // Header: ikon peringatan dalam lingkaran bernada merah, judul, tombol tutup.
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 16.0, danger.gamma_multiply(0.16));
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    egui_icons::icons::ICON_WARNING.codepoint,
                    egui::FontId::new(18.0, egui_icons::icons::ICON_WARNING.font_family()),
                    danger,
                );
                ui.add_space(tokens::SPACE_SM);
                ui.vertical(|ui| {
                    ui.add_space(tokens::SPACE_2XS);
                    ui.label(
                        egui::RichText::new(spec.title)
                            .size(tokens::TEXT_HEADING)
                            .strong(),
                    );
                    ui.label(
                        egui::RichText::new(spec.object)
                            .size(tokens::TEXT_SMALL)
                            .family(egui::FontFamily::Monospace)
                            .color(ui.visuals().weak_text_color()),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    let close_btn = egui::Button::new(
                        egui_icons::icons::ICON_CLOSE
                            .rich_text()
                            .size(16.0)
                            .color(ui.visuals().weak_text_color()),
                    )
                    .frame(false);
                    if ui
                        .add(close_btn)
                        .on_hover_text("Close (Esc)")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        close = true;
                    }
                });
            });

            ui.add_space(tokens::SPACE_LG);
            ui.label(egui::RichText::new(spec.body).size(tokens::TEXT_BODY));

            // Pratinjau perintah.
            ui.add_space(tokens::SPACE_LG);
            ui.label(
                egui::RichText::new("Command to run")
                    .size(tokens::TEXT_CAPTION)
                    .strong()
                    .color(ui.visuals().weak_text_color()),
            );
            ui.add_space(tokens::SPACE_XS);
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                .corner_radius(egui::CornerRadius::same(tokens::RADIUS_MD))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt(("sql_confirm_cmd", id_salt))
                        .max_height(140.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(spec.command)
                                        .size(tokens::TEXT_SMALL)
                                        .family(egui::FontFamily::Monospace),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                });

            // Catatan tidak bisa dibatalkan.
            ui.add_space(tokens::SPACE_MD);
            egui::Frame::new()
                .fill(danger.gamma_multiply(0.10))
                .stroke(egui::Stroke::new(1.0, danger.gamma_multiply(0.35)))
                .corner_radius(egui::CornerRadius::same(tokens::RADIUS_MD))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            egui_icons::icons::ICON_ERROR_OUTLINE
                                .rich_text()
                                .size(tokens::ICON_INLINE)
                                .color(danger),
                        );
                        ui.label(
                            egui::RichText::new("This cannot be undone.")
                                .size(tokens::TEXT_SMALL)
                                .color(danger),
                        );
                    });
                });

            // Footer: Cancel di kiri tombol aksi, rata kanan. `horizontal` dulu
            // supaya layout kanan-ke-kiri tidak memakan sisa tinggi jendela.
            ui.add_space(tokens::SPACE_XL);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let action =
                        btn_danger_ctx(ctx, spec.action_label).min_size(egui::vec2(96.0, 30.0));
                    if ui.add(action).clicked() {
                        choice = ConfirmChoice::Confirmed;
                    }
                    if ui
                        .add(btn_secondary("Cancel").min_size(egui::vec2(80.0, 30.0)))
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        });
    if close && choice == ConfirmChoice::Pending {
        choice = ConfirmChoice::Cancelled;
    }
    choice
}

/// Kotak "ketik nama untuk konfirmasi" untuk operasi yang menimpa atau
/// menghapus data. Teks yang diketik disimpan di memori egui per `id_salt`
/// sehingga dialog tidak perlu field state sendiri. Mengembalikan `true` bila
/// teks persis sama dengan `expected`.
pub fn type_to_confirm(ui: &mut egui::Ui, id_salt: &str, expected: &str) -> bool {
    let id = egui::Id::new(("type_to_confirm", id_salt));
    let mut typed: String = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    ui.label(
        egui::RichText::new(format!("Type \"{expected}\" to confirm:"))
            .small()
            .strong(),
    );
    ui.add(
        egui::TextEdit::singleline(&mut typed)
            .hint_text(expected)
            .desired_width(f32::INFINITY),
    );
    let matches = typed.trim() == expected;
    ui.ctx().data_mut(|d| d.insert_temp(id, typed));
    matches
}

/// Kosongkan teks [`type_to_confirm`] saat dialog ditutup.
pub fn clear_type_to_confirm(ctx: &egui::Context, id_salt: &str) {
    ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new(("type_to_confirm", id_salt))));
}

/// Render header standar modal: Judul di sisi kiri dan tombol 'X' (Esc) di sisi kanan.
pub fn render_modal_header(
    ui: &mut egui::Ui,
    title: impl Into<egui::RichText>,
    on_close: &mut bool,
) {
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        *on_close = true;
    }

    ui.horizontal(|ui| {
        ui.set_width(ui.available_width());
        ui.heading(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close_btn = egui::Button::new(
                egui_icons::icons::ICON_CLOSE
                    .rich_text()
                    .size(16.0)
                    .color(ui.visuals().weak_text_color()),
            )
            .frame(false);
            if ui
                .add(close_btn)
                .on_hover_text("Close (Esc)")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                *on_close = true;
            }
        });
    });
}

/// Helper untuk merender seksi kartu berkategori dengan judul dan deskripsi opsional.
pub fn render_modal_card<R>(
    ui: &mut egui::Ui,
    title: Option<&str>,
    subtitle: Option<&str>,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    modal_card_frame(ui.ctx())
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if let Some(t) = title {
                ui.label(egui::RichText::new(t).strong().size(13.5));
                if let Some(sub) = subtitle {
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(sub)
                            .size(11.5)
                            .color(ui.visuals().weak_text_color()),
                    );
                }
                ui.add_space(10.0);
            }
            content(ui)
        })
        .inner
}

/// Render a modern macOS/Linear style keyboard shortcut pill badge
pub fn render_shortcut_badge(ui: &mut egui::Ui, shortcut: &str) {
    let is_dark = ui.visuals().dark_mode;
    let bg = if is_dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 18)
    } else {
        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 15)
    };
    let border = if is_dark {
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 30)
    } else {
        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 25)
    };
    let fg = ui.visuals().text_color().linear_multiply(0.85);

    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(egui::CornerRadius::same(4u8))
        .inner_margin(egui::Margin::symmetric(5, 2))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(shortcut)
                    .size(10.5)
                    .family(egui::FontFamily::Monospace)
                    .color(fg),
            );
        });
}

/// Render an interactive execution time / row count badge (e.g. 14ms • 200 rows)
pub fn render_execution_pill(ui: &mut egui::Ui, duration_ms: u128, row_count: usize) {
    let is_dark = ui.visuals().dark_mode;
    let bg = if is_dark {
        egui::Color32::from_rgb(16, 44, 32)
    } else {
        egui::Color32::from_rgb(220, 248, 230)
    };
    let stroke = if is_dark {
        egui::Color32::from_rgb(34, 134, 80)
    } else {
        egui::Color32::from_rgb(70, 180, 110)
    };
    let text_col = if is_dark {
        egui::Color32::from_rgb(110, 235, 160)
    } else {
        egui::Color32::from_rgb(20, 110, 55)
    };

    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0, stroke))
        .corner_radius(egui::CornerRadius::same(12u8))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
                ui.label(
                    egui::RichText::new(egui_icons::icons::ICON_BOLT.codepoint)
                        .size(11.0)
                        .color(text_col),
                );
                ui.label(
                    egui::RichText::new(format!("{}ms • {} rows", duration_ms, row_count))
                        .size(11.5)
                        .strong()
                        .color(text_col),
                );
            });
        });
}

/// Mengembalikan pasangan warna `(icon_color, text_color)` untuk tipe node di sidebar tree.
/// Membedakan Databases, Tables, Columns, Views, Stored Procedures, Triggers, DBA Views, dll.
pub fn sidebar_node_colors(
    node_type: &crate::models::enums::NodeType,
    is_dark: bool,
) -> (egui::Color32, egui::Color32) {
    use crate::models::enums::NodeType;
    if is_dark {
        match node_type {
            NodeType::DatabasesFolder | NodeType::Database => (
                egui::Color32::from_rgb(251, 191, 36),  // Amber-400
                egui::Color32::from_rgb(253, 230, 138), // Amber-200
            ),
            NodeType::TablesFolder | NodeType::Table | NodeType::TableGroupFolder => (
                egui::Color32::from_rgb(56, 189, 248),  // Sky-400
                egui::Color32::from_rgb(186, 230, 253), // Sky-200
            ),
            NodeType::ColumnsFolder | NodeType::Column => (
                egui::Color32::from_rgb(45, 212, 191),  // Teal-400
                egui::Color32::from_rgb(153, 246, 228), // Teal-200
            ),
            NodeType::PrimaryKeysFolder => (
                egui::Color32::from_rgb(252, 211, 77),  // Gold-300
                egui::Color32::from_rgb(254, 240, 138), // Gold-200
            ),
            NodeType::IndexesFolder | NodeType::Index => (
                egui::Color32::from_rgb(251, 146, 60),  // Orange-400
                egui::Color32::from_rgb(254, 215, 170), // Orange-200
            ),
            NodeType::PartitionsFolder => (
                egui::Color32::from_rgb(167, 139, 250), // Purple-400
                egui::Color32::from_rgb(221, 214, 254), // Purple-200
            ),
            NodeType::ViewsFolder | NodeType::View | NodeType::CustomView => (
                egui::Color32::from_rgb(52, 211, 153),  // Emerald-400
                egui::Color32::from_rgb(167, 243, 208), // Emerald-200
            ),
            NodeType::StoredProceduresFolder | NodeType::StoredProcedure => (
                egui::Color32::from_rgb(192, 132, 252), // Purple-400
                egui::Color32::from_rgb(233, 213, 255), // Purple-200
            ),
            NodeType::UserFunctionsFolder | NodeType::UserFunction => (
                egui::Color32::from_rgb(167, 139, 250), // Violet-400
                egui::Color32::from_rgb(221, 214, 254), // Violet-200
            ),
            NodeType::TriggersFolder
            | NodeType::Trigger
            | NodeType::EventsFolder
            | NodeType::Event => (
                egui::Color32::from_rgb(251, 113, 133), // Rose-400
                egui::Color32::from_rgb(254, 205, 211), // Rose-200
            ),
            NodeType::DBAViewsFolder => (
                egui::Color32::from_rgb(251, 113, 133), // Rose-400
                egui::Color32::from_rgb(254, 205, 211), // Rose-200
            ),
            NodeType::UsersFolder => (
                egui::Color32::from_rgb(96, 165, 250),  // Blue-400
                egui::Color32::from_rgb(191, 219, 254), // Blue-200
            ),
            NodeType::PrivilegesFolder => (
                egui::Color32::from_rgb(251, 191, 36),  // Amber-400
                egui::Color32::from_rgb(253, 230, 138), // Amber-200
            ),
            NodeType::ProcessesFolder => (
                egui::Color32::from_rgb(74, 222, 128),  // Green-400
                egui::Color32::from_rgb(187, 247, 208), // Green-200
            ),
            NodeType::StatusFolder => (
                egui::Color32::from_rgb(167, 139, 250), // Purple-400
                egui::Color32::from_rgb(221, 214, 254), // Purple-200
            ),
            NodeType::BlockedQueriesFolder => (
                egui::Color32::from_rgb(248, 113, 113), // Red-400
                egui::Color32::from_rgb(254, 202, 202), // Red-200
            ),
            NodeType::ReplicationStatusFolder | NodeType::MasterStatusFolder => (
                egui::Color32::from_rgb(45, 212, 191),  // Teal-400
                egui::Color32::from_rgb(153, 246, 228), // Teal-200
            ),
            NodeType::MetricsUserActiveFolder => (
                egui::Color32::from_rgb(129, 140, 248), // Indigo-400
                egui::Color32::from_rgb(199, 210, 254), // Indigo-200
            ),
            NodeType::DiagramsFolder | NodeType::Diagram => (
                egui::Color32::from_rgb(147, 197, 253), // Sky-300
                egui::Color32::from_rgb(224, 242, 254), // Sky-100
            ),
            NodeType::QueryFolder | NodeType::Query => (
                egui::Color32::from_rgb(148, 163, 184), // Slate-400
                egui::Color32::from_rgb(226, 232, 240), // Slate-200
            ),
            _ => (
                egui::Color32::from_rgb(203, 213, 225),
                egui::Color32::from_rgb(226, 232, 240),
            ),
        }
    } else {
        // Light mode
        match node_type {
            NodeType::DatabasesFolder | NodeType::Database => (
                egui::Color32::from_rgb(180, 83, 9),  // Amber-700
                egui::Color32::from_rgb(120, 53, 15), // Amber-900
            ),
            NodeType::TablesFolder | NodeType::Table | NodeType::TableGroupFolder => (
                egui::Color32::from_rgb(2, 132, 199), // Sky-600
                egui::Color32::from_rgb(12, 74, 110), // Sky-900
            ),
            NodeType::ColumnsFolder | NodeType::Column => (
                egui::Color32::from_rgb(13, 148, 136), // Teal-600
                egui::Color32::from_rgb(19, 78, 74),   // Teal-900
            ),
            NodeType::PrimaryKeysFolder => (
                egui::Color32::from_rgb(202, 138, 4), // Gold-600
                egui::Color32::from_rgb(113, 63, 18), // Gold-900
            ),
            NodeType::IndexesFolder | NodeType::Index => (
                egui::Color32::from_rgb(234, 88, 12), // Orange-600
                egui::Color32::from_rgb(124, 45, 18), // Orange-900
            ),
            NodeType::PartitionsFolder => (
                egui::Color32::from_rgb(124, 58, 237), // Purple-600
                egui::Color32::from_rgb(76, 29, 149),  // Purple-900
            ),
            NodeType::ViewsFolder | NodeType::View | NodeType::CustomView => (
                egui::Color32::from_rgb(5, 150, 105), // Emerald-600
                egui::Color32::from_rgb(6, 78, 59),   // Emerald-900
            ),
            NodeType::StoredProceduresFolder | NodeType::StoredProcedure => (
                egui::Color32::from_rgb(147, 51, 234), // Purple-600
                egui::Color32::from_rgb(88, 28, 135),  // Purple-900
            ),
            NodeType::UserFunctionsFolder | NodeType::UserFunction => (
                egui::Color32::from_rgb(124, 58, 237), // Violet-600
                egui::Color32::from_rgb(76, 29, 149),  // Violet-900
            ),
            NodeType::TriggersFolder
            | NodeType::Trigger
            | NodeType::EventsFolder
            | NodeType::Event => (
                egui::Color32::from_rgb(225, 29, 72), // Rose-600
                egui::Color32::from_rgb(136, 19, 55), // Rose-900
            ),
            NodeType::DBAViewsFolder => (
                egui::Color32::from_rgb(225, 29, 72), // Rose-600
                egui::Color32::from_rgb(136, 19, 55), // Rose-900
            ),
            NodeType::UsersFolder => (
                egui::Color32::from_rgb(29, 78, 216), // Blue-700
                egui::Color32::from_rgb(30, 58, 138), // Blue-900
            ),
            NodeType::PrivilegesFolder => (
                egui::Color32::from_rgb(180, 83, 9),  // Amber-700
                egui::Color32::from_rgb(120, 53, 15), // Amber-900
            ),
            NodeType::ProcessesFolder => (
                egui::Color32::from_rgb(22, 163, 74), // Green-600
                egui::Color32::from_rgb(20, 83, 45),  // Green-900
            ),
            NodeType::StatusFolder => (
                egui::Color32::from_rgb(124, 58, 237), // Purple-600
                egui::Color32::from_rgb(76, 29, 149),  // Purple-900
            ),
            NodeType::BlockedQueriesFolder => (
                egui::Color32::from_rgb(220, 38, 38), // Red-600
                egui::Color32::from_rgb(127, 29, 29), // Red-900
            ),
            NodeType::ReplicationStatusFolder | NodeType::MasterStatusFolder => (
                egui::Color32::from_rgb(13, 148, 136), // Teal-600
                egui::Color32::from_rgb(19, 78, 74),   // Teal-900
            ),
            NodeType::MetricsUserActiveFolder => (
                egui::Color32::from_rgb(67, 56, 202), // Indigo-700
                egui::Color32::from_rgb(49, 46, 129), // Indigo-900
            ),
            NodeType::DiagramsFolder | NodeType::Diagram => (
                egui::Color32::from_rgb(2, 132, 199), // Sky-600
                egui::Color32::from_rgb(12, 74, 110), // Sky-900
            ),
            NodeType::QueryFolder | NodeType::Query => (
                egui::Color32::from_rgb(100, 116, 139), // Slate-500
                egui::Color32::from_rgb(30, 41, 59),    // Slate-800
            ),
            _ => (
                egui::Color32::from_rgb(71, 85, 105),
                egui::Color32::from_rgb(15, 23, 42),
            ),
        }
    }
}

/// Menentukan warna teks sel dan penanda italic (untuk NULL).
/// Mengombinasikan ColumnMetadata (jika ada) dan parsing nilai cerdas (fallback).
pub fn table_cell_style(
    cell: &str,
    col_type_hint: Option<&str>,
    is_dark: bool,
) -> (egui::Color32, bool) {
    let trimmed = cell.trim();

    // 1. Cek NULL
    if trimmed.is_empty() || crate::models::structs::is_null_cell(cell) {
        let null_color = if is_dark {
            egui::Color32::from_rgb(148, 163, 184) // Slate-400
        } else {
            egui::Color32::from_rgb(100, 116, 139) // Slate-500
        };
        return (null_color, true); // Italic = true
    }

    // 2. Cek Boolean
    let is_bool_type = col_type_hint.is_some_and(|t| {
        let upper = t.to_uppercase();
        upper.contains("BOOL")
    });
    if is_bool_type || trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false")
    {
        let bool_color = if is_dark {
            egui::Color32::from_rgb(192, 132, 252) // Purple-400
        } else {
            egui::Color32::from_rgb(126, 34, 206) // Purple-700
        };
        return (bool_color, false);
    }

    // 3. Cek Integer
    let is_int_type = col_type_hint.is_some_and(|t| {
        let upper = t.to_uppercase();
        upper.contains("INT") || upper.contains("SERIAL")
    });
    let is_int_val = trimmed.parse::<i64>().is_ok();
    if (col_type_hint.is_none() || is_int_type) && is_int_val {
        let int_color = if is_dark {
            egui::Color32::from_rgb(103, 232, 249) // Cyan-300
        } else {
            egui::Color32::from_rgb(2, 132, 199) // Sky-600
        };
        return (int_color, false);
    }

    // 4. Cek Float / Decimal
    let is_float_type = col_type_hint.is_some_and(|t| {
        let upper = t.to_uppercase();
        upper.contains("FLOAT")
            || upper.contains("DOUBLE")
            || upper.contains("DECIMAL")
            || upper.contains("NUMERIC")
            || upper.contains("REAL")
    });
    let is_float_val = trimmed.parse::<f64>().is_ok()
        && (trimmed.contains('.') || trimmed.contains('e') || trimmed.contains('E'));
    if (is_float_type && (is_float_val || is_int_val)) || (col_type_hint.is_none() && is_float_val)
    {
        let float_color = if is_dark {
            egui::Color32::from_rgb(56, 189, 248) // Sky-400
        } else {
            egui::Color32::from_rgb(3, 105, 161) // Sky-700
        };
        return (float_color, false);
    }

    // 5. Cek Date / DateTime / Timestamp
    let is_date_type = col_type_hint.is_some_and(|t| {
        let upper = t.to_uppercase();
        upper.contains("DATE") || upper.contains("TIME")
    });
    let is_iso_date = (trimmed.len() >= 10
        && trimmed.as_bytes().get(4) == Some(&b'-')
        && trimmed.as_bytes().get(7) == Some(&b'-'))
        || (trimmed.len() >= 8
            && trimmed.as_bytes().get(2) == Some(&b':')
            && trimmed.as_bytes().get(5) == Some(&b':'));
    if is_date_type || is_iso_date {
        let date_color = if is_dark {
            egui::Color32::from_rgb(251, 191, 36) // Amber-400
        } else {
            egui::Color32::from_rgb(180, 83, 9) // Amber-700
        };
        return (date_color, false);
    }

    // 6. Cek JSON / Array
    let is_json_type = col_type_hint.is_some_and(|t| t.to_uppercase().contains("JSON"));
    let is_json_val = (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'));
    if is_json_type || is_json_val {
        let json_color = if is_dark {
            egui::Color32::from_rgb(244, 114, 182) // Pink-400
        } else {
            egui::Color32::from_rgb(190, 24, 93) // Pink-700
        };
        return (json_color, false);
    }

    // 7. Default: Text / String
    let text_color = if is_dark {
        egui::Color32::from_rgb(226, 232, 240) // Slate-200 (bersih dan kontras)
    } else {
        egui::Color32::from_rgb(30, 41, 59) // Slate-800
    };
    (text_color, false)
}

/// Mengembalikan (background_color, text_color) untuk sticky header tabel.
pub fn table_header_colors(is_dark: bool, is_pinned: bool) -> (egui::Color32, egui::Color32) {
    if is_dark {
        if is_pinned {
            (
                egui::Color32::from_rgb(37, 48, 74),
                egui::Color32::from_rgb(186, 230, 253),
            )
        } else {
            (
                egui::Color32::from_rgb(28, 32, 44),
                egui::Color32::from_rgb(147, 197, 253), // Soft Sky Blue
            )
        }
    } else if is_pinned {
        (
            egui::Color32::from_rgb(219, 234, 254),
            egui::Color32::from_rgb(30, 58, 138),
        )
    } else {
        (
            egui::Color32::from_rgb(237, 242, 247),
            egui::Color32::from_rgb(30, 64, 175), // Deep Royal Blue
        )
    }
}

/// Mengembalikan warna untuk SQL data type string (misal: "varchar(255)", "int", "datetime", dll.)
pub fn sql_type_color(data_type_str: &str, is_dark: bool) -> egui::Color32 {
    let lower = data_type_str.trim().to_ascii_lowercase();
    let base = lower.split('(').next().unwrap_or(&lower).trim();

    // 1. Integer / Serial / Identity -> Cyan
    if base.contains("int") || base.contains("serial") || base == "rowid" || base == "identity" {
        if is_dark {
            egui::Color32::from_rgb(103, 232, 249) // Cyan-300
        } else {
            egui::Color32::from_rgb(2, 132, 199) // Sky-600
        }
    }
    // 2. Float / Double / Decimal / Numeric / Real -> Sky Blue
    else if base.contains("float")
        || base.contains("double")
        || base.contains("decimal")
        || base.contains("numeric")
        || base.contains("real")
        || base.contains("money")
    {
        if is_dark {
            egui::Color32::from_rgb(56, 189, 248) // Sky-400
        } else {
            egui::Color32::from_rgb(3, 105, 161) // Sky-700
        }
    }
    // 3. String / Text / Char -> Emerald Green
    else if base.contains("char")
        || base.contains("text")
        || base.contains("string")
        || base.contains("clob")
    {
        if is_dark {
            egui::Color32::from_rgb(110, 231, 183) // Emerald-300
        } else {
            egui::Color32::from_rgb(5, 150, 105) // Emerald-600
        }
    }
    // 4. Date / Time / Timestamp / Year -> Amber
    else if base.contains("date") || base.contains("time") || base.contains("year") {
        if is_dark {
            egui::Color32::from_rgb(251, 191, 36) // Amber-400
        } else {
            egui::Color32::from_rgb(180, 83, 9) // Amber-700
        }
    }
    // 5. Boolean / Bit -> Purple
    else if base.contains("bool") || base == "bit" {
        if is_dark {
            egui::Color32::from_rgb(192, 132, 252) // Purple-400
        } else {
            egui::Color32::from_rgb(126, 34, 206) // Purple-700
        }
    }
    // 6. JSON / Binary / UUID / BLOB -> Pink / Fuchsia
    else if base.contains("json")
        || base.contains("blob")
        || base.contains("bytea")
        || base.contains("binary")
        || base.contains("uuid")
        || base.contains("guid")
    {
        if is_dark {
            egui::Color32::from_rgb(244, 114, 182) // Pink-400
        } else {
            egui::Color32::from_rgb(190, 24, 93) // Pink-700
        }
    }
    // 7. Enum / Set -> Indigo
    else if base.contains("enum") || base.contains("set") {
        if is_dark {
            egui::Color32::from_rgb(165, 180, 252) // Indigo-300
        } else {
            egui::Color32::from_rgb(79, 70, 229) // Indigo-600
        }
    }
    // 8. Default
    else if is_dark {
        egui::Color32::from_rgb(203, 213, 225) // Slate-300
    } else {
        egui::Color32::from_rgb(51, 65, 85) // Slate-700
    }
}

/// Mengembalikan warna untuk nama kolom di tampilan struktur tabel.
pub fn column_name_color(is_dark: bool, is_pk: bool) -> egui::Color32 {
    if is_pk {
        if is_dark {
            egui::Color32::from_rgb(252, 211, 77) // Gold-300
        } else {
            egui::Color32::from_rgb(180, 83, 9) // Amber-700
        }
    } else if is_dark {
        egui::Color32::from_rgb(45, 212, 191) // Teal-400
    } else {
        egui::Color32::from_rgb(15, 118, 110) // Teal-700
    }
}

/// Mengembalikan warna untuk nama index di tampilan indeks.
pub fn index_name_color(name: &str, is_unique: bool, is_dark: bool) -> egui::Color32 {
    if name.eq_ignore_ascii_case("PRIMARY")
        || (is_unique && name.to_ascii_lowercase().contains("primary"))
    {
        if is_dark {
            egui::Color32::from_rgb(252, 211, 77) // Gold-300
        } else {
            egui::Color32::from_rgb(180, 83, 9) // Amber-700
        }
    } else if is_unique {
        if is_dark {
            egui::Color32::from_rgb(52, 211, 153) // Emerald-400
        } else {
            egui::Color32::from_rgb(5, 150, 105) // Emerald-600
        }
    } else if is_dark {
        egui::Color32::from_rgb(251, 146, 60) // Orange-400
    } else {
        egui::Color32::from_rgb(234, 88, 12) // Orange-600
    }
}

/// Mengembalikan warna untuk metode/algoritma index (BTREE, HASH, dll.)
pub fn index_algorithm_color(is_dark: bool) -> egui::Color32 {
    if is_dark {
        egui::Color32::from_rgb(165, 180, 252) // Lavender-300
    } else {
        egui::Color32::from_rgb(79, 70, 229) // Indigo-600
    }
}

/// Mengembalikan warna untuk badge nullable ("YES", "NO", "?")
pub fn nullable_badge_color(nullable_str: &str, is_dark: bool) -> egui::Color32 {
    match nullable_str.trim() {
        "NO" => {
            if is_dark {
                egui::Color32::from_rgb(248, 113, 113) // Red-400 (NOT NULL penting terlihat)
            } else {
                egui::Color32::from_rgb(220, 38, 38) // Red-600
            }
        }
        "YES" => {
            if is_dark {
                egui::Color32::from_rgb(148, 163, 184) // Slate-400 (boleh NULL)
            } else {
                egui::Color32::from_rgb(100, 116, 139) // Slate-500
            }
        }
        _ => {
            if is_dark {
                egui::Color32::from_rgb(100, 116, 139) // Muted
            } else {
                egui::Color32::from_rgb(148, 163, 184)
            }
        }
    }
}

/// Mengembalikan warna untuk nomor baris (#) di tabel struktur & indeks.
pub fn table_row_number_color(is_dark: bool) -> egui::Color32 {
    if is_dark {
        egui::Color32::from_rgb(148, 163, 184) // Slate-400
    } else {
        egui::Color32::from_rgb(100, 116, 139) // Slate-500
    }
}

/// Mengembalikan warna untuk kolom "extra" (misal: auto_increment)
pub fn extra_info_color(extra: &str, is_dark: bool) -> egui::Color32 {
    let lower = extra.to_ascii_lowercase();
    if lower.contains("auto_increment") || lower.contains("identity") || lower.contains("generated")
    {
        if is_dark {
            egui::Color32::from_rgb(252, 211, 77) // Gold-300
        } else {
            egui::Color32::from_rgb(180, 83, 9) // Amber-700
        }
    } else if is_dark {
        egui::Color32::from_rgb(148, 163, 184)
    } else {
        egui::Color32::from_rgb(100, 116, 139)
    }
}

/// Mengembalikan warna untuk deskripsi/komentar kolom
pub fn column_description_color(is_dark: bool) -> egui::Color32 {
    if is_dark {
        egui::Color32::from_rgb(203, 213, 225) // Slate-300
    } else {
        egui::Color32::from_rgb(71, 85, 105) // Slate-600
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn glass_level_follows_preference_and_os() {
        assert_eq!(glass_level(false, true), Glass::Off);
        assert_eq!(glass_level(false, false), Glass::Off);
        assert_eq!(glass_level(true, false), Glass::Styled);
        assert_eq!(glass_level(true, true), Glass::Translucent);
    }

    #[test]
    fn glass_visuals_keep_text_and_accent_colours() {
        for base in [dark_visuals(), light_visuals(), light_soft_visuals()] {
            let mut v = base.clone();
            apply_glass_visuals(&mut v, false);
            assert_eq!(v.override_text_color, base.override_text_color);
            assert_eq!(v.selection, base.selection);
            assert_eq!(v.panel_fill, base.panel_fill);
            assert_eq!(v.text_edit_bg_color, base.text_edit_bg_color);
            assert_eq!(
                v.widgets.inactive.fg_stroke,
                base.widgets.inactive.fg_stroke
            );
            // Bentuk kaca: sudut lebih besar dan jendela sedikit tembus.
            assert!(v.widgets.inactive.corner_radius.nw > base.widgets.inactive.corner_radius.nw);
            assert!(v.window_corner_radius.nw >= tokens::RADIUS_GLASS);
            assert!(v.window_fill.a() < 255 && v.window_fill.a() > 200);
        }
        let mut touch = dark_visuals();
        apply_glass_visuals(&mut touch, true);
        let mut desk = dark_visuals();
        apply_glass_visuals(&mut desk, false);
        assert!(touch.widgets.inactive.corner_radius.nw > desk.widgets.inactive.corner_radius.nw);
    }

    #[test]
    fn chrome_is_translucent_only_over_os_glass() {
        let solid = egui::Color32::from_rgb(20, 20, 20);
        assert_eq!(chrome_fill_for(Glass::Off, true, solid), solid);
        assert_eq!(chrome_fill_for(Glass::Styled, false, solid), solid);
        for dark in [true, false] {
            let fill = chrome_fill_for(Glass::Translucent, dark, solid);
            assert!(fill.a() > 0 && fill.a() < 200, "{fill:?}");
        }
    }

    #[test]
    fn confirm_dialog_escape_cancels_and_tone_controls_note() {
        let spec = ConfirmSpec {
            title: "Check out branch?",
            body: "Switch to main.",
            action_label: "Check Out",
            tone: ConfirmTone::Neutral,
            irreversible: false,
        };
        let ctx = egui::Context::default();
        // Header modal memakai family font ikon; daftarkan seperti aplikasi.
        ctx.add_font(egui_icons::font_insert());
        ctx.add_font(egui_icons::font_insert_mdi());
        let mut choice = ConfirmChoice::Confirmed;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            choice = confirm_dialog_with(ui.ctx(), "t", &spec);
        });
        out.textures_delta.clear();
        assert_eq!(choice, ConfirmChoice::Pending);
        let esc = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(esc, |ui| {
            choice = confirm_dialog_with(ui.ctx(), "t", &spec);
        });
        out.textures_delta.clear();
        assert_eq!(choice, ConfirmChoice::Cancelled);

        assert_eq!(confirm_note(&spec), None);
        let destructive = ConfirmSpec {
            tone: ConfirmTone::Destructive,
            irreversible: true,
            ..spec
        };
        assert_eq!(confirm_note(&destructive), Some("This cannot be undone."));
        assert!(confirm_is_danger(ConfirmTone::Destructive));
        assert!(!confirm_is_danger(ConfirmTone::Neutral));
    }

    #[test]
    fn token_scales_increase() {
        use tokens::*;
        let space = [
            SPACE_2XS, SPACE_XS, SPACE_SM, SPACE_MD, SPACE_LG, SPACE_XL, SPACE_2XL,
        ];
        let text = [
            TEXT_CAPTION,
            TEXT_SMALL,
            TEXT_BODY,
            TEXT_TITLE,
            TEXT_HEADING,
        ];
        let radius = [
            RADIUS_SM,
            RADIUS_MD,
            RADIUS_LG,
            RADIUS_PILL,
            RADIUS_GLASS,
            RADIUS_CAPSULE,
        ];
        assert!(space.windows(2).all(|w| w[0] < w[1]));
        assert!(text.windows(2).all(|w| w[0] < w[1]));
        assert!(radius.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn tone_color_matches_theme_helpers() {
        let ctx = egui::Context::default();
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            ctx.set_visuals(visuals);
            assert_eq!(tone_color(&ctx, Tone::Success), theme_success(&ctx));
            assert_eq!(tone_color(&ctx, Tone::Danger), theme_danger(&ctx));
            assert_eq!(tone_color(&ctx, Tone::Warning), theme_warning(&ctx));
            assert_eq!(tone_color(&ctx, Tone::Info), theme_info(&ctx));
            assert_eq!(tone_color(&ctx, Tone::Muted), theme_muted_text(&ctx));
        }
    }

    #[test]
    fn window_theme_defers_to_os_when_following() {
        assert_eq!(
            window_theme(AppTheme::Dark, true),
            egui::SystemTheme::SystemDefault
        );
        assert_eq!(
            window_theme(AppTheme::LightSoft, false),
            egui::SystemTheme::Light
        );
        assert_eq!(window_theme(AppTheme::Dark, false), egui::SystemTheme::Dark);
    }
}
