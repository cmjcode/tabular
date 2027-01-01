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
/// Tinggi activity bar saat berada di bawah layar ponsel.
pub(crate) const BOTTOM_BAR_HEIGHT: f32 = BUTTON_HEIGHT + style::tokens::SPACE_SM;
const ICON_SIZE: f32 = 16.0;
/// Label di bawah ikon sengaja lebih kecil dari `TEXT_CAPTION` agar muat di rail.
const LABEL_SIZE: f32 = 9.5;

/// Item yang tidak bisa disembunyikan: tanpa Databases sidebar kehilangan
/// isi utamanya.
const ALWAYS_SHOWN: &[&str] = &["Database"];

/// Kunci item untuk preferensi `hidden_activity_items` (separator tidak punya).
pub(crate) fn item_key(item: &ActivityItem) -> Option<&'static str> {
    match item {
        ActivityItem::Panel(k) | ActivityItem::Command(k) => Some(k),
        ActivityItem::Separator => None,
    }
}

/// `key` ada di daftar tersembunyi (dipisah koma).
pub(crate) fn is_hidden(hidden: &str, key: &str) -> bool {
    !ALWAYS_SHOWN.contains(&key) && hidden.split(',').any(|h| h.trim() == key)
}

/// Daftar baru setelah `key` ditampilkan/disembunyikan; urutan dijaga.
pub(crate) fn toggle_hidden(hidden: &str, key: &str) -> String {
    let mut keys: Vec<&str> = hidden
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .collect();
    if let Some(pos) = keys.iter().position(|k| *k == key) {
        keys.remove(pos);
    } else if !ALWAYS_SHOWN.contains(&key) {
        keys.push(key);
    }
    keys.join(",")
}

/// Item yang tampil, separator dibuang bila tak ada item terlihat sesudahnya.
fn visible_items(
    hidden: &str,
) -> Vec<&'static (ActivityItem, &'static str, &'static str, &'static str)> {
    let mut out: Vec<&'static (ActivityItem, &str, &str, &str)> = Vec::new();
    for entry in ACTIVITY_ITEMS {
        match item_key(&entry.0) {
            Some(key) if is_hidden(hidden, key) => {}
            _ => out.push(entry),
        }
    }
    // Separator di akhir atau berurutan tidak berguna.
    let mut cleaned: Vec<&'static (ActivityItem, &str, &str, &str)> = Vec::new();
    for entry in out {
        let is_sep = matches!(entry.0, ActivityItem::Separator);
        if is_sep
            && cleaned
                .last()
                .is_none_or(|l| matches!(l.0, ActivityItem::Separator))
        {
            continue;
        }
        cleaned.push(entry);
    }
    while cleaned
        .last()
        .is_some_and(|l| matches!(l.0, ActivityItem::Separator))
    {
        cleaned.pop();
    }
    cleaned
}

/// Kotak centang "tampil di activity bar" untuk tiap item; dipakai menu klik
/// kanan rail dan Preferences. Mengembalikan true bila ada yang berubah.
pub(crate) fn render_visibility_checkboxes(t: &mut Tabular, ui: &mut egui::Ui) -> bool {
    let mut changed = false;
    for (item, tooltip, ..) in ACTIVITY_ITEMS {
        let Some(key) = item_key(item) else { continue };
        let fixed = ALWAYS_SHOWN.contains(&key);
        let mut shown = !is_hidden(&t.hidden_activity_items, key);
        let resp = ui.add_enabled(!fixed, egui::Checkbox::new(&mut shown, *tooltip));
        if fixed {
            resp.on_disabled_hover_text("Always shown");
        } else if resp.changed() {
            t.hidden_activity_items = toggle_hidden(&t.hidden_activity_items, key);
            changed = true;
        }
    }
    if ui
        .add_enabled(
            !t.hidden_activity_items.is_empty(),
            egui::Button::new("Show All"),
        )
        .clicked()
    {
        t.hidden_activity_items.clear();
        changed = true;
    }
    if changed {
        t.prefs_dirty = true;
    }
    changed
}

/// Isi menu klik kanan rail.
fn customize_menu(t: &mut Tabular, ui: &mut egui::Ui) {
    ui.label(
        egui::RichText::new("Show in activity bar")
            .size(style::tokens::TEXT_CAPTION)
            .weak(),
    );
    render_visibility_checkboxes(t, ui);
}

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

/// Jendela sangat sempit: item yang sama berderet di bawah dan bisa digulir, supaya
/// seluruh lebar tersisa untuk isi.
fn render_bottom_bar(t: &mut Tabular, root_ui: &mut egui::Ui) {
    let ctx = root_ui.ctx().clone();
    // Di atas keyboard layar tempatnya dipakai baris tombol.
    if crate::touch_input::keyboard_visible(&ctx) {
        return;
    }
    let mut panel_click: Option<&'static str> = None;
    let mut command: Option<&'static str> = None;
    egui::Panel::bottom("activity_bar_bottom")
        .resizable(false)
        .exact_size(BOTTOM_BAR_HEIGHT)
        .frame(
            egui::Frame::NONE
                .fill(style::nav_surface(&ctx))
                .stroke(egui::Stroke::new(1.0, style::nav_border(&ctx))),
        )
        .show(root_ui, |ui| {
            egui::ScrollArea::horizontal()
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (item, tooltip, label, icon) in visible_items(&t.hidden_activity_items)
                        {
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
                                ActivityItem::Separator => {}
                            }
                        }
                        for (key, tooltip, label, icon) in BOTTOM_ITEMS {
                            if rail_button(ui, icon, label, tooltip, false).clicked() {
                                command = Some(key);
                            }
                        }
                    });
                });
        });
    if let Some(menu) = panel_click {
        select_panel(t, menu);
    }
    if let Some(key) = command {
        crate::editor::execute_command(t, key);
    }
}

pub(crate) fn render_activity_bar(t: &mut Tabular, root_ui: &mut egui::Ui) {
    let ctx = root_ui.ctx().clone();
    let mut panel_click: Option<&'static str> = None;
    let mut command: Option<&'static str> = None;
    if super::device_profile::typing_only(&ctx) {
        return;
    }
    if super::device_profile::bottom_bar(&ctx) {
        render_bottom_bar(t, root_ui);
        return;
    }
    egui::Panel::left("activity_bar")
        .resizable(false)
        .exact_size(RAIL_WIDTH)
        .frame(
            egui::Frame::NONE
                .fill(style::nav_surface(&ctx))
                .stroke(egui::Stroke::new(1.0, style::nav_border(&ctx))),
        )
        .show(root_ui, |ui| {
            // Latar rail menerima klik kanan untuk mengatur item; tombol yang
            // digambar sesudahnya tetap menang untuk klik kiri.
            let background = ui.interact(
                ui.max_rect(),
                ui.id().with("activity_bar_background"),
                egui::Sense::click(),
            );
            background.context_menu(|ui| customize_menu(t, ui));
            ui.spacing_mut().item_spacing.y = 2.0;
            // Ponsel lanskap: tinggi layar tidak cukup untuk semua item, jadi rail digulir
            // dan item bawah ikut di dalamnya.
            let scroll = super::device_profile::phone(&ctx);
            let mut items = |ui: &mut egui::Ui| {
                ui.add_space(4.0);
                for (item, tooltip, label, icon) in visible_items(&t.hidden_activity_items) {
                    match item {
                        ActivityItem::Panel(menu) => {
                            let active = t.sidebar_visible && t.selected_menu == *menu;
                            let resp = rail_button(ui, icon, label, tooltip, active);
                            if resp.clicked() {
                                panel_click = Some(menu);
                            }
                            resp.context_menu(|ui| customize_menu(t, ui));
                        }
                        ActivityItem::Command(key) => {
                            let resp = rail_button(ui, icon, label, tooltip, false);
                            if resp.clicked() {
                                command = Some(key);
                            }
                            resp.context_menu(|ui| customize_menu(t, ui));
                        }
                        ActivityItem::Separator => {
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                    }
                }
                if scroll {
                    for (key, tooltip, label, icon) in BOTTOM_ITEMS {
                        if rail_button(ui, icon, label, tooltip, false).clicked() {
                            command = Some(key);
                        }
                    }
                }
            };
            if scroll {
                egui::ScrollArea::vertical()
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, items);
                return;
            }
            items(ui);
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
    fn hidden_items_toggle_and_database_stays() {
        let h = toggle_hidden("", "Project: Security Audit");
        assert_eq!(h, "Project: Security Audit");
        assert!(is_hidden(&h, "Project: Security Audit"));
        let h = toggle_hidden(&h, "Collaborations");
        assert_eq!(h, "Project: Security Audit,Collaborations");
        assert_eq!(
            toggle_hidden(&h, "Project: Security Audit"),
            "Collaborations"
        );
        // Databases tidak bisa disembunyikan, juga bila preferensi diubah manual.
        assert_eq!(toggle_hidden("", "Database"), "");
        assert!(!is_hidden("Database", "Database"));
    }

    #[test]
    fn hiding_every_tool_drops_the_separator() {
        let tools: Vec<&str> = ACTIVITY_ITEMS
            .iter()
            .skip_while(|(i, ..)| !matches!(i, ActivityItem::Separator))
            .filter_map(|(i, ..)| item_key(i))
            .collect();
        let hidden = tools.join(",");
        let items = visible_items(&hidden);
        assert!(!items.iter().any(|e| matches!(e.0, ActivityItem::Separator)));
        assert_eq!(visible_items("").len(), ACTIVITY_ITEMS.len());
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
