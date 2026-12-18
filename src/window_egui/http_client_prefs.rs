//! Halaman Preferences › HTTP Client: timeout, redirect, proxy, aturan TLS
//! per host, dan penyimpanan cookie. Pengeditan memakai salinan draf; Save
//! menulis `http_client.json` di task latar dan baru menerapkan hasilnya ke
//! `Tabular::http_net` bila berhasil.

use std::sync::Arc;

use eframe::egui;

use super::preferences::{Tone, callout, hint, page_header, row, section, status, toggle_row};
use crate::http_client_config::{ClientSettings, HostRule};
use crate::window_egui::{Tabular, style};

/// Keadaan halaman: draf yang sedang diedit.
#[derive(Default)]
pub struct HttpClientPrefsState {
    /// None = draf belum dibuat dari pengaturan aktif.
    pub draft: Option<ClientSettings>,
    pub saving: bool,
    /// Pengaturan dari disk sudah dimuat (Save menunggu ini agar default
    /// tidak menimpa file pengguna).
    pub loaded: bool,
}

/// Terapkan pengaturan hasil muat saat startup. Draf yang belum diubah
/// dibuat ulang dari pengaturan ini; draf yang sudah diedit dibiarkan.
pub(crate) fn apply_loaded_settings(t: &mut Tabular, settings: ClientSettings) {
    let untouched = t
        .http_client_prefs
        .draft
        .as_ref()
        .is_none_or(|d| *d == *t.http_net.settings);
    t.http_net.settings = Arc::new(settings);
    t.http_client_prefs.loaded = true;
    if untouched {
        t.http_client_prefs.draft = None;
    }
}

/// Save hanya aktif bila ada perubahan, tidak sedang menyimpan, dan
/// pengaturan dari disk sudah dimuat.
pub(crate) fn save_allowed(t: &Tabular, dirty: bool) -> bool {
    dirty && !t.http_client_prefs.saving && t.http_client_prefs.loaded
}

/// Nama secret jar cookie yang harus dihapus saat "Keep cookies" dimatikan.
pub(crate) fn cookie_secrets_to_forget(
    old: &ClientSettings,
    new: &ClientSettings,
    keys: impl IntoIterator<Item = String>,
) -> Vec<String> {
    if !old.keep_cookies || new.keep_cookies {
        return Vec::new();
    }
    let names: std::collections::BTreeSet<String> = keys
        .into_iter()
        .map(|k| crate::http_cookies::secret_name(&k))
        .collect();
    names.into_iter().collect()
}

/// Kunci semua jar yang dikenal: koleksi, scratch, dan jar sesi ini.
fn known_jar_keys(t: &Tabular) -> Vec<String> {
    let mut keys: Vec<String> = t.yaak_workspaces.iter().map(|w| w.id.clone()).collect();
    keys.push(crate::http_cookies::SCRATCH_JAR.to_string());
    keys.extend(t.http_net.jars.keys());
    keys
}

const SAVE_TASK: &str = "http_client_settings_save";

/// Terapkan hasil simpan. Berhasil: pengaturan aktif diganti. Gagal: pesan
/// galat, draf tetap, pengaturan aktif tidak berubah.
pub(crate) fn apply_save_result(
    t: &mut Tabular,
    saved: ClientSettings,
    result: Result<(), String>,
) {
    t.http_client_prefs.saving = false;
    match result {
        Ok(()) => {
            let forget = cookie_secrets_to_forget(&t.http_net.settings, &saved, known_jar_keys(t));
            t.http_net.settings = Arc::new(saved);
            t.http_client_prefs.draft = None;
            t.toasts.success("HTTP client settings saved");
            if !forget.is_empty() {
                t.spawn_then(
                    async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            for name in &forget {
                                crate::secrets::delete_secret(name);
                            }
                        })
                        .await;
                    },
                    |_, _| {},
                );
            }
        }
        Err(e) => t
            .toasts
            .error(format!("HTTP client settings were not saved: {e}")),
    }
}

fn start_save(t: &mut Tabular, draft: ClientSettings) {
    // Kredensial di URL proxy dipindah ke kolom sebelum disimpan.
    let draft = match draft.normalized() {
        Ok(d) => d,
        Err(e) => {
            t.toasts
                .error(format!("HTTP client settings were not saved: {e}"));
            return;
        }
    };
    t.http_client_prefs.saving = true;
    let to_save = draft.clone();
    let started = t.spawn_then_once(
        SAVE_TASK.to_string(),
        async move {
            tokio::task::spawn_blocking(move || to_save.save())
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        },
        move |t, result| apply_save_result(t, draft, result),
    );
    if !started {
        t.http_client_prefs.saving = false;
    }
}

fn number_field(ui: &mut egui::Ui, value: &mut u32, max: u32) -> bool {
    ui.add(egui::DragValue::new(value).range(0..=max).speed(1))
        .changed()
}

fn path_field(ui: &mut egui::Ui, value: &mut Option<std::path::PathBuf>, hint_text: &str) -> bool {
    let mut text = value
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let resp = style::render_text_field(
        ui,
        egui::TextEdit::singleline(&mut text).hint_text(hint_text),
        180.0,
        None,
    );
    if resp.changed() {
        let trimmed = text.trim();
        *value = (!trimmed.is_empty()).then(|| std::path::PathBuf::from(trimmed));
        return true;
    }
    false
}

fn render_hosts(ui: &mut egui::Ui, hosts: &mut Vec<HostRule>) {
    use style::tokens;
    hint(
        ui,
        "The first matching row wins. Use *.example.com for subdomains.",
    );
    let mut remove = None;
    egui::Grid::new("http_client_hosts")
        .num_columns(5)
        .spacing([tokens::SPACE_MD, tokens::SPACE_SM])
        .show(ui, |ui| {
            for title in [
                "Host pattern",
                "Verify TLS certificate",
                "Client certificate (PEM)",
                "Client key (PEM)",
            ] {
                ui.label(egui::RichText::new(title).size(tokens::TEXT_SMALL).strong());
            }
            ui.label("");
            ui.end_row();
            for (i, rule) in hosts.iter_mut().enumerate() {
                style::render_text_field(
                    ui,
                    egui::TextEdit::singleline(&mut rule.pattern).hint_text("api.example.com"),
                    150.0,
                    None,
                );
                super::preferences::toggle(ui, &mut rule.verify_tls);
                path_field(ui, &mut rule.client_cert, "/path/cert.pem");
                path_field(ui, &mut rule.client_key, "/path/key.pem");
                if style::ai_icon_button(
                    ui,
                    egui_icons::icons::ICON_DELETE.codepoint,
                    "Remove this host",
                )
                .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove {
        hosts.remove(i);
    }
    for rule in hosts.iter() {
        if !rule.verify_tls && !rule.pattern.trim().is_empty() {
            status(
                ui,
                Tone::Warning,
                format!(
                    "{}: Requests to this host accept any certificate.",
                    rule.pattern.trim()
                ),
            );
        }
    }
    if ui
        .button(format!(
            "{} Add host",
            egui_icons::icons::ICON_ADD.codepoint
        ))
        .clicked()
    {
        hosts.push(HostRule::default());
    }
}

pub fn render(t: &mut Tabular, ui: &mut egui::Ui) {
    page_header(
        ui,
        "HTTP Client",
        "How Tabular sends HTTP requests: time limits, redirects, proxy, TLS per host and cookies.",
    );
    if t.http_client_prefs.draft.is_none() {
        t.http_client_prefs.draft = Some((*t.http_net.settings).clone());
    }
    let Some(mut draft) = t.http_client_prefs.draft.take() else {
        return;
    };

    section(ui, "Requests", |ui| {
        row(ui, "Timeout (seconds)", Some("0 waits forever"), |ui| {
            number_field(ui, &mut draft.timeout_secs, 3600)
        });
        row(
            ui,
            "Connect timeout (seconds)",
            Some("Time allowed to open the connection"),
            |ui| number_field(ui, &mut draft.connect_timeout_secs, 600),
        );
        toggle_row(ui, &mut draft.follow_redirects, "Follow redirects", None);
        row(ui, "Maximum redirects", None, |ui| {
            ui.add_enabled(
                draft.follow_redirects,
                egui::DragValue::new(&mut draft.max_redirects)
                    .range(0..=50)
                    .speed(1),
            )
        });
    });

    section(ui, "Proxy", |ui| {
        toggle_row(
            ui,
            &mut draft.proxy.enabled,
            "Use a proxy",
            Some("HTTP or HTTPS proxy; SOCKS is not supported"),
        );
        let on = draft.proxy.enabled;
        ui.add_enabled_ui(on, |ui| {
            row(ui, "Proxy URL", None, |ui| {
                style::render_text_field(
                    ui,
                    egui::TextEdit::singleline(&mut draft.proxy.url)
                        .hint_text("http://proxy.example.com:3128"),
                    f32::INFINITY,
                    None,
                )
            });
            row(
                ui,
                "Username",
                Some("Leave empty when the proxy needs no sign-in"),
                |ui| {
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut draft.proxy.username),
                        f32::INFINITY,
                        None,
                    )
                },
            );
            row(ui, "Password", Some("Stored in the secret store"), |ui| {
                style::render_text_field(
                    ui,
                    egui::TextEdit::singleline(&mut draft.proxy.password).password(true),
                    f32::INFINITY,
                    None,
                )
            });
            row(
                ui,
                "Bypass proxy for",
                Some("Comma-separated hosts, e.g. localhost, *.internal"),
                |ui| {
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut draft.proxy.no_proxy)
                            .hint_text("localhost, 127.0.0.1"),
                        f32::INFINITY,
                        None,
                    )
                },
            );
        });
    });

    section(ui, "Hosts", |ui| render_hosts(ui, &mut draft.hosts));

    let mut open_cookies = false;
    section(ui, "Cookies", |ui| {
        toggle_row(
            ui,
            &mut draft.keep_cookies,
            "Keep cookies after restart",
            Some("Cookies of each collection are stored in the secret store"),
        );
        open_cookies = ui
            .button(format!(
                "{} Manage Cookies…",
                egui_icons::icons::ICON_COOKIE.codepoint
            ))
            .clicked();
    });

    let dirty = draft != *t.http_net.settings;
    let can_save = save_allowed(t, dirty);
    let saving = t.http_client_prefs.saving;
    if !t.http_client_prefs.loaded {
        hint(ui, "Loading saved settings…");
    }
    if dirty {
        callout(ui, Tone::Info, |ui| {
            ui.label("You have unsaved changes.");
        });
        ui.add_space(style::tokens::SPACE_SM);
    }
    let mut save = false;
    let mut revert = false;
    ui.horizontal(|ui| {
        save = ui
            .add_enabled(can_save, egui::Button::new("Save"))
            .clicked();
        revert = ui
            .add_enabled(dirty && !saving, egui::Button::new("Revert"))
            .clicked();
    });

    if revert {
        draft = (*t.http_net.settings).clone();
    }
    if save {
        start_save(t, draft.clone());
    }
    t.http_client_prefs.draft = Some(draft);
    if open_cookies {
        super::http_cookies_ui::open(t, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_client_settings_command_opens_page() {
        let mut t = Tabular::new();
        assert!(super::super::app_menu::run_extra_command(
            &mut t,
            "HTTP: Client Settings"
        ));
        assert!(t.show_settings_window);
        assert_eq!(
            t.settings_active_pref_tab,
            super::super::PrefTab::HttpClient
        );
    }

    #[test]
    fn save_failure_keeps_draft_and_does_not_apply() {
        let mut t = Tabular::new();
        let before = t.http_net.settings.clone();
        let draft = ClientSettings {
            timeout_secs: 99,
            ..Default::default()
        };
        t.http_client_prefs.draft = Some(draft.clone());
        t.http_client_prefs.saving = true;
        apply_save_result(&mut t, draft.clone(), Err("disk full".into()));
        assert!(Arc::ptr_eq(&before, &t.http_net.settings));
        assert_eq!(t.http_client_prefs.draft.as_ref(), Some(&draft));
        assert!(!t.http_client_prefs.saving);
        let last = t.toasts.history().next().expect("toast");
        assert_eq!(last.kind, super::super::notifications::ToastKind::Error);
        assert!(last.message.contains("disk full"));
    }

    #[test]
    fn turning_keep_cookies_off_forgets_stored_jars() {
        let on = ClientSettings {
            keep_cookies: true,
            ..Default::default()
        };
        let off = ClientSettings::default();
        let keys = vec!["ws1".to_string(), "scratch".to_string(), "ws1".to_string()];
        let mut names = cookie_secrets_to_forget(&on, &off, keys.clone());
        names.sort();
        assert_eq!(
            names,
            vec![
                "http_cookies:scratch".to_string(),
                "http_cookies:ws1".to_string()
            ]
        );
        assert!(cookie_secrets_to_forget(&off, &off, keys.clone()).is_empty());
        assert!(cookie_secrets_to_forget(&off, &on, keys).is_empty());
    }

    #[test]
    fn startup_load_replaces_untouched_draft() {
        let mut t = Tabular::new();
        t.http_client_prefs.draft = Some((*t.http_net.settings).clone());
        assert!(!save_allowed(&t, true), "Save must wait for the load");
        let loaded = ClientSettings {
            timeout_secs: 5,
            ..Default::default()
        };
        apply_loaded_settings(&mut t, loaded);
        assert_eq!(t.http_net.settings.timeout_secs, 5);
        assert!(
            t.http_client_prefs
                .draft
                .as_ref()
                .is_none_or(|d| d.timeout_secs == 5)
        );
        assert!(save_allowed(&t, true));
    }

    #[test]
    fn startup_load_keeps_edited_draft() {
        let mut t = Tabular::new();
        let edited = ClientSettings {
            timeout_secs: 99,
            ..Default::default()
        };
        t.http_client_prefs.draft = Some(edited.clone());
        apply_loaded_settings(
            &mut t,
            ClientSettings {
                timeout_secs: 5,
                ..Default::default()
            },
        );
        assert_eq!(t.http_client_prefs.draft.as_ref(), Some(&edited));
    }

    #[test]
    fn save_success_applies_settings() {
        let mut t = Tabular::new();
        let draft = ClientSettings {
            timeout_secs: 7,
            ..Default::default()
        };
        apply_save_result(&mut t, draft, Ok(()));
        assert_eq!(t.http_net.settings.timeout_secs, 7);
    }
}
