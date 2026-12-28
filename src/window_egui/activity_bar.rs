//! Activity bar: rail ikon di kiri window. Panel (Databases, APIs, Git,
//! Team) memilih isi sidebar; klik panel yang aktif menyembunyikan atau
//! menampilkan sidebar. Item alat menjalankan kunci perintah yang sama
//! dengan menu bar, jadi menu, palette, dan rail berbagi satu jalur.

use eframe::egui;
use egui_icons::icons;

use super::{Tabular, style};

pub(crate) enum ActivityItem {
    /// Nilai `Tabular::selected_menu`.
    Panel(&'static str),
    /// Kunci perintah untuk `editor::execute_command`.
    Command(&'static str),
    Separator,
}

/// Item atas: Project Home paling atas, lalu panel sidebar, lalu alat project.
/// Isi tuple: (item, tooltip, label pendek di bawah ikon, ikon).
pub(crate) const ACTIVITY_ITEMS: &[(ActivityItem, &str, &str, &str)] = &[
    (
        ActivityItem::Command("Project: Home"),
        "Project Home",
        "Home",
        icons::ICON_HOME_OUTLINE.codepoint,
    ),
    (
        ActivityItem::Panel("Database"),
        "Databases",
        "Database",
        icons::ICON_DATABASE.codepoint,
    ),
    (
        ActivityItem::Panel("APIs"),
        "APIs",
        "APIs",
        icons::ICON_API.codepoint,
    ),
    (
        ActivityItem::Panel("Git"),
        "Git",
        "Git",
        icons::ICON_SOURCE_BRANCH.codepoint,
    ),
    (
        ActivityItem::Panel("Collaborations"),
        "Team",
        "Team",
        icons::ICON_ACCOUNT_GROUP.codepoint,
    ),
    (ActivityItem::Separator, "", "", ""),
    (
        ActivityItem::Command("Project: Database Diagram"),
        "Database Diagram",
        "Diagram",
        icons::ICON_SITEMAP.codepoint,
    ),
    (
        ActivityItem::Command("Project: Integration Tests"),
        "Integration Tests",
        "Tests",
        icons::ICON_TEST_TUBE.codepoint,
    ),
    (
        ActivityItem::Command("Project: Security Audit"),
        "Security Audit",
        "Audit",
        icons::ICON_SHIELD_CHECK.codepoint,
    ),
    (
        ActivityItem::Command("Project: Data Health"),
        "Data Health",
        "Health",
        icons::ICON_HEART_PULSE.codepoint,
    ),
];

/// Item bawah rail.
const BOTTOM_ITEMS: &[(&str, &str, &str, &str)] = &[
    (
        "View: Notifications",
        "Notifications",
        "Alerts",
        icons::ICON_BELL_OUTLINE.codepoint,
    ),
    (
        "Preferences: Settings",
        "Preferences",
        "Settings",
        icons::ICON_COG.codepoint,
    ),
];

const RAIL_WIDTH: f32 = 56.0;
/// Tinggi satu tombol rail (ikon + label).
const BUTTON_HEIGHT: f32 = 42.0;
const ICON_SIZE: f32 = 16.0;
/// Label di bawah ikon sengaja lebih kecil dari `TEXT_CAPTION` agar muat di rail.
const LABEL_SIZE: f32 = 9.5;

/// Hasil klik panel `clicked`: (panel terpilih, sidebar terlihat).
pub(crate) fn activity_click(menu: &str, visible: bool, clicked: &str) -> (String, bool) {
    if menu == clicked {
        (menu.to_string(), !visible)
    } else {
        (clicked.to_string(), true)
    }
}

/// Pilih panel sidebar lewat activity bar (dipakai juga oleh perintah).
pub(crate) fn select_panel(t: &mut Tabular, clicked: &str) {
    let (menu, visible) = activity_click(&t.selected_menu, t.sidebar_visible, clicked);
    if menu == "Git" && t.selected_menu != "Git" && t.git.repos_loaded {
        super::git_jobs::refresh_status(t);
    }
    if menu != t.selected_menu || visible != t.sidebar_visible {
        t.prefs_dirty = true;
    }
    t.selected_menu = menu;
    t.sidebar_visible = visible;
}

fn rail_button(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    tooltip: &str,
    active: bool,
) -> egui::Response {
    let size = egui::vec2(RAIL_WIDTH, BUTTON_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.visuals();
    let color = if active || response.hovered() {
        visuals.strong_text_color()
    } else {
        visuals.weak_text_color()
    };
    if active {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())),
            0.0,
            visuals.selection.bg_fill,
        );
    }
    // Ikon sedikit di atas tengah, label kecil di bawahnya.
    let icon_center = egui::pos2(rect.center().x, rect.center().y - 6.0);
    ui.painter().text(
        icon_center,
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(ICON_SIZE),
        color,
    );
    ui.painter().text(
        egui::pos2(rect.center().x, icon_center.y + ICON_SIZE * 0.5 + 3.0),
        egui::Align2::CENTER_TOP,
        label,
        egui::FontId::proportional(LABEL_SIZE),
        color,
    );
    response.on_hover_text(tooltip)
}

pub(crate) fn render_activity_bar(t: &mut Tabular, root_ui: &mut egui::Ui) {
    let ctx = root_ui.ctx().clone();
    let mut panel_click: Option<&'static str> = None;
    let mut command: Option<&'static str> = None;
    egui::Panel::left("activity_bar")
        .resizable(false)
        .exact_size(RAIL_WIDTH)
        .frame(
            egui::Frame::NONE
                .fill(style::nav_surface(&ctx))
                .stroke(egui::Stroke::new(1.0, style::nav_border(&ctx))),
        )
        .show(root_ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(4.0);
            for (item, tooltip, label, icon) in ACTIVITY_ITEMS {
                match item {
                    ActivityItem::Panel(menu) => {
                        let active = t.sidebar_visible && t.selected_menu == *menu;
                        if rail_button(ui, icon, label, tooltip, active).clicked() {
                            panel_click = Some(menu);
                        }
                    }
                    ActivityItem::Command(key) => {
                        if rail_button(ui, icon, label, tooltip, false).clicked() {
                            command = Some(key);
                        }
                    }
                    ActivityItem::Separator => {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                    }
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                for (key, tooltip, label, icon) in BOTTOM_ITEMS.iter().rev() {
                    if rail_button(ui, icon, label, tooltip, false).clicked() {
                        command = Some(key);
                    }
                }
            });
        });
    if let Some(menu) = panel_click {
        select_panel(t, menu);
    }
    if let Some(key) = command {
        crate::editor::execute_command(t, key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Project Home adalah item pertama rail.
    #[test]
    fn project_home_is_the_first_activity_item() {
        assert!(matches!(
            ACTIVITY_ITEMS.first(),
            Some((ActivityItem::Command("Project: Home"), ..))
        ));
    }

    #[test]
    fn activity_click_toggles_and_switches() {
        assert_eq!(
            activity_click("Database", true, "Database"),
            ("Database".into(), false)
        );
        assert_eq!(
            activity_click("Database", false, "Database"),
            ("Database".into(), true)
        );
        assert_eq!(
            activity_click("Database", false, "Git"),
            ("Git".into(), true)
        );
        assert_eq!(
            activity_click("Database", true, "Git"),
            ("Git".into(), true)
        );
    }

    #[test]
    fn every_activity_command_is_a_menu_command() {
        let keys: Vec<&str> = super::super::app_menu::command_keys().collect();
        let commands = ACTIVITY_ITEMS
            .iter()
            .filter_map(|(item, ..)| match item {
                ActivityItem::Command(k) => Some(*k),
                _ => None,
            })
            .chain(BOTTOM_ITEMS.iter().map(|(k, ..)| *k));
        for key in commands {
            assert!(keys.contains(&key), "{key} is not a menu command");
        }
    }
}
