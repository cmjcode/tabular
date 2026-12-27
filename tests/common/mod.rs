//! Bantuan bersama untuk test pemindai sumber (`no_block_on_in_ui`,
//! `ui_english_strings`, `ui_glyph_coverage`, `ui_design_system`).
//!
//! Sumber Rust ada di `src/` paket root dan, setelah pemecahan workspace, di
//! `crates/<nama>/src/`. Semua akar itu dipindai; path dilaporkan relatif ke
//! root repo (mis. `crates/tabular-core/src/connection/crud.rs`). Tanpa folder
//! `crates/` hasilnya sama persis dengan memindai `src/` saja.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Satu file `.rs` yang ditemukan pemindai.
pub struct SourceFile {
    /// Path absolut.
    pub path: PathBuf,
    /// Path relatif ke root repo, pemisah `/` (dipakai di laporan dan baseline).
    pub rel: String,
    /// Path relatif ke akar `src/` crate-nya (dipakai daftar pengecualian,
    /// supaya tetap cocok bila file pindah crate).
    pub in_crate: String,
}

/// Root repo = direktori paket `tabular` (test integrasi milik paket root).
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// `src/` plus setiap `crates/*/src/` yang ada, urut nama agar deterministik.
pub fn source_roots_in(root: &Path) -> Vec<PathBuf> {
    let mut roots = vec![root.join("src")];
    if let Ok(entries) = std::fs::read_dir(root.join("crates")) {
        let mut members: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("src"))
            .filter(|p| p.is_dir())
            .collect();
        members.sort();
        roots.extend(members);
    }
    roots
}

pub fn source_roots() -> Vec<PathBuf> {
    source_roots_in(&repo_root())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Semua file `.rs` di bawah semua akar sumber `root`.
pub fn rust_files_in(root: &Path) -> Vec<SourceFile> {
    let mut out = Vec::new();
    for src in source_roots_in(root) {
        let mut paths = Vec::new();
        walk(&src, &mut paths);
        paths.sort();
        for path in paths {
            let rel = slash(path.strip_prefix(root).unwrap_or(&path));
            let in_crate = slash(path.strip_prefix(&src).unwrap_or(&path));
            out.push(SourceFile {
                path,
                rel,
                in_crate,
            });
        }
    }
    out
}

pub fn rust_files() -> Vec<SourceFile> {
    rust_files_in(&repo_root())
}
