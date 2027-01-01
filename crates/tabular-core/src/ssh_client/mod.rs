//! Klien SSH dalam proses (`russh`), tanpa program `ssh`: dipakai terminal SSH
//! dan Merge & Fix/Repair di iPad. Tunnel dan file browser di desktop tetap
//! memakai `ssh`/`sftp` sistem.
//!
//! Headless: pertanyaan ke pengguna (host baru, passphrase) dikirim lewat
//! [`Ask`]; menjatuhkan `reply` berarti menolak.

mod conn;
pub mod known_hosts;
#[cfg(all(test, unix))]
#[path = "tests.rs"]
mod server_tests;
mod shell;
#[cfg(all(any(test, feature = "test-support"), unix))]
pub mod test_server;

use std::sync::Arc;

use tokio::sync::oneshot;
use zeroize::Zeroizing;

pub use conn::{ExecOutput, SshConn, connect};
pub use shell::spawn_terminal;

use crate::connection_profiles::{self, SshProfile};
use crate::models::enums::SshAuthMethod;

/// Pesannya tampil ke pengguna: tidak pernah memuat password, passphrase atau
/// isi kunci.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshError {
    #[error("Could not connect to {host}: {reason}")]
    Connect { host: String, reason: String },
    #[error("The host key of {0} was not accepted")]
    HostKeyRejected(String),
    #[error(
        "The host key of {host} has changed (saved {old}, received {new}). Someone may be intercepting the connection. If the key was really replaced, use Forget Host Key in Database > SSH & Credential Profiles."
    )]
    HostKeyChanged {
        host: String,
        old: String,
        new: String,
    },
    #[error("{0} refused the username, password or key")]
    Auth(String),
    #[error("Cannot use the private key: {0}")]
    Key(String),
    #[error("{0} did not answer in time")]
    Timeout(String),
    #[error("Cancelled")]
    Cancelled,
    #[error("Connection lost")]
    Lost,
    #[error("The SSH server refused the session: {0}")]
    Channel(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Unsupported(&'static str),
}

pub enum SshAuth {
    Password(Zeroizing<String>),
    /// Isi kunci privat (OpenSSH/PEM), bukan path-nya.
    Key(Zeroizing<String>),
}

/// Tujuan sambungan. Sengaja tanpa `Debug`: memuat rahasia.
pub struct SshTarget {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
}

impl SshTarget {
    /// `user@host` untuk judul dan pesan.
    pub fn label(&self) -> String {
        format!("{}@{}", self.username, self.host)
    }
}

/// Pertanyaan yang menunggu jawaban pengguna.
pub enum SshQuestion {
    HostKey {
        host: String,
        algorithm: String,
        fingerprint: String,
        reply: oneshot::Sender<bool>,
    },
    Passphrase {
        host: String,
        /// Jawaban sebelumnya salah.
        retry: bool,
        reply: oneshot::Sender<Zeroizing<String>>,
    },
}

/// Penerima pertanyaan; dipanggil dari thread jaringan dan tidak boleh memblok.
pub type Ask = Arc<dyn Fn(SshQuestion) + Send + Sync>;

/// Sambung ke profil `id`, dibaca ulang dari database supaya selalu nilai
/// terbaru.
pub async fn connect_profile(
    pool: &sqlx::SqlitePool,
    id: i64,
    known_dir: std::path::PathBuf,
    ask: Ask,
) -> Result<SshConn, SshError> {
    let profile = connection_profiles::list_ssh_profiles(pool)
        .await
        .map_err(SshError::Io)?
        .into_iter()
        .find(|p| p.id == Some(id))
        .ok_or_else(|| SshError::Io("The SSH profile no longer exists".into()))?;
    let target = tokio::task::spawn_blocking(move || target_from_profile(&profile))
        .await
        .map_err(|e| SshError::Io(e.to_string()))??;
    connect(target, known_dir, ask).await
}

/// Susun tujuan dari profil. Membaca secret store dan mungkin file kunci:
/// panggil dari thread latar.
pub fn target_from_profile(p: &SshProfile) -> Result<SshTarget, SshError> {
    if !p.jump_host.trim().is_empty() {
        return Err(SshError::Unsupported(
            "SSH sessions in Tabular do not support a jump host yet",
        ));
    }
    let port = match p.port.trim() {
        "" => 22,
        s => s
            .parse()
            .map_err(|_| SshError::Io(format!("Invalid SSH port \"{s}\"")))?,
    };
    let auth = match p.auth_method {
        SshAuthMethod::Password => SshAuth::Password(Zeroizing::new(p.password.clone())),
        SshAuthMethod::Key => SshAuth::Key(private_key_of(p)?),
    };
    Ok(SshTarget {
        host: p.host.trim().to_string(),
        port,
        username: p.username.trim().to_string(),
        auth,
    })
}

/// Kunci yang diimpor ke secret store, atau isi file `private_key_path`.
fn private_key_of(p: &SshProfile) -> Result<Zeroizing<String>, SshError> {
    let saved = p
        .id
        .and_then(|id| crate::secrets::get_secret(&connection_profiles::ssh_key_secret_name(id)))
        .filter(|k| !k.trim().is_empty());
    if let Some(k) = saved {
        return Ok(Zeroizing::new(k));
    }
    let path = p.private_key_path.trim();
    if path.is_empty() {
        return Err(SshError::Key(
            "no key is set for this SSH profile. Import one, or set its path".into(),
        ));
    }
    let full = match (path.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => path.into(),
    };
    std::fs::read_to_string(&full)
        .map(Zeroizing::new)
        .map_err(|e| SshError::Key(format!("{}: {e}", full.display())))
}

/// Simpan kunci privat yang diimpor untuk profil `id` ke secret store.
pub fn save_imported_key(id: i64, pem: &str) -> Result<(), SshError> {
    check_private_key(pem)?;
    if crate::secrets::set_secret(&connection_profiles::ssh_key_secret_name(id), pem) {
        Ok(())
    } else {
        Err(SshError::Io(
            "The private key could not be saved to the secret store".into(),
        ))
    }
}

/// Terima hanya teks yang benar-benar kunci privat (boleh terenkripsi).
pub fn check_private_key(pem: &str) -> Result<(), SshError> {
    match russh::keys::decode_secret_key(pem, None) {
        Ok(_) | Err(russh::keys::Error::KeyIsEncrypted) => Ok(()),
        Err(_) => Err(SshError::Key(
            "the file is not a private key in OpenSSH or PEM format".into(),
        )),
    }
}

/// Kutip satu argumen untuk shell POSIX.
pub fn sh_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./:=@%+-".contains(&b));
    if plain {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_quote_cases() {
        assert_eq!(sh_quote("/srv/app-1"), "/srv/app-1");
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("my repo"), "'my repo'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(sh_quote("a\n$(id)`x`"), "'a\n$(id)`x`'");
        assert_eq!(sh_quote("~/app"), "'~/app'", "tilde tidak diperluas");
    }

    fn profile() -> SshProfile {
        SshProfile {
            host: " dev.box ".into(),
            username: "ann".into(),
            auth_method: SshAuthMethod::Password,
            password: "hunter2".into(),
            ..Default::default()
        }
    }

    #[test]
    fn target_uses_default_port_and_trims() {
        let t = target_from_profile(&profile()).expect("target");
        assert_eq!((t.host.as_str(), t.port), ("dev.box", 22));
        assert_eq!(t.label(), "ann@dev.box");
    }

    #[test]
    fn target_refuses_what_it_cannot_do() {
        let err = |p: SshProfile| target_from_profile(&p).err().expect("error").to_string();
        let mut p = profile();
        p.jump_host = "bastion".into();
        assert!(err(p).contains("jump host"));
        let mut p = profile();
        p.port = "ssh".into();
        assert!(err(p).contains("port"));
        let mut p = profile();
        p.auth_method = SshAuthMethod::Key;
        assert!(err(p).contains("no key"));
    }

    #[test]
    fn error_messages_carry_no_secret() {
        let e = check_private_key("-----BEGIN hunter2").expect_err("not a key");
        assert!(!e.to_string().contains("hunter2"), "{e}");
    }
}
