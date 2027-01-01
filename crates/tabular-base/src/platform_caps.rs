//! Kemampuan platform dalam satu tempat: menu, palette, dan jalur headless bertanya ke
//! sini, bukan menulis `cfg(target_os)` sendiri-sendiri.

/// Tablet/ponsel: sandbox tanpa proses anak dan dengan memori terbatas.
pub const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// Menjalankan program lain (`std::process::Command`).
    SpawnProcess,
    Terminal,
    Sftp,
    /// Perintah yang butuh program `git` dan clone lokal.
    Git,
    SshTunnel,
    /// Backup/restore/copy lewat `pg_dump`, `mysqldump`, dan sejenisnya.
    BackupRestore,
    /// Server lokal yang menerima koneksi dari aplikasi lain.
    LocalServer,
    /// Server MCP lewat stdio untuk agent di komputer yang sama.
    McpServer,
    /// Jendela OS tambahan.
    MultiWindow,
    /// Driver dan plugin berupa program eksternal.
    ExternalPlugins,
    /// Perintah `tabular` di PATH.
    ShellCommand,
    /// Aplikasi memperbarui dirinya sendiri (di iPad: App Store).
    SelfUpdate,
    /// Membuka folder di pengelola berkas.
    RevealFolder,
}

pub const fn has(capability: Capability) -> bool {
    available(capability, MOBILE)
}

/// Bagian murni dari [`has`], supaya aturan mobile bisa diuji di desktop.
pub const fn available(_capability: Capability, mobile: bool) -> bool {
    // Semua kemampuan di atas hanya ada di desktop. Tambah `match` bila ada yang berbeda.
    !mobile
}

/// Kesalahan untuk pengguna saat fitur dipanggil tanpa kemampuannya.
pub fn unsupported(feature: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        format!("{feature} is not available on iPad. Use Tabular on a computer for this."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_has_no_process_features() {
        for c in [
            Capability::SpawnProcess,
            Capability::Git,
            Capability::SshTunnel,
        ] {
            assert!(!available(c, true));
            assert!(available(c, false));
        }
        assert_eq!(has(Capability::Git), !MOBILE);
    }

    #[test]
    fn unsupported_names_the_feature() {
        let e = unsupported("SSH tunneling");
        assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
        assert!(e.to_string().starts_with("SSH tunneling is not available"));
    }
}
