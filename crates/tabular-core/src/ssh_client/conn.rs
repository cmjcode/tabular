//! Sambungan SSH: TCP, cek host key, autentikasi, dan perintah sekali jalan.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::ChannelMsg;
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::{Ask, SshAuth, SshError, SshQuestion, SshTarget};
use crate::ssh_host_keys::{self, Verdict};

const TCP_TIMEOUT: Duration = Duration::from_secs(15);
/// Termasuk waktu pengguna menjawab dialog host key.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(180);
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
const KEEPALIVE: Duration = Duration::from_secs(30);
const MAX_PASSPHRASE_TRIES: usize = 3;
/// Batas stdout dan stderr satu perintah; sisanya dibuang dan ditandai.
const MAX_EXEC_OUTPUT: usize = 1024 * 1024;

pub(super) struct Verifier {
    host: String,
    port: u16,
    /// File kunci host yang dipercaya.
    known: PathBuf,
    ask: Ask,
    /// Alasan penolakan: russh sendiri hanya melapor "unknown key".
    refused: Arc<Mutex<Option<SshError>>>,
}

impl Verifier {
    /// `key` = kunci publik format OpenSSH.
    async fn verify(&self, key: &str) -> Result<(), SshError> {
        let id = ssh_host_keys::host_id(&self.host, self.port);
        let fingerprint = ssh_host_keys::fingerprint(key);
        match ssh_host_keys::check_in(&self.known, &id, key).map_err(SshError::Io)? {
            Verdict::Trusted => Ok(()),
            Verdict::Changed { previous } => Err(SshError::HostKeyChanged {
                host: self.host.clone(),
                old: ssh_host_keys::fingerprint(&previous),
                new: fingerprint,
            }),
            Verdict::Unknown => {
                let (reply, answer) = oneshot::channel();
                (self.ask)(SshQuestion::HostKey {
                    host: id.clone(),
                    algorithm: ssh_host_keys::algorithm(key).to_string(),
                    fingerprint,
                    reply,
                });
                if answer.await != Ok(true) {
                    return Err(SshError::HostKeyRejected(self.host.clone()));
                }
                ssh_host_keys::trust_in(&self.known, &id, key).map_err(SshError::Io)
            }
        }
    }
}

impl client::Handler for Verifier {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let text = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.to_openssh(),
            PublicKeyOrCertificate::Certificate(c) => {
                PublicKey::from(c.public_key().clone()).to_openssh()
            }
        };
        let verdict = match text {
            Ok(text) => self.verify(&text).await,
            Err(e) => Err(SshError::Io(e.to_string())),
        };
        match verdict {
            Ok(()) => Ok(true),
            Err(e) => {
                if let Ok(mut slot) = self.refused.lock() {
                    *slot = Some(e);
                }
                Ok(false)
            }
        }
    }
}

/// Sambungan yang sudah terautentikasi. Menjatuhkannya memutus sambungan.
pub struct SshConn {
    pub(super) handle: Handle<Verifier>,
    label: String,
}

/// Sambung dan autentikasi. `known_dir` = folder file known hosts.
pub async fn connect(target: SshTarget, known_dir: PathBuf, ask: Ask) -> Result<SshConn, SshError> {
    let host = target.host.clone();
    let failed = |reason: String| SshError::Connect {
        host: host.clone(),
        reason,
    };
    let tcp = tokio::time::timeout(
        TCP_TIMEOUT,
        tokio::net::TcpStream::connect((target.host.as_str(), target.port)),
    )
    .await
    .map_err(|_| SshError::Timeout(host.clone()))?
    .map_err(|e| failed(e.to_string()))?;
    let _ = tcp.set_nodelay(true);
    let mut config = client::Config::default();
    config.keepalive_interval = Some(KEEPALIVE);
    config.keepalive_max = 3;
    let known = known_dir.join(ssh_host_keys::FILE_NAME);
    let id = ssh_host_keys::host_id(&target.host, target.port);
    let trusted = ssh_host_keys::known_key_in(&known, &id).map_err(SshError::Io)?;
    config.preferred = ssh_host_keys::preferred(trusted.as_deref());
    let refused = Arc::new(Mutex::new(None));
    let verifier = Verifier {
        host: target.host.clone(),
        port: target.port,
        known,
        ask: ask.clone(),
        refused: refused.clone(),
    };
    let handshake = client::connect_stream(Arc::new(config), tcp, verifier);
    let mut handle = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake)
        .await
        .map_err(|_| SshError::Timeout(host.clone()))?
        .map_err(|e| {
            let reason = refused.lock().ok().and_then(|mut r| r.take());
            reason.unwrap_or_else(|| failed(e.to_string()))
        })?;
    let label = target.label();
    let user = target.username.clone();
    let attempt = async {
        match target.auth {
            SshAuth::Password(p) => handle
                .authenticate_password(user, p.as_str())
                .await
                .map_err(|e| failed(e.to_string())),
            SshAuth::Key { pem, passphrase } => {
                let key = unlock_key(pem, passphrase, &label, &ask).await?;
                let hash = match handle.best_supported_rsa_hash().await {
                    Ok(Some(h)) => h,
                    _ => Some(HashAlg::Sha256),
                };
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                let res = handle.authenticate_publickey(user, key).await;
                res.map_err(|e| failed(e.to_string()))
            }
        }
    };
    // Batas waktu longgar: passphrase diketik pengguna di tengahnya.
    let auth = tokio::time::timeout(HANDSHAKE_TIMEOUT + AUTH_TIMEOUT, attempt)
        .await
        .map_err(|_| SshError::Timeout(host.clone()))??;
    if !auth.success() {
        return Err(SshError::Auth(host));
    }
    log::info!("[SSH] connected to {label}");
    Ok(SshConn { handle, label })
}

/// Buka kunci privat dengan passphrase dari profil; bila tidak ada atau salah,
/// ditanyakan dan tidak disimpan.
async fn unlock_key(
    pem: Zeroizing<String>,
    saved: Option<Zeroizing<String>>,
    label: &str,
    ask: &Ask,
) -> Result<PrivateKey, SshError> {
    let pem = Arc::new(pem);
    let mut passphrase = saved;
    let mut asked = false;
    for attempt in 0..=MAX_PASSPHRASE_TRIES {
        let had = passphrase.is_some();
        let pem = pem.clone();
        // bcrypt-pbkdf lambat dengan sengaja: jangan tahan thread runtime.
        let decoded = tokio::task::spawn_blocking(move || {
            russh::keys::decode_secret_key(&pem, passphrase.as_ref().map(|p| p.as_str()))
        })
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
        match decoded {
            Ok(k) => return Ok(k),
            Err(russh::keys::Error::KeyIsEncrypted) => {}
            Err(_) if had => {}
            Err(_) => return Err(SshError::Key("unknown or damaged key format".into())),
        }
        if attempt == MAX_PASSPHRASE_TRIES {
            break;
        }
        let (reply, answer) = oneshot::channel();
        ask(SshQuestion::Passphrase {
            host: label.to_string(),
            retry: asked,
            reply,
        });
        passphrase = Some(answer.await.map_err(|_| SshError::Cancelled)?);
        asked = true;
    }
    Err(SshError::Key("wrong passphrase".into()))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecOutput {
    /// Kode keluar; `None` bila dihentikan sinyal atau server tidak melapor.
    pub code: Option<u32>,
    pub stdout: String,
    pub stderr: String,
    /// Output melebihi batas dan dipotong.
    pub truncated: bool,
}

impl ExecOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

fn push_capped(buf: &mut Vec<u8>, data: &[u8], truncated: &mut bool) {
    let room = MAX_EXEC_OUTPUT.saturating_sub(buf.len());
    *truncated |= data.len() > room;
    buf.extend_from_slice(&data[..data.len().min(room)]);
}

pub(super) fn channel_error(e: russh::Error) -> SshError {
    match e {
        russh::Error::Disconnect | russh::Error::SendError | russh::Error::HUP => SshError::Lost,
        e => SshError::Channel(e.to_string()),
    }
}

impl SshConn {
    /// `user@host`.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Jalankan satu perintah non-interaktif; `stdin` dikirim lalu ditutup.
    pub async fn exec(
        &self,
        command: &str,
        stdin: Option<&[u8]>,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<ExecOutput, SshError> {
        let run = self.exec_inner(command, stdin);
        let cancelled = async {
            while !cancel.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            r = run => r,
            () = cancelled => Err(SshError::Cancelled),
            () = tokio::time::sleep(timeout) => Err(SshError::Timeout(self.label.clone())),
        }
    }

    async fn exec_inner(
        &self,
        command: &str,
        stdin: Option<&[u8]>,
    ) -> Result<ExecOutput, SshError> {
        let channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(channel_error)?;
        channel.exec(true, command).await.map_err(channel_error)?;
        let (mut read, write) = channel.split();
        let send = async {
            if let Some(data) = stdin {
                write.data(data).await?;
            }
            write.eof().await
        };
        let receive = async {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let mut res = ExecOutput::default();
            let mut closed = false;
            while let Some(msg) = read.wait().await {
                match msg {
                    ChannelMsg::Data { data } => push_capped(&mut out, &data, &mut res.truncated),
                    ChannelMsg::ExtendedData { data, .. } => {
                        push_capped(&mut err, &data, &mut res.truncated)
                    }
                    ChannelMsg::ExitStatus { exit_status } => res.code = Some(exit_status),
                    ChannelMsg::ExitSignal { .. } => closed = true,
                    ChannelMsg::Failure => {
                        return Err(SshError::Channel("the command was not accepted".into()));
                    }
                    ChannelMsg::Close => {
                        closed = true;
                        break;
                    }
                    _ => {}
                }
            }
            if res.code.is_none() && !closed {
                return Err(SshError::Lost);
            }
            res.stdout = String::from_utf8_lossy(&out).into_owned();
            res.stderr = String::from_utf8_lossy(&err).into_owned();
            Ok(res)
        };
        // Perintah boleh selesai tanpa membaca stdin: kegagalan kirim saja
        // bukan kegagalan perintah.
        let (_, res) = tokio::join!(send, receive);
        res
    }
}
