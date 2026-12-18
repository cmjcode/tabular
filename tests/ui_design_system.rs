//! Penjaga design system: widget kit didefinisikan sekali di
//! `src/window_egui/style.rs`, bukan disalin per file.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn src_files() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files
        .into_iter()
        .filter_map(|p| {
            let rel = p
                .strip_prefix(&src)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            Some((rel, std::fs::read_to_string(&p).ok()?))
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
    for (rel, text) in src_files() {
        for def in [
            "fn pill(",
            "fn icon_toggle(",
            "fn section_header(",
            "fn empty_state(",
        ] {
            if rel == KIT || KIT_EXCEPTIONS.contains(&(rel.as_str(), def)) {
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
    for (rel, text) in src_files() {
        let prod = text.split("#[cfg(test)]\nmod ").next().unwrap_or(&text);
        let hit = prod
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .any(|l| l.contains("\"Are you sure"));
        if !hit {
            continue;
        }
        if ARE_YOU_SURE_ALLOWED.contains(&rel.as_str()) {
            seen.insert(rel);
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
