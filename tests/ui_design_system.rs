//! Penjaga design system: widget kit didefinisikan sekali di
//! `src/window_egui/style.rs`, bukan disalin per file.

mod common;

/// `(path relatif ke src/ crate-nya, path relatif root repo, isi)` untuk `src/` dan `crates/*/src/`.
/// Daftar di bawah memakai path relatif crate supaya tetap cocok bila file
/// pindah ke crate anggota workspace; laporan memakai path relatif root repo.
fn src_files() -> Vec<(String, String, String)> {
    common::rust_files()
        .into_iter()
        .filter_map(|f| {
            // Checkout Windows memakai CRLF; pola seperti "#[cfg(test)]\nmod " butuh LF.
            let text = std::fs::read_to_string(&f.path).ok()?.replace("\r\n", "\n");
            Some((f.in_crate, f.rel, text))
        })
        .collect()
}

const KIT: &str = "window_egui/style.rs";

/// Definisi yang sengaja tetap lokal, dengan alasannya.
const KIT_EXCEPTIONS: &[(&str, &str)] = &[
    // Kartu onboarding dengan tombol aksi, bukan empty state generik.
    ("window_egui/data_health_ui.rs", "fn empty_state("),
    // Kartu onboarding dengan tombol aksi, bukan empty state generik.
    ("window_egui/integration_test_ui.rs", "fn empty_state("),
];

#[test]
fn kit_widgets_are_defined_once() {
    let mut problems = Vec::new();
    for (key, rel, text) in src_files() {
        for def in [
            "fn pill(",
            "fn icon_toggle(",
            "fn section_header(",
            "fn empty_state(",
        ] {
            if key == KIT || KIT_EXCEPTIONS.contains(&(key.as_str(), def)) {
                continue;
            }
            if text.contains(def) {
                problems.push(format!(
                    "{rel}: defines `{def}`; use style::{}",
                    &def[3..def.len() - 1]
                ));
            }
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// File yang masih boleh memuat "Are you sure" (dengan alasannya). Konfirmasi
/// baru memakai `style::confirm_dialog_with` dengan judul berbentuk pertanyaan.
const ARE_YOU_SURE_ALLOWED: &[&str] = &[
    // Drop database memakai type_to_confirm dan tetap seperti sekarang.
    "window_egui/render_dialogs.rs",
];

#[test]
fn no_new_are_you_sure_dialogs() {
    let mut problems = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (key, rel, text) in src_files() {
        let prod = text.split("#[cfg(test)]\nmod ").next().unwrap_or(&text);
        let hit = prod
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .any(|l| l.contains("\"Are you sure"));
        if !hit {
            continue;
        }
        if ARE_YOU_SURE_ALLOWED.contains(&key.as_str()) {
            seen.insert(key);
        } else {
            problems.push(format!(
                "{rel}: ad hoc \"Are you sure\" confirmation; use style::confirm_dialog_with"
            ));
        }
    }
    for allowed in ARE_YOU_SURE_ALLOWED {
        if !seen.contains(*allowed) {
            problems.push(format!(
                "{allowed}: no \"Are you sure\" left; remove it from ARE_YOU_SURE_ALLOWED"
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// Jendela ad hoc berjudul "Drop …"/"Delete …"/"Truncate …" adalah konfirmasi
/// destruktif buatan sendiri: pakai `style::sql_confirm_dialog` (ada perintah
/// yang dijalankan), `style::confirm_dialog` atau `style::type_to_confirm`.
/// Pengecualian: alur yang sengaja khusus, dengan alasannya.
const DESTRUCTIVE_WINDOW_ALLOWED: &[&str] = &[
    // Ketik email untuk konfirmasi + progres hapus di server.
    "Delete Account",
];

#[test]
fn destructive_confirmations_use_the_shared_dialogs() {
    let mut problems = Vec::new();
    for (_, rel, text) in src_files() {
        let prod = text.split("#[cfg(test)]\nmod ").next().unwrap_or(&text);
        for (n, line) in prod.lines().enumerate() {
            let Some(rest) = line.split("Window::new(\"").nth(1) else {
                continue;
            };
            let title = rest.split('"').next().unwrap_or("");
            let destructive = ["Drop ", "Delete ", "Truncate "]
                .iter()
                .any(|p| title.starts_with(p));
            if destructive && !DESTRUCTIVE_WINDOW_ALLOWED.contains(&title) {
                problems.push(format!(
                    "{rel}:{}: ad hoc destructive window \"{title}\"; use style::sql_confirm_dialog or style::confirm_dialog",
                    n + 1
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Jendela yang sengaja memakai title bar bawaan egui, dengan alasannya.
const DEFAULT_FRAME_WINDOW_ALLOWED: &[&str] = &[
    // Tanpa tombol tutup (hanya Apply / Keep / Discard) dan bisa dilipat
    // untuk melihat suite di belakangnya.
    "\"Review code fix\"",
];

/// Setiap `egui::Window` memakai frame bersama (`style::modal_window_frame`)
/// dan `render_modal_header` (judul, tombol tutup, Esc), bukan title bar
/// bawaan egui yang tampil berbeda di setiap dialog.
#[test]
fn windows_use_the_shared_modal_frame() {
    let mut problems = Vec::new();
    for (_, rel, text) in src_files() {
        let prod = text.split("#[cfg(test)]\nmod ").next().unwrap_or(&text);
        let mut from = 0;
        while let Some(i) = prod[from..].find("egui::Window::new(") {
            let start = from + i;
            from = start + 1;
            let plain = prod[start..].find(".show(");
            let fitted = prod[start..].find(".show_fit(");
            let chain_end = start
                + match (plain, fitted) {
                    (Some(a), Some(b)) => a.min(b),
                    (a, b) => a.or(b).unwrap_or(prod.len() - start),
                };
            let chain = &prod[start..chain_end];
            if !prod[chain_end..].starts_with(".show_fit(") {
                let line = prod[..start].lines().count() + 1;
                problems.push(format!(
                    "{rel}:{line}: use .show_fit(ctx, ..) (style::WindowFit) instead of \
                     .show(ctx, ..) so the window scrolls on a phone"
                ));
            }
            let title = chain["egui::Window::new(".len()..]
                .lines()
                .next()
                .unwrap_or("")
                .trim_end_matches(')')
                .trim();
            if chain.contains(".frame(") || DEFAULT_FRAME_WINDOW_ALLOWED.contains(&title) {
                continue;
            }
            let line = prod[..start].lines().count() + 1;
            problems.push(format!(
                "{rel}:{line}: window {title} uses egui's default frame; add \
                 .title_bar(false).frame(style::modal_window_frame(ctx)) and \
                 style::render_modal_header"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
