//! Operasi file remote di atas `batch::run_batch`. Semua fungsi memblok
//! (jalankan di `spawn_blocking`), punya batas waktu, dan bisa dibatalkan.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::batch::{self, SftpCmd};
use super::{RemoteEntry, SftpError, file_name_remote};
use crate::models::structs::ConnectionConfig;

/// Batas waktu operasi metadata (list, hapus, rename, folder baru).
pub const META_TIMEOUT: Duration = Duration::from_secs(60);
/// Batas waktu transfer file.
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn path_str(p: &Path) -> Result<String, SftpError> {
    p.to_str()
        .map(str::to_string)
        .ok_or_else(|| SftpError::InvalidName(p.display().to_string()))
}

fn is_not_found(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("not found") || m.contains("no such file")
}

/// Folder kerja awal (home) user SSH.
pub fn home(conn: &ConnectionConfig, cancel: &AtomicBool) -> Result<String, SftpError> {
    let out = batch::run_batch(conn, &[SftpCmd::Pwd], META_TIMEOUT, cancel)?;
    batch::parse_pwd(&out)
        .ok_or_else(|| SftpError::Failed("Could not read the remote home folder".to_string()))
}

/// Urutan tampilan: folder dulu, lalu nama tanpa beda huruf besar/kecil.
pub fn sort_entries(entries: &mut [RemoteEntry]) {
    entries.sort_by(|a, b| {
        b.is_dir()
            .cmp(&a.is_dir())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Isi folder `dir`.
pub fn list(
    conn: &ConnectionConfig,
    dir: &str,
    cancel: &AtomicBool,
) -> Result<Vec<RemoteEntry>, SftpError> {
    let out = batch::run_batch(
        conn,
        &[SftpCmd::List(dir.to_string())],
        META_TIMEOUT,
        cancel,
    )?;
    let mut entries = batch::parse_ls(&out);
    sort_entries(&mut entries);
    Ok(entries)
}

/// Entri file `path` dari keluaran `ls` (bukan folder).
fn entry_for(out: &str, path: &str) -> Option<RemoteEntry> {
    let name = file_name_remote(path);
    batch::parse_ls(out)
        .into_iter()
        .find(|e| e.name == name && !e.is_dir())
}

/// Metadata file `path`; `None` bila sudah tidak ada.
pub fn stat(
    conn: &ConnectionConfig,
    path: &str,
    cancel: &AtomicBool,
) -> Result<Option<RemoteEntry>, SftpError> {
    match batch::run_batch(
        conn,
        &[SftpCmd::Stat(path.to_string())],
        META_TIMEOUT,
        cancel,
    ) {
        Ok(out) => Ok(entry_for(&out, path)),
        Err(SftpError::Failed(m)) if is_not_found(&m) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Unduh `remote` ke `local` (folder induk dibuat). Mengembalikan metadata
/// file saat diunduh, untuk cek konflik "Save back".
pub fn download(
    conn: &ConnectionConfig,
    remote: &str,
    local: &Path,
    cancel: &AtomicBool,
) -> Result<Option<RemoteEntry>, SftpError> {
    if let Some(dir) = local.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| SftpError::Io(format!("Cannot create {}: {e}", dir.display())))?;
    }
    let cmds = [
        SftpCmd::Stat(remote.to_string()),
        SftpCmd::Get {
            remote: remote.to_string(),
            local: path_str(local)?,
        },
    ];
    let out = batch::run_batch(conn, &cmds, TRANSFER_TIMEOUT, cancel)?;
    Ok(entry_for(&out, remote))
}

/// Unggah `local` ke `remote` (menimpa bila ada). Mengembalikan metadata
/// file remote sesudahnya.
pub fn upload(
    conn: &ConnectionConfig,
    local: &Path,
    remote: &str,
    cancel: &AtomicBool,
) -> Result<Option<RemoteEntry>, SftpError> {
    if !local.is_file() {
        return Err(SftpError::Io(format!(
            "{} is not a file (folders are not uploaded)",
            local.display()
        )));
    }
    let cmds = [
        SftpCmd::Put {
            local: path_str(local)?,
            remote: remote.to_string(),
        },
        SftpCmd::Stat(remote.to_string()),
    ];
    let out = batch::run_batch(conn, &cmds, TRANSFER_TIMEOUT, cancel)?;
    Ok(entry_for(&out, remote))
}

/// `true` bila file remote berubah sejak `seen` (ukuran atau waktu ubah
/// berbeda, atau file sudah dihapus).
pub fn changed_since(seen: &RemoteEntry, now: Option<&RemoteEntry>) -> bool {
    match now {
        None => true,
        Some(now) => now.size != seen.size || now.modified != seen.modified,
    }
}

/// "Save back": unggah hanya bila file remote belum berubah sejak dibuka.
pub fn upload_checked(
    conn: &ConnectionConfig,
    local: &Path,
    remote: &str,
    seen: &RemoteEntry,
    cancel: &AtomicBool,
) -> Result<Option<RemoteEntry>, SftpError> {
    let now = stat(conn, remote, cancel)?;
    if changed_since(seen, now.as_ref()) {
        return Err(SftpError::Conflict(remote.to_string()));
    }
    upload(conn, local, remote, cancel)
}

/// Hapus file (`rm`) atau folder kosong (`rmdir`).
pub fn remove(
    conn: &ConnectionConfig,
    path: &str,
    is_dir: bool,
    cancel: &AtomicBool,
) -> Result<(), SftpError> {
    let cmd = if is_dir {
        SftpCmd::RemoveDir(path.to_string())
    } else {
        SftpCmd::Remove(path.to_string())
    };
    batch::run_batch(conn, &[cmd], META_TIMEOUT, cancel).map(|_| ())
}

pub fn mkdir(conn: &ConnectionConfig, path: &str, cancel: &AtomicBool) -> Result<(), SftpError> {
    batch::run_batch(
        conn,
        &[SftpCmd::Mkdir(path.to_string())],
        META_TIMEOUT,
        cancel,
    )
    .map(|_| ())
}

pub fn rename(
    conn: &ConnectionConfig,
    from: &str,
    to: &str,
    cancel: &AtomicBool,
) -> Result<(), SftpError> {
    let cmd = SftpCmd::Rename {
        from: from.to_string(),
        to: to.to_string(),
    };
    batch::run_batch(conn, &[cmd], META_TIMEOUT, cancel).map(|_| ())
}

/// Nama baru yang sah untuk satu entri (tanpa `/`, bukan `.`/`..`).
pub fn valid_new_name(name: &str) -> Result<&str, SftpError> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(SftpError::InvalidName(format!("\"{name}\"")));
    }
    if name.contains(['\n', '\r', '\0']) {
        return Err(SftpError::InvalidName(
            "names with line breaks cannot be used over SFTP".to_string(),
        ));
    }
    Ok(name)
}

/// Salinan lokal file remote untuk "Open":
/// `<data dir>/sftp_cache/<connection id>/<path remote>`. Komponen `..`, `.`
/// dan kosong dibuang dan karakter yang tidak sah di Windows diganti, jadi
/// hasilnya selalu di dalam folder cache koneksi.
pub fn cache_path(data_dir: &Path, conn_id: i64, remote: &str) -> PathBuf {
    let mut p = cache_dir(data_dir, conn_id);
    let mut any = false;
    for part in remote.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            continue;
        }
        let clean: String = part
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' => '_',
                c if c.is_control() => '_',
                c => c,
            })
            .collect();
        p.push(clean);
        any = true;
    }
    if !any {
        p.push("_");
    }
    p
}

/// Folder cache satu koneksi.
pub fn cache_dir(data_dir: &Path, conn_id: i64) -> PathBuf {
    data_dir.join("sftp_cache").join(conn_id.to_string())
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::sftp::EntryKind;

    fn entry(size: u64, modified: &str) -> RemoteEntry {
        RemoteEntry {
            name: "a.txt".into(),
            kind: EntryKind::File,
            size,
            modified: modified.into(),
            mode: "-rw-r--r--".into(),
            link_target: None,
        }
    }

    #[test]
    fn cache_path_stays_inside_cache_dir() {
        let data = Path::new("/data");
        let base = cache_dir(data, 4);
        for remote in [
            "/../../etc/passwd",
            "/a/./b/../c.txt",
            "/",
            "",
            "/x/a:b*?.txt",
        ] {
            let p = cache_path(data, 4, remote);
            assert!(p.starts_with(&base), "{remote} -> {}", p.display());
            assert!(
                p.components()
                    .all(|c| !matches!(c, std::path::Component::ParentDir)),
                "{}",
                p.display()
            );
        }
        assert_eq!(
            cache_path(data, 4, "/var/log/app.log"),
            base.join("var/log/app.log")
        );
        assert_eq!(
            cache_path(data, 4, "/x/a:b*?.txt"),
            base.join("x").join("a_b__.txt")
        );
    }

    #[test]
    fn conflict_detects_size_or_time_change() {
        let seen = entry(10, "Dec 18 10:00");
        assert!(!changed_since(&seen, Some(&entry(10, "Dec 18 10:00"))));
        assert!(changed_since(&seen, Some(&entry(11, "Dec 18 10:00"))));
        assert!(changed_since(&seen, Some(&entry(10, "Dec 18 10:01"))));
        assert!(changed_since(&seen, None));
    }

    #[test]
    fn sorts_folders_first_then_name() {
        let mut v = vec![entry(1, "x"), entry(1, "x"), entry(1, "x")];
        v[0].name = "b.txt".into();
        v[1].name = "Zeta".into();
        v[1].kind = EntryKind::Dir;
        v[2].name = "A.txt".into();
        sort_entries(&mut v);
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Zeta", "A.txt", "b.txt"]);
    }

    #[test]
    fn new_names_are_single_components() {
        assert_eq!(valid_new_name(" ok.txt ").unwrap(), "ok.txt");
        for bad in ["", "..", "a/b", "x\ny"] {
            assert!(valid_new_name(bad).is_err(), "{bad:?}");
        }
    }

    /// Uji langsung ke server SSH sungguhan, hanya bila
    /// `TABULAR_TEST_SSH_URL=ssh://user@host:port/path` diset (autentikasi
    /// kunci lewat agent/kunci bawaan). Tanpa variabel itu tidak ada koneksi
    /// jaringan sama sekali.
    #[test]
    fn live_list_home() {
        let Ok(url) = std::env::var("TABULAR_TEST_SSH_URL") else {
            return;
        };
        let Some(rest) = url.strip_prefix("ssh://") else {
            panic!("TABULAR_TEST_SSH_URL must start with ssh://");
        };
        let (auth, path) = match rest.split_once('/') {
            Some((a, p)) => (a, format!("/{p}")),
            None => (rest, String::new()),
        };
        let (user, hostport) = auth.split_once('@').expect("user@host");
        let (host, port) = hostport.split_once(':').unwrap_or((hostport, "22"));
        let mut conn = ConnectionConfig::default();
        conn.ssh_enabled = true;
        conn.ssh_host = host.into();
        conn.ssh_port = port.into();
        conn.ssh_username = user.into();
        let cancel = AtomicBool::new(false);
        let dir = if path.is_empty() {
            home(&conn, &cancel).expect("pwd")
        } else {
            path
        };
        list(&conn, &dir, &cancel).expect("ls");
    }
}
