//! Tema buatan user (lihat `crate::user_theme`): memuat file tema terpilih di
//! latar, pemilih di Preferences > Appearance, dan perintah View > Open Themes
//! Folder / Reload Custom Theme.
//!
//! File tema hanya dibaca di task latar (`spawn_then`); render cukup membaca
//! state di sini dan tema yang terpasang di `style`.

use super::Tabular;
use super::style::{self, tokens};
use crate::user_theme::{self, ThemeEntry, UserTheme};
use eframe::egui;

#[derive(Default)]
pub(crate) struct UserThemeState {
    /// Id tema yang terakhir dimuat (berhasil atau gagal); dimuat ulang bila
    /// berbeda dari `Tabular::custom_theme`.
    loaded_id: Option<String>,
    loading: bool,
    /// Daftar file tema untuk Preferences; `None` = belum dibaca.
    list: Option<Vec<ThemeEntry>>,
    listing: bool,
}

/// Panggil sekali per frame, sebelum `apply_theme`.
pub(crate) fn tick(t: &mut Tabular) {
    let wanted = t.custom_theme.trim().to_string();
    if wanted.is_empty() {
        if t.user_themes.loaded_id.is_some() {
            t.user_themes.loaded_id = None;
            style::set_user_theme(None);
        }
        return;
    }
    if t.user_themes.loading || t.user_themes.loaded_id.as_deref() == Some(wanted.as_str()) {
        return;
    }
    t.user_themes.loading = true;
    let id = wanted.clone();
    t.spawn_then(
        async move {
            let dir = user_theme::themes_dir();
            let id2 = id.clone();
            let res = tokio::task::spawn_blocking(move || user_theme::load_in(&dir, &id2))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            (id, res)
        },
        |t, (id, res): (String, Result<UserTheme, String>)| {
            t.user_themes.loading = false;
            // User sudah memilih tema lain selama file dibaca.
            if t.custom_theme.trim() != id {
                return;
            }
            t.user_themes.loaded_id = Some(id.clone());
            match res {
                Ok(theme) => style::set_user_theme(Some(theme)),
                Err(e) => {
                    style::set_user_theme(None);
                    t.toasts.error(format!(
                        "Theme \"{id}\" could not be loaded, so the built-in theme is used: {e}"
                    ));
                }
            }
        },
    );
}

/// Baca ulang file tema terpilih dan daftar tema.
pub(crate) fn reload(t: &mut Tabular) {
    t.user_themes.loaded_id = None;
    t.user_themes.list = None;
    if t.custom_theme.trim().is_empty() {
        t.toasts
            .info("No custom theme is selected. Choose one in Preferences > Appearance");
    }
}

/// Buka folder tema; dibuat dengan satu tema contoh bila masih kosong.
pub(crate) fn open_folder(t: &mut Tabular) {
    t.spawn_then(
        async {
            tokio::task::spawn_blocking(|| {
                user_theme::ensure_dir_with_example(&user_theme::themes_dir())
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        |t, res: Result<std::path::PathBuf, String>| match res {
            Ok(dir) => {
                t.user_themes.list = None;
                if let Err(e) = crate::url_opener::open_folder(&dir) {
                    t.toasts
                        .error(format!("Cannot open {}: {e}", dir.display()));
                }
            }
            Err(e) => t
                .toasts
                .error(format!("Could not create the themes folder: {e}")),
        },
    );
}

fn ensure_list(t: &mut Tabular) {
    if t.user_themes.list.is_some() || t.user_themes.listing {
        return;
    }
    t.user_themes.listing = true;
    t.spawn_then(
        async {
            tokio::task::spawn_blocking(|| user_theme::list_in(&user_theme::themes_dir()))
                .await
                .unwrap_or_default()
        },
        |t, list: Vec<ThemeEntry>| {
            t.user_themes.listing = false;
            t.user_themes.list = Some(list);
        },
    );
}

/// Bagian "Custom theme" di Preferences > Appearance. Mengembalikan `true`
/// bila pilihan berubah (pemanggil menyimpan preferensi).
pub(crate) fn render_prefs(t: &mut Tabular, ui: &mut egui::Ui) -> bool {
    ensure_list(t);
    let mut changed = false;
    let current = t.custom_theme.trim().to_string();
    let entries = t.user_themes.list.clone().unwrap_or_default();
    let current_label = if current.is_empty() {
        "None (built-in theme)".to_string()
    } else {
        entries
            .iter()
            .find(|e| e.id == current)
            .and_then(|e| e.theme.as_ref().ok().map(|th| th.name.clone()))
            .unwrap_or_else(|| current.clone())
    };
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("custom_theme_picker")
            .selected_text(current_label)
            .width(220.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current.is_empty(), "None (built-in theme)")
                    .clicked()
                    && !current.is_empty()
                {
                    t.custom_theme.clear();
                    changed = true;
                }
                for entry in &entries {
                    match &entry.theme {
                        Ok(theme) => {
                            if ui
                                .selectable_label(current == entry.id, theme.name.as_str())
                                .on_hover_text(format!("{}.json", entry.id))
                                .clicked()
                                && current != entry.id
                            {
                                t.custom_theme = entry.id.clone();
                                t.user_themes.loaded_id = None;
                                changed = true;
                            }
                        }
                        Err(e) => {
                            ui.add_enabled(false, egui::Button::new(format!("{}.json", entry.id)))
                                .on_disabled_hover_text(format!("This file has an error: {e}"));
                        }
                    }
                }
            });
        if ui.button("Open Themes Folder").clicked() {
            open_folder(t);
        }
        if ui
            .button("Reload")
            .on_hover_text("Read the theme files again after editing them")
            .clicked()
        {
            reload(t);
        }
    });
    let note = if t.user_themes.listing {
        "Looking for themes…".to_string()
    } else if entries.is_empty() {
        "Add a .json theme to the themes folder. Open Themes Folder creates an example to copy."
            .to_string()
    } else {
        "A custom theme replaces the theme cards above and sets the accent colour. Editor colours \
         stay in Preferences > Editor."
            .to_string()
    };
    ui.label(
        egui::RichText::new(note)
            .size(tokens::TEXT_CAPTION)
            .color(style::theme_muted_text(ui.ctx())),
    );
    changed
}
