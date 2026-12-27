// connection/mod.rs
// Splits the original monolithic connection.rs into focused submodules.
//
// Module structure:
//   types    – shared data structures (QueryJob, QueryResultMessage, etc.)
//   sql      – SQL analysis helpers (pagination detection, simple-select check, etc.)
//   pool     – connection pool creation, caching, and lifecycle management
//   execute  – per-driver async query execution
//   metadata – schema/database/column discovery and row-cache prefetch
//   crud     – connection CRUD (update, remove, test) + background refresh

pub mod atomic;
pub mod crud;
pub mod execute;
#[cfg(test)]
mod live_db_tests;
pub mod metadata;
pub mod pool;
pub mod server_messages;
pub mod session;
pub mod sql;
pub mod timing;
pub mod types;
pub mod validate;

// ── Re-exports ────────────────────────────────────────────────────────────────
// Keep the same API surface that the rest of the crate expects.

// Types
pub(crate) use types::{QueryJobStatus, QueryResultMessage};

// SQL utilities
pub(crate) use sql::{
    add_auto_limit_if_needed, should_enable_auto_pagination, split_sql_statements,
};

// Pool management
pub(crate) use pool::{
    cancel_all_connection_attempts, cancel_connection_attempt, cleanup_connection_pool,
    ensure_background_pool_creation, get_or_create_connection_pool, pool_if_connected_or_start,
    start_background_pool_creation,
};

// Query execution
pub(crate) use execute::{prepare_query_job, spawn_query_job, spawn_query_job_batch};

// Metadata / schema discovery
pub use metadata::fetch_databases_background_task; // fully pub in original
#[allow(deprecated)]
pub(crate) use metadata::{
    fetch_columns_from_database, fetch_databases_from_connection_blocking,
    fetch_procedure_definition, fetch_table_definition, fetch_view_definition,
};

// Connection CRUD + testing
pub(crate) use crud::{
    note_cache_clear_failure, refresh_connection_background_async, remove_connection,
    test_database_connection, update_connection_in_database,
};
pub(crate) use pool::create_connection_pool_by_id;

// UI

/// Percent-encode userinfo (user/password) untuk URL koneksi.
pub(crate) fn url_encode(input: &str) -> String {
    input
        .replace("%", "%25") // Must be first
        .replace("#", "%23")
        .replace("&", "%26")
        .replace("@", "%40")
        .replace("?", "%3F")
        .replace("=", "%3D")
        .replace("+", "%2B")
        .replace(" ", "%20")
        .replace(":", "%3A")
        .replace("/", "%2F")
}
