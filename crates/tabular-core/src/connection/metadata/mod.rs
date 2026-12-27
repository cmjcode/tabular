// connection/metadata/mod.rs
// Splits metadata.rs into focused sub-modules:
//   cache       – fetch_and_cache_all_data, row-cache helpers, prefetch
//   databases   – fetch_databases_* (blocking, async, background)
//   columns     – fetch_columns_from_database
//   ddl         – fetch_view_definition, fetch_procedure_definition,
//                 fetch_table_definition, FK cache write-through

// `pub` agar lapisan headless `crate::agent` bisa memuat ulang cache skema.
pub mod cache;
mod columns;
mod databases;
mod ddl;
pub mod staging;

// Re-export everything that the parent connection module (and the rest of the
// crate) expects to find at the `metadata::*` path.

pub use cache::fetch_and_cache_all_data;
#[allow(unused_imports)]
pub use staging::MetadataStaging;

pub use databases::fetch_databases_background_task; // fully pub in original
#[allow(deprecated)]
pub use databases::fetch_databases_with_pool;

pub use columns::fetch_columns_from_database;

pub use ddl::{
    fetch_mssql_foreign_keys, fetch_procedure_definition, fetch_table_definition,
    fetch_view_definition, write_foreign_key_cache,
};
