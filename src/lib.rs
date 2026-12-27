// Lint yang sengaja diizinkan global karena perbaikannya struktural (fungsi
// UI dengan banyak parameter, tipe callback kompleks) atau menyentuh ratusan
// lokasi sekaligus (collapsible_if). Lint lain wajib lolos `clippy -D warnings`.
#![allow(
    clippy::collapsible_if,
    clippy::too_many_arguments,
    clippy::type_complexity
)]
// Test boleh membangun runtime tokio sendiri (isolasi per test); kode aplikasi
// memakai `crate::runtime` (lihat clippy.toml).
#![cfg_attr(test, allow(clippy::disallowed_methods))]

use eframe::egui;

pub mod agent;
pub mod ai_assistant;
pub mod ai_chat_history;
pub mod ai_query_fix;
pub mod ai_tool_calling;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod ai_tool_chat;
pub mod api_docs;
pub mod app_logging;
pub mod auto_updater;
pub mod autocomplete;
pub mod backup_restore;
pub mod business_flows;
pub mod cache_data;
pub mod cache_store;
pub mod code_font;
pub mod config;
pub mod connection;
pub mod connection_env;
pub mod connection_import;
pub mod connection_profiles;
pub mod connection_safety;
pub mod connections_db;
pub mod curl_import;
pub mod data_check_cli;
pub mod data_checks;
pub mod data_dictionary;
pub mod data_table;
pub mod data_transfer;
pub mod dba_monitor;
pub mod dba_queries;
pub mod deeplink;
pub mod dev_tools;
pub mod diagram_api_rail;
pub mod diagram_api_rail_view;
pub mod diagram_arrange;
pub mod diagram_commands;
pub mod diagram_dbml;
pub mod diagram_ddl_import;
pub mod diagram_design;
pub mod diagram_design_view;
pub mod diagram_endpoints_view;
pub mod diagram_export;
pub mod diagram_flow;
pub mod diagram_flow_gen;
pub mod diagram_flow_gen_view;
pub mod diagram_flow_layout;
pub mod diagram_flow_play;
pub mod diagram_flow_play_view;
pub mod diagram_flow_view;
pub mod diagram_forward;
pub mod diagram_history;
pub mod diagram_layout;
pub mod diagram_links;
pub mod diagram_lod;
pub mod diagram_mermaid;
pub mod diagram_minimap;
pub mod diagram_notation;
pub mod diagram_notes;
pub mod diagram_notes_view;
pub mod diagram_relation_editor;
pub mod diagram_relations;
pub mod diagram_repo;
pub mod diagram_repo_paths;
pub mod diagram_schema;
pub mod diagram_search;
pub mod diagram_selection;
pub mod diagram_storage;
pub mod diagram_svg;
pub mod diagram_sync;
pub mod diagram_view;
pub mod dialog;
pub mod dialog_backup_restore;
pub mod dialog_copy_database;
pub mod dialog_export_import_all;
pub mod directory;
pub mod driver_api;
pub mod driver_mongodb;
pub mod driver_mssql;
pub mod driver_mysql;
pub mod driver_postgres;
pub mod driver_redis;
pub mod driver_sqlite;
pub mod editor;
pub mod editor_autocomplete;
pub mod editor_autocomplete_new; // temporary clean implementation backing the shim
pub mod editor_bookmarks;
pub mod editor_buffer;
pub mod editor_folding;
pub mod editor_ghost;
pub mod editor_selection;
pub mod editor_state_adapter;
pub mod engram;
pub mod env_matrix;
pub mod export;
pub mod export_import_all;
pub mod favorites;
pub mod file_viewer;
pub mod flexurio_import;
pub mod geo_map;
pub mod git;
pub mod graphql;
pub mod gui_glue;
pub mod history_harness;
pub mod http_ai;
pub mod http_auth;
pub mod http_client;
pub mod http_client_config;
pub mod http_client_widgets;
pub mod http_code_export;
pub mod http_collection;
pub mod http_cookies;
pub mod http_env;
pub mod http_history;
pub mod http_import;
pub mod http_preview;
pub mod http_repo;
pub mod http_response_diff;
pub mod http_script;
pub mod http_send;
pub mod http_stream;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod http_test_cli;
pub mod http_test_codefix;
pub mod http_test_contract;
pub mod http_test_control;
pub mod http_test_data;
pub mod http_test_db;
pub mod http_test_findings;
pub mod http_test_jsonpath;
pub mod http_test_load;
pub mod http_test_portable;
pub mod http_test_quick;
pub mod http_test_repo_plan;
pub mod http_test_report;
pub mod http_test_validate;
pub mod http_tests;
pub mod http_timing;
pub mod http_upload;
pub mod http_vars;
pub mod i18n;
pub mod in_app_docs;
pub mod index_check;
pub mod json_schema_check;
pub mod json_tree_state;
pub mod keymap;
pub mod log_view;
pub mod managed_policy;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod migrate_cli;
pub mod migrations;
pub mod mock_server;
pub mod models;
pub mod modules;
pub mod obsidian;
pub mod openapi_examples;
pub mod openapi_spec;
pub mod os_notify;
pub mod outside_mcp;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod outside_mcp_client;
pub mod pdf_writer;
pub mod persist_notice;
#[cfg(target_os = "ios")]
pub mod platform_ios;
#[cfg(target_os = "macos")]
pub mod platform_macos;
pub mod platform_prefs;
pub mod plugin_runtime;
pub mod privacy;
pub mod project;
pub mod project_home;
pub mod project_memory;
pub mod query_diagnostics;
pub mod query_diagram;
pub mod query_diagram_view;
pub mod query_params;
pub mod query_profiler;
pub mod query_profiler_view;
pub mod query_stats;
pub mod query_tools;
pub mod quick_open;
pub mod redis_browser;
pub mod redis_ops;
pub mod redis_pubsub;
pub mod repo_endpoints;
pub mod repo_links;
pub mod repo_scan;
pub mod repo_setup;
pub mod result_chart;
pub mod runtime;
pub mod safety_guard;
pub mod sample_data;
pub mod schema_compare;
pub mod schema_objects;
pub mod search_match;
pub mod secrets;
pub mod security_audit;
pub mod security_audit_cli;
pub mod self_update;
pub mod server_metrics;
pub mod session_restore;
pub mod sftp;
pub mod shell_command;
pub mod sidebar_collection;
pub mod sidebar_database;
pub mod sidebar_history;
pub mod sidebar_query;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod single_instance;
pub mod spreadsheet;
pub mod ssh_tunnel;
pub mod sync;
pub mod table_group;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod terminal;
pub mod test_data;
pub mod ui_models;
pub mod url_opener;
pub mod user_manager;
pub mod user_snippets;
pub mod vault_crypto;
pub mod vector_index;
// Unified syntax / parsing module (legacy highlighter + optional tree-sitter parsing)
#[cfg(feature = "query_ast")]
pub mod query_ast;
pub mod syntax_ts;
pub mod window_chrome;
pub mod window_egui; // re-enabled syntax highlighting helpers

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use ::rfd;

#[cfg(target_os = "ios")]
pub mod platform_ios_dialogs;

/// Di iOS `rfd` tidak tersedia; API yang sama disediakan oleh
/// `UIDocumentPickerViewController` (lihat `platform_ios_dialogs`).
#[cfg(target_os = "ios")]
pub mod rfd {
    pub use crate::platform_ios_dialogs::{FileDialog, MessageDialog};
}

/// Android belum punya picker native (SAF); semua dialog mengembalikan `None`.
#[cfg(target_os = "android")]
pub mod rfd {
    use std::path::PathBuf;

    #[derive(Default, Clone)]
    pub struct FileDialog;

    impl FileDialog {
        pub fn new() -> Self {
            Self
        }

        pub fn add_filter<S: AsRef<str>, T: AsRef<str>>(self, _name: S, _ext: &[T]) -> Self {
            self
        }

        pub fn set_file_name<S: AsRef<str>>(self, _name: S) -> Self {
            self
        }

        pub fn set_title<S: AsRef<str>>(self, _title: S) -> Self {
            self
        }

        pub fn set_directory<P: AsRef<std::path::Path>>(self, _dir: P) -> Self {
            self
        }

        pub fn pick_file(self) -> Option<PathBuf> {
            None
        }

        pub fn pick_files(self) -> Option<Vec<PathBuf>> {
            None
        }

        pub fn save_file(self) -> Option<PathBuf> {
            None
        }

        pub fn pick_folder(self) -> Option<PathBuf> {
            None
        }

        /// Pilih banyak folder sekaligus; belum didukung di Android.
        pub fn pick_folders(self) -> Option<Vec<PathBuf>> {
            None
        }
    }

    #[derive(Default, Clone)]
    pub struct MessageDialog;

    impl MessageDialog {
        pub fn new() -> Self {
            Self
        }

        pub fn set_title<S: AsRef<str>>(self, _title: S) -> Self {
            self
        }

        pub fn set_description<S: AsRef<str>>(self, _desc: S) -> Self {
            self
        }

        pub fn show(self) {}
    }
}

pub static STARTUP_TIME: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

pub fn log_startup_step(step: &str) {
    #[cfg(debug_assertions)]
    {
        let start = *STARTUP_TIME.get_or_init(std::time::Instant::now);
        let elapsed = start.elapsed();
        eprintln!("[STARTUP-TIMER {:>7.2?}] {}", elapsed, step);
    }
    #[cfg(not(debug_assertions))]
    {
        if std::env::var_os("TABULAR_DEBUG_STARTUP").is_some() {
            let start = *STARTUP_TIME.get_or_init(std::time::Instant::now);
            let elapsed = start.elapsed();
            eprintln!("[STARTUP-TIMER {:>7.2?}] {}", elapsed, step);
        }
    }
}

/// Reusable entrypoint so other launchers (e.g., iOS) can run the UI.
pub fn run() -> Result<(), eframe::Error> {
    // Mode CLI (`tabular mcp`, `--help`, `--version`) tidak membuka jendela.
    // Argumen lain (mis. `-psn_*` dari Finder) tetap jatuh ke GUI.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Some(result) = agent::cli::try_run_from_args() {
        return match result {
            Ok(()) => Ok(()),
            Err(message) => {
                eprintln!("tabular: {message}");
                std::process::exit(1);
            }
        };
    }

    log_startup_step("run() entrypoint started");
    // Harus sebelum pool SQLite pertama dibuka agar vec_* tersedia di semua koneksi.
    vector_index::register_sqlite_vec();
    dotenvy::dotenv().ok();
    log_startup_step("dotenv loaded");
    config::init_data_dir();
    log_startup_step("init_data_dir completed");
    platform_prefs::load_from_disk();

    // Log ke file + crash report; setelah init_data_dir agar folder log benar.
    app_logging::init();
    app_logging::install_panic_hook();
    connection::server_messages::install();

    log::debug!(
        "Application starting with data directory: {}",
        config::get_data_dir().display()
    );

    // Deep link (M1): Apple Event harus terdaftar sebelum event loop agar URL
    // yang meluncurkan aplikasi tidak hilang; listener single-instance
    // menerima URL dari proses `tabular open` / klik link berikutnya.
    #[cfg(target_os = "macos")]
    platform_macos::install_apple_event_handlers();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    single_instance::start_global();

    #[allow(unused_mut)]
    let mut options = build_native_options();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        options.renderer = renderer_select::select();
        log::info!("[RENDER] using renderer: {}", options.renderer);
    }
    log_startup_step("starting eframe::run_native");
    let result = eframe::run_native("Tabular", options, app_creator());
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let result = renderer_select::retry_with_glow_if_wgpu_failed(result);
    result
}

/// Pemilihan renderer desktop: wgpu (default) atau OpenGL/glow sebagai cadangan.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod renderer_select {
    use eframe::Renderer;

    /// Penanda bahwa wgpu gagal di mesin ini. Isinya versi aplikasi, sehingga
    /// rilis baru mencoba wgpu lagi (dan kembali ke glow bila masih gagal).
    const MARKER_FILE: &str = "renderer_fallback";

    /// `TABULAR_RENDERER=glow|wgpu` menang; lalu penanda fallback; lalu wgpu.
    pub fn select() -> Renderer {
        let env = std::env::var("TABULAR_RENDERER").ok();
        if let Some(renderer) = parse_env(env.as_deref()) {
            return renderer;
        }
        let marker = std::fs::read_to_string(crate::config::get_data_dir().join(MARKER_FILE)).ok();
        if marker_applies(marker.as_deref(), env!("CARGO_PKG_VERSION")) {
            log::info!("[RENDER] wgpu failed on a previous launch; using OpenGL (glow)");
            return Renderer::Glow;
        }
        Renderer::Wgpu
    }

    fn remember_glow_fallback() {
        let path = crate::config::get_data_dir().join(MARKER_FILE);
        if let Err(err) = std::fs::write(&path, env!("CARGO_PKG_VERSION")) {
            log::warn!("[RENDER] could not write {}: {err}", path.display());
        }
    }

    /// wgpu bisa gagal sebelum jendela tampil (driver Metal/Vulkan tidak lengkap,
    /// mis. Intel Iris Pro di macOS 15 via OCLP). Event loop eframe dipakai ulang
    /// (`run_and_return`), jadi cukup ulangi sekali dengan OpenGL (glow).
    pub fn retry_with_glow_if_wgpu_failed(
        result: Result<(), eframe::Error>,
    ) -> Result<(), eframe::Error> {
        match result {
            Err(eframe::Error::Wgpu(err)) => {
                log::warn!("[RENDER] wgpu failed to start ({err}); retrying with OpenGL (glow)");
                remember_glow_fallback();
                let mut options = super::build_native_options();
                options.renderer = Renderer::Glow;
                eframe::run_native("Tabular", options, super::app_creator())
            }
            other => other,
        }
    }

    fn parse_env(value: Option<&str>) -> Option<Renderer> {
        match value?.trim().to_ascii_lowercase().as_str() {
            "glow" | "gl" | "opengl" => Some(Renderer::Glow),
            "wgpu" => Some(Renderer::Wgpu),
            _ => None,
        }
    }

    fn marker_applies(marker: Option<&str>, version: &str) -> bool {
        marker.is_some_and(|m| m.trim() == version)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn env_override_parsing() {
            assert_eq!(parse_env(Some("GLOW")), Some(Renderer::Glow));
            assert_eq!(parse_env(Some(" opengl ")), Some(Renderer::Glow));
            assert_eq!(parse_env(Some("wgpu")), Some(Renderer::Wgpu));
            assert_eq!(parse_env(Some("vulkan")), None);
            assert_eq!(parse_env(None), None);
        }

        #[test]
        fn marker_only_applies_to_same_version() {
            assert!(marker_applies(Some("1.8.0\n"), "1.8.0"));
            assert!(!marker_applies(Some("1.7.9"), "1.8.0"));
            assert!(!marker_applies(None, "1.8.0"));
        }
    }
}

/// Opsi jendela eframe bersama desktop/iOS/Android. Android menimpa
/// `android_app` setelahnya (lihat `android_main`).
fn build_native_options() -> eframe::NativeOptions {
    let mut options = eframe::NativeOptions::default();
    options.viewport.inner_size = Some(egui::vec2(1600.0, 1000.0));
    options.viewport.min_inner_size = Some(egui::vec2(800.0, 600.0));
    if let Some(geometry) = session_restore::saved_window_geometry() {
        options.viewport.inner_size = Some(egui::vec2(geometry.width, geometry.height));
        options.viewport.maximized = Some(geometry.maximized);
    }
    if let Some(icon) = modules::load_icon() {
        options.viewport.icon = Some(std::sync::Arc::new(icon));
    }
    // macOS: traffic lights masuk ke baris menu (title bar terintegrasi).
    options.viewport = window_chrome::apply_viewport(options.viewport);
    options
}

/// Closure pembuat `Tabular` yang dipakai `run()` (desktop/iOS) dan `android_main`.
fn app_creator() -> eframe::AppCreator<'static> {
    let fast_prefs = config::load_fast_preferences();
    let initial_sys_theme =
        window_egui::style::window_theme(fast_prefs.theme, fast_prefs.follow_system_theme);

    // `egui_icons::initialize` hanya mendaftarkan font ikon ke family Proportional,
    // jadi teks dengan family Monospace (mis. badge shortcut) menampilkan ikon sebagai
    // kotak pengganti. Daftarkan sendiri supaya kedua family terlayani. Prioritas
    // Lowest menjaga font teks utama tetap dipakai lebih dulu.
    fn initialize_icon_fonts(ctx: &egui::Context) {
        use egui::epaint::text::{FontPriority, InsertFontFamily};

        for mut insert in [egui_icons::font_insert(), egui_icons::font_insert_mdi()] {
            insert.families.push(InsertFontFamily {
                family: egui::FontFamily::Monospace,
                priority: FontPriority::Lowest,
            });
            ctx.add_font(insert);
        }

        // Ubuntu-Light (Proportional) tidak punya panah dan garis kotak (→ ● ▼ └ ─);
        // Hack bawaan egui punya. Daftarkan Hack dengan nama lain sebagai fallback
        // terakhir Proportional supaya teks seperti "a → b" tidak tampil kotak.
        if let Some(hack) = egui::FontDefinitions::default().font_data.get("Hack") {
            ctx.add_font(egui::epaint::text::FontInsert::new(
                "tabular-symbol-fallback",
                (**hack).clone(),
                vec![InsertFontFamily {
                    family: egui::FontFamily::Proportional,
                    priority: FontPriority::Lowest,
                }],
            ));
        }
    }

    Box::new(move |cc| {
        log_startup_step("eframe creation closure entered");
        initialize_icon_fonts(&cc.egui_ctx);
        // Delegate winit sudah ada di sini; di iOS closure ini berjalan di
        // dalam didFinishLaunching sehingga URL cold-start tidak hilang.
        #[cfg(target_os = "ios")]
        platform_ios::install_url_receivers();
        #[cfg(target_os = "macos")]
        platform_macos::install_handoff_receiver();
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::SetTheme(initial_sys_theme));
        let app = window_egui::Tabular::new();
        log_startup_step("Tabular::new() returned");
        Ok(Box::new(app))
    })
}

// ----------------- FFI (iOS) -----------------
// Basic exported C ABI helpers so Swift can query version and (optionally) launch.
use std::os::raw::c_char;

#[unsafe(no_mangle)]
pub extern "C" fn tabular_version() -> *const c_char {
    // Compile-time string; ends with NUL for C.
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr() as *const c_char
}

#[unsafe(no_mangle)]
pub extern "C" fn tabular_run() -> i32 {
    let result = std::panic::catch_unwind(|| match run() {
        Ok(_) => 0,
        Err(e) => {
            log::error!("eframe run error: {:?}", e);
            1
        }
    });
    match result {
        Ok(code) => code,
        Err(_) => {
            log::error!("tabular_run encountered an unhandled panic");
            -1
        }
    }
}

// ----------------- Entrypoint Android -----------------
/// Dipanggil oleh NativeActivity (android-activity) saat proses dimulai. Tidak ada
/// CLI, single-instance, maupun dialog file di sini; log masuk ke logcat.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("tabular"),
    );
    log_startup_step("android_main entered");
    vector_index::register_sqlite_vec();
    config::init_data_dir();
    platform_prefs::load_from_disk();
    app_logging::install_panic_hook();

    let mut options = build_native_options();
    options.android_app = Some(app);
    if let Err(err) = eframe::run_native("Tabular", options, app_creator()) {
        log::error!("[ANDROID] eframe::run_native failed: {err}");
    }
}
