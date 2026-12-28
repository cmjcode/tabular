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
    // Kill/Cancel PID menampilkan rincian proses; dimigrasi di gelombang DBA.
    "dba_monitor.rs",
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
