//! Server SSH kecil di dalam proses tes: satu user, satu password, dan `exec`
//! yang benar-benar menjalankan `/bin/sh -c` dengan `HOME` sementara. Kanal
//! ber-PTY hanya memantulkan input (tanpa PTY sungguhan).

#![cfg(test)]

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Auth, Handle, Msg, Session};
use russh::{Channel, ChannelId, Pty};

use super::{Ask, SshAuth, SshQuestion, SshTarget};

pub const USER: &str = "ann";
pub const PASSWORD: &str = "hunter2";

/// Folder sementara yang dihapus saat di-drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tabular-ssh-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Default for TempDir {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn new_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("key")
}

/// Jawab semua pertanyaan host key dengan `trust`; passphrase dari `phrases`.
pub fn ask_with(trust: bool, phrases: &[&str]) -> (Ask, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let phrases = Mutex::new(
        phrases
            .iter()
            .rev()
            .map(|s| s.to_string())
            .collect::<Vec<_>>(),
    );
    let ask: Ask = Arc::new(move |q| match q {
        SshQuestion::HostKey {
            fingerprint, reply, ..
        } => {
            seen.lock().expect("lock").push(fingerprint);
            let _ = reply.send(trust);
        }
        SshQuestion::Passphrase { retry, reply, .. } => {
            seen.lock()
                .expect("lock")
                .push(format!("passphrase retry={retry}"));
            // Tanpa jawaban lagi: `reply` dijatuhkan = batal.
            if let Some(p) = phrases.lock().expect("lock").pop() {
                let _ = reply.send(p.into());
            }
        }
    });
    (ask, log)
}

pub struct TestServer {
    pub port: u16,
    pub home: TempDir,
    /// Ukuran PTY yang diterima: (kolom, baris).
    pub sizes: Arc<Mutex<Vec<(u32, u32)>>>,
    /// Perintah `exec` yang diterima.
    pub commands: Arc<Mutex<Vec<String>>>,
    accept: tokio::task::JoinHandle<()>,
    sockets: Arc<Mutex<Vec<std::net::TcpStream>>>,
}

impl TestServer {
    pub async fn start(host_key: PrivateKey, client_key: Option<&PrivateKey>) -> Self {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let mut config = server::Config::default();
        config.keys = vec![host_key];
        config.auth_rejection_time = std::time::Duration::from_millis(1);
        config.auth_rejection_time_initial = Some(std::time::Duration::ZERO);
        let config = Arc::new(config);
        let home = TempDir::new();
        let client = Conn {
            home: home.path().to_path_buf(),
            client_key: client_key.map(|k| k.public_key().clone()),
            sizes: Default::default(),
            commands: Default::default(),
            stdin: HashMap::new(),
            pty: HashSet::new(),
        };
        let (sizes, commands) = (client.sizes.clone(), client.commands.clone());
        let sockets: Arc<Mutex<Vec<std::net::TcpStream>>> = Default::default();
        let open = sockets.clone();
        let accept = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (config, client) = (config.clone(), client.fresh());
                let tcp = tcp.into_std().expect("std socket");
                open.lock()
                    .expect("lock")
                    .push(tcp.try_clone().expect("clone"));
                let tcp = tokio::net::TcpStream::from_std(tcp).expect("tokio socket");
                tokio::spawn(async move {
                    if let Ok(s) = server::run_stream(config, tcp, client).await {
                        let _ = s.await;
                    }
                });
            }
        });
        Self {
            port,
            home,
            sizes,
            commands,
            accept,
            sockets,
        }
    }

    pub fn target(&self) -> SshTarget {
        self.target_with(SshAuth::Password(PASSWORD.to_string().into()))
    }

    pub fn target_with(&self, auth: SshAuth) -> SshTarget {
        SshTarget {
            host: "127.0.0.1".into(),
            port: self.port,
            username: USER.into(),
            auth,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.accept.abort();
        for s in self.sockets.lock().expect("lock").iter() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

struct Conn {
    home: PathBuf,
    client_key: Option<russh::keys::PublicKey>,
    sizes: Arc<Mutex<Vec<(u32, u32)>>>,
    commands: Arc<Mutex<Vec<String>>>,
    stdin: HashMap<ChannelId, mpsc::Sender<Vec<u8>>>,
    pty: HashSet<ChannelId>,
}

impl Conn {
    fn fresh(&self) -> Self {
        Self {
            home: self.home.clone(),
            client_key: self.client_key.clone(),
            sizes: self.sizes.clone(),
            commands: self.commands.clone(),
            stdin: HashMap::new(),
            pty: HashSet::new(),
        }
    }
}

enum Out {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exit(u32),
}

/// Jalankan `command` dan teruskan I/O-nya ke kanal `id`.
fn run_command(
    home: PathBuf,
    command: String,
    id: ChannelId,
    handle: Handle,
) -> mpsc::Sender<Vec<u8>> {
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    // Thread pembaca -> kanal -> tugas async yang mengirim ke klien; kanal
    // berkapasitas kecil supaya perintah ikut melambat bila klien lambat.
    let (out, mut chunks) = tokio::sync::mpsc::channel::<Out>(4);
    tokio::spawn(async move {
        while let Some(chunk) = chunks.recv().await {
            let sent = match chunk {
                Out::Stdout(b) => handle.data(id, b).await.is_ok(),
                Out::Stderr(b) => handle.extended_data(id, 1, b).await.is_ok(),
                Out::Exit(code) => handle.exit_status_request(id, code).await.is_ok(),
            };
            if !sent {
                return;
            }
        }
        let _ = handle.eof(id).await;
        let _ = handle.close(id).await;
    });
    std::thread::spawn(move || {
        let mut child = Command::new("/bin/sh")
            .args(["-c", &command])
            .env("HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("sh");
        let mut stdin = child.stdin.take().expect("stdin");
        std::thread::spawn(move || {
            for bytes in rx {
                if stdin.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
        let mut stderr = child.stderr.take().expect("stderr");
        let err = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = stderr.read_to_end(&mut v);
            v
        });
        let mut stdout = child.stdout.take().expect("stdout");
        let mut buf = [0u8; 16 * 1024];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 || out.blocking_send(Out::Stdout(buf[..n].to_vec())).is_err() {
                break;
            }
        }
        let err = err.join().unwrap_or_default();
        if !err.is_empty() {
            let _ = out.blocking_send(Out::Stderr(err));
        }
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(255);
        let _ = out.blocking_send(Out::Exit(code.unsigned_abs()));
    });
    tx
}

impl server::Handler for Conn {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == USER && password == PASSWORD {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let ok = self
            .client_key
            .as_ref()
            .is_some_and(|k| k.key_data() == key.public_key.key_data());
        Ok(if user == USER && ok {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.pty.insert(id);
        self.sizes.lock().expect("lock").push((cols, rows));
        session.channel_success(id)
    }

    async fn window_change_request(
        &mut self,
        _: ChannelId,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.sizes.lock().expect("lock").push((cols, rows));
        Ok(())
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(data).into_owned();
        self.commands.lock().expect("lock").push(command.clone());
        session.channel_success(id)?;
        let tx = run_command(self.home.clone(), command, id, session.handle());
        self.stdin.insert(id, tx);
        Ok(())
    }

    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(tx) = self.stdin.get(&id) {
            let _ = tx.send(data.to_vec());
        }
        Ok(())
    }

    async fn channel_eof(&mut self, id: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.stdin.remove(&id);
        Ok(())
    }

    async fn channel_close(&mut self, id: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.stdin.remove(&id);
        Ok(())
    }
}
