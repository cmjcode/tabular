//! Kode headless Tabular: koneksi dan eksekusi, driver, cache, agent/MCP,
//! transfer data, Schema Compare, migrasi, HTTP client, tes integrasi, Git,
//! Security Audit, dan model diagram. Tidak boleh bergantung pada egui/eframe
//! (geometri dan warna memakai `emath`/`ecolor`/`epaint`). Crate `tabular` (GUI)
//! meng-ekspor ulang semuanya, jadi jalur `tabular::X` dan `crate::X` tetap sama.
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

// Modul daun dari `tabular-base`, supaya jalur `crate::runtime` dll. tetap berlaku.
pub use tabular_base::*;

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
pub mod cache_store;
pub mod config;
pub mod connection;
pub mod connection_env;
pub mod connection_import;
pub mod connection_profiles;
pub mod connection_safety;
pub mod connections_db;
pub mod credential_command;
pub mod curl_import;
pub mod data_check_cli;
pub mod data_checks;
pub mod data_dictionary;
pub mod data_transfer;
pub mod dba_queries;
pub mod deeplink;
pub mod diagram_api_rail;
pub mod diagram_arrange;
pub mod diagram_commands;
pub mod diagram_dbml;
pub mod diagram_ddl_import;
pub mod diagram_design;
pub mod diagram_export;
pub mod diagram_flow;
pub mod diagram_flow_gen;
pub mod diagram_flow_layout;
pub mod diagram_flow_play;
pub mod diagram_forward;
pub mod diagram_history;
pub mod diagram_layout;
pub mod diagram_links;
pub mod diagram_lod;
pub mod diagram_mermaid;
pub mod diagram_minimap;
pub mod diagram_notation;
pub mod diagram_notes;
pub mod diagram_relations;
pub mod diagram_repo_paths;
pub mod diagram_schema;
pub mod diagram_selection;
pub mod diagram_storage;
pub mod diagram_svg;
pub mod diagram_sync;
pub mod directory;
pub mod driver_api;
pub mod driver_mongodb;
pub mod driver_mssql;
pub mod driver_mysql;
pub mod driver_postgres;
pub mod driver_redis;
pub mod driver_sqlite;
pub mod engram;
pub mod env_matrix;
pub mod favorites;
pub mod flexurio_import;
pub mod git;
pub mod graphql;
pub mod history_harness;
pub mod http_ai;
pub mod http_auth;
pub mod http_client_config;
pub mod http_code_export;
pub mod http_collection;
pub mod http_cookies;
pub mod http_env;
pub mod http_history;
pub mod http_import;
pub mod http_preview;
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
pub mod http_test_load;
pub mod http_test_portable;
pub mod http_test_quick;
pub mod http_test_repo_plan;
pub mod http_test_report;
pub mod http_test_validate;
pub mod http_tests;
pub mod http_timing;
pub mod http_upload;
pub mod i18n;
pub mod in_app_docs;
pub mod json_schema_check;
pub mod json_tree_state;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod migrate_cli;
pub mod migrations;
pub mod mock_server;
pub mod models;
pub mod obsidian;
pub mod openapi_examples;
pub mod openapi_spec;
pub mod outside_mcp;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod outside_mcp_client;
pub mod pdf_writer;
#[cfg(target_os = "macos")]
pub mod platform_macos;
pub mod platform_prefs;
pub mod privacy;
pub mod project;
pub mod project_home;
pub mod project_memory;
#[cfg(feature = "query_ast")]
pub mod query_ast;
pub mod query_diagnostics;
pub mod query_diagram;
pub mod query_params;
pub mod query_profiler;
pub mod query_stats;
pub mod query_tools;
pub mod redis_ops;
pub mod redis_pubsub;
pub mod repo_endpoints;
pub mod repo_links;
pub mod repo_scan;
pub mod repo_setup;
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
pub mod sftp;
pub mod shell_command;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod single_instance;
pub mod ssh_client;
pub mod ssh_host_keys;
#[cfg(any(target_os = "ios", target_os = "android", test))]
mod ssh_native;
pub mod ssh_tunnel;
pub mod test_data;
pub mod tunnel_command;
pub mod user_snippets;
pub mod user_theme;
pub mod vault_crypto;
pub mod vector_index;
