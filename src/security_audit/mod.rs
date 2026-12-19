//! Security Audit: pemeriksaan read-only atas database, REST API dan kode
//! sumber sebuah project. Fakta dikumpulkan, aturan tetap menghasilkan temuan,
//! lalu AI meninjau dan memberi saran. Verdict hanya dari temuan aturan.
//! Modul ini headless: tidak bergantung pada `Tabular` atau egui.

pub mod active;
pub mod ai;
pub mod api;
pub mod code;
pub mod code_ai;
pub mod db_checks;
pub mod db_facts;
pub mod deps;
pub mod history;
pub mod iac;
pub mod model;
pub mod osv;
pub mod pdf;
pub mod report;
pub mod run;
pub mod sarif;
pub mod store;
pub mod tls;
pub mod trend;

pub use model::*;
