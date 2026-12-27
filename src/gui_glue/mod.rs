//! Lem antara state GUI (`window_egui::Tabular`) dan modul headless.
//!
//! Modul headless menerima data biasa (`&SqlitePool`, `&ConnectionConfig`); fungsi yang
//! harus membaca atau mengubah field `Tabular` tinggal di sini, di sisi GUI.

pub mod ai;
pub mod connection;
pub mod drivers;
pub mod fonts;
pub mod icons;
