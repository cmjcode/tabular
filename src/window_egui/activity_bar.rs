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

/// Item atas: panel sidebar lalu alat project.
pub(crate) const ACTIVITY_ITEMS: &[(ActivityItem, &str, &str)] = &[
    (
        ActivityItem::Panel("Database"),
        "Databases",
        icons::ICON_DATABASE.codepoint,
    ),
    (
        ActivityItem::Panel("APIs"),
        "APIs",
        icons::ICON_API.codepoint,
    ),
    (
        ActivityItem::Panel("Git"),
        "Git",
        icons::ICON_SOURCE_BRANCH.codepoint,
    ),
    (
        ActivityItem::Panel("Collaborations"),
        "Team",
        icons::ICON_ACCOUNT_GROUP.codepoint,
    ),
    (ActivityItem::Separator, "", ""),
    (
        ActivityItem::Command("Project: Home"),
        "Project Home",
        icons::ICON_HOME_OUTLINE.codepoint,
    ),
    (
        ActivityItem::Command("Project: Database Diagram"),
        "Database Diagram",
        icons::ICON_SITEMAP.codepoint,
    ),
    (
        ActivityItem::Command("Project: Integration Tests"),
        "Integration Tests",
        icons::ICON_TEST_TUBE.codepoint,
    ),
    (
        ActivityItem::Command("Project: Security Audit"),
        "Security Audit",
        icons::ICON_SHIELD_CHECK.codepoint,
    ),
    (
        ActivityItem::Command("Project: Data Health"),
        "Data Health",
        icons::ICON_HEART_PULSE.codepoint,
    ),
];

/// Item bawah rail.
const BOTTOM_ITEMS: &[(&str, &str, &str)] = &[
    (
        "View: Notifications",
        "Notifications",
        icons::ICON_BELL_OUTLINE.codepoint,
    ),
    (
        "Preferences: Settings",
        "Preferences",
        icons::ICON_COG.codepoint,
    ),
];

const RAIL_WIDTH: f32 = 44.0;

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

fn rail_button(ui: &mut egui::Ui, icon: &str, tooltip: &str, active: bool) -> egui::Response {
    let size = egui::vec2(RAIL_WIDTH, 40.0);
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
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(20.0),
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
            for (item, tooltip, icon) in ACTIVITY_ITEMS {
                match item {
                    ActivityItem::Panel(menu) => {
                        let active = t.sidebar_visible && t.selected_menu == *menu;
                        if rail_button(ui, icon, tooltip, active).clicked() {
                            panel_click = Some(menu);
                        }
                    }
                    ActivityItem::Command(key) => {
                        if rail_button(ui, icon, tooltip, false).clicked() {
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
                for (key, tooltip, icon) in BOTTOM_ITEMS.iter().rev() {
                    if rail_button(ui, icon, tooltip, false).clicked() {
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

    #[test]
    fn activity_items_include_project_home() {
        assert!(
            ACTIVITY_ITEMS
                .iter()
                .any(|(item, _, _)| matches!(item, ActivityItem::Command("Project: Home")))
        );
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
