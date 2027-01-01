//! Terminal tersemat: sesi (`session`), kode tombol xterm (`keys`) dan
//! tampilan layar bergaya (`screen`) ada di semua platform. Shell lokal lewat
//! PTY (`pty`) dan pilihan shell/cwd/env per project (`launch`) hanya di
//! desktop; di iOS/Android sesi memakai backend SSH dari `tabular-core`.
//! Tidak mengimpor `egui`.

pub mod keys;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod launch;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod pty;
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
///
/// `Debug` hanya mencetak NAMA variabel env: sesi SSH dari Files browser
/// membawa password di `SSHPASS` (Wave 7I), yang tidak boleh masuk log.
#[derive(Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: std::path::PathBuf,
    pub env: Vec<(String, String)>,
    pub title: String,
}

impl std::fmt::Debug for LaunchSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("LaunchSpec")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env_keys", &keys)
            .field("title", &self.title)
            .finish()
    }
}

/// Tes yang menjalankan shell sungguhan diserialkan: `shutdown_all` mematikan
/// semua sesi di proses, termasuk milik tes lain yang berjalan paralel.
#[cfg(any(test, feature = "test-support"))]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    #[test]
    fn launch_spec_debug_hides_env_values() {
        let spec = super::LaunchSpec {
            program: "sshpass".into(),
            args: vec!["-e".into(), "ssh".into()],
            cwd: std::path::PathBuf::from("/"),
            env: vec![("SSHPASS".into(), "hunter2".into())],
            title: "deploy@app".into(),
        };
        let dbg = format!("{spec:?}");
        assert!(dbg.contains("SSHPASS"));
        assert!(!dbg.contains("hunter2"), "{dbg}");
    }
}
