//! Log viewer headless: tail file log, deteksi level, ring buffer dengan
//! indeks filter, dan ekstraksi lokasi stack trace. Tidak bergantung pada
//! `egui`/`window_egui`; UI ada di `window_egui::log_viewer_ui`.

pub mod buffer;
pub mod links;
pub mod parse;
pub mod source;

/// Folder sementara untuk tes; dihapus saat di-drop.
#[cfg(test)]
pub(crate) struct TestDir(std::path::PathBuf);

#[cfg(test)]
impl TestDir {
    pub(crate) fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tabular-log-view-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test dir");
        Self(dir)
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
