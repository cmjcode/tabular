//! Tunnel SSH di dalam proses (`russh`) untuk platform tanpa proses anak: iPhone, iPad
//! dan Android. Desktop tetap memakai OpenSSH. Lihat ADR 0075.
//!
//! Dipanggil hanya lewat `ssh_tunnel`. Modul ini juga dikompilasi untuk tes, supaya
//! perilakunya teruji di desktop.

use std::borrow::Cow;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use russh::Disconnect;
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::ssh_key::{Algorithm, HashAlg};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf, ReadHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};

use crate::models::enums::SshAuthMethod;
use crate::models::structs::ConnectionConfig;
use crate::ssh_host_keys::{self, HostKeyPrompt, Verdict};

/// Sambung, periksa kunci host, dan masuk. Di bawah `pool::CONNECT_TIMEOUT` supaya pesan
/// dari sini yang sampai ke pengguna.
const SETUP_TIMEOUT: Duration = Duration::from_secs(13);
/// Jawaban server saat tunnel diperiksa setelah aplikasi aktif lagi.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

type Session = Handle<Client>;
type Shared<T> = Arc<Mutex<T>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Satu lompatan SSH.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hop {
    user: String,
    host: String,
    port: u16,
}

impl Hop {
    fn id(&self) -> String {
        ssh_host_keys::host_id(&self.host, self.port)
    }
}

/// Urai `[user@]host[:port]`; IPv6 dengan port memakai kurung siku.
fn parse_hop(text: &str, default_user: &str) -> Result<Hop, String> {
    let bad = || format!("The SSH jump host \"{text}\" is not valid. Use host or user@host:port.");
    let text = text.trim();
    let text = text.strip_prefix("ssh://").unwrap_or(text);
    let (user, rest) = match text.rsplit_once('@') {
        Some((u, r)) => (u.trim(), r),
        None => (default_user, text),
    };
    let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
        let (host, tail) = v6.split_once(']').ok_or_else(bad)?;
        (host, tail.strip_prefix(':'))
    } else if rest.matches(':').count() == 1 {
        let (host, port) = rest.split_once(':').ok_or_else(bad)?;
        (host, Some(port))
    } else {
        (rest, None)
    };
    let port = match port {
        Some(p) => p.parse().map_err(|_| bad())?,
        None => 22,
    };
    if host.trim().is_empty() || user.is_empty() {
        return Err(bad());
    }
    Ok(Hop {
        user: user.to_string(),
        host: host.trim().to_string(),
        port,
    })
}

/// Semua lompatan berurutan: jump host (dipisah koma) lalu server SSH tujuan.
fn hops(connection: &ConnectionConfig) -> Result<Vec<Hop>, String> {
    let user = connection.ssh_username.trim();
    let mut all = connection
        .ssh_jump_host
        .split(',')
        .filter(|h| !h.trim().is_empty())
        .map(|h| parse_hop(h, user))
        .collect::<Result<Vec<_>, _>>()?;
    let port = match connection.ssh_port.trim() {
        "" => 22,
        p => p
            .parse()
            .map_err(|_| "SSH port must be a valid number".to_string())?,
    };
    all.push(Hop {
        user: user.to_string(),
        host: connection.ssh_host.trim().to_string(),
        port,
    });
    Ok(all)
}

enum Credential {
    Password(String),
    Key(Arc<PrivateKey>),
}

/// Kunci privat dari isi kunci (keychain) atau dari path berkas.
fn credential(connection: &ConnectionConfig) -> Result<Credential, String> {
    let secret = connection.ssh_password.trim();
    if matches!(connection.ssh_auth_method, SshAuthMethod::Password) {
        return Ok(Credential::Password(secret.to_string()));
    }
    let key = connection.ssh_private_key.trim();
    if key.is_empty() {
        return Err("Add a private key to this connection to use the SSH tunnel".to_string());
    }
    let text = if crate::ssh_tunnel::is_key_text(key) {
        key.to_string()
    } else {
        std::fs::read_to_string(key).map_err(|e| {
            format!("Could not read the SSH private key: {e}. Import the key again.")
        })?
    };
    decode_key(&text, secret).map(|k| Credential::Key(Arc::new(k)))
}

fn decode_key(text: &str, passphrase: &str) -> Result<PrivateKey, String> {
    let passphrase = (!passphrase.is_empty()).then_some(passphrase);
    match russh::keys::decode_secret_key(text, passphrase) {
        Ok(key) if key.is_encrypted() => Err(KEY_ENCRYPTED.to_string()),
        Ok(key) => Ok(key),
        Err(russh::keys::Error::KeyIsEncrypted) => Err(KEY_ENCRYPTED.to_string()),
        Err(e) if e.to_string().contains("unsupported") => Err(format!(
            "The SSH private key uses a format Tabular cannot open. Convert it on a computer with \"ssh-keygen -p -f KEYFILE\", then import it again ({e})"
        )),
        Err(e) if passphrase.is_some() => Err(format!(
            "The SSH private key could not be opened; check its passphrase ({e})"
        )),
        Err(e) => Err(format!("The SSH private key could not be read: {e}")),
    }
}

const KEY_ENCRYPTED: &str = "The SSH private key has a passphrase. Enter it in the connection.";

/// Penangan sesi: hanya memeriksa kunci host.
struct Client {
    connection_id: Option<i64>,
    host: String,
    accept_new: bool,
    /// Alasan penolakan, karena russh hanya melaporkan "unknown key".
    rejected: Shared<Option<String>>,
}

impl Client {
    fn verify(&self, presented: &PublicKeyOrCertificate) -> Result<(), String> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            return Err("SSH host certificates are not supported".to_string());
        };
        let key = key.to_openssh().map_err(|e| e.to_string())?;
        let previous = match ssh_host_keys::check(&self.host, &key)? {
            Verdict::Trusted => return Ok(()),
            Verdict::Unknown if self.accept_new => return ssh_host_keys::trust(&self.host, &key),
            Verdict::Unknown => None,
            // Kunci yang berubah selalu menghentikan koneksi, apa pun opsinya.
            Verdict::Changed { previous } => Some(previous),
        };
        let message = if previous.is_some() {
            format!(
                "The SSH key of {} has changed. Connecting was stopped to protect you.",
                self.host
            )
        } else {
            format!(
                "The SSH server {} is new. Check its fingerprint and trust it to connect.",
                self.host
            )
        };
        ssh_host_keys::request(HostKeyPrompt {
            connection_id: self.connection_id,
            host: self.host.clone(),
            key,
            previous,
        });
        Err(message)
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        match self.verify(server_public_key) {
            Ok(()) => Ok(true),
            Err(reason) => {
                *lock(&self.rejected) = Some(reason);
                Ok(false)
            }
        }
    }
}

/// Jenis kunci yang sudah dikenal ditawarkan lebih dulu: server dengan beberapa kunci host
/// harus mengirim kunci yang sama seperti saat disetujui. `ssh-rsa` (SHA-1) dibuang.
fn preferred(known: Option<&str>) -> russh::Preferred {
    let defaults = russh::Preferred::DEFAULT;
    let mut keys: Vec<Algorithm> = defaults
        .key
        .iter()
        .filter(|a| !matches!(a, Algorithm::Rsa { hash: None }))
        .cloned()
        .collect();
    if let Some(known) = known {
        let kind = ssh_host_keys::algorithm(known);
        let same = |a: &Algorithm| match a {
            Algorithm::Rsa { .. } => kind == "ssh-rsa",
            other => other.as_str() == kind,
        };
        keys.sort_by_key(|a| !same(a));
    }
    russh::Preferred {
        key: Cow::Owned(keys),
        ..defaults
    }
}

async fn authenticate(
    session: &mut Session,
    hop: &Hop,
    credential: &Credential,
) -> Result<(), String> {
    let fail = |e: russh::Error| format!("SSH sign-in to {} failed: {e}", hop.id());
    let ok = match credential {
        Credential::Key(key) => {
            let hash = match key.algorithm() {
                Algorithm::Rsa { .. } => match session.best_supported_rsa_hash().await {
                    Ok(Some(None)) => {
                        return Err(format!(
                            "{} only accepts RSA keys with SHA-1, which is not secure. Use an Ed25519 key.",
                            hop.id()
                        ));
                    }
                    Ok(Some(hash)) => hash,
                    // Server tidak mengumumkan: semua OpenSSH sejak 7.2 menerima SHA-2.
                    Ok(None) => Some(HashAlg::Sha256),
                    Err(e) => return Err(fail(e)),
                },
                _ => None,
            };
            session
                .authenticate_publickey(
                    hop.user.as_str(),
                    PrivateKeyWithHashAlg::new(key.clone(), hash),
                )
                .await
                .map_err(fail)?
                .success()
        }
        Credential::Password(password) => {
            let first = session
                .authenticate_password(hop.user.as_str(), password.as_str())
                .await
                .map_err(fail)?;
            match first {
                AuthResult::Success => true,
                // Server dengan PAM sering hanya menerima keyboard-interactive.
                AuthResult::Failure {
                    remaining_methods, ..
                } if remaining_methods.contains(&russh::MethodKind::KeyboardInteractive) => {
                    keyboard_interactive(session, hop, password)
                        .await
                        .map_err(fail)?
                }
                AuthResult::Failure { .. } => false,
            }
        }
    };
    if ok {
        return Ok(());
    }
    Err(format!(
        "{} did not accept the SSH {} for user \"{}\"",
        hop.id(),
        match credential {
            Credential::Key(_) => "key",
            Credential::Password(_) => "password",
        },
        hop.user
    ))
}

/// Jawab satu pertanyaan password. Pertanyaan lain (mis. kode sekali pakai) tidak bisa
/// dijawab dari data koneksi, jadi dianggap gagal.
async fn keyboard_interactive(
    session: &mut Session,
    hop: &Hop,
    password: &str,
) -> Result<bool, russh::Error> {
    let mut answered = false;
    let mut reply = session
        .authenticate_keyboard_interactive_start(hop.user.as_str(), None)
        .await?;
    // Batas putaran: server tidak boleh bertanya tanpa akhir.
    for _ in 0..4 {
        let answers = match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                match prompts.as_slice() {
                    [] => Vec::new(),
                    [one] if !one.echo && !answered => {
                        answered = true;
                        vec![password.to_string()]
                    }
                    _ => return Ok(false),
                }
            }
        };
        reply = session
            .authenticate_keyboard_interactive_respond(answers)
            .await?;
    }
    Ok(matches!(reply, KeyboardInteractiveAuthResponse::Success))
}

/// Aliran ke server SSH yang penulisannya tidak pernah menahan pembacaan.
///
/// Loop sesi `russh` menunggu `write_all` selesai sebelum membaca lagi. Bila server juga
/// begitu (server berbasis `russh`) dan dua arah sama-sama penuh, keduanya saling menunggu
/// selamanya. Di sini task terpisah yang menulis, jadi klien selalu sempat membaca.
/// Antreannya dibatasi jendela channel SSH: server menentukan berapa banyak yang boleh
/// dikirim sebelum ia membaca.
struct Duplex<S> {
    read: ReadHalf<S>,
    /// `None` setelah ditutup; task penulis lalu mengosongkan antrean dan menutup soket.
    queue: Option<mpsc::UnboundedSender<Vec<u8>>>,
}

impl<S: AsyncRead + AsyncWrite + Send + 'static> Duplex<S> {
    fn new(stream: S) -> Self {
        let (read, mut write) = tokio::io::split(stream);
        let (queue, mut pending) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(data) = pending.recv().await {
                if let Err(e) = write.write_all(&data).await {
                    log::debug!("[SSH] sending to the server failed: {e}");
                    return;
                }
                if pending.is_empty() && write.flush().await.is_err() {
                    return;
                }
            }
            let _ = write.shutdown().await;
        });
        Self {
            read,
            queue: Some(queue),
        }
    }
}

impl<S: AsyncRead> AsyncRead for Duplex<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.read).poll_read(cx, buf)
    }
}

impl<S> AsyncWrite for Duplex<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let sent = self
            .queue
            .as_ref()
            .is_some_and(|q| q.send(data.to_vec()).is_ok());
        Poll::Ready(if sent {
            Ok(data.len())
        } else {
            Err(std::io::ErrorKind::BrokenPipe.into())
        })
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.queue = None;
        Poll::Ready(Ok(()))
    }
}

async fn open_hop(
    connection: &ConnectionConfig,
    hop: &Hop,
    via: Option<&Session>,
    credential: &Credential,
) -> Result<Session, String> {
    let id = hop.id();
    let known = ssh_host_keys::known_key(&id)?;
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(30));
    config.keepalive_max = 3;
    config.nodelay = true;
    config.preferred = preferred(known.as_deref());
    let config = Arc::new(config);
    let rejected: Shared<Option<String>> = Arc::default();
    let handler = Client {
        connection_id: connection.id,
        host: id.clone(),
        accept_new: connection.ssh_accept_unknown_host_keys,
        rejected: rejected.clone(),
    };
    let opened = match via {
        None => {
            let socket = TcpStream::connect((hop.host.as_str(), hop.port))
                .await
                .map_err(|e| format!("Could not reach the SSH server {id}: {e}"))?;
            let _ = socket.set_nodelay(true);
            client::connect_stream(config, Duplex::new(socket), handler).await
        }
        Some(previous) => {
            let channel = previous
                .channel_open_direct_tcpip(hop.host.as_str(), u32::from(hop.port), "127.0.0.1", 0)
                .await
                .map_err(|e| format!("The jump host could not reach {id}: {e}"))?;
            client::connect_stream(config, Duplex::new(channel.into_stream()), handler).await
        }
    };
    let mut session = opened.map_err(|e| {
        lock(&rejected)
            .take()
            .unwrap_or_else(|| format!("SSH connection to {id} failed: {e}"))
    })?;
    authenticate(&mut session, hop, credential).await?;
    Ok(session)
}

/// Tunnel yang berjalan: sesi SSH ditambah listener di loopback.
pub struct NativeTunnel {
    local_port: u16,
    /// Urut dari lompatan pertama; yang terakhir membawa koneksi database.
    sessions: Arc<Vec<Session>>,
    closed: Shared<Option<String>>,
    accept: AbortHandle,
}

impl NativeTunnel {
    /// Sambungkan dan dengarkan di port loopback. Memblokir pemanggil, seperti
    /// menjalankan `ssh` di desktop.
    pub fn start(connection: &ConnectionConfig, remote_port: u16) -> Result<Self, String> {
        // Dijalankan di runtime bersama: tunnel harus hidup lebih lama dari pemanggilnya.
        let rt = crate::runtime::shared().ok_or("The background runtime is not available")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let connection = connection.clone();
        rt.spawn(async move {
            let result =
                match tokio::time::timeout(SETUP_TIMEOUT, Self::connect(&connection, remote_port))
                    .await
                {
                    Ok(result) => result,
                    Err(_) => Err(format!(
                        "The SSH server did not answer within {} seconds",
                        SETUP_TIMEOUT.as_secs()
                    )),
                };
            let _ = tx.send(result);
        });
        rx.recv_timeout(SETUP_TIMEOUT + Duration::from_secs(2))
            .map_err(|_| "The SSH tunnel could not be started".to_string())?
    }

    async fn connect(connection: &ConnectionConfig, remote_port: u16) -> Result<Self, String> {
        let hops = hops(connection)?;
        // bcrypt untuk kunci berpassphrase berat; jangan menahan worker.
        let conn = connection.clone();
        let credential = tokio::task::spawn_blocking(move || credential(&conn))
            .await
            .map_err(|e| e.to_string())??;
        let mut sessions: Vec<Session> = Vec::with_capacity(hops.len());
        for hop in &hops {
            let session = open_hop(connection, hop, sessions.last(), &credential).await?;
            sessions.push(session);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| format!("Failed to allocate local port: {e}"))?;
        let local_port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read allocated local port: {e}"))?
            .port();
        let sessions = Arc::new(sessions);
        let closed: Shared<Option<String>> = Arc::default();
        let accept = tokio::spawn(accept_loop(
            listener,
            sessions.clone(),
            connection.host.trim().to_string(),
            remote_port,
            closed.clone(),
        ))
        .abort_handle();
        Ok(Self {
            local_port,
            sessions,
            closed,
            accept,
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn check_alive(&self) -> Result<(), String> {
        if let Some(reason) = lock(&self.closed).clone() {
            return Err(reason);
        }
        if self.sessions.iter().any(Handle::is_closed) {
            return Err("The SSH connection was closed".to_string());
        }
        Ok(())
    }

    /// Tanya server apakah masih ada; tanpa jawaban, tunnel dinyatakan mati. iOS memutus
    /// socket selama aplikasi ditangguhkan, dan keep-alive baru menyadarinya setelah
    /// lebih dari satu menit.
    pub fn probe(&self) {
        let sessions = self.sessions.clone();
        let closed = self.closed.clone();
        let accept = self.accept.clone();
        crate::runtime::spawn(async move {
            let alive = match sessions.last() {
                Some(last) => tokio::time::timeout(PROBE_TIMEOUT, last.send_ping())
                    .await
                    .is_ok_and(|r| r.is_ok() && !last.is_closed()),
                None => false,
            };
            if !alive {
                log::info!("[SSH] tunnel did not survive in the background; it will reopen");
                *lock(&closed) = Some("The SSH connection was lost in the background".into());
                accept.abort();
            }
        });
    }
}

impl Drop for NativeTunnel {
    fn drop(&mut self) {
        // Menutup listener dan semua koneksi yang diteruskan.
        self.accept.abort();
        let sessions = self.sessions.clone();
        crate::runtime::spawn(async move {
            for session in sessions.iter().rev() {
                let bye = session.disconnect(Disconnect::ByApplication, "", "");
                let _ = tokio::time::timeout(Duration::from_secs(1), bye).await;
            }
        });
    }
}

async fn accept_loop(
    listener: TcpListener,
    sessions: Arc<Vec<Session>>,
    host: String,
    port: u16,
    closed: Shared<Option<String>>,
) {
    // Koneksi yang diteruskan ikut berhenti saat task ini dibatalkan.
    let mut forwards = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = forwards.join_next(), if !forwards.is_empty() => {}
            incoming = listener.accept() => match incoming {
                Ok((socket, _)) => {
                    forwards.spawn(forward(socket, sessions.clone(), host.clone(), port));
                }
                Err(e) => {
                    // iOS menutup listener selama aplikasi ditangguhkan.
                    log::warn!("[SSH] tunnel listener stopped: {e}");
                    *lock(&closed) = Some(format!("The SSH tunnel stopped listening: {e}"));
                    return;
                }
            }
        }
    }
}

async fn forward(mut socket: TcpStream, sessions: Arc<Vec<Session>>, host: String, port: u16) {
    let Some(session) = sessions.last() else {
        return;
    };
    let _ = socket.set_nodelay(true);
    match session
        .channel_open_direct_tcpip(host.as_str(), u32::from(port), "127.0.0.1", 0)
        .await
    {
        Ok(channel) => {
            let mut stream = channel.into_stream();
            if let Err(e) = tokio::io::copy_bidirectional(&mut socket, &mut stream).await {
                log::debug!("[SSH] forwarded connection ended: {e}");
            }
        }
        Err(e) => log::warn!("[SSH] the SSH server could not reach {host}:{port}: {e}"),
    }
}

#[cfg(test)]
#[path = "ssh_native_tests.rs"]
mod tests;
