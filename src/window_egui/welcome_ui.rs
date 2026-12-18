//! Tab Welcome dan pembuka panduan yang dibundel (Help > What's New, User Guide).
//!
//! Tab Welcome tidak pernah disimpan ke sesi: ia dibuka oleh aturan startup
//! (`startup_page`) saat tidak ada sesi yang dipulihkan, atau dari Help > Welcome.

use eframe::egui;
use egui_icons::icons;

use crate::in_app_docs::{self, Guide};

use super::Tabular;

#[derive(Clone, Debug, Default)]
pub struct WelcomeTabState;

#[derive(Debug, PartialEq)]
pub(crate) enum StartupPage {
    Nothing,
    Welcome,
    WhatsNew,
}

/// `existing_user`: sudah ada koneksi tersimpan (membedakan upgrade dari
/// instalasi baru saat `last_seen` masih kosong).
pub(crate) fn startup_page(
    show_welcome: bool,
    last_seen: &str,
    current: &str,
    untouched_start: bool,
    existing_user: bool,
) -> StartupPage {
    let upgraded = in_app_docs::should_show_whats_new(last_seen, current)
        || (last_seen.trim().is_empty() && existing_user);
    if upgraded {
        StartupPage::WhatsNew
    } else if show_welcome && untouched_start {
        StartupPage::Welcome
    } else {
        StartupPage::Nothing
    }
}

/// Tombol bagian Start: (label, ikon, kunci perintah yang sudah ada).
pub(crate) const START_ACTIONS: &[(&str, &str, &str)] = &[
    (
        "New Connection",
        icons::ICON_ADD.codepoint,
        "Database: New Connection",
    ),
    (
        "Try the Sample Database",
        icons::ICON_DATASET.codepoint,
        "Database: Add Sample Database",
    ),
    (
        "New Query",
        icons::ICON_DESCRIPTION.codepoint,
        "Query: New Tab",
    ),
    (
        "Open File",
        icons::ICON_FOLDER_OPEN.codepoint,
        "File: Open File...",
    ),
    (
        "Set Up from Git Folder",
        icons::ICON_SOURCE.codepoint,
        "Project: Set Up from Git Folder",
    ),
    (
        "Keyboard Shortcuts",
        icons::ICON_KEYBOARD.codepoint,
        "Help: Keyboard Shortcuts",
    ),
    (
        "Preferences",
        icons::ICON_TUNE.codepoint,
        "Preferences: Settings",
    ),
];

const MAX_RECENT_CONNECTIONS: usize = 6;

/// Tulis panduan ke folder help (di latar) lalu buka di File Viewer.
pub(crate) fn open_guide(t: &mut Tabular, guide: &'static Guide) {
    open_guide_with(t, guide, false);
}

/// Seperti `open_guide`; bila `replace_blank`, tab query kosong bawaan
/// startup ditutup setelah panduan terbuka.
fn open_guide_with(t: &mut Tabular, guide: &'static Guide, replace_blank: bool) {
    t.spawn_then_once(
        format!("guide:{}", guide.file),
        async move {
            tokio::task::spawn_blocking(move || {
                in_app_docs::materialize(&in_app_docs::help_dir(), guide)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r)
        },
        move |t: &mut Tabular, res: Result<std::path::PathBuf, String>| match res {
            Ok(path) => {
                let blank = replace_blank
                    .then(|| crate::editor::find_initial_blank_tab(t))
                    .flatten();
                let before = t.query_tabs.len();
                super::file_viewer_ui::open_path(t, &path);
                if let Some(i) = blank
                    && t.query_tabs.len() > before
                {
                    crate::editor::close_tab(t, i);
                }
            }
            Err(e) => t
                .toasts
                .error(format!("Could not open {}: {e}", guide.title)),
        },
    );
}

/// Aktifkan tab Welcome yang ada atau buat baru.
pub(crate) fn open_welcome(t: &mut Tabular) {
    if let Some(idx) = t
        .query_tabs
        .iter()
        .position(|tab| tab.welcome_state.is_some())
    {
        crate::editor::switch_to_tab(t, idx);
        return;
    }
    crate::editor::create_new_tab(t, "Welcome".to_string(), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.welcome_state = Some(WelcomeTabState);
    }
}

/// Sekali per sesi, setelah preferensi dan pemulihan sesi selesai: buka
/// What's New (setelah upgrade) atau Welcome (startup tanpa sesi).
pub(crate) fn startup_tick(t: &mut Tabular) {
    if t.startup_page_done || !t.prefs_loaded || !t.session_restore_done {
        return;
    }
    t.startup_page_done = true;
    let current = env!("CARGO_PKG_VERSION");
    let page = startup_page(
        t.show_welcome_on_startup,
        &t.last_seen_version,
        current,
        crate::session_restore::is_untouched_start(t),
        is_existing_user(&t.connections),
    );
    match page {
        StartupPage::WhatsNew => open_guide_with(t, &in_app_docs::WHATS_NEW, true),
        StartupPage::Welcome => {
            let blank = crate::editor::find_initial_blank_tab(t);
            let before = t.query_tabs.len();
            open_welcome(t);
            if let Some(i) = blank
                && t.query_tabs.len() > before
            {
                crate::editor::close_tab(t, i);
            }
        }
        StartupPage::Nothing => {}
    }
    if t.last_seen_version != current {
        t.last_seen_version = current.to_string();
        t.prefs_dirty = true;
    }
}

enum WelcomeAction {
    Command(&'static str),
    Connection(i64),
    Guide(&'static Guide),
}

fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.add_space(18.0);
    ui.label(
        egui::RichText::new(title.to_uppercase())
            .size(11.0)
            .strong()
            .color(super::style::theme_muted_text(ui.ctx())),
    );
    ui.add_space(6.0);
}

fn tile(ui: &mut egui::Ui, icon: &str, label: &str) -> bool {
    ui.add(
        egui::Button::new(egui::RichText::new(format!("{icon}  {label}")).size(13.0))
            .min_size(egui::vec2(210.0, 34.0)),
    )
    .clicked()
}

pub(crate) fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let mut action: Option<WelcomeAction> = None;
    let recent: Vec<(String, i64)> = t
        .connections
        .iter()
        .filter_map(|c| c.id.map(|id| (c.name.clone(), id)))
        .take(MAX_RECENT_CONNECTIONS)
        .collect();
    let mut show_on_startup = t.show_welcome_on_startup;

    egui::ScrollArea::vertical()
        .id_salt("welcome_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_width();
            let w = avail.min(880.0);
            ui.horizontal(|ui| {
                ui.add_space(((avail - w) / 2.0).max(0.0));
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.add_space(28.0);
                    ui.label(
                        egui::RichText::new("Welcome to Tabular")
                            .size(26.0)
                            .strong(),
                    );
                    ui.label(
                        egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .color(super::style::theme_muted_text(ui.ctx())),
                    );

                    section_title(ui, "Start");
                    ui.horizontal_wrapped(|ui| {
                        for (label, icon, key) in START_ACTIONS {
                            if tile(ui, icon, label) {
                                action = Some(WelcomeAction::Command(key));
                            }
                        }
                    });

                    if !recent.is_empty() {
                        section_title(ui, "Recent connections");
                        ui.horizontal_wrapped(|ui| {
                            for (name, id) in &recent {
                                if tile(ui, icons::MDI_DATABASE.codepoint, name) {
                                    action = Some(WelcomeAction::Connection(*id));
                                }
                            }
                        });
                    }

                    section_title(ui, "Learn");
                    ui.horizontal_wrapped(|ui| {
                        if tile(ui, icons::ICON_NEW_RELEASES.codepoint, "What's New") {
                            action = Some(WelcomeAction::Guide(&in_app_docs::WHATS_NEW));
                        }
                        for guide in in_app_docs::GUIDES {
                            if tile(ui, icons::ICON_MENU_BOOK.codepoint, guide.title) {
                                action = Some(WelcomeAction::Guide(guide));
                            }
                        }
                        if tile(
                            ui,
                            icons::ICON_OPEN_IN_NEW.codepoint,
                            "Online documentation",
                        ) {
                            action = Some(WelcomeAction::Command("Help: Documentation"));
                        }
                    });

                    ui.add_space(24.0);
                    super::preferences::toggle_row(
                        ui,
                        &mut show_on_startup,
                        "Show Welcome on startup",
                        Some("Open the Welcome tab when there is no previous session to restore."),
                    );
                    ui.add_space(24.0);
                });
            });
        });

    if show_on_startup != t.show_welcome_on_startup {
        t.show_welcome_on_startup = show_on_startup;
        t.prefs_dirty = true;
    }
    match action {
        Some(WelcomeAction::Command(key)) => crate::editor::execute_command(t, key),
        // Lewat aturan sidebar: HTTP API dan Redis membuka tab khususnya.
        Some(WelcomeAction::Connection(id)) => {
            t.open_connection_tab(id);
        }
        Some(WelcomeAction::Guide(guide)) => open_guide(t, guide),
        None => {}
    }
}

/// Pengguna lama = punya koneksi selain database contoh (iOS membuat
/// "Sample Database" otomatis pada peluncuran pertama).
pub(crate) fn is_existing_user(connections: &[crate::models::structs::ConnectionConfig]) -> bool {
    connections
        .iter()
        .any(|c| c.name != crate::sample_data::SAMPLE_CONNECTION_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_database_alone_is_not_an_existing_user() {
        let sample = crate::models::structs::ConnectionConfig {
            name: "Sample Database".into(),
            ..Default::default()
        };
        let mine = crate::models::structs::ConnectionConfig {
            name: "orders-prod".into(),
            ..Default::default()
        };
        assert!(!is_existing_user(&[]));
        assert!(!is_existing_user(std::slice::from_ref(&sample)));
        assert!(is_existing_user(&[sample, mine]));
    }

    #[test]
    fn startup_page_rules() {
        use StartupPage::*;
        assert_eq!(startup_page(true, "", "1.18.0", true, false), Welcome);
        assert_eq!(startup_page(false, "", "1.18.0", true, false), Nothing);
        assert_eq!(startup_page(true, "", "1.18.0", true, true), WhatsNew);
        assert_eq!(
            startup_page(true, "1.17.0", "1.18.0", false, true),
            WhatsNew
        );
        // Sesi yang dipulihkan tidak pernah diganti.
        assert_eq!(startup_page(true, "1.18.0", "1.18.0", false, true), Nothing);
    }

    #[test]
    fn start_actions_are_real_commands() {
        let keys: Vec<&str> = super::super::app_menu::command_keys().collect();
        for (label, _, key) in START_ACTIONS {
            assert!(keys.contains(key), "{label}: {key} is not a command");
        }
    }

    #[test]
    fn open_welcome_reuses_existing_tab() {
        let mut t = Tabular::new();
        open_welcome(&mut t);
        open_welcome(&mut t);
        let n = t
            .query_tabs
            .iter()
            .filter(|tab| tab.welcome_state.is_some())
            .count();
        assert_eq!(n, 1);
        assert!(t.query_tabs[t.active_tab_index].welcome_state.is_some());
    }

    #[test]
    fn startup_tick_records_the_version_once() {
        let mut t = Tabular::new();
        t.prefs_loaded = true;
        t.session_restore_done = true;
        t.last_seen_version = "1.18.0-old".into();
        t.show_welcome_on_startup = false;
        startup_tick(&mut t);
        assert_eq!(t.last_seen_version, env!("CARGO_PKG_VERSION"));
        assert!(t.startup_page_done);
    }
}
