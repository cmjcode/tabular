//! Askpass git di dalam Tabular. Untuk operasi yang dimulai pengguna, git
//! dijalankan dengan `GIT_ASKPASS`/`SSH_ASKPASS` = executable Tabular. Git lalu
//! menjalankan `tabular "<prompt>"`; proses itu (sisi klien) menghubungi
//! [`AskpassSession`] milik operasi lewat koneksi loopback dengan token acak
//! per operasi, menunggu jawaban, mencetaknya ke stdout untuk git, lalu keluar.
//!
//! Jawaban (password, passphrase) tidak pernah ditulis ke disk, argv, log,
//! atau `Debug`: hanya lewat socket dari sesi ke klien, lalu stdout klien ke git.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Variabel lingkungan alamat sesi (`127.0.0.1:<port>`).
pub const ENV_ADDR: &str = "TABULAR_ASKPASS";
/// Variabel lingkungan token sesi.
pub const ENV_TOKEN: &str = "TABULAR_ASKPASS_TOKEN";
/// Batas tunggu jawaban di sisi klien.
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(120);
/// Penanda "dibatalkan" yang dikirim sesi ke klien.
const CANCEL: &[u8] = b"\x18";
/// Batas ukuran permintaan (token + prompt).
const MAX_REQUEST: u64 = 64 * 1024;
/// Batas baca permintaan di sisi sesi (dipanggil dari loop tunggu git).
const READ_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Username,
    Password,
    Passphrase,
    /// Pertanyaan ssh "continue connecting (yes/no/[fingerprint])?".
    HostKey,
    Other,
}

/// Satu pertanyaan dari git. Hanya berisi prompt, tidak pernah jawaban.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskRequest {
    pub id: String,
    pub prompt: String,
    pub kind: PromptKind,
}

/// Jenis prompt dari teksnya (git, git-credential, ssh).
///
/// Hanya `Username` yang ditampilkan tanpa masker, jadi jenis itu dipilih
/// dari awalan prompt saja (`Username for '...': `). Kata "username" di
/// tengah prompt (mis. URL `https://username@host` pada prompt password)
/// tidak boleh membuka masker; yang tidak pasti jatuh ke jenis bermasker.
pub fn classify(prompt: &str) -> PromptKind {
    let p = prompt.trim().to_ascii_lowercase();
    if p.contains("continue connecting") {
        PromptKind::HostKey
    } else if p.starts_with("username") {
        PromptKind::Username
    } else if p.contains("passphrase") {
        PromptKind::Passphrase
    } else if p.contains("password") {
        PromptKind::Password
    } else {
        PromptKind::Other
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AskpassError {
    #[error("not an askpass session")]
    NoSession,
    #[error("cancelled")]
    Cancelled,
    #[error("timed out")]
    TimedOut,
    #[error("I/O: {0}")]
    Io(String),
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn random_token() -> String {
    use rand::RngExt;
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    hex::encode(bytes)
}

/// Sesi askpass satu operasi git. Klien yang masih menunggu menerima
/// "dibatalkan" saat sesi di-drop.
pub struct AskpassSession {
    listener: TcpListener,
    addr: SocketAddr,
    token: String,
    seq: AtomicU64,
    pending: Mutex<HashMap<String, TcpStream>>,
}

impl std::fmt::Debug for AskpassSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Token tidak ditampilkan.
        f.debug_struct("AskpassSession")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl AskpassSession {
    pub fn new() -> std::io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        Ok(Self {
            listener,
            addr,
            token: random_token(),
            seq: AtomicU64::new(0),
            pending: Mutex::new(HashMap::new()),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Env untuk proses git. Tidak pernah berisi jawaban.
    pub fn env(&self, exe: &Path) -> Vec<(String, String)> {
        let exe = exe.display().to_string();
        let mut env = vec![
            ("GIT_ASKPASS".to_string(), exe.clone()),
            ("SSH_ASKPASS".to_string(), exe),
            ("SSH_ASKPASS_REQUIRE".to_string(), "force".to_string()),
            (ENV_ADDR.to_string(), self.addr.to_string()),
            (ENV_TOKEN.to_string(), self.token.clone()),
        ];
        // OpenSSH lama hanya memakai SSH_ASKPASS bila DISPLAY terisi.
        if cfg!(unix) && std::env::var_os("DISPLAY").is_none() {
            env.push(("DISPLAY".to_string(), ":0".to_string()));
        }
        env
    }

    /// Terima satu permintaan baru bila ada. Koneksi dengan token salah
    /// ditutup tanpa jawaban.
    pub fn poll(&self) -> Option<AskRequest> {
        let (stream, peer) = self.listener.accept().ok()?;
        if !peer.ip().is_loopback() {
            return None;
        }
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        let mut raw = Vec::new();
        if (&stream).take(MAX_REQUEST).read_to_end(&mut raw).is_err() {
            return None;
        }
        let nl = raw.iter().position(|b| *b == b'\n')?;
        if !constant_time_eq(&raw[..nl], self.token.as_bytes()) {
            log::warn!("[GIT] askpass request with a wrong token was refused");
            return None;
        }
        let prompt = String::from_utf8_lossy(&raw[nl + 1..]).into_owned();
        let id = format!("{}", self.seq.fetch_add(1, Ordering::SeqCst) + 1);
        if let Ok(mut map) = self.pending.lock() {
            map.insert(id.clone(), stream);
        }
        Some(AskRequest {
            kind: classify(&prompt),
            id,
            prompt,
        })
    }

    /// Kirim jawaban untuk `id`; `None` = batal (klien keluar dengan gagal).
    pub fn answer(&self, id: &str, value: Option<&str>) -> std::io::Result<()> {
        let stream = self
            .pending
            .lock()
            .ok()
            .and_then(|mut m| m.remove(id))
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such request"))?;
        let mut s = &stream;
        match value {
            Some(v) => s.write_all(v.as_bytes())?,
            None => s.write_all(CANCEL)?,
        }
        s.flush()?;
        let _ = stream.shutdown(Shutdown::Write);
        Ok(())
    }

    /// Batalkan semua permintaan yang belum dijawab.
    pub fn cancel_all(&self) {
        if let Ok(mut map) = self.pending.lock() {
            for (_, s) in map.drain() {
                let _ = (&s).write_all(CANCEL);
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }
}

impl Drop for AskpassSession {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

/// Sisi klien (proses `tabular` yang dijalankan git): kirim prompt, tunggu
/// jawaban paling lama `timeout`.
pub fn run_client(
    addr: &str,
    token: &str,
    prompt: &str,
    timeout: Duration,
) -> Result<String, AskpassError> {
    let addr: SocketAddr = addr.parse().map_err(|_| AskpassError::NoSession)?;
    if !addr.ip().is_loopback() || token.is_empty() {
        return Err(AskpassError::NoSession);
    }
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|_| AskpassError::NoSession)?;
    let mut s = &stream;
    s.write_all(token.as_bytes())
        .and_then(|_| s.write_all(b"\n"))
        .and_then(|_| s.write_all(prompt.as_bytes()))
        .map_err(|e| AskpassError::Io(e.to_string()))?;
    let _ = stream.shutdown(Shutdown::Write);
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| AskpassError::Io(e.to_string()))?;
    let mut buf = Vec::new();
    match (&stream).read_to_end(&mut buf) {
        Ok(_) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            return Err(AskpassError::TimedOut);
        }
        Err(_) => return Err(AskpassError::Cancelled),
    }
    if buf.is_empty() || buf == CANCEL {
        return Err(AskpassError::Cancelled);
    }
    String::from_utf8(buf).map_err(|_| AskpassError::Cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn token_of(s: &AskpassSession) -> String {
        s.token.clone()
    }

    /// Tunggu permintaan berikutnya (maks 5 dtk).
    fn wait_request(s: &AskpassSession) -> AskRequest {
        let start = Instant::now();
        loop {
            if let Some(r) = s.poll() {
                return r;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "tidak ada permintaan"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn spawn_client(
        s: &AskpassSession,
        prompt: &str,
        timeout: Duration,
    ) -> std::thread::JoinHandle<Result<String, AskpassError>> {
        let (addr, token, prompt) = (s.addr().to_string(), token_of(s), prompt.to_string());
        std::thread::spawn(move || run_client(&addr, &token, &prompt, timeout))
    }

    #[test]
    fn prompt_kind_classification() {
        assert_eq!(
            classify("Username for 'https://github.com': "),
            PromptKind::Username
        );
        assert_eq!(
            classify("Password for 'https://x@github.com': "),
            PromptKind::Password
        );
        assert_eq!(
            classify("Enter passphrase for key '/Users/x/.ssh/id_ed25519': "),
            PromptKind::Passphrase
        );
        assert_eq!(
            classify(
                "The authenticity of host 'h (1.2.3.4)' can't be established.\n\
ED25519 key fingerprint is SHA256:abc.\n\
Are you sure you want to continue connecting (yes/no/[fingerprint])? "
            ),
            PromptKind::HostKey
        );
        assert_eq!(classify("Something else? "), PromptKind::Other);
    }

    #[test]
    fn username_inside_a_password_prompt_stays_masked() {
        assert_eq!(
            classify("Password for 'https://username@github.com': "),
            PromptKind::Password
        );
        assert_eq!(
            classify("Password for 'https://my-username@host': "),
            PromptKind::Password
        );
        assert_eq!(
            classify("Enter passphrase for key '/home/username/.ssh/id_rsa': "),
            PromptKind::Passphrase
        );
        assert_eq!(classify("git@host's password: "), PromptKind::Password);
        assert_eq!(
            classify("  username for 'https://h': "),
            PromptKind::Username
        );
        // Tidak dikenal → bermasker (bukan Username).
        assert_eq!(classify("Token (username ok): "), PromptKind::Other);
        assert_eq!(classify(""), PromptKind::Other);
    }

    #[test]
    fn round_trip_answer() {
        let s = AskpassSession::new().expect("sesi");
        let client = spawn_client(&s, "Password for 'https://x@h': ", Duration::from_secs(5));
        let req = wait_request(&s);
        assert_eq!(req.kind, PromptKind::Password);
        assert_eq!(req.prompt, "Password for 'https://x@h': ");
        s.answer(&req.id, Some("s3cret")).expect("jawab");
        assert_eq!(client.join().expect("join"), Ok("s3cret".to_string()));
        assert!(s.pending.lock().expect("lock").is_empty());
        // Jawaban untuk id yang sudah dipakai ditolak.
        assert!(s.answer(&req.id, Some("x")).is_err());
    }

    #[test]
    fn client_times_out_and_cancel_exits_nonzero() {
        let s = AskpassSession::new().expect("sesi");
        let client = spawn_client(&s, "Password: ", Duration::from_millis(200));
        let _req = wait_request(&s);
        assert_eq!(client.join().expect("join"), Err(AskpassError::TimedOut));

        let client = spawn_client(&s, "Password: ", Duration::from_secs(5));
        let req = wait_request(&s);
        s.answer(&req.id, None).expect("batal");
        assert_eq!(client.join().expect("join"), Err(AskpassError::Cancelled));

        // Sesi berakhir (operasi selesai/dibatalkan) → klien yang menunggu gagal.
        let client = spawn_client(&s, "Password: ", Duration::from_secs(5));
        let _req = wait_request(&s);
        drop(s);
        assert_eq!(client.join().expect("join"), Err(AskpassError::Cancelled));
    }

    #[test]
    fn two_sessions_do_not_cross() {
        let a = AskpassSession::new().expect("a");
        let b = AskpassSession::new().expect("b");
        let ca = spawn_client(&a, "Password for 'https://a': ", Duration::from_secs(5));
        let cb = spawn_client(&b, "Password for 'https://b': ", Duration::from_secs(5));
        let ra = wait_request(&a);
        let rb = wait_request(&b);
        assert!(ra.prompt.contains("https://a"));
        assert!(rb.prompt.contains("https://b"));
        b.answer(&rb.id, Some("pw-b")).expect("b");
        a.answer(&ra.id, Some("pw-a")).expect("a");
        assert_eq!(ca.join().expect("join"), Ok("pw-a".to_string()));
        assert_eq!(cb.join().expect("join"), Ok("pw-b".to_string()));
        assert!(a.poll().is_none() && b.poll().is_none());
    }

    #[test]
    fn rejects_wrong_token() {
        let s = AskpassSession::new().expect("sesi");
        let addr = s.addr().to_string();
        let client = std::thread::spawn(move || {
            run_client(&addr, "not-the-token", "Password: ", Duration::from_secs(5))
        });
        // Permintaan dengan token salah tidak pernah sampai ke UI.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(600) {
            assert!(s.poll().is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(client.join().expect("join"), Err(AskpassError::Cancelled));
        assert_eq!(
            run_client("10.0.0.1:1", "t", "p", Duration::from_secs(1)),
            Err(AskpassError::NoSession)
        );
        assert_eq!(
            run_client("nonsense", "t", "p", Duration::from_secs(1)),
            Err(AskpassError::NoSession)
        );
    }

    #[test]
    fn env_and_debug_hold_no_secret() {
        let s = AskpassSession::new().expect("sesi");
        let env = s.env(Path::new("/opt/tabular"));
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("GIT_ASKPASS").as_deref(), Some("/opt/tabular"));
        assert_eq!(get("SSH_ASKPASS").as_deref(), Some("/opt/tabular"));
        assert_eq!(get("SSH_ASKPASS_REQUIRE").as_deref(), Some("force"));
        assert_eq!(get(ENV_ADDR), Some(s.addr().to_string()));
        assert!(!format!("{s:?}").contains(&token_of(&s)));
    }
}
