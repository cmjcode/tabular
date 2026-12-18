//! Kotak alat developer (Dev Toolbox): fungsi murni tanpa UI untuk JWT,
//! Base64/URL, hash, UUID, timestamp, regex, JSON↔YAML, dan cron.
//!
//! Modul ini headless: tidak boleh mengimpor `eframe`, `egui`, atau
//! `window_egui` (juga dikompilasi untuk iOS). Semua alat bekerja lokal,
//! tanpa jaringan.

pub mod codec;
pub mod cron;
pub mod hash;
pub mod ids;
pub mod jwt;
pub mod regex_test;
pub mod time;
pub mod yaml_json;

/// Batas ukuran input setiap alat (1 MiB) supaya kerja di thread UI tetap singkat.
pub const MAX_INPUT_BYTES: usize = 1_048_576;

/// Galat bersama semua alat Dev Toolbox.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("Input is larger than {0} KB")]
    TooLarge(usize),
    #[error("The result would be too large: {0}")]
    OutputTooLarge(String),
}

/// Tolak input di atas [`MAX_INPUT_BYTES`].
pub(crate) fn check_size(input: &str) -> Result<(), ToolError> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(ToolError::TooLarge(MAX_INPUT_BYTES / 1024));
    }
    Ok(())
}
