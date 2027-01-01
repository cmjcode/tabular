//! Modul daun Tabular tanpa ketergantungan ke modul Tabular lain: runtime tokio
//! bersama, Dev Toolbox, log viewer, terminal, file viewer, dan
//! utilitas kecil. Tidak boleh bergantung pada egui/eframe maupun `tabular-core`.
// Lint yang sengaja diizinkan global (sama dengan crate `tabular`): perbaikannya
// struktural atau menyentuh ratusan lokasi. Lint lain wajib lolos `clippy -D warnings`.
#![allow(
    clippy::collapsible_if,
    clippy::too_many_arguments,
    clippy::type_complexity
)]
// Test boleh membangun runtime tokio sendiri (isolasi per test); kode aplikasi
// memakai `crate::runtime` (lihat clippy.toml).
#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod dev_tools;
pub mod file_viewer;
pub mod frame_stats;
pub mod http_test_jsonpath;
pub mod http_vars;
pub mod log_view;
pub mod managed_policy;
pub mod os_notify;
pub mod persist_notice;
pub mod platform_caps;
#[cfg(target_os = "ios")]
pub mod platform_ios_dialogs;
pub mod runtime;
pub mod table_group;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod terminal;
pub mod url_opener;
