//! Tunnel dari perintah eksternal, sebagai ganti tunnel SSH: `kubectl
//! port-forward`, AWS SSM port forwarding, `cloudflared access tcp`, Cloud SQL
//! Auth Proxy, atau skrip apa pun yang membuka port lokal.
//!
//! Perintah memuat placeholder `{port}`. Tabular memilih port lokal yang bebas,
//! menggantinya, menjalankan perintah lewat shell, lalu menunggu sampai
//! `127.0.0.1:{port}` menerima koneksi. Koneksi database kemudian diarahkan ke
//! port itu (`connection::pool::resolve_connection_target*`).
//!
//! Proses dipakai ulang per koneksi selama masih hidup, dan dimatikan bersama
//! tunnel SSH: `ssh_tunnel::shutdown_by_id` (koneksi diedit/diputus) dan
//! `ssh_tunnel::shutdown_all` (aplikasi atau server MCP berhenti). Di Unix
//! proses berjalan di process group sendiri sehingga anak dari shell ikut mati.

use crate::models::structs::ConnectionConfig;
use std::time::Duration;

/// Placeholder port lokal di dalam perintah.
pub const PORT_PLACEHOLDER: &str = "{port}";
/// Lama menunggu port terbuka setelah perintah dijalankan.
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(not(any(target_os = "ios", target_os = "android")))]
const STDERR_TAIL: usize = 4 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TunnelCommandError {
    #[error("The tunnel command must contain {{port}} where the local port goes")]
    MissingPlaceholder,
    #[error("No free local port for the tunnel: {0}")]
    NoPort(String),
    #[error("The tunnel command could not start: {0}")]
    Spawn(String),
    #[error("The tunnel command exited ({status}) before the port opened: {output}")]
    Exited { status: String, output: String },
    #[error("The tunnel did not open port {port} within {secs} seconds: {output}")]
    NotReady {
        port: u16,
        secs: u64,
        output: String,
    },
    #[error("Tunnel commands are not available on this platform")]
    Unsupported,
}

/// Perintah siap jalan dengan `{port}` diganti.
pub fn render(command: &str, port: u16) -> Result<String, TunnelCommandError> {
    if !command.contains(PORT_PLACEHOLDER) {
        return Err(TunnelCommandError::MissingPlaceholder);
    }
    Ok(command.replace(PORT_PLACEHOLDER, &port.to_string()))
}

/// Ringkasan output untuk pesan error: satu baris, maksimal 300 karakter.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn summary(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = line.chars().count().saturating_sub(300);
    let tail: String = line.chars().skip(start).collect();
    if tail.is_empty() {
        "no output".to_string()
    } else {
        tail
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use std::io::Read;
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    struct TunnelProcess {
        child: Child,
        port: u16,
        command: String,
    }

    impl TunnelProcess {
        fn alive(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(None))
        }

        fn terminate(mut self) {
            #[cfg(unix)]
            {
                // Seluruh process group (shell + kubectl/aws/cloudflared).
                let pid = self.child.id() as libc::pid_t;
                // SAFETY: `kill` hanya mengirim sinyal; pid negatif menunjuk
                // process group yang dibuat `process_group(0)` saat spawn,
                // jadi hanya proses milik tunnel ini yang terkena.
                unsafe {
                    libc::kill(-pid, libc::SIGTERM);
                }
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline {
                    if !self.alive() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                // SAFETY: sama dengan di atas.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    static REGISTRY: Mutex<Option<HashMap<String, TunnelProcess>>> = Mutex::new(None);

    fn with_registry<R>(f: impl FnOnce(&mut HashMap<String, TunnelProcess>) -> R) -> R {
        let mut guard = REGISTRY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(guard.get_or_insert_with(HashMap::new))
    }

    fn key_for(cfg: &ConnectionConfig) -> String {
        match cfg.id {
            Some(id) => format!("id:{id}"),
            None => format!("cmd:{}", cfg.tunnel_command.trim()),
        }
    }

    fn free_port() -> Result<u16, TunnelCommandError> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| TunnelCommandError::NoPort(e.to_string()))?;
        listener
            .local_addr()
            .map(|a| a.port())
            .map_err(|e| TunnelCommandError::NoPort(e.to_string()))
    }

    fn port_open(port: u16) -> bool {
        port_open_within(port, Duration::from_millis(300))
    }

    fn port_open_within(port: u16, timeout: Duration) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        TcpStream::connect_timeout(&addr, timeout).is_ok()
    }

    /// Tunnel yang prosesnya masih hidup masih melayani port-nya. Lebih sabar
    /// dari cek kesiapan: satu probe yang lambat saat mesin sibuk tidak boleh
    /// membuat tunnel yang sehat dimatikan lalu diganti port lain.
    fn still_serving(port: u16) -> bool {
        (0..3).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(150));
            }
            port_open_within(port, Duration::from_secs(1))
        })
    }

    /// Port lokal tunnel untuk koneksi ini; proses yang masih hidup dipakai
    /// ulang. Memblokir sampai port terbuka: panggil dari thread blocking.
    pub fn ensure(cfg: &ConnectionConfig) -> Result<u16, TunnelCommandError> {
        let command = cfg.tunnel_command.trim().to_string();
        if !command.contains(PORT_PLACEHOLDER) {
            return Err(TunnelCommandError::MissingPlaceholder);
        }
        let key = key_for(cfg);
        let reused = with_registry(|reg| {
            let p = reg.get_mut(&key)?;
            (p.command == command && p.alive()).then_some(p.port)
        });
        if let Some(port) = reused
            && still_serving(port)
        {
            return Ok(port);
        }
        // Proses lama mati, perintah berubah, atau port tertutup: ganti.
        if let Some(old) = with_registry(|reg| reg.remove(&key)) {
            old.terminate();
        }
        let port = free_port()?;
        let rendered = render(&command, port)?;
        let mut process = spawn(&rendered, port, &command)?;
        let output = Arc::new(Mutex::new(Vec::<u8>::new()));
        collect_output(&mut process.child, &output);

        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = process.child.try_wait() {
                let out = output.lock().map(|o| summary(&o)).unwrap_or_default();
                return Err(TunnelCommandError::Exited {
                    status: status.to_string(),
                    output: out,
                });
            }
            if port_open(port) {
                log::info!("[TUNNEL] command tunnel for '{}' ready on {port}", cfg.name);
                with_registry(|reg| reg.insert(key, process));
                return Ok(port);
            }
            if started.elapsed() >= READY_TIMEOUT {
                let out = output.lock().map(|o| summary(&o)).unwrap_or_default();
                process.terminate();
                return Err(TunnelCommandError::NotReady {
                    port,
                    secs: READY_TIMEOUT.as_secs(),
                    output: out,
                });
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn spawn(
        rendered: &str,
        port: u16,
        command: &str,
    ) -> Result<TunnelProcess, TunnelCommandError> {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(rendered);
            c
        } else {
            let mut c = Command::new("sh");
            // `exec`: shell digantikan perintahnya, jadi pid = proses tunnel.
            c.arg("-c").arg(format!("exec {rendered}"));
            c
        };
        cmd.env("PATH", crate::agent::harness::augmented_path());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd
            .spawn()
            .map_err(|e| TunnelCommandError::Spawn(e.to_string()))?;
        Ok(TunnelProcess {
            child,
            port,
            command: command.to_string(),
        })
    }

    /// Baca stdout+stderr di thread latar; simpan ekornya untuk pesan error.
    /// Pipe harus terus dibaca agar proses tunnel tidak macet saat buffer penuh.
    fn collect_output(child: &mut Child, sink: &Arc<Mutex<Vec<u8>>>) {
        let readers: Vec<Box<dyn Read + Send>> = [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        .collect();
        for mut reader in readers {
            let sink = Arc::clone(sink);
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut out) = sink.lock() {
                        out.extend_from_slice(&buf[..n]);
                        let excess = out.len().saturating_sub(STDERR_TAIL);
                        if excess > 0 {
                            out.drain(..excess);
                        }
                    }
                }
            });
        }
    }

    pub fn shutdown_by_id(connection_id: i64) {
        if let Some(p) = with_registry(|reg| reg.remove(&format!("id:{connection_id}"))) {
            p.terminate();
        }
    }

    pub fn shutdown_all() -> usize {
        let all: Vec<TunnelProcess> = with_registry(|reg| reg.drain().map(|(_, p)| p).collect());
        let n = all.len();
        for p in all {
            p.terminate();
        }
        n
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
mod imp {
    use super::*;
    pub fn ensure(_cfg: &ConnectionConfig) -> Result<u16, TunnelCommandError> {
        Err(TunnelCommandError::Unsupported)
    }
    pub fn shutdown_by_id(_connection_id: i64) {}
    pub fn shutdown_all() -> usize {
        0
    }
}

pub use imp::{ensure, shutdown_all, shutdown_by_id};

/// Koneksi ini memakai tunnel perintah (bukan SSH).
pub fn is_enabled(cfg: &ConnectionConfig) -> bool {
    !cfg.tunnel_command.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_requires_placeholder() {
        assert_eq!(
            render("kubectl port-forward svc/pg {port}:5432", 15432).unwrap(),
            "kubectl port-forward svc/pg 15432:5432"
        );
        assert_eq!(
            render("kubectl port-forward svc/pg 5432:5432", 1),
            Err(TunnelCommandError::MissingPlaceholder)
        );
    }

    #[test]
    fn summary_keeps_the_tail() {
        let long = format!("{}END", "a ".repeat(400));
        let s = summary(long.as_bytes());
        assert!(s.ends_with("END"));
        assert!(s.chars().count() <= 300);
        assert_eq!(summary(b""), "no output");
    }

    #[cfg(unix)]
    #[test]
    fn exited_command_reports_its_output() {
        let cfg = ConnectionConfig {
            id: Some(-9001),
            tunnel_command: "echo forwarding failed {port} >&2; exit 4".to_string(),
            ..Default::default()
        };
        match ensure(&cfg) {
            Err(TunnelCommandError::Exited { output, .. }) => {
                assert!(output.contains("forwarding failed"), "{output}")
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn listening_command_is_reused_and_shut_down() {
        // `nc -l` tersedia di macOS dan kebanyakan Linux; lewati bila tidak ada.
        if std::process::Command::new("sh")
            .args(["-c", "command -v nc"])
            .output()
            .map(|o| !o.status.success())
            .unwrap_or(true)
        {
            return;
        }
        let cfg = ConnectionConfig {
            id: Some(-9002),
            tunnel_command: "nc -lk 127.0.0.1 {port}".to_string(),
            ..Default::default()
        };
        let Ok(port) = ensure(&cfg) else {
            // Varian `nc` tanpa -k / alamat bind: tidak bisa diuji di mesin ini.
            return;
        };
        assert_eq!(ensure(&cfg).unwrap(), port);
        shutdown_by_id(-9002);
        // Port harus tertutup; beri waktu bila mesin sedang sibuk.
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let closed = (0..25).any(|_| {
            std::thread::sleep(Duration::from_millis(200));
            std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err()
        });
        assert!(closed, "port {port} still open after shutdown");
    }
}
