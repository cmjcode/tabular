//! Sidik jari host SSH yang dipercaya pengguna: `<data dir>/ssh_known_hosts.json`,
//! kunci `host:port`. Terpisah dari `~/.ssh/known_hosts` karena iPad tidak
//! punya file itu.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::SshError;

/// Baca-ubah-tulis file diserialkan antar sambungan di proses ini.
static WRITE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyCheck {
    Known,
    Unknown,
    /// Sidik jari yang tersimpan berbeda dari yang dikirim host.
    Changed {
        old: String,
    },
}

#[derive(Debug, Clone)]
pub struct KnownHosts {
    path: PathBuf,
}

fn key(host: &str, port: u16) -> String {
    format!("{}:{port}", host.trim().to_ascii_lowercase())
}

impl KnownHosts {
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            path: dir.join("ssh_known_hosts.json"),
        }
    }

    /// File yang rusak adalah error, bukan "belum ada host": kalau tidak,
    /// host yang kuncinya berubah akan ditanyakan seperti host baru.
    fn read(&self) -> Result<BTreeMap<String, String>, SshError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| SshError::Io(format!("{} is not readable: {e}", self.path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(SshError::Io(format!("{}: {e}", self.path.display()))),
        }
    }

    fn write(&self, map: &BTreeMap<String, String>) -> Result<(), SshError> {
        let text = serde_json::to_vec_pretty(map).map_err(|e| SshError::Io(e.to_string()))?;
        crate::diagram_arrange::write_atomic(&self.path, &text)
            .map_err(|e| SshError::Io(format!("could not save the host key: {e}")))
    }

    pub fn check(
        &self,
        host: &str,
        port: u16,
        fingerprint: &str,
    ) -> Result<HostKeyCheck, SshError> {
        Ok(match self.read()?.remove(&key(host, port)) {
            None => HostKeyCheck::Unknown,
            Some(old) if old == fingerprint => HostKeyCheck::Known,
            Some(old) => HostKeyCheck::Changed { old },
        })
    }

    pub fn trust(&self, host: &str, port: u16, fingerprint: &str) -> Result<(), SshError> {
        let _guard = WRITE.lock().unwrap_or_else(|p| p.into_inner());
        let mut map = self.read()?;
        map.insert(key(host, port), fingerprint.to_string());
        self.write(&map)
    }

    /// Lupakan host ini (kuncinya memang diganti). `true` bila ada yang dihapus.
    pub fn forget(&self, host: &str, port: u16) -> Result<bool, SshError> {
        let _guard = WRITE.lock().unwrap_or_else(|p| p.into_inner());
        let mut map = self.read()?;
        if map.remove(&key(host, port)).is_none() {
            return Ok(false);
        }
        self.write(&map).map(|()| true)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::test_server::TempDir;
    use super::*;

    #[test]
    fn known_hosts_unknown_then_trusted() {
        let dir = TempDir::new();
        let k = KnownHosts::in_dir(dir.path());
        assert_eq!(
            k.check("Dev.Box", 22, "SHA256:a"),
            Ok(HostKeyCheck::Unknown)
        );
        k.trust("Dev.Box", 22, "SHA256:a").expect("trust");
        assert_eq!(k.check("dev.box", 22, "SHA256:a"), Ok(HostKeyCheck::Known));
        assert_eq!(
            k.check("dev.box", 2222, "SHA256:a"),
            Ok(HostKeyCheck::Unknown),
            "port lain = host lain"
        );
        assert_eq!(
            k.check("dev.box", 22, "SHA256:b"),
            Ok(HostKeyCheck::Changed {
                old: "SHA256:a".into()
            })
        );
        assert_eq!(k.forget("dev.box", 22), Ok(true));
        assert_eq!(k.forget("dev.box", 22), Ok(false));
        assert_eq!(
            k.check("dev.box", 22, "SHA256:b"),
            Ok(HostKeyCheck::Unknown)
        );
    }

    #[test]
    fn known_hosts_damaged_file_is_an_error() {
        let dir = TempDir::new();
        std::fs::write(dir.path().join("ssh_known_hosts.json"), "{oops").expect("write");
        let k = KnownHosts::in_dir(dir.path());
        assert!(k.check("h", 22, "x").is_err());
        assert!(k.trust("h", 22, "x").is_err(), "file rusak tidak ditimpa");
    }

    #[test]
    fn known_hosts_save_failure_reports_error() {
        let dir = TempDir::new();
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, "x").expect("write");
        assert!(KnownHosts::in_dir(&file).trust("h", 22, "x").is_err());
    }
}
