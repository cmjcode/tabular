//! Terminal tersemat (desktop saja): PTY + shell anak (`session`), kode
//! tombol xterm (`keys`), tampilan layar bergaya (`screen`), dan pilihan
//! shell/cwd/env per project (`launch`). Tidak mengimpor `egui`.

pub mod keys;
pub mod launch;
pub mod screen;
pub mod session;

/// Jumlah baris scrollback yang disimpan parser per sesi.
pub const SCROLLBACK_LINES: usize = 5000;

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error("Could not open a terminal: {0}")]
    Pty(String),
    #[error("Could not start {shell}: {reason}")]
    Spawn { shell: String, reason: String },
}

/// Program, argumen, folder kerja, dan environment untuk satu shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: std::path::PathBuf,
    pub env: Vec<(String, String)>,
    pub title: String,
}

/// Tes yang menjalankan shell sungguhan diserialkan: `shutdown_all` mematikan
/// semua sesi di proses, termasuk milik tes lain yang berjalan paralel.
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}
