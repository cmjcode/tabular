//! Mock server dari collection HTTP (Wave 7C).
//!
//! Setiap request collection menjadi route; jawabannya diambil dari contoh
//! respons yang tersimpan (`SavedRequest::examples`). Headless: dipakai tab
//! Mock Server dan `tabular mock`. Default hanya mendengarkan di 127.0.0.1.

//! `routes` dan `respond` murni (semua platform); listener dan CLI hanya desktop.

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod cli;
pub mod respond;
pub mod routes;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod server;

/// Port default (sama dengan Prism).
pub const DEFAULT_PORT: u16 = 4010;

pub use respond::{MockOptions, MockRequest, MockResponse, respond};
pub use routes::{MockRoute, MockRoutes, compile};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use server::{MockError, MockHit, MockServerHandle, start};
