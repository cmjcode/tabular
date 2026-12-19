//! Browser file lewat SSH/SFTP untuk koneksi yang punya pengaturan SSH
//! (Wave 7I). Headless: memakai klien OpenSSH sistem (`sftp`, `ssh`, dan
//! `sshpass` untuk autentikasi password) dengan opsi yang sama persis dengan
//! tunnel (`ssh_tunnel::common_ssh_options`), lihat ADR 0062.
//!
//! - `args`: program + argumen + env anak dari `ConnectionConfig`;
//! - `batch`: perintah `sftp -b -`, quoting, parser `ls -l`, runner dengan
//!   batas waktu dan pembatalan;
//! - `ops`: operasi tingkat tinggi (list, download, upload, hapus, rename,
//!   folder baru) dan cek konflik untuk "Save back".
//!
//! Tidak mengimpor `egui`/`window_egui`. Password hanya lewat env `SSHPASS`
//! proses anak; tidak pernah di argumen, log, maupun file.

pub mod args;
pub mod batch;
pub mod ops;

/// Galat operasi SFTP. Pesannya ditampilkan ke user (bahasa Inggris).
#[derive(Debug, thiserror::Error)]
pub enum SftpError {
    #[error("This connection has no SSH settings (SSH host and SSH username are required)")]
    NotConfigured,
    #[error("The SSH password is empty; enter it in Edit Connection")]
    MissingPassword,
    #[error("Unsupported file name: {0}")]
    InvalidName(String),
    #[error("Could not start {program}: {reason}")]
    Spawn { program: String, reason: String },
    #[error("The SSH server did not answer within {0} seconds")]
    Timeout(u64),
    #[error("Cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    Io(String),
    #[error("{0} changed on the server since you opened it")]
    Conflict(String),
}

/// Jenis entri direktori remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Link,
    Other,
}

/// Satu baris hasil `ls -l` remote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    /// Waktu ubah seperti yang dicetak `ls -l` (mis. `Dec 18 10:00` atau
    /// `Jan  3  2024`); resolusinya menit, cukup untuk cek konflik.
    pub modified: String,
    /// String mode, mis. `-rw-r--r--`.
    pub mode: String,
    /// Target symlink bila server mencetaknya (`name -> target`).
    pub link_target: Option<String>,
}

impl RemoteEntry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }
}

/// Gabungkan folder remote dan nama entri (path remote selalu memakai `/`).
pub fn join_remote(dir: &str, name: &str) -> String {
    if name.starts_with('/') {
        return name.to_string();
    }
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Folder induk path remote absolut; `/` tetap `/`.
pub fn parent_remote(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(i) => trimmed[..i].to_string(),
    }
}

/// Nama terakhir path remote (`/a/b.txt` → `b.txt`).
pub fn file_name_remote(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// Remah roti path absolut: `(label, path)` dari `/` sampai folder itu.
pub fn breadcrumbs(path: &str) -> Vec<(String, String)> {
    let mut out = vec![("/".to_string(), "/".to_string())];
    let mut acc = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        acc.push('/');
        acc.push_str(part);
        out.push((part.to_string(), acc.clone()));
    }
    out
}

/// Normalisasi path yang diketik user: harus absolut, `.`/`..` diselesaikan,
/// `/` ganda dibuang. `None` bila relatif (path bar hanya menerima absolut;
/// `~` diganti folder home oleh pemanggil).
pub fn normalize_remote(path: &str) -> Option<String> {
    let path = path.trim();
    if !path.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    Some(format!("/{}", parts.join("/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_path_helpers() {
        assert_eq!(join_remote("/home/u", "a b.txt"), "/home/u/a b.txt");
        assert_eq!(join_remote("/", "etc"), "/etc");
        assert_eq!(join_remote("/x/", "y"), "/x/y");
        assert_eq!(parent_remote("/home/u/a"), "/home/u");
        assert_eq!(parent_remote("/home"), "/");
        assert_eq!(parent_remote("/"), "/");
        assert_eq!(file_name_remote("/a/b.txt"), "b.txt");
        assert_eq!(
            breadcrumbs("/var/log"),
            vec![
                ("/".to_string(), "/".to_string()),
                ("var".to_string(), "/var".to_string()),
                ("log".to_string(), "/var/log".to_string()),
            ]
        );
        assert_eq!(normalize_remote("/a//b/../c/."), Some("/a/c".to_string()));
        assert_eq!(normalize_remote("/.."), Some("/".to_string()));
        assert_eq!(normalize_remote("relative"), None);
    }
}
