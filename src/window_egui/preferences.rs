//! Jendela Preferences: navigasi kiri, halaman per kategori, dan komponen
//! UI bersama (header, section card, baris form, toggle, callout) supaya
//! semua halaman punya tampilan yang seragam dan mengikuti tema aktif.

use super::settings_index;
use crate::window_egui::style::WindowFit as _;
use eframe::egui;

use super::{PrefTab, Tabular, style};
use crate::config::{AiProvider, AppTheme, UiModePreference};
use crate::models::structs::EditorColorTheme;

/// Lebar kolom navigasi kiri.
const NAV_WIDTH: f32 = 184.0;
/// Di bawah lebar layar ini navigasi kiri diganti pilihan halaman di atas isi.
const NARROW_WIDTH: f32 = 620.0;
/// Di bawah lebar baris ini kontrol pindah ke bawah labelnya.
const STACKED_ROW_WIDTH: f32 = 360.0;
/// Tinggi area footer (separator + tombol).
const FOOTER_HEIGHT: f32 = 44.0;
/// Lama pesan umpan balik di footer tetap tampil.
const FEEDBACK_SECS: f32 = 4.0;
/// Keterangan toggle Liquid Glass di Appearance.
const LIQUID_GLASS_HINT: &str = "Rounded glass controls. On macOS the sidebar and toolbars also blur the desktop behind the window, unless Reduce transparency is on.";

impl PrefTab {
    /// Urutan tab di navigasi. Tab Update disembunyikan bila self-update
    /// tidak didukung (build iOS / App Store).
    pub fn visible() -> Vec<PrefTab> {
        let mut tabs = vec![
            PrefTab::ApplicationTheme,
            PrefTab::EditorTheme,
            PrefTab::Performance,
            PrefTab::DataDirectory,
        ];
        if crate::self_update::SELF_UPDATE_SUPPORTED {
            tabs.push(PrefTab::Update);
        }
        if crate::shell_command::SUPPORTED {
            tabs.push(PrefTab::CommandLine);
        }
        tabs.extend([
            PrefTab::AiAssistant,
            PrefTab::Sync,
            PrefTab::Privacy,
            PrefTab::Git,
            PrefTab::HttpClient,
            PrefTab::Labs,
            PrefTab::Plugins,
        ]);
        tabs
    }

    pub fn label(self) -> &'static str {
        crate::i18n::tr(match self {
            PrefTab::ApplicationTheme => "Appearance",
            PrefTab::EditorTheme => "Editor",
            PrefTab::Performance => "Performance",
            PrefTab::DataDirectory => "Data & App Export",
            PrefTab::Update => "Updates",
            PrefTab::CommandLine => "Command Line",
            PrefTab::AiAssistant => "AI Assistant",
            PrefTab::Sync => "Cloud Sync",
            PrefTab::Privacy => "Privacy",
            PrefTab::Git => "Git",
            PrefTab::HttpClient => "HTTP Client",
            PrefTab::Labs => "Labs",
            PrefTab::Plugins => "Plugins",
        })
    }

    pub fn icon(self) -> &'static str {
        use egui_icons::icons as i;
        match self {
            PrefTab::ApplicationTheme => i::ICON_PALETTE.codepoint,
            PrefTab::EditorTheme => i::ICON_CODE.codepoint,
            PrefTab::Performance => i::ICON_SPEED.codepoint,
            PrefTab::DataDirectory => i::ICON_FOLDER.codepoint,
            PrefTab::Update => i::ICON_SYSTEM_UPDATE.codepoint,
            PrefTab::CommandLine => i::ICON_TERMINAL.codepoint,
            PrefTab::AiAssistant => i::ICON_AUTO_AWESOME.codepoint,
            PrefTab::Sync => i::ICON_CLOUD_SYNC.codepoint,
            PrefTab::Privacy => i::ICON_PRIVACY_TIP.codepoint,
            PrefTab::Git => i::ICON_SOURCE_BRANCH.codepoint,
            PrefTab::HttpClient => i::ICON_HTTP.codepoint,
            PrefTab::Labs => i::ICON_FLASK.codepoint,
            PrefTab::Plugins => i::MDI_PUZZLE.codepoint,
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Komponen UI bersama
// ─────────────────────────────────────────────────────────────────────────────

/// Nada status untuk teks status dan callout (dari kit bersama di `style`).
pub(crate) use style::{Tone, tone_color};

/// Judul halaman beserta kalimat pengantar.
pub(crate) fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(egui::RichText::new(title).size(19.0).strong());
    if !subtitle.is_empty() {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(subtitle)
                .size(12.0)
                .color(style::theme_muted_text(ui.ctx())),
        );
    }
    ui.add_space(14.0);
}

/// Section berjudul dengan isi di dalam card bertema.
pub(crate) fn section<R>(
    ui: &mut egui::Ui,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.label(
        egui::RichText::new(title.to_uppercase())
            .size(10.5)
            .strong()
            .color(style::theme_muted_text(ui.ctx())),
    );
    ui.add_space(4.0);
    settings_index::set_current_section(ui.ctx(), Some(title));
    let shown = style::theme_card_frame(ui.ctx())
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add_contents(ui)
        });
    settings_index::set_current_section(ui.ctx(), None);
    if let Some(scroll) = settings_index::highlight_for(ui.ctx(), title, "") {
        settings_index::paint_highlight(ui, shown.response.rect, scroll);
    }
    ui.add_space(16.0);
    shown.inner
}

/// Garis pemisah tipis antar baris di dalam section.
pub(crate) fn divider(ui: &mut egui::Ui) {
    ui.add_space(4.0);
    let color = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, color.gamma_multiply(0.7));
    ui.add_space(4.0);
}

/// Teks bantuan kecil berwarna redup.
pub(crate) fn hint(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(
        egui::RichText::new(text.into())
            .size(11.0)
            .color(style::theme_muted_text(ui.ctx())),
    );
}

/// Teks status berwarna sesuai tone.
pub(crate) fn status(ui: &mut egui::Ui, tone: Tone, text: impl Into<String>) {
    let color = tone_color(ui.ctx(), tone);
    ui.label(egui::RichText::new(text.into()).size(11.5).color(color));
}

/// Kotak pemberitahuan dengan latar tipis sesuai tone.
pub(crate) fn callout(ui: &mut egui::Ui, tone: Tone, add_contents: impl FnOnce(&mut egui::Ui)) {
    let color = tone_color(ui.ctx(), tone);
    egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            add_contents(ui);
        });
}

/// Baris form dua kolom: label (dan hint) di kiri, kontrol di kanan.
/// Kolom kontrol selalu mulai pada posisi x yang sama sehingga rata.
pub(crate) fn row<R>(
    ui: &mut egui::Ui,
    label: &str,
    hint_text: Option<&str>,
    add_control: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    if ui.available_width() < STACKED_ROW_WIDTH {
        let shown = ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(egui::RichText::new(label).size(13.0));
            if let Some(h) = hint_text {
                hint(ui, h);
            }
            ui.add_space(2.0);
            ui.horizontal_wrapped(add_control).inner
        });
        highlight_row(ui, label, shown.response.rect);
        return shown.inner;
    }
    let shown = ui.horizontal(|ui| {
        let total = ui.available_width();
        let label_w = (total * 0.42).clamp(150.0, 300.0);
        ui.allocate_ui_with_layout(
            egui::vec2(label_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(label_w);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(egui::RichText::new(label).size(13.0));
                if let Some(h) = hint_text {
                    hint(ui, h);
                }
            },
        );
        ui.add_space(12.0);
        add_control(ui)
    });
    highlight_row(ui, label, shown.response.rect);
    shown.inner
}

/// Sorot baris yang dituju pencarian Preferences (lihat `settings_index`).
fn highlight_row(ui: &egui::Ui, label: &str, rect: egui::Rect) {
    let section = settings_index::current_section(ui.ctx());
    if let Some(scroll) = settings_index::highlight_for(ui.ctx(), &section, label) {
        settings_index::paint_highlight(ui, rect, scroll);
    }
}

/// Baris dengan toggle switch. Mengembalikan `true` bila nilainya berubah.
pub(crate) fn toggle_row(
    ui: &mut egui::Ui,
    value: &mut bool,
    label: &str,
    hint_text: Option<&str>,
) -> bool {
    let total = ui.available_width();
    if total >= STACKED_ROW_WIDTH {
        return row(ui, label, hint_text, |ui| toggle(ui, value).changed());
    }
    // Sempit: saklar tetap sebaris, label memakai sisa lebarnya.
    let shown = ui.horizontal(|ui| {
        let label_w = (total - 56.0).max(80.0);
        ui.allocate_ui_with_layout(
            egui::vec2(label_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(label_w);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(egui::RichText::new(label).size(13.0));
                if let Some(h) = hint_text {
                    hint(ui, h);
                }
            },
        );
        toggle(ui, value).changed()
    });
    highlight_row(ui, label, shown.response.rect);
    shown.inner
}

/// Field bertumpuk: label di atas, kontrol selebar penuh di bawah.
pub(crate) fn stacked<R>(
    ui: &mut egui::Ui,
    label: &str,
    hint_text: Option<&str>,
    add_control: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let shown = ui.scope(|ui| {
        ui.label(egui::RichText::new(label).size(13.0));
        let r = add_control(ui);
        if let Some(h) = hint_text {
            hint(ui, h);
        }
        r
    });
    highlight_row(ui, label, shown.response.rect);
    shown.inner
}

/// Toggle switch bergaya iOS/macOS dengan animasi.
pub(crate) fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let height = 20.0;
    let desired = egui::vec2(36.0, height);
    let (rect, mut response) = ui.allocate_exact_size(desired, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, "")
    });
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let off_bg = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(70, 74, 84)
        } else {
            egui::Color32::from_rgb(200, 204, 212)
        };
        let bg = off_bg.lerp_to_gamma(style::theme_accent(ui.ctx()), t);
        let radius = rect.height() / 2.0;
        ui.painter().rect_filled(rect, radius, bg);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob = egui::pos2(x, rect.center().y);
        ui.painter()
            .circle_filled(knob, radius - 3.0, egui::Color32::WHITE);
    }
    response
}

/// Kontrol tersegmentasi. Mengembalikan indeks opsi yang baru diklik.
pub(crate) fn segmented(ui: &mut egui::Ui, options: &[&str], selected: usize) -> Option<usize> {
    let accent = style::theme_accent(ui.ctx());
    let mut clicked = None;
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(7.0)
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, opt) in options.iter().enumerate() {
                    let is_sel = i == selected;
                    let mut text = egui::RichText::new(*opt).size(12.0);
                    if is_sel {
                        text = text.color(egui::Color32::WHITE).strong();
                    }
                    let btn = egui::Button::new(text)
                        .fill(if is_sel {
                            accent
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(5.0)
                        .min_size(egui::vec2(72.0, 24.0));
                    if ui.add(btn).clicked() && !is_sel {
                        clicked = Some(i);
                    }
                }
            });
        });
    clicked
}

/// Chip yang bisa dipilih (dipakai untuk "quick pick" model).
pub(crate) fn chip(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    let accent = style::theme_accent(ui.ctx());
    let (fill, stroke, fg) = if selected {
        (
            accent.gamma_multiply(0.18),
            accent,
            ui.visuals().strong_text_color(),
        )
    } else {
        (
            egui::Color32::TRANSPARENT,
            ui.visuals().widgets.inactive.bg_stroke.color,
            ui.visuals().text_color(),
        )
    };
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(11.0).monospace().color(fg))
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, stroke))
            .corner_radius(12.0)
            .min_size(egui::vec2(0.0, 22.0)),
    )
}

/// Deretan chip model pilihan cepat; mengembalikan model yang diklik.
pub(crate) fn quick_pick(
    ui: &mut egui::Ui,
    presets: &[&'static str],
    current: &str,
) -> Option<&'static str> {
    if presets.is_empty() {
        return None;
    }
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        hint(ui, "Quick pick:");
        for &m in presets {
            if chip(ui, m, current == m).clicked() {
                picked = Some(m);
            }
        }
    });
    picked
}

/// Card pilihan yang bisa diklik (judul, deskripsi, tanda centang).
fn choice_card(
    ui: &mut egui::Ui,
    width: f32,
    title: &str,
    desc: &str,
    selected: bool,
) -> egui::Response {
    let size = egui::vec2(width, 64.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        paint_card_background(ui, rect, selected, response.hovered());
        let muted = style::theme_muted_text(ui.ctx());
        let text_col = ui.visuals().strong_text_color();
        let painter = ui.painter();
        painter.text(
            rect.left_top() + egui::vec2(12.0, 12.0),
            egui::Align2::LEFT_TOP,
            title,
            egui::FontId::proportional(13.0),
            text_col,
        );
        let galley = painter.layout(
            desc.to_string(),
            egui::FontId::proportional(11.0),
            muted,
            width - 24.0,
        );
        painter.galley(rect.left_top() + egui::vec2(12.0, 32.0), galley, muted);
        if selected {
            paint_check(ui, rect);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_card_background(ui: &egui::Ui, rect: egui::Rect, selected: bool, hovered: bool) {
    let v = ui.visuals();
    let accent = style::theme_accent(ui.ctx());
    let fill = if selected {
        accent.gamma_multiply(0.08)
    } else if hovered {
        v.widgets.hovered.weak_bg_fill.gamma_multiply(0.5)
    } else {
        v.extreme_bg_color
    };
    let stroke = if selected {
        egui::Stroke::new(1.5, accent)
    } else if hovered {
        egui::Stroke::new(1.0, v.widgets.hovered.bg_stroke.color)
    } else {
        egui::Stroke::new(1.0, v.widgets.noninteractive.bg_stroke.color)
    };
    ui.painter()
        .rect(rect, 8.0, fill, stroke, egui::StrokeKind::Inside);
}

fn paint_check(ui: &egui::Ui, rect: egui::Rect) {
    let accent = style::theme_accent(ui.ctx());
    let center = egui::pos2(rect.right() - 16.0, rect.top() + 18.0);
    ui.painter().circle_filled(center, 8.0, accent);
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        egui_icons::icons::ICON_CHECK.codepoint,
        egui::FontId::proportional(11.0),
        egui::Color32::WHITE,
    );
}

/// Card tema aplikasi dengan pratinjau mini warna tema tersebut.
fn theme_card(
    ui: &mut egui::Ui,
    width: f32,
    theme: AppTheme,
    title: &str,
    caption: &str,
    selected: bool,
) -> egui::Response {
    let size = egui::vec2(width, 150.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        paint_card_background(ui, rect, selected, response.hovered());
        let tv = match theme {
            AppTheme::Dark => style::dark_visuals(),
            AppTheme::Light => style::light_visuals(),
            AppTheme::LightSoft => style::light_soft_visuals(),
        };
        let accent = style::theme_accent(ui.ctx());
        let painter = ui.painter();

        // Pratinjau: panel utama, sidebar, dan beberapa "baris teks".
        let preview = egui::Rect::from_min_size(
            rect.left_top() + egui::vec2(10.0, 10.0),
            egui::vec2(width - 20.0, 70.0),
        );
        painter.rect(
            preview,
            5.0,
            tv.panel_fill,
            egui::Stroke::new(1.0, tv.widgets.noninteractive.bg_stroke.color),
            egui::StrokeKind::Inside,
        );
        let sidebar = egui::Rect::from_min_max(
            preview.left_top() + egui::vec2(1.0, 1.0),
            egui::pos2(
                preview.left() + preview.width() * 0.28,
                preview.bottom() - 1.0,
            ),
        );
        painter.rect_filled(
            sidebar,
            egui::CornerRadius {
                nw: 4,
                sw: 4,
                ne: 0,
                se: 0,
            },
            tv.extreme_bg_color,
        );
        painter.rect_filled(
            egui::Rect::from_min_size(
                sidebar.left_top() + egui::vec2(6.0, 8.0),
                egui::vec2(sidebar.width() - 12.0, 5.0),
            ),
            2.0,
            accent,
        );
        for (i, frac) in [0.55_f32, 0.4, 0.62, 0.3].iter().enumerate() {
            let y = preview.top() + 12.0 + i as f32 * 13.0;
            let x = sidebar.right() + 10.0;
            let w = (preview.right() - x - 10.0) * frac;
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, 5.0)),
                2.0,
                tv.text_color().gamma_multiply(0.45),
            );
        }

        let text_col = ui.visuals().strong_text_color();
        let muted = style::theme_muted_text(ui.ctx());
        painter.text(
            egui::pos2(rect.left() + 12.0, preview.bottom() + 10.0),
            egui::Align2::LEFT_TOP,
            title,
            egui::FontId::proportional(13.0),
            text_col,
        );
        let galley = painter.layout(
            caption.to_string(),
            egui::FontId::proportional(11.0),
            muted,
            width - 24.0,
        );
        painter.galley(
            egui::pos2(rect.left() + 12.0, preview.bottom() + 30.0),
            galley,
            muted,
        );
        if selected {
            paint_check(
                ui,
                egui::Rect::from_min_max(egui::pos2(rect.left(), preview.bottom()), rect.max),
            );
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Lebar card agar `count` card muat dalam satu baris.
fn card_width(ui: &egui::Ui, count: usize, gap: f32, min: f32) -> f32 {
    let avail = ui.available_width();
    ((avail - gap * (count as f32 - 1.0)) / count as f32)
        .max(min)
        .floor()
}

/// Item navigasi kiri: ikon + label, latar lembut dan garis accent saat aktif.
fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> egui::Response {
    let height = ui.spacing().interact_size.y.max(32.0);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let dark = ui.visuals().dark_mode;
        let hovered = response.hovered();
        if selected || hovered {
            let alpha = if selected { 1.0 } else { 0.5 };
            let base = if dark {
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 16)
            } else {
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 12)
            };
            ui.painter()
                .rect_filled(rect, 6.0, base.gamma_multiply(alpha));
        }
        if selected {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top() + 7.0),
                egui::vec2(3.0, rect.height() - 14.0),
            );
            ui.painter()
                .rect_filled(bar, 1.5, style::theme_accent(ui.ctx()));
        }
        let color = if selected {
            ui.visuals().strong_text_color()
        } else if hovered {
            ui.visuals().text_color()
        } else {
            style::theme_muted_text(ui.ctx())
        };
        ui.painter().text(
            egui::pos2(rect.left() + 22.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            icon,
            egui::FontId::proportional(15.0),
            color,
        );
        ui.painter().text(
            egui::pos2(rect.left() + 40.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.0),
            color,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ─────────────────────────────────────────────────────────────────────────────
// Shell dialog
// ─────────────────────────────────────────────────────────────────────────────

impl Tabular {
    /// Render jendela Preferences (modal).
    pub(super) fn render_settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_settings_window {
            return;
        }
        // Preferensi lama bisa menyimpan tab Update di platform tanpa self-update.
        if !PrefTab::visible().contains(&self.settings_active_pref_tab) {
            self.settings_active_pref_tab = PrefTab::ApplicationTheme;
        }

        let screen = ctx.content_rect();
        // Jangan melebihi layar (iPad Split View / Slide Over, M11).
        let dialog_w = 1000.0_f32
            .min(screen.width() - 40.0)
            .max(560.0_f32.min(screen.width() - 16.0));
        let phone = super::device_profile::phone(ctx);
        let narrow = phone || screen.width() < NARROW_WIDTH;
        let dialog_h = if phone {
            screen.height() - 24.0
        } else {
            640.0_f32.min(screen.height() - 60.0).max(380.0)
        };
        let body_h = dialog_h - FOOTER_HEIGHT - 38.0;

        let mut open_flag = true;
        let mut close_requested = false;
        settings_index::publish_target(ctx, &mut self.settings_search_target);

        crate::window_egui::style::render_modal_backdrop(
            ctx,
            "settings_dialog_backdrop",
            self.show_settings_window,
        );

        egui::Window::new("Preferences")
            .open(&mut open_flag)
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .fixed_pos(screen.center())
            .fixed_size(egui::vec2(dialog_w, dialog_h))
            .show_fit(ctx, |ui| {
                crate::window_egui::style::render_modal_header(
                    ui,
                    crate::i18n::tr("Preferences"),
                    &mut close_requested,
                );

                if narrow {
                    self.render_settings_search_field(ui);
                    ui.add_space(style::tokens::SPACE_SM);
                    let searching = !self.settings_search.trim().is_empty();
                    if !searching {
                        self.render_pref_tab_picker(ui);
                        ui.add_space(style::tokens::SPACE_SM);
                    }
                    let content_h =
                        (ui.max_rect().bottom() - ui.cursor().top() - FOOTER_HEIGHT - 12.0)
                            .clamp(80.0, body_h);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), content_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_size(egui::vec2(ui.available_width(), content_h));
                            if searching {
                                self.render_settings_search_results(ui);
                            } else {
                                self.render_pref_content(ui, content_h);
                            }
                        },
                    );
                } else {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;

                        // Navigasi kiri
                        ui.allocate_ui_with_layout(
                            egui::vec2(NAV_WIDTH, body_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_size(egui::vec2(NAV_WIDTH, body_h));
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.add_space(4.0);
                                self.render_settings_search_field(ui);
                                ui.add_space(6.0);
                                if self.settings_search.trim().is_empty() {
                                    for tab in PrefTab::visible() {
                                        let selected = self.settings_active_pref_tab == tab;
                                        if nav_item(ui, tab.icon(), tab.label(), selected).clicked()
                                        {
                                            self.settings_active_pref_tab = tab;
                                        }
                                    }
                                } else {
                                    self.render_settings_search_results(ui);
                                }
                            },
                        );

                        ui.add_space(12.0);
                        let (line, _) =
                            ui.allocate_exact_size(egui::vec2(1.0, body_h), egui::Sense::hover());
                        ui.painter().rect_filled(
                            line,
                            0.0,
                            ui.visuals().widgets.noninteractive.bg_stroke.color,
                        );
                        ui.add_space(20.0);

                        // Konten halaman
                        let content_w = ui.available_width();
                        ui.allocate_ui_with_layout(
                            egui::vec2(content_w, body_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_size(egui::vec2(content_w, body_h));
                                ui.set_max_height(body_h);
                                self.render_pref_content(ui, body_h);
                            },
                        );
                    });
                }

                self.render_pref_footer(ui, &mut close_requested);
            });

        if !open_flag || close_requested {
            self.show_settings_window = false;
        }
    }

    /// Pengganti navigasi kiri di layar sempit: satu pilihan halaman selebar penuh.
    fn render_pref_tab_picker(&mut self, ui: &mut egui::Ui) {
        let current = self.settings_active_pref_tab;
        let text = |tab: PrefTab| format!("{}  {}", tab.icon(), tab.label());
        egui::ComboBox::from_id_salt("settings_tab_picker")
            .width(ui.available_width() - 2.0 * ui.spacing().button_padding.x)
            .height(ui.ctx().content_rect().height() * 0.6)
            .selected_text(text(current))
            .show_ui(ui, |ui| {
                for tab in PrefTab::visible() {
                    ui.selectable_value(&mut self.settings_active_pref_tab, tab, text(tab));
                }
            });
    }

    /// Isi halaman Preferences yang aktif, setinggi `body_h`.
    fn render_pref_content(&mut self, ui: &mut egui::Ui, body_h: f32) {
        if self.settings_active_pref_tab == PrefTab::Plugins {
            ui.add_space(4.0);
            self.render_pref_plugins(ui);
        } else {
            // Isi yang lebih lebar dari ponsel digeser, tidak melebarkan dialognya.
            egui::ScrollArea::new([ui.available_width() < NARROW_WIDTH, true])
                .id_salt((
                    "settings_content_scroll",
                    self.settings_active_pref_tab as u8,
                ))
                .auto_shrink([false, false])
                .max_height(body_h)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    // Sisakan ruang untuk scrollbar di kanan.
                    ui.set_width(ui.available_width() - 14.0);
                    self.render_pref_page(ui);
                    ui.add_space(8.0);
                });
        }
    }

    /// Kolom "Search settings" di atas navigasi Preferences.
    fn render_settings_search_field(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(egui_icons::icons::ICON_SEARCH.codepoint)
                    .color(style::theme_muted_text(ui.ctx())),
            );
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.settings_search)
                    .hint_text("Search settings")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.settings_search_focus) {
                resp.request_focus();
            }
            if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.settings_search.clear();
            }
        });
    }

    /// Daftar hasil pencarian, menggantikan navigasi tab selama kueri terisi.
    fn render_settings_search_results(&mut self, ui: &mut egui::Ui) {
        let results = settings_index::search(&self.settings_search);
        if results.is_empty() {
            hint(ui, "No settings match");
            return;
        }
        let muted = style::theme_muted_text(ui.ctx());
        egui::ScrollArea::vertical()
            .id_salt("settings_search_results")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in results {
                    let title = if entry.label.is_empty() {
                        entry.section
                    } else {
                        entry.label
                    };
                    let resp = ui
                        .vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(egui::RichText::new(title).size(12.5));
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} / {}",
                                    entry.tab.label(),
                                    entry.section
                                ))
                                .size(10.5)
                                .color(muted),
                            );
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.hovered() {
                        ui.painter().rect_filled(
                            resp.rect.expand(2.0),
                            4.0,
                            ui.visuals()
                                .widgets
                                .hovered
                                .weak_bg_fill
                                .gamma_multiply(0.5),
                        );
                    }
                    if resp.clicked() {
                        settings_index::open_settings_at(self, entry);
                    }
                    ui.add_space(4.0);
                }
            });
    }

    fn render_pref_page(&mut self, ui: &mut egui::Ui) {
        match self.settings_active_pref_tab {
            PrefTab::ApplicationTheme => self.render_pref_appearance(ui),
            PrefTab::EditorTheme => self.render_pref_editor(ui),
            PrefTab::Performance => self.render_pref_performance(ui),
            PrefTab::DataDirectory => self.render_pref_data(ui),
            PrefTab::Update => self.render_pref_updates(ui),
            PrefTab::CommandLine => super::shell_command_ui::render(self, ui),
            PrefTab::AiAssistant => self.render_pref_ai(ui),
            PrefTab::Sync => crate::sync::ui_login::render_sync_panel(self, ui),
            PrefTab::Privacy => self.render_pref_privacy(ui),
            PrefTab::Git => super::git_prefs::render(self, ui),
            PrefTab::HttpClient => super::http_client_prefs::render(self, ui),
            PrefTab::Labs => super::labs_ui::render(self, ui),
            PrefTab::Plugins => {}
        }
    }

    fn render_pref_footer(&mut self, ui: &mut egui::Ui, _close_requested: &mut bool) {
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            let recent = self
                .prefs_last_saved_at
                .map(|t| t.elapsed().as_secs_f32() < FEEDBACK_SECS)
                .unwrap_or(false);
            match (&self.prefs_save_feedback, recent) {
                (Some(msg), true) => {
                    status(
                        ui,
                        Tone::Success,
                        format!("{}  {}", egui_icons::icons::ICON_CHECK.codepoint, msg),
                    );
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(500));
                }
                _ if super::device_profile::phone(ui.ctx()) => {}
                _ => hint(ui, crate::i18n::tr("Changes are saved automatically.")),
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Perubahan sudah tersimpan otomatis; "Done" hanya menutup
                // (dan memastikan perubahan terakhir ikut ditulis).
                if ui
                    .add(
                        style::btn_primary_ctx(ui.ctx(), crate::i18n::tr("Done"))
                            .min_size(egui::vec2(80.0, 28.0)),
                    )
                    .clicked()
                {
                    self.prefs_dirty = true;
                    self.try_save_prefs();
                    crate::platform_prefs::persist();
                    self.show_settings_window = false;
                }
            });
        });
    }

    /// Tampilkan pesan singkat di footer Preferences.
    pub(crate) fn set_pref_feedback(&mut self, msg: impl Into<String>) {
        self.prefs_save_feedback = Some(msg.into());
        self.prefs_last_saved_at = Some(std::time::Instant::now());
    }

    pub(crate) fn save_prefs_now(&mut self) {
        self.prefs_dirty = true;
        self.try_save_prefs();
    }

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: Appearance
    // ─────────────────────────────────────────────────────────────────────

    /// Saat mengikuti sistem: samakan `app_theme` dengan tampilan OS (gelap →
    /// Dark, terang → `system_light_theme`). Tidak menandai prefs kotor karena
    /// perubahan dari OS tidak perlu ditulis ke disk. Tanpa info tema dari OS
    /// (mis. iOS/Android), tema tidak diubah.
    pub(crate) fn sync_system_theme(&mut self, ctx: &egui::Context) {
        if !self.follow_system_theme {
            self.theme_follow_primed = false;
            return;
        }
        // Frame pertama sesudah mulai mengikuti: baca OS langsung. Selama tema
        // jendela dipaksa, winit tidak meneruskan perubahan tampilan, jadi
        // `ctx.system_theme()` bisa basi. Sesudahnya event winit sudah cukup.
        let os_dark = if self.theme_follow_primed {
            None
        } else {
            self.theme_follow_primed = true;
            crate::window_chrome::os_prefers_dark()
        };
        let Some(theme) = follow_target(os_dark, ctx.system_theme(), self.system_light_theme)
        else {
            return;
        };
        if theme != self.app_theme {
            self.app_theme = theme;
            if self.link_editor_theme {
                self.advanced_editor.theme = linked_editor_theme(self.app_theme);
            }
        }
    }

    fn apply_app_theme(&mut self, ctx: &egui::Context, theme: AppTheme) {
        self.app_theme = theme;
        let metrics =
            crate::window_egui::device_profile::DeviceUiMetrics::compute(ctx, self.ui_mode);
        style::apply_theme(
            ctx,
            self.app_theme,
            &metrics,
            self.follow_system_theme,
            self.liquid_glass,
        );
        if self.link_editor_theme {
            self.advanced_editor.theme = linked_editor_theme(self.app_theme);
        }
        self.save_prefs_now();
    }

    fn render_pref_appearance(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        page_header(
            ui,
            "Appearance",
            "Choose how Tabular looks and how its controls are sized.",
        );

        section(ui, "Theme", |ui| {
            let themes = [
                (
                    AppTheme::Dark,
                    "Dark",
                    "Rich contrast and calm surfaces for late-night work.",
                ),
                (
                    AppTheme::Light,
                    "Light",
                    "Bright, crisp palette for a clean editor experience.",
                ),
                (
                    AppTheme::LightSoft,
                    "Light Soft",
                    "Gentle warmth with soft backgrounds for long sessions.",
                ),
            ];
            if toggle_row(
                ui,
                &mut self.follow_system_theme,
                "Match system appearance",
                Some("Use Dark when the system is dark and your light theme when it is light."),
            ) {
                self.sync_system_theme(&ctx);
                self.apply_app_theme(&ctx, self.app_theme);
            }
            if toggle_row(
                ui,
                &mut self.liquid_glass,
                "Liquid Glass",
                Some(LIQUID_GLASS_HINT),
            ) {
                self.apply_app_theme(&ctx, self.app_theme);
                ctx.request_repaint();
            }
            let gap = 10.0;
            let w = card_width(ui, themes.len(), gap, 150.0);
            let following = self.follow_system_theme;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                for (theme, title, caption) in themes {
                    let selected = match (following, theme) {
                        (true, AppTheme::Dark) => false,
                        (true, _) => self.system_light_theme == theme,
                        (false, _) => self.app_theme == theme,
                    };
                    if theme_card(ui, w, theme, title, caption, selected).clicked() && !selected {
                        if theme == AppTheme::Dark {
                            // Memilih Dark berarti berhenti mengikuti sistem.
                            self.follow_system_theme = false;
                            self.apply_app_theme(&ctx, theme);
                        } else {
                            self.system_light_theme = theme;
                            if following {
                                self.sync_system_theme(&ctx);
                                self.apply_app_theme(&ctx, self.app_theme);
                            } else {
                                self.apply_app_theme(&ctx, theme);
                            }
                        }
                    }
                }
            });
            if following {
                hint(
                    ui,
                    "Following the system. The light card you pick is used in light mode.",
                );
            }
        });

        section(ui, "Custom theme", |ui| {
            if super::user_theme_ui::render_prefs(self, ui) {
                self.save_prefs_now();
                ctx.request_repaint();
            }
        });

        section(ui, "Activity bar", |ui| {
            ui.label(
                egui::RichText::new(
                    "Hide the tools you do not use. You can also right-click the activity bar.",
                )
                .weak(),
            );
            if super::activity_bar::render_visibility_checkboxes(self, ui) {
                self.save_prefs_now();
            }
        });

        section(ui, "Interface", |ui| {
            let modes = [
                (
                    UiModePreference::Auto,
                    "Automatic",
                    "Detect from the system (iOS/Android) or the screen resolution.",
                ),
                (
                    UiModePreference::Desktop,
                    "Desktop",
                    "Compact, dense controls for mouse and physical keyboard.",
                ),
                (
                    UiModePreference::TouchTablet,
                    "Touch",
                    "44pt touch targets, 38px table rows and a quick keyword toolbar.",
                ),
            ];
            let current = modes.iter().position(|m| m.0 == self.ui_mode).unwrap_or(0);
            let labels: Vec<&str> = modes.iter().map(|m| m.1).collect();
            row(ui, "Interface mode", Some(modes[current].2), |ui| {
                if let Some(i) = segmented(ui, &labels, current) {
                    self.ui_mode = modes[i].0;
                    let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(
                        &ctx,
                        self.ui_mode,
                    );
                    style::apply_theme(
                        &ctx,
                        self.app_theme,
                        &metrics,
                        self.follow_system_theme,
                        self.liquid_glass,
                    );
                    self.save_prefs_now();
                    ctx.request_repaint();
                }
            });

            ui.add_space(8.0);
            row(
                ui,
                "Interface scale",
                Some("Also Cmd+Plus, Cmd+Minus and Cmd+0"),
                |ui| {
                    // Nilai slider disimpan sementara selama drag: zoom langsung
                    // akan menggeser slider di bawah kursor.
                    let id = ui.id().with("pref_ui_scale_drag");
                    let mut pct = ui
                        .data(|d| d.get_temp::<f32>(id))
                        .unwrap_or(self.ui_scale * 100.0);
                    let resp = ui.add(
                        egui::Slider::new(&mut pct, 75.0..=200.0)
                            .suffix("%")
                            .step_by(5.0),
                    );
                    let commit = resp.drag_stopped() || (resp.changed() && !resp.dragged());
                    if resp.dragged() {
                        ui.data_mut(|d| d.insert_temp(id, pct));
                    } else {
                        ui.data_mut(|d| d.remove::<f32>(id));
                    }
                    if commit {
                        self.ui_scale = crate::config::clamp_ui_scale(pct / 100.0);
                        self.save_prefs_now();
                    }
                    if self.ui_scale != 1.0 && ui.button("Reset").clicked() {
                        self.ui_scale = 1.0;
                        self.save_prefs_now();
                    }
                },
            );

            ui.add_space(8.0);
            // Tidak berlaku dengan jari, lihat `menu_bar_auto_hides`.
            let pointer_first = !super::device_profile::is_touch_first(self.ui_mode);
            if pointer_first
                && toggle_row(
                    ui,
                    &mut self.auto_hide_menu_bar,
                    "Auto-hide menu bar",
                    Some(
                        "Hide the top menu bar automatically; reveal by hovering top edge or pressing Alt.",
                    ),
                )
            {
                self.save_prefs_now();
            }
            if toggle_row(
                ui,
                &mut self.touch_key_row,
                "Show key row above keyboard",
                Some(
                    "Tab, Esc, arrows and SQL symbols above the on-screen keyboard (iPhone, iPad).",
                ),
            ) {
                self.save_prefs_now();
            }
            if toggle_row(
                ui,
                &mut self.show_welcome_on_startup,
                "Show Welcome on startup",
                Some("Open the Welcome tab when there is no previous session to restore."),
            ) {
                self.save_prefs_now();
            }
        });

        self.render_pref_language(ui);
    }

    /// Bahasa UI (M6). Bisa dikunci oleh kebijakan terkelola.
    fn render_pref_language(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::{LANGUAGES, tr};
        let managed = crate::managed_policy::current().policy.language.is_some();
        let mut code = crate::platform_prefs::current().language;
        section(ui, tr("Language"), |ui| {
            row(
                ui,
                tr("Interface language"),
                Some(tr(
                    "Applies immediately. Screens that are not translated yet stay in English.",
                )),
                |ui| {
                    let selected_text = LANGUAGES
                        .iter()
                        .find(|(c, _)| *c == code)
                        .map(|(_, n)| n.to_string())
                        .unwrap_or_else(|| tr("System default").to_string());
                    ui.add_enabled_ui(!managed, |ui| {
                        egui::ComboBox::from_id_salt("pref_language")
                            .selected_text(selected_text)
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                let mut changed = ui
                                    .selectable_value(
                                        &mut code,
                                        String::new(),
                                        tr("System default"),
                                    )
                                    .changed();
                                for (c, name) in LANGUAGES {
                                    changed |= ui
                                        .selectable_value(&mut code, c.to_string(), *name)
                                        .changed();
                                }
                                if changed {
                                    crate::platform_prefs::update(|p| p.language = code.clone());
                                    crate::platform_prefs::persist();
                                    ui.ctx().request_repaint();
                                }
                            });
                    });
                    if managed {
                        hint(ui, tr("Managed by your organization"));
                    }
                },
            );
        });
    }

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: Editor
    // ─────────────────────────────────────────────────────────────────────

    fn render_pref_editor(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            "Editor",
            "Syntax highlighting and text settings for the SQL editor.",
        );

        section(ui, "Syntax Theme", |ui| {
            if toggle_row(
                ui,
                &mut self.link_editor_theme,
                "Follow application theme",
                Some("Uses GitHub Dark or GitHub Light to match the current app theme."),
            ) {
                if self.link_editor_theme {
                    self.advanced_editor.theme = linked_editor_theme(self.app_theme);
                }
                self.save_prefs_now();
            }
            divider(ui);

            let themes = [
                (
                    EditorColorTheme::GithubDark,
                    "GitHub Dark",
                    "Dark theme with blue accents",
                ),
                (
                    EditorColorTheme::GithubLight,
                    "GitHub Light",
                    "Clean light theme",
                ),
                (
                    EditorColorTheme::Gruvbox,
                    "Gruvbox",
                    "Warm earthy retro palette",
                ),
            ];
            let gap = 10.0;
            let w = card_width(ui, themes.len(), gap, 150.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                for (theme, name, desc) in themes {
                    let selected = self.advanced_editor.theme == theme;
                    if choice_card(ui, w, name, desc, selected).clicked() && !selected {
                        self.advanced_editor.theme = theme;
                        // Memilih tema manual memutus tautan ke tema aplikasi.
                        self.link_editor_theme = false;
                        self.save_prefs_now();
                    }
                }
            });
        });

        section(ui, "Text", |ui| {
            row(
                ui,
                "Font",
                Some("Used by the SQL editor and other code views."),
                |ui| self.render_code_font_picker(ui),
            );
            ui.add_space(4.0);
            // Pratinjau memakai family Monospace (bukan `.monospace()`, yang
            // dimatikan oleh `override_font_id` global).
            ui.label(
                egui::RichText::new("SELECT id, total FROM orders o  -- 0O 1lI {}[]")
                    .family(egui::FontFamily::Monospace)
                    .size(self.advanced_editor.font_size),
            );
            divider(ui);
            row(ui, "Font size", Some("Between 8 and 32 points."), |ui| {
                let mut fs = self.advanced_editor.font_size as i32;
                if ui
                    .add(egui::DragValue::new(&mut fs).range(8..=32).suffix(" pt"))
                    .changed()
                {
                    self.advanced_editor.font_size = fs as f32;
                    self.save_prefs_now();
                }
            });
            divider(ui);
            if toggle_row(
                ui,
                &mut self.advanced_editor.show_line_numbers,
                "Line numbers",
                None,
            ) {
                self.save_prefs_now();
            }
            divider(ui);
            if toggle_row(
                ui,
                &mut self.advanced_editor.word_wrap,
                "Word wrap",
                Some("Wrap long lines instead of scrolling horizontally."),
            ) {
                self.save_prefs_now();
            }
            divider(ui);
            let mut vim = self.vim_mode;
            if toggle_row(
                ui,
                &mut vim,
                "Vim mode",
                Some(
                    "Normal and insert modes: hjkl, w/b/e, gg/G, x, dd, yy, p, d/c/y with a motion \
                     and counts. The current mode shows in the status bar.",
                ),
            ) {
                crate::editor::vim_input::toggle(self);
                self.save_prefs_now();
            }
        });

        section(ui, "Error checking", |ui| {
            if toggle_row(
                ui,
                &mut self.live_diagnostics,
                "Check queries while typing",
                Some(
                    "Underline syntax errors, unknown tables and columns, ambiguous columns and \
                     other mistakes before you run the query. Uses the cached schema of the connection.",
                ),
            ) {
                self.save_prefs_now();
            }
            divider(ui);
            row(
                ui,
                "Confirm with the server",
                Some(
                    "Prepares each statement on the server without running it, so the server's own \
                     error is shown in place. Only idle pool connections are used.",
                ),
                |ui| {
                    let current = self.diagnostics_server_mode;
                    let mut chosen = current;
                    egui::ComboBox::from_id_salt("pref_diagnostics_server")
                        .selected_text(chosen.label())
                        .show_ui(ui, |ui| {
                            for mode in super::diagnostics_jobs::ServerValidationMode::ALL {
                                ui.selectable_value(&mut chosen, mode, mode.label());
                            }
                        });
                    if chosen != current {
                        self.diagnostics_server_mode = chosen;
                        self.save_prefs_now();
                    }
                },
            );
            divider(ui);
            if toggle_row(
                ui,
                &mut self.live_lints,
                "Suggest style and performance improvements",
                Some(
                    "Point out SELECT *, DELETE or UPDATE without WHERE, DROP without IF EXISTS, \
                     joins without a condition and columns that need an index.",
                ),
            ) {
                self.diagnostics.needs_merge = true;
                self.save_prefs_now();
            }
            divider(ui);
            self.render_hidden_rules(ui);
        });
    }

    /// Daftar aturan yang disembunyikan lewat "Hide this rule" di kartu
    /// diagnostik, dengan tombol untuk menampilkannya lagi.
    fn render_hidden_rules(&mut self, ui: &mut egui::Ui) {
        let mut hidden: Vec<String> = self.diagnostics_disabled_codes.iter().cloned().collect();
        hidden.sort();
        let mut show_again: Option<String> = None;
        row(
            ui,
            "Hidden rules",
            Some("Rules hidden with \"Hide this rule\" on a problem card."),
            |ui| {
                if hidden.is_empty() {
                    ui.weak("None");
                    return;
                }
                ui.vertical(|ui| {
                    for id in &hidden {
                        ui.horizontal(|ui| {
                            let title = crate::query_diagnostics::explain::find_by_id(id)
                                .map(|c| c.title())
                                .unwrap_or("Unknown rule");
                            ui.label(
                                egui::RichText::new(id.as_str())
                                    .family(egui::FontFamily::Monospace)
                                    .weak(),
                            );
                            ui.label(title);
                            if ui.small_button("Show again").clicked() {
                                show_again = Some(id.clone());
                            }
                        });
                    }
                });
            },
        );
        if let Some(id) = show_again {
            self.diagnostics_disabled_codes.remove(&id);
            self.diagnostics.needs_merge = true;
            self.save_prefs_now();
        }
    }

    /// Dropdown font kode + tombol pilih file. Perubahan langsung disimpan;
    /// font dipasang ke egui oleh `apply_code_font` pada frame berikutnya.
    fn render_code_font_picker(&mut self, ui: &mut egui::Ui) {
        let current = self.advanced_editor.font_path.clone();
        let mut chosen = current.clone();
        let installed = crate::code_font::installed_fonts();
        let is_custom = !current.is_empty()
            && !installed
                .iter()
                .any(|f| f.path.to_string_lossy() == current);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("pref_editor_font")
                .selected_text(crate::code_font::label_for(&current))
                .width(200.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut chosen, String::new(), "Hack (built-in)");
                    for font in installed {
                        let path = font.path.to_string_lossy().to_string();
                        ui.selectable_value(&mut chosen, path, &font.label);
                    }
                    if is_custom {
                        ui.selectable_value(
                            &mut chosen,
                            current.clone(),
                            crate::code_font::label_for(&current),
                        );
                    }
                });
            if ui.add(style::btn_secondary("Choose file…")).clicked()
                && let Some(path) = crate::rfd::FileDialog::new()
                    .set_title("Choose a font file")
                    .add_filter("Fonts", &["ttf", "otf", "ttc"])
                    .pick_file()
            {
                chosen = crate::platform_caps::keep_picked_file(path)
                    .to_string_lossy()
                    .to_string();
            }
        });
        if chosen != current {
            self.advanced_editor.font_path = chosen;
            self.save_prefs_now();
            ui.ctx().request_repaint();
        }
    }

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: Performance
    // ─────────────────────────────────────────────────────────────────────

    fn render_pref_performance(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            "Performance",
            "Control how much data is loaded and how long queries may run.",
        );

        section(ui, "Data Loading", |ui| {
            let prev = self.use_server_pagination;
            if toggle_row(
                ui,
                &mut self.use_server_pagination,
                "Server-side pagination",
                Some(
                    "Fetch large tables in pages (e.g. 100 rows) instead of all at once. May not work with every custom query.",
                ),
            ) {
                self.save_prefs_now();
                if prev != self.use_server_pagination && !self.current_table_headers.is_empty() {
                    self.set_pref_feedback(if self.use_server_pagination {
                        "Server pagination enabled. Browse a table to see the difference!"
                    } else {
                        "Client pagination enabled. Data will be loaded all at once."
                    });
                }
            }
            divider(ui);
            row(
                ui,
                "Max rows per result",
                Some(
                    "Larger result sets are truncated (with a notice) so a stray SELECT * cannot exhaust memory.",
                ),
                |ui| {
                    let mut rows = self.max_result_rows as i64;
                    if ui
                        .add(
                            egui::DragValue::new(&mut rows)
                                .range(100..=5_000_000)
                                .speed(100),
                        )
                        .changed()
                    {
                        self.max_result_rows = rows.max(100) as u32;
                        self.save_prefs_now();
                    }
                },
            );
        });

        section(ui, "Query Execution", |ui| {
            row(
                ui,
                "Query timeout",
                Some(
                    "A statement running longer than this is cancelled on the server. 0 = never time out.",
                ),
                |ui| {
                    let mut secs = self.query_timeout_secs as i64;
                    if ui
                        .add(
                            egui::DragValue::new(&mut secs)
                                .range(0..=86_400)
                                .suffix(" s"),
                        )
                        .changed()
                    {
                        self.query_timeout_secs = secs.max(0) as u32;
                        self.save_prefs_now();
                    }
                    if self.query_timeout_secs == 0 {
                        hint(ui, "no limit");
                    }
                },
            );
            divider(ui);
            if toggle_row(
                ui,
                &mut self.notify_long_queries,
                "Notify when long queries finish",
                Some(
                    "Show a system notification when a query runs longer than the threshold and Tabular is not the focused window.",
                ),
            ) {
                self.save_prefs_now();
            }
            if self.notify_long_queries {
                row(ui, "Notification threshold", None, |ui| {
                    let mut secs = self.notify_threshold_secs.max(1) as i64;
                    if ui
                        .add(
                            egui::DragValue::new(&mut secs)
                                .range(1..=86_400)
                                .suffix(" s"),
                        )
                        .changed()
                    {
                        self.notify_threshold_secs = secs.max(1) as u32;
                        self.save_prefs_now();
                    }
                });
            }
        });

        section(ui, "Redis Browser", |ui| {
            row(
                ui,
                "Auto-refresh interval",
                Some("Default interval used when Redis browser auto-refresh is enabled."),
                |ui| {
                    let mut seconds = self.redis_browser_auto_refresh_default_seconds.max(1) as i32;
                    if ui
                        .add(
                            egui::DragValue::new(&mut seconds)
                                .range(1..=3600)
                                .suffix(" s"),
                        )
                        .changed()
                    {
                        self.redis_browser_auto_refresh_default_seconds = seconds.max(1) as u32;
                        self.save_prefs_now();
                    }
                },
            );
        });

        section(ui, "Session & Diagnostics", |ui| {
            if toggle_row(
                ui,
                &mut self.restore_session,
                "Restore session on startup",
                Some("Reopen tabs and unsaved drafts from the last session."),
            ) {
                self.save_prefs_now();
            }
            divider(ui);
            let mut show_system = self.show_system_objects;
            if toggle_row(
                ui,
                &mut show_system,
                "Show system databases and schemas",
                Some(
                    "List information_schema, mysql, sys, postgres, master, msdb and similar in the sidebar.",
                ),
            ) {
                self.apply_show_system_objects(show_system);
            }
            divider(ui);
            let log_hint = format!(
                "Verbose logs (may include SQL text) are written to {}. Leave off for normal use.",
                crate::app_logging::log_file_path().display()
            );
            if toggle_row(
                ui,
                &mut self.enable_debug_logging,
                "Debug logging",
                Some(&log_hint),
            ) {
                self.save_prefs_now();
                crate::app_logging::set_verbose(self.enable_debug_logging);
                self.set_pref_feedback(if self.enable_debug_logging {
                    "Debug logging enabled."
                } else {
                    "Debug logging disabled."
                });
            }
        });
    }

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: Data & Backup
    // ─────────────────────────────────────────────────────────────────────

    fn render_pref_data(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            "Data & App Export",
            "Where Tabular stores connections, saved queries and history, and how to back them up.",
        );

        if self.temp_data_directory.is_empty() {
            self.temp_data_directory = self.data_directory.clone();
        }

        section(ui, "Storage Location", |ui| {
            stacked(ui, "Current location", None, |ui| {
                // Tampilan read-only disamakan dengan style::render_text_field.
                egui::Frame::new()
                    .fill(ui.visuals().text_edit_bg_color())
                    .stroke(ui.visuals().widgets.inactive.bg_stroke)
                    .corner_radius(ui.visuals().widgets.inactive.corner_radius)
                    .inner_margin(egui::Margin::symmetric(9, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&self.data_directory)
                                    .monospace()
                                    .size(12.0),
                            )
                            .selectable(true),
                        );
                    });
            });
            ui.add_space(4.0);
            stacked(ui, "New location", None, |ui| {
                ui.horizontal(|ui| {
                    let browse_w = 96.0;
                    let spacing = 8.0;
                    let field_w = (ui.available_width() - browse_w - spacing).max(120.0);
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut self.temp_data_directory)
                            .hint_text("/absolute/path/to/folder"),
                        field_w,
                        None,
                    );
                    ui.add_space(spacing);
                    let label = format!("{}  Browse", egui_icons::icons::ICON_FOLDER.codepoint);
                    if ui
                        .add(style::btn_field_action(ui, label).min_size(egui::vec2(browse_w, 0.0)))
                        .clicked()
                    {
                        self.handle_directory_picker();
                    }
                });
            });
            ui.add_space(6.0);
            callout(ui, Tone::Warning, |ui| {
                status(
                    ui,
                    Tone::Warning,
                    "Changing the data directory requires restarting the application.",
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let changed = self.temp_data_directory != self.data_directory;
                let valid = !self.temp_data_directory.trim().is_empty()
                    && std::path::Path::new(&self.temp_data_directory).is_absolute();
                if ui
                    .add_enabled(
                        changed && valid,
                        style::btn_primary_ctx(ui.ctx(), "Apply Changes"),
                    )
                    .clicked()
                {
                    self.apply_data_directory();
                }
                if ui.add(style::btn_secondary("Reset to Default")).clicked() {
                    self.temp_data_directory = crate::config::get_default_tabular_dir()
                        .to_string_lossy()
                        .to_string();
                }
                if changed && !valid {
                    status(ui, Tone::Danger, "Enter an absolute path.");
                }
            });
        });

        section(ui, "Export and Import App Data", |ui| {
            hint(
                ui,
                "Export or restore all database connections, saved queries, HTTP API collections and query history as a portable ZIP archive.",
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(style::btn_secondary("📦  Export All Data…"))
                    .clicked()
                {
                    self.show_export_all_dialog = true;
                }
                if ui
                    .add(style::btn_secondary("📥  Import & Restore…"))
                    .clicked()
                {
                    self.show_import_all_dialog = true;
                }
            });
        });
    }

    fn apply_data_directory(&mut self) {
        match crate::config::set_data_dir(&self.temp_data_directory) {
            Ok(()) => {
                self.refresh_data_directory();
                self.save_prefs_now();
                if let Some(rt) = &self.runtime
                    && let Ok(new_store) = rt.block_on(crate::config::ConfigStore::new())
                {
                    self.config_store = Some(new_store);
                    log::debug!("Config store reinitialized for new data directory");
                }
                self.set_pref_feedback("Data directory updated successfully!");
                log::debug!("Data directory changed to: {}", self.data_directory);
            }
            Err(e) => {
                self.toasts
                    .error(format!("Failed to change data directory: {}", e));
            }
        }
    }

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: Updates
    // ─────────────────────────────────────────────────────────────────────

    fn render_pref_updates(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::{tr, trf};
        let policy = crate::managed_policy::current();
        page_header(
            ui,
            tr("Updates"),
            tr("Keep Tabular up to date with the latest GitHub release."),
        );
        if let Some(src) = &policy.source {
            callout(ui, Tone::Info, |ui| {
                ui.label(trf(
                    "Some settings are managed by your organization ({}).",
                    &[&src.display().to_string()],
                ));
            });
            ui.add_space(8.0);
        }
        if policy.below_minimum_version() {
            callout(ui, Tone::Warning, |ui| {
                ui.label(format!(
                    "Your organization requires Tabular {} or newer.",
                    policy.policy.minimum_version.as_deref().unwrap_or_default()
                ));
            });
            ui.add_space(8.0);
        }
        let checks_disabled = crate::platform_prefs::update_check_disabled_by_policy();

        section(ui, tr("Software Update"), |ui| {
            row(ui, tr("Installed version"), None, |ui| {
                ui.label(
                    egui::RichText::new(env!("CARGO_PKG_VERSION"))
                        .monospace()
                        .strong(),
                );
            });
            divider(ui);
            ui.add_enabled_ui(!checks_disabled, |ui| {
                if toggle_row(
                    ui,
                    &mut self.auto_check_updates,
                    tr("Check automatically"),
                    Some(tr(
                        "Look for a new version on startup (at most once a day).",
                    )),
                ) {
                    self.save_prefs_now();
                }
            });
            divider(ui);
            row(ui, tr("Check now"), None, |ui| {
                let checking = self.update_check_in_progress;
                if ui
                    .add_enabled(
                        !checking && !checks_disabled,
                        style::btn_secondary(tr("Check for Updates")),
                    )
                    .clicked()
                {
                    self.check_for_updates(true);
                }
                if checking {
                    ui.spinner();
                    hint(ui, tr("Checking…"));
                }
                if checks_disabled {
                    hint(ui, tr("Managed by your organization"));
                }
            });
            if let Some(err) = &self.update_check_error {
                status(ui, Tone::Danger, format!("Last check failed: {err}"));
            }
        });

        // M8: unduh di latar belakang + pasang saat keluar.
        let mut prefs = crate::platform_prefs::current();
        let auto_locked = policy.policy.automatic_download.is_some();
        let quit_locked = policy.policy.install_on_quit.is_some();
        let mut auto_download = crate::platform_prefs::effective_auto_download();
        let mut install_on_quit = crate::platform_prefs::effective_install_on_quit();
        let mut changed = false;
        section(ui, tr("Download"), |ui| {
            ui.add_enabled_ui(!auto_locked, |ui| {
                if toggle_row(
                    ui,
                    &mut auto_download,
                    tr("Download updates in the background"),
                    Some(tr(
                        "When a new version is found, download it without asking. You still choose when to install.",
                    )),
                ) {
                    prefs.update_auto_download = auto_download;
                    changed = true;
                }
            });
            divider(ui);
            ui.add_enabled_ui(!quit_locked, |ui| {
                if toggle_row(
                    ui,
                    &mut install_on_quit,
                    tr("Install when quitting"),
                    Some(tr(
                        "Apply a downloaded update the next time you quit Tabular, without relaunching.",
                    )),
                ) {
                    prefs.update_install_on_quit = install_on_quit;
                    changed = true;
                }
            });
            if let Some(skipped) = prefs.update_skipped_version.clone() {
                divider(ui);
                row(ui, tr("Skip This Version"), Some(&skipped), |ui| {
                    if ui.add(style::btn_secondary(tr("Clear"))).clicked() {
                        prefs.update_skipped_version = None;
                        changed = true;
                    }
                });
            }
            if self.update_installed && install_on_quit {
                status(
                    ui,
                    Tone::Success,
                    tr("Update ready. It will be installed when you quit."),
                );
            }
        });
        if changed {
            crate::platform_prefs::set(prefs);
            crate::platform_prefs::persist();
        }
    }

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: AI Assistant
    // ─────────────────────────────────────────────────────────────────────

    fn render_pref_ai(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            "AI Assistant",
            "Configure API providers and local CLI coding agents.",
        );

        section(ui, "API Provider", |ui| {
            row(ui, "Provider", None, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for p in AiProvider::ALL {
                        if ui
                            .radio_value(&mut self.ai_provider, p, p.display_name())
                            .clicked()
                        {
                            // Reset model + base URL ke default provider baru.
                            self.ai_settings_model_input = p.default_model().to_string();
                            self.ai_settings_base_url_input = p.default_base_url().to_string();
                            self.ai_model = self.ai_settings_model_input.clone();
                            self.ai_base_url = self.ai_settings_base_url_input.clone();
                            self.save_prefs_now();
                        }
                    }
                });
            });
            if self.ai_provider == AiProvider::GitHub {
                ui.add_space(4.0);
                callout(ui, Tone::Info, |ui| {
                    ui.label(
                        egui::RichText::new("GitHub Copilot / Models")
                            .strong()
                            .size(12.0),
                    );
                    hint(
                        ui,
                        "Requires a GitHub Personal Access Token (PAT) with 'models:read' scope (or 'copilot' scope for Copilot subscribers).",
                    );
                    ui.hyperlink_to(
                        egui::RichText::new("Create a token at github.com/settings/tokens")
                            .size(11.0),
                        "https://github.com/settings/tokens",
                    );
                });
            }
            if self.ai_provider.is_local() {
                ui.add_space(4.0);
                callout(ui, Tone::Info, |ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} runs on this machine",
                            self.ai_provider.display_name()
                        ))
                        .strong()
                        .size(12.0),
                    );
                    let how = match self.ai_provider {
                        AiProvider::Ollama => {
                            "Start it with `ollama serve` and pull a model first (for example `ollama pull llama3.2`). No API key is needed."
                        }
                        AiProvider::LlamaCpp => {
                            "Start `llama-server -m <model.gguf> --port 8080`. The model name is ignored; no API key is needed."
                        }
                        _ => {
                            "Start `mlx_lm.server --model <model> --port 8080`. No API key is needed."
                        }
                    };
                    hint(ui, how);
                });
            }
        });

        section(ui, "Credentials", |ui| {
            row(
                ui,
                "API key",
                Some("Stored locally and only sent to the chosen provider."),
                |ui| {
                    let hint_text = self.ai_provider.api_key_hint();
                    let buttons_w = 70.0;
                    let spacing = 6.0;
                    let field_w = (ui.available_width() - buttons_w - spacing).clamp(160.0, 320.0);
                    let resp = style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut self.ai_settings_api_key_input)
                            .password(true)
                            .hint_text(hint_text),
                        field_w,
                        None,
                    );
                    ui.add_space(spacing);
                    if resp.lost_focus() || ui.add(style::btn_field_action(ui, "Apply")).clicked() {
                        self.ai_api_key = self.ai_settings_api_key_input.clone();
                        self.save_prefs_now();
                        self.set_pref_feedback("API key saved.");
                    }
                },
            );
            divider(ui);
            if self.ai_api_key.is_empty() && !self.ai_provider.requires_api_key() {
                status(
                    ui,
                    Tone::Info,
                    "No API key set. That is fine for this provider unless your server requires one.",
                );
            } else if self.ai_api_key.is_empty() {
                status(
                    ui,
                    Tone::Warning,
                    "⚠ No API key set. The API backend will be unavailable until a key is added.",
                );
            } else {
                status(
                    ui,
                    Tone::Success,
                    format!("Key configured: {}", mask_secret(&self.ai_api_key)),
                );
            }
        });

        section(ui, "Model", |ui| {
            row(ui, "Model", None, |ui| {
                let buttons_w = 140.0;
                let spacing = 6.0;
                let field_w = (ui.available_width() - buttons_w - spacing).clamp(160.0, 320.0);
                let resp = style::render_text_field(
                    ui,
                    egui::TextEdit::singleline(&mut self.ai_settings_model_input)
                        .hint_text(self.ai_provider.default_model()),
                    field_w,
                    None,
                );
                ui.add_space(spacing);
                if resp.lost_focus() || ui.add(style::btn_field_action(ui, "Apply")).clicked() {
                    self.ai_model = self.ai_settings_model_input.clone();
                    self.save_prefs_now();
                }
                ui.add_space(spacing);
                if ui.add(style::btn_field_action(ui, "Default")).clicked() {
                    self.ai_settings_model_input = self.ai_provider.default_model().to_string();
                    self.ai_model = self.ai_settings_model_input.clone();
                    self.save_prefs_now();
                }
            });
            if let Some(m) = quick_pick(
                ui,
                self.ai_provider.preset_models(),
                &self.ai_settings_model_input,
            ) {
                self.ai_settings_model_input = m.to_string();
                self.ai_model = m.to_string();
                self.save_prefs_now();
            }
        });

        section(ui, "Endpoint", |ui| {
            let is_custom = self.ai_provider == AiProvider::Custom;
            let label = if is_custom {
                "Server URL (required)"
            } else {
                "Base URL"
            };
            let default_url = self.ai_provider.default_base_url();
            stacked(ui, label, None, |ui| {
                ui.horizontal(|ui| {
                    let buttons_w = if is_custom { 160.0 } else { 140.0 };
                    let spacing = 6.0;
                    let hint_url = if is_custom {
                        "https://localhost:11434/v1"
                    } else {
                        default_url
                    };
                    let field_w = (ui.available_width() - buttons_w - spacing).max(160.0);
                    let resp = style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut self.ai_settings_base_url_input)
                            .hint_text(hint_url),
                        field_w,
                        None,
                    );
                    ui.add_space(spacing);
                    if resp.lost_focus() || ui.add(style::btn_field_action(ui, "Apply")).clicked() {
                        self.ai_base_url = self.ai_settings_base_url_input.clone();
                        self.save_prefs_now();
                    }
                    ui.add_space(spacing);
                    if ui.add(style::btn_field_action(ui, "Default")).clicked() {
                        self.ai_settings_base_url_input = default_url.to_string();
                        self.ai_base_url = self.ai_settings_base_url_input.clone();
                        self.save_prefs_now();
                    }
                });
            });
            if is_custom {
                hint(
                    ui,
                    "Base URL of your OpenAI-compatible server (e.g. Ollama, LM Studio).",
                );
            } else {
                hint(
                    ui,
                    format!(
                        "Default: {default_url}. Change it for OpenAI-compatible local servers (e.g. Ollama, LM Studio)."
                    ),
                );
            }
        });

        self.render_ai_cli_section(ui);
        self.render_ai_mcp_servers_section(ui);
        self.render_ai_default_target(ui);
        self.render_ai_inline_suggestions_pref(ui);
        self.render_ai_memory_settings(ui);
        if !cfg!(any(target_os = "ios", target_os = "android")) {
            self.render_engram_settings(ui);
        }
        self.render_ai_context_settings(ui);
    }

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: Plugins
    // ─────────────────────────────────────────────────────────────────────

    // ─────────────────────────────────────────────────────────────────────
    // Halaman: Privacy (M12)
    // ─────────────────────────────────────────────────────────────────────

    fn render_pref_privacy(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::{tr, trf};
        use crate::privacy::{self, NetCategory};
        page_header(
            ui,
            tr("Privacy"),
            tr(
                "See every connection Tabular makes outside your databases and turn off the ones you do not want.",
            ),
        );
        if let Some(src) = &crate::managed_policy::current().source {
            callout(ui, Tone::Info, |ui| {
                ui.label(trf(
                    "Some settings are managed by your organization ({}).",
                    &[&src.display().to_string()],
                ));
            });
            ui.add_space(8.0);
        }

        let mut prefs = crate::platform_prefs::current();
        let mut changed = false;
        section(ui, tr("Outbound connections"), |ui| {
            let cats: Vec<NetCategory> = NetCategory::ALL
                .into_iter()
                .filter(|c| c.available())
                .collect();
            for (i, cat) in cats.iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                let locked = privacy::blocked_by_policy(*cat);
                let mut on = privacy::allowed(*cat);
                let hint_text = format!(
                    "{}\n{}: {}",
                    cat.description(),
                    tr("Endpoints"),
                    cat.endpoints().join(", ")
                );
                ui.add_enabled_ui(!locked, |ui| {
                    if toggle_row(ui, &mut on, cat.label(), Some(&hint_text)) {
                        prefs.network.insert(cat.key().to_string(), on);
                        if *cat == NetCategory::Handoff {
                            prefs.handoff_enabled = on;
                        }
                        changed = true;
                    }
                });
                if locked {
                    hint(ui, tr("Disabled by your organization"));
                }
            }
        });

        section(ui, tr("Always initiated by you"), |ui| {
            for (i, (label, text)) in privacy::USER_INITIATED.iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                row(ui, label, Some(text), |_ui| {});
            }
        });

        section(ui, tr("Recent activity (this session)"), |ui| {
            let entries = privacy::recent();
            if entries.is_empty() {
                hint(ui, tr("No outbound requests in this session yet."));
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("privacy_log")
                    .max_height(200.0)
                    .show(ui, |ui| {
                        egui::Grid::new("privacy_log_grid")
                            .num_columns(4)
                            .spacing(egui::vec2(12.0, 4.0))
                            .striped(true)
                            .show(ui, |ui| {
                                for e in entries.iter().take(100) {
                                    ui.label(egui::RichText::new(&e.time).monospace().size(11.0));
                                    ui.label(egui::RichText::new(e.category.label()).size(11.5));
                                    ui.label(egui::RichText::new(&e.target).monospace().size(11.0));
                                    let (tone, text) = if e.allowed {
                                        (Tone::Success, tr("Allowed"))
                                    } else {
                                        (Tone::Danger, tr("Blocked"))
                                    };
                                    status(ui, tone, text);
                                    ui.end_row();
                                }
                            });
                    });
                if ui.add(style::btn_secondary(tr("Clear"))).clicked() {
                    privacy::clear_log();
                }
            }
        });

        if changed {
            crate::platform_prefs::set(prefs);
            crate::platform_prefs::persist();
        }
    }

    fn render_pref_plugins(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            "Plugins",
            "Browse, run and build WebAssembly plugins for the current table.",
        );

        let db_type = self
            .current_connection_id
            .and_then(|cid| self.connections.iter().find(|c| c.id == Some(cid)))
            .map(|c| c.connection_type.clone());

        let selected_rows_vec: Vec<Vec<String>> = self
            .selected_rows
            .iter()
            .filter_map(|&idx| self.current_table_data.get(idx).cloned())
            .collect();

        crate::plugin_runtime::ui::render_plugin_panel(
            ui,
            &mut self.plugin_modal_state,
            &mut self.plugin_manager,
            &self.current_table_name,
            &self.current_table_headers,
            &selected_rows_vec,
            &self.all_table_data,
            Some(&self.structure_columns),
            self.current_column_metadata.as_deref(),
            db_type.as_ref(),
        );
    }
}

/// Tema editor yang dipakai saat tertaut ke tema aplikasi.
fn linked_editor_theme(app: AppTheme) -> EditorColorTheme {
    if app.is_dark() {
        EditorColorTheme::GithubDark
    } else {
        EditorColorTheme::GithubLight
    }
}

/// Samarkan secret: 6 karakter awal + 4 karakter akhir (aman untuk UTF-8).
pub(crate) fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 10 {
        return "•".repeat(chars.len().max(4));
    }
    let head: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// Tema saat mengikuti sistem. `os_dark` (bacaan langsung dari OS) menang atas
/// `ctx_theme` milik egui, yang basi selama tema jendela dipaksa.
pub(crate) fn follow_target(
    os_dark: Option<bool>,
    ctx_theme: Option<egui::Theme>,
    light: AppTheme,
) -> Option<AppTheme> {
    let dark = os_dark.or(ctx_theme.map(|t| t == egui::Theme::Dark))?;
    Some(AppTheme::for_system(dark, light))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabling_follow_prefers_the_os_reading() {
        use crate::config::AppTheme;
        // Bacaan OS langsung menang atas nilai egui yang basi.
        assert_eq!(
            follow_target(Some(false), Some(egui::Theme::Dark), AppTheme::LightSoft),
            Some(AppTheme::LightSoft)
        );
        assert_eq!(
            follow_target(None, Some(egui::Theme::Dark), AppTheme::Light),
            Some(AppTheme::Dark)
        );
        assert_eq!(follow_target(None, None, AppTheme::Light), None);
    }

    #[test]
    fn sync_system_theme_is_noop_when_not_following() {
        let mut t = crate::window_egui::Tabular::new();
        t.follow_system_theme = false;
        t.app_theme = AppTheme::Light;
        let ctx = egui::Context::default();
        t.sync_system_theme(&ctx);
        assert_eq!(t.app_theme, AppTheme::Light);
    }

    #[test]
    fn mask_secret_keeps_head_and_tail() {
        assert_eq!(mask_secret("sk-abcdef123456wxyz"), "sk-abc…wxyz");
    }

    #[test]
    fn mask_secret_hides_short_values_entirely() {
        assert_eq!(mask_secret("abc"), "••••");
        assert_eq!(mask_secret("0123456789"), "••••••••••");
    }

    #[test]
    fn mask_secret_handles_multibyte_chars() {
        // Sebelumnya slicing byte bisa panic pada batas karakter UTF-8.
        let s = "ééééééééééééé";
        assert_eq!(mask_secret(s), "éééééé…éééé");
    }

    #[test]
    fn visible_tabs_start_with_appearance_and_end_with_plugins() {
        let tabs = PrefTab::visible();
        assert_eq!(tabs.first(), Some(&PrefTab::ApplicationTheme));
        assert_eq!(tabs.last(), Some(&PrefTab::Plugins));
        assert_eq!(
            tabs.contains(&PrefTab::Update),
            crate::self_update::SELF_UPDATE_SUPPORTED
        );
        assert_eq!(
            tabs.contains(&PrefTab::CommandLine),
            crate::shell_command::SUPPORTED
        );
    }
}
