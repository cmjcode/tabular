//! Migrasi project: folder berisi file SQL bernomor (`000001_nama.up.sql` +
//! `.down.sql`, penamaan golang-migrate/dbmate), tabel riwayat di database
//! tujuan, status per koneksi, dan runner yang selalu lewat
//! `connection_safety::assess` (via `schema_compare::apply::preflight`).
//! Headless: tidak pernah memakai `window_egui`.

pub mod files;
pub mod from_compare;
pub mod history;
pub mod run;
pub mod status;

pub use files::{MIGRATIONS_DIR, MigrationError, MigrationFile, migrations_root};
pub use history::{AppliedRow, HISTORY_TABLE};
pub use status::{MigrationState, MigrationStatus, StatusReport};
