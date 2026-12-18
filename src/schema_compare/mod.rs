//! Schema Compare: bandingkan dua database pada kolom, primary key, indeks,
//! foreign key, check constraint, view, routine dan trigger, lalu susun skrip
//! maju dan skrip rollback. Headless: tidak bergantung pada `window_egui`.
//! Lihat `docs/DATA_TRANSFER.md` bagian "Schema Compare".

pub mod apply;
pub mod catalog_sql;
pub mod diff;
pub mod fetch;
pub mod model;
pub mod script;

pub use diff::{SchemaCompareOptions, SchemaDiff, diff_schema};
pub use model::*;
pub use script::{MigrationScript, ScriptOptions, ScriptPair, forward_script, script_pair};
