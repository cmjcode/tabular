//! Jendela "Cookie Jar": lihat, saring, hapus cookie tiap koleksi HTTP.
//! Muat dan simpan jar lewat task latar; render hanya membaca jar di memori.

use crate::window_egui::style::WindowFit as _;
use std::sync::Arc;

use eframe::egui;

use crate::http_cookies::{CollectionJar, SCRATCH_JAR};
use crate::window_egui::{Tabular, style};

/// Keadaan jendela Cookie Jar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CookiesWindow {
    pub selected_jar: String,
    pub filter: String,
    /// Nilai cookie ditampilkan apa adanya (default tersamar).
    pub reveal: bool,
    /// Konfirmasi "Clear All Cookies" sedang terbuka.
    pub confirm_clear: bool,
}

/// Buka jendela pada jar `key` (None = jar terakhir / scratch). Bila cookie
/// disimpan permanen, semua jar koleksi yang dikenal dimuat di latar.
pub(crate) fn open(t: &mut Tabular, key: Option<&str>) {
    let selected = key
        .map(str::to_string)
        .or_else(|| t.cookies_window.as_ref().map(|w| w.selected_jar.clone()))
        .unwrap_or_else(|| SCRATCH_JAR.to_string());
    t.cookies_window = Some(CookiesWindow {
        selected_jar: selected,
        ..Default::default()
    });
    // Pastikan jar terpilih ada di daftar walau belum pernah dipakai.
    if let Some(w) = &t.cookies_window {
        t.http_net.jars.jar(&w.selected_jar);
    }
    if t.http_net.settings.keep_cookies {
        let jars = t.http_net.jars.clone();
        let mut keys: Vec<String> = t.yaak_workspaces.iter().map(|w| w.id.clone()).collect();
        keys.push(SCRATCH_JAR.to_string());
        t.spawn_then(
            async move {
                tokio::task::spawn_blocking(move || {
                    keys.iter()
                        .filter_map(|k| crate::http_cookies::load_stored(&jars, k).err())
                        .collect::<Vec<String>>()
                })
                .await
                .unwrap_or_default()
            },
            |t, errors| {
                for e in errors {
                    t.toasts.error_once("http_cookies_load", e);
                }
            },
        );
    }
}

/// Nama tampilan jar: nama koleksi, atau keterangan untuk scratch.
pub(crate) fn jar_label(t: &Tabular, key: &str) -> String {
    if key == SCRATCH_JAR {
        return "Requests outside a collection".to_string();
    }
    t.yaak_workspaces
        .iter()
        .find(|w| w.id == key)
        .map(|w| w.name.clone())
        .unwrap_or_else(|| key.to_string())
}

/// Samakan data tersimpan dengan penghapusan di latar, juga saat Keep
/// cookies nonaktif; gagal → toast error.
fn persist_in_background(
    t: &mut Tabular,
    key: String,
    jar: Arc<CollectionJar>,
    removal: crate::http_cookies::Removal,
) {
    let keep = t.http_net.settings.keep_cookies;
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                crate::http_cookies::update_stored_after_removal(
                    &key,
                    &jar,
                    keep,
                    &removal,
                    crate::secrets::get_secret,
                    crate::secrets::set_secret,
                    crate::secrets::delete_secret,
                )
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        |t, result| {
            if let Err(e) = result {
                t.toasts.error(format!("Cookies were not saved: {e}"));
            }
        },
    );
}

pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    use style::tokens;
    let Some(mut win) = t.cookies_window.take() else {
        return;
    };
    let mut keys = t.http_net.jars.keys();
    keys.sort_by_key(|k| (k != SCRATCH_JAR, jar_label(t, k).to_lowercase()));
    let labels: Vec<(String, String)> = keys.iter().map(|k| (k.clone(), jar_label(t, k))).collect();
    let jar = t.http_net.jars.jar(&win.selected_jar);
    let rows = jar.rows();
    let filter = win.filter.trim().to_lowercase();
    let shown: Vec<_> = rows
        .iter()
        .filter(|r| {
            filter.is_empty()
                || r.name.to_lowercase().contains(&filter)
                || r.domain.to_lowercase().contains(&filter)
                || r.path.to_lowercase().contains(&filter)
        })
        .collect();

    let mut open = true;
    let mut removal: Option<crate::http_cookies::Removal> = None;
    let selected_label = jar_label(t, &win.selected_jar);
    egui::Window::new("Cookie Jar")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("http_cookie_jar_window"))
        .default_size([640.0, 360.0])
        .resizable(true)
        .collapsible(false)
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(ui, "Cookie Jar", &mut header_close);
            if header_close {
                open = false;
            }

            ui.horizontal(|ui| {
                ui.label(egui_icons::icons::ICON_COOKIE.codepoint);
                egui::ComboBox::from_id_salt("http_cookie_jar_select")
                    .selected_text(&selected_label)
                    .show_ui(ui, |ui| {
                        for (key, label) in &labels {
                            ui.selectable_value(&mut win.selected_jar, key.clone(), label);
                        }
                    });
                style::render_search_field(ui, &mut win.filter, "Filter cookies", 180.0);
                if style::icon_toggle(
                    ui,
                    egui_icons::icons::ICON_VISIBILITY.codepoint,
                    "Show cookie values",
                    win.reveal,
                )
                .clicked()
                {
                    win.reveal = !win.reveal;
                }
            });
            ui.add_space(tokens::SPACE_SM);
            if rows.is_empty() {
                style::empty_state(
                    ui,
                    egui_icons::icons::ICON_COOKIE.codepoint,
                    "No cookies",
                    "Cookies set by responses in this collection appear here.",
                );
                return;
            }
            egui::ScrollArea::both()
                .id_salt("http_cookie_jar_scroll")
                .max_height(280.0)
                .show(ui, |ui| {
                    egui::Grid::new("http_cookie_jar_grid")
                        .num_columns(6)
                        .striped(true)
                        .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
                        .show(ui, |ui| {
                            for title in ["Name", "Value", "Domain", "Path", "Expires", ""] {
                                ui.label(
                                    egui::RichText::new(title).size(tokens::TEXT_SMALL).strong(),
                                );
                            }
                            ui.end_row();
                            for r in &shown {
                                ui.label(
                                    egui::RichText::new(&r.name)
                                        .family(egui::FontFamily::Monospace),
                                );
                                let value = if win.reveal {
                                    r.value.clone()
                                } else {
                                    crate::http_cookies::masked_value(&r.value).to_string()
                                };
                                ui.label(
                                    egui::RichText::new(value).family(egui::FontFamily::Monospace),
                                );
                                ui.label(&r.domain);
                                ui.label(&r.path);
                                ui.label(r.expires.as_deref().unwrap_or("Session"));
                                if style::ai_icon_button(
                                    ui,
                                    egui_icons::icons::ICON_DELETE.codepoint,
                                    "Delete this cookie",
                                )
                                .clicked()
                                {
                                    jar.remove(&r.domain, &r.path, &r.name);
                                    removal = Some(crate::http_cookies::Removal::One {
                                        domain: r.domain.clone(),
                                        path: r.path.clone(),
                                        name: r.name.clone(),
                                    });
                                }
                                ui.end_row();
                            }
                        });
                });
            ui.add_space(tokens::SPACE_SM);
            if ui
                .button(format!(
                    "{} Clear All Cookies",
                    egui_icons::icons::ICON_DELETE_SWEEP.codepoint
                ))
                .clicked()
            {
                win.confirm_clear = true;
            }
        });

    if win.confirm_clear {
        let title = format!("Clear all cookies of {selected_label}?");
        let body = "Every cookie stored for this collection is removed.";
        match style::confirm_dialog_with(
            ctx,
            "http_cookie_jar_clear",
            &style::ConfirmSpec {
                title: &title,
                body,
                action_label: "Clear All Cookies",
                tone: style::ConfirmTone::Destructive,
                irreversible: true,
            },
        ) {
            style::ConfirmChoice::Confirmed => {
                jar.clear();
                removal = Some(crate::http_cookies::Removal::All);
                win.confirm_clear = false;
            }
            style::ConfirmChoice::Cancelled => win.confirm_clear = false,
            style::ConfirmChoice::Pending => {}
        }
    }
    if let Some(removal) = removal {
        persist_in_background(t, win.selected_jar.clone(), jar, removal);
    }
    if open {
        t.cookies_window = Some(win);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manage_cookies_command_opens_window() {
        let mut t = Tabular::new();
        assert!(super::super::app_menu::run_extra_command(
            &mut t,
            "HTTP: Manage Cookies"
        ));
        let win = t.cookies_window.as_ref().expect("window");
        assert_eq!(win.selected_jar, SCRATCH_JAR);
        assert!(t.http_net.jars.keys().contains(&SCRATCH_JAR.to_string()));
    }

    #[test]
    fn scratch_jar_has_readable_label() {
        let t = Tabular::new();
        assert_eq!(jar_label(&t, SCRATCH_JAR), "Requests outside a collection");
        assert_eq!(jar_label(&t, "unknown-id"), "unknown-id");
    }
}
