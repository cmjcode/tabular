//! Kunci host SSH yang dipercaya oleh klien di dalam proses: tunnel di iPhone/iPad
//! (ADR 0075), serta terminal SSH dan repair di semua platform (ADR 0076). Tunnel
//! desktop memakai `known_hosts` milik OpenSSH.
//!
//! Disimpan per `host:port` di `<data dir>/ssh_known_hosts.json`, supaya beberapa
//! koneksi lewat bastion yang sama cukup disetujui sekali. Isinya kunci publik, bukan
//! rahasia.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use sha2::{Digest, Sha256};

pub(crate) const FILE_NAME: &str = "ssh_known_hosts.json";

/// Kunci host yang menunggu keputusan pengguna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyPrompt {
    /// Koneksi yang dicoba ulang setelah kunci disetujui.
    pub connection_id: Option<i64>,
    /// `host:port` server SSH.
    pub host: String,
    /// Kunci publik format OpenSSH (`jenis base64`).
    pub key: String,
    /// Kunci lama bila server ini dulu memakai kunci lain.
    pub previous: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Trusted,
    Unknown,
    Changed { previous: String },
}

static PROMPTS: Mutex<Vec<HostKeyPrompt>> = Mutex::new(Vec::new());
/// Satu penulis sekaligus: baca-ubah-tulis tidak boleh saling menimpa.
static WRITE: Mutex<()> = Mutex::new(());

#[cfg(not(test))]
fn store_path() -> PathBuf {
    crate::config::get_data_dir().join(FILE_NAME)
}

/// Tes tidak boleh menyentuh data dir pengguna.
#[cfg(test)]
fn store_path() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("tabular-ssh-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    })
    .join(FILE_NAME)
}

/// Nama entri untuk `host` dan `port`; IPv6 memakai kurung siku.
pub fn host_id(host: &str, port: u16) -> String {
    let host = host.trim().to_ascii_lowercase();
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Hanya jenis dan isi kunci; komentar dibuang supaya perbandingan tepat.
fn normalize(key: &str) -> String {
    key.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

/// Jenis kunci (`ssh-ed25519`, …).
pub fn algorithm(key: &str) -> &str {
    key.split_whitespace().next().unwrap_or_default()
}

/// Sidik jari seperti `ssh-keygen -lf`: `SHA256:<base64 tanpa padding>`.
pub fn fingerprint(key: &str) -> String {
    let blob = key
        .split_whitespace()
        .nth(1)
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok());
    match blob {
        Some(blob) => format!(
            "SHA256:{}",
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(blob))
        ),
        None => "unreadable key".to_string(),
    }
}

/// Berkas yang rusak adalah error, bukan "belum ada kunci": menganggapnya kosong akan
/// menyembunyikan kunci yang berubah.
fn load(path: &Path) -> Result<BTreeMap<String, String>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("The list of trusted SSH servers ({FILE_NAME}) is damaged: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!(
            "Could not read the list of trusted SSH servers: {e}"
        )),
    }
}

pub(crate) fn check_in(path: &Path, host: &str, key: &str) -> Result<Verdict, String> {
    let key = normalize(key);
    Ok(match load(path)?.get(host) {
        Some(known) if *known == key => Verdict::Trusted,
        Some(known) => Verdict::Changed {
            previous: known.clone(),
        },
        None => Verdict::Unknown,
    })
}

pub(crate) fn trust_in(path: &Path, host: &str, key: &str) -> Result<(), String> {
    let _guard = WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = load(path)?;
    all.insert(host.to_string(), normalize(key));
    save(path, &all)
}

fn save(path: &Path, all: &BTreeMap<String, String>) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
    crate::directory::write_file_atomically(path, &json)
        .map_err(|e| format!("Could not save the trusted SSH server: {e}"))
}

fn forget_in(path: &Path, host: &str) -> Result<bool, String> {
    let _guard = WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = load(path)?;
    if all.remove(host).is_none() {
        return Ok(false);
    }
    save(path, &all).map(|()| true)
}

/// Lupakan kunci `host` (servernya memang diganti). `true` bila ada yang dihapus.
pub fn forget(host: &str) -> Result<bool, String> {
    forget_in(&store_path(), host)
}

/// Kunci yang dipercaya untuk `host` (hasil [`host_id`]).
pub fn known_key(host: &str) -> Result<Option<String>, String> {
    known_key_in(&store_path(), host)
}

pub(crate) fn known_key_in(path: &Path, host: &str) -> Result<Option<String>, String> {
    Ok(load(path)?.remove(host))
}

pub fn check(host: &str, key: &str) -> Result<Verdict, String> {
    check_in(&store_path(), host, key)
}

/// Percayai `key` untuk `host`, menggantikan kunci lama bila ada.
pub fn trust(host: &str, key: &str) -> Result<(), String> {
    trust_in(&store_path(), host, key)
}

/// Minta UI menanyakan kunci ini. Permintaan terbaru untuk host yang sama menang.
pub fn request(prompt: HostKeyPrompt) {
    let mut list = PROMPTS.lock().unwrap_or_else(PoisonError::into_inner);
    list.retain(|p| p.host != prompt.host);
    list.push(prompt);
}

/// Ambil permintaan tertua. Tidak memblokir: dipanggil UI tiap frame.
pub fn take_prompt() -> Option<HostKeyPrompt> {
    let mut list = PROMPTS.try_lock().ok()?;
    (!list.is_empty()).then(|| list.remove(0))
}

/// Jenis kunci yang sudah dikenal ditawarkan lebih dulu: server dengan beberapa kunci host
/// harus mengirim kunci yang sama seperti saat disetujui. `ssh-rsa` (SHA-1) dibuang.
pub(crate) fn preferred(known: Option<&str>) -> russh::Preferred {
    let defaults = russh::Preferred::DEFAULT;
    let mut keys: Vec<russh::keys::Algorithm> = defaults
        .key
        .iter()
        .filter(|a| !matches!(a, russh::keys::Algorithm::Rsa { hash: None }))
        .cloned()
        .collect();
    if let Some(known) = known {
        let kind = algorithm(known);
        let same = |a: &russh::keys::Algorithm| match a {
            russh::keys::Algorithm::Rsa { .. } => kind == "ssh-rsa",
            other => other.as_str() == kind,
        };
        keys.sort_by_key(|a| !same(a));
    }
    russh::Preferred {
        key: std::borrow::Cow::Owned(keys),
        ..defaults
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";
    const B: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgIC";

    #[test]
    fn unknown_trusted_then_changed() {
        let dir = std::env::temp_dir().join(format!("tabular-hostkeys-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        let host = host_id("Bastion.Example", 22);
        assert_eq!(host, "bastion.example:22");
        assert_eq!(check_in(&path, &host, A), Ok(Verdict::Unknown));
        trust_in(&path, &host, &format!("{A} a comment")).unwrap();
        assert_eq!(check_in(&path, &host, A), Ok(Verdict::Trusted));
        assert_eq!(
            check_in(&path, &host, B),
            Ok(Verdict::Changed { previous: A.into() })
        );
        // Port lain adalah server lain.
        assert_eq!(
            check_in(&path, &host_id("bastion.example", 2222), B),
            Ok(Verdict::Unknown)
        );
        assert_eq!(forget_in(&path, &host), Ok(true));
        assert_eq!(forget_in(&path, &host), Ok(false));
        assert_eq!(check_in(&path, &host, B), Ok(Verdict::Unknown));
        std::fs::write(&path, b"{").unwrap();
        assert!(check_in(&path, &host, A).is_err());
        assert!(trust_in(&path, &host, A).is_err(), "never overwritten");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_ids_and_fingerprints() {
        assert_eq!(host_id("::1", 22), "[::1]:22");
        assert!(fingerprint(A).starts_with("SHA256:"));
        assert!(!fingerprint(A).ends_with('='));
        assert_ne!(fingerprint(A), fingerprint(B));
        assert_eq!(algorithm(A), "ssh-ed25519");
        assert_eq!(fingerprint("nonsense"), "unreadable key");
    }
}
