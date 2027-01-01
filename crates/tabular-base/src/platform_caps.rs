//! Kemampuan platform dalam satu tempat: menu, palette, dan jalur headless bertanya ke
//! sini, bukan menulis `cfg(target_os)` sendiri-sendiri.

/// Tablet/ponsel: sandbox tanpa proses anak dan dengan memori terbatas.
pub const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// Menjalankan program lain (`std::process::Command`).
    SpawnProcess,
    /// Panel terminal; di iPad isinya hanya sesi SSH.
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
pub const fn available(capability: Capability, mobile: bool) -> bool {
    match capability {
        // Di desktop lewat OpenSSH, di iOS/Android di dalam proses (ADR 0075).
        Capability::SshTunnel | Capability::Terminal => true,
        _ => !mobile,
    }
}

/// Pesan saat program `git` tidak ada.
pub const GIT_MISSING_MESSAGE: &str = if MOBILE {
    "Local git repositories are not available on iPhone and iPad. Use Tabular on a computer for this."
} else {
    "git is not installed or not found in PATH"
};

/// Kesalahan untuk pengguna saat fitur dipanggil tanpa kemampuannya.
pub fn unsupported(feature: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        format!(
            "{feature} is not available on iPhone and iPad. Use Tabular on a computer for this."
        ),
    )
}

/// Gagal lebih awal dengan pesan jelas, sebelum mencoba menjalankan program.
pub fn require(capability: Capability, feature: &str) -> Result<(), String> {
    if has(capability) {
        Ok(())
    } else {
        Err(unsupported(feature).to_string())
    }
}

/// Berkas hasil picker yang path-nya akan disimpan. Di iOS picker menyalin berkas ke
/// `tmp/`, yang boleh dikosongkan sistem kapan saja; pindahkan ke `Documents/Imported`.
pub fn keep_picked_file(path: std::path::PathBuf) -> std::path::PathBuf {
    #[cfg(target_os = "ios")]
    return crate::platform_ios_dialogs::keep_picked_file(path);
    #[cfg(not(target_os = "ios"))]
    path
}

/// Path di sandbox iOS memuat UUID yang berganti saat aplikasi diperbarui atau
/// dipulihkan. `Some(path baru)` bila `path` menunjuk sandbox lama aplikasi ini.
pub fn rebase_container_path(path: &str, home: &str) -> Option<String> {
    const MARK: &str = "/Containers/Data/Application/";
    let start = path.find(MARK)? + MARK.len();
    let rest = path.get(start..)?;
    let (_, inside) = rest.split_once('/')?;
    let home = home.trim_end_matches('/');
    let rebased = format!("{home}/{inside}");
    // Di beberapa versi iOS path yang sama ditulis dengan awalan `/private`.
    let same = path.trim_start_matches("/private") == rebased.trim_start_matches("/private");
    (home.contains(MARK) && !same).then_some(rebased)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_has_no_process_features() {
        for c in [Capability::SpawnProcess, Capability::Git, Capability::Sftp] {
            assert!(!available(c, true));
            assert!(available(c, false));
        }
        assert!(available(Capability::SshTunnel, true));
        assert_eq!(has(Capability::Git), !MOBILE);
    }

    #[test]
    fn unsupported_names_the_feature() {
        let e = unsupported("SSH tunneling");
        assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
        assert!(e.to_string().starts_with("SSH tunneling is not available"));
    }

    #[test]
    fn container_path_follows_the_new_sandbox() {
        let home = "/var/mobile/Containers/Data/Application/NEW";
        let old = "/var/mobile/Containers/Data/Application/OLD/Documents/Imported/a b.db";
        assert_eq!(
            rebase_container_path(old, home).as_deref(),
            Some("/var/mobile/Containers/Data/Application/NEW/Documents/Imported/a b.db")
        );
        for unchanged in [
            "/var/mobile/Containers/Data/Application/NEW/Documents/x.db",
            "/private/var/mobile/Containers/Data/Application/NEW/Documents/x.db",
            "/var/mobile/Library/Mobile Documents/iCloud/x.db",
            "/Users/me/x.db",
        ] {
            assert_eq!(rebase_container_path(unchanged, home), None, "{unchanged}");
        }
        assert_eq!(rebase_container_path(old, "/Users/me"), None);
    }
}
