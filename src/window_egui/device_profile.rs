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
        UiModePreference::Auto => cfg!(any(target_os = "ios", target_os = "android")),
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
    touch_first(ctx) && ctx.content_rect().width() < COLLAPSED_WIDTH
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

        let is_mobile_os = cfg!(target_os = "ios") || cfg!(target_os = "android");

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
}
