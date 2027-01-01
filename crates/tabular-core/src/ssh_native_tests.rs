//! Tes tunnel SSH di dalam proses terhadap server `russh` lokal, dan (dengan
//! `TABULAR_TEST_SSHD=1`) terhadap `sshd` sungguhan.
#![cfg(test)]

use std::io::{Read, Write};
use std::time::Instant;

use russh::server::{self, Auth, Msg, Response, Server as _, VerifiedPublicKey};
use russh::{Channel, MethodKind, MethodSet};

use super::*;

const USER: &str = "dev";
const PASSWORD: &str = "s3cret";

fn new_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("key")
}

fn pem(key: &PrivateKey) -> String {
    key.to_openssh(Default::default()).expect("pem").to_string()
}

#[derive(Clone, Default)]
struct TestServer {
    /// Kunci publik pengguna yang diterima.
    user_key: Option<String>,
    /// Hanya menerima password lewat keyboard-interactive, seperti sshd dengan PAM.
    interactive_only: bool,
}

struct Running {
    port: u16,
    handle: server::RunningServerHandle,
    task: AbortHandle,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.handle.shutdown("bye".into());
        self.task.abort();
    }
}

fn serve(mut server: TestServer, host_key: PrivateKey) -> Running {
    serve_on(&mut server, host_key, 0)
}

fn serve_on(server: &mut TestServer, host_key: PrivateKey, port: u16) -> Running {
    let mut server = server.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let task = crate::runtime::shared()
        .expect("runtime")
        .spawn(async move {
            let socket = TcpListener::bind(("127.0.0.1", port)).await.expect("bind");
            let mut config = server::Config::default();
            config.keys = vec![host_key];
            config.auth_rejection_time = Duration::from_millis(1);
            let running = server.run_on_socket(Arc::new(config), &socket);
            tx.send((socket.local_addr().expect("addr").port(), running.handle()))
                .expect("send");
            let _ = running.await;
        })
        .abort_handle();
    let (port, handle) = rx.recv().expect("server started");
    Running { port, handle, task }
}

impl server::Server for TestServer {
    type Handler = Self;
    fn new_client(&mut self, _peer: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if self.interactive_only {
            return Ok(Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::KeyboardInteractive][..])),
                partial_success: false,
            });
        }
        Ok(if user == USER && password == PASSWORD {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        Ok(match response.and_then(|mut r| r.next()) {
            None => Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![("Password: ".into(), false)].into(),
            },
            Some(answer) if answer.as_ref() == PASSWORD.as_bytes() => Auth::Accept,
            Some(_) => Auth::reject(),
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let offered = key.public_key.to_openssh().unwrap_or_default();
        Ok(
            if user == USER && self.user_key.as_ref() == Some(&offered) {
                Auth::Accept
            } else {
                Auth::reject()
            },
        )
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _from: &str,
        _from_port: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let target = (host.to_string(), port as u16);
        tokio::spawn(async move {
            match TcpStream::connect(target).await {
                Ok(mut socket) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                }
                Err(_) => drop(reply),
            }
        });
        Ok(())
    }
}

/// "Database": memantulkan apa yang diterima.
fn echo_server() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = socket.try_clone().expect("clone");
                let mut writer = socket;
                let _ = std::io::copy(&mut reader, &mut writer);
            });
        }
    });
    port
}

fn config(ssh_port: u16, db_port: u16) -> ConnectionConfig {
    ConnectionConfig {
        id: None,
        host: "127.0.0.1".into(),
        port: db_port.to_string(),
        ssh_enabled: true,
        ssh_host: "127.0.0.1".into(),
        ssh_port: ssh_port.to_string(),
        ssh_username: USER.into(),
        ssh_auth_method: SshAuthMethod::Password,
        ssh_password: PASSWORD.into(),
        ssh_accept_unknown_host_keys: true,
        ..Default::default()
    }
}

fn start(cfg: &ConnectionConfig) -> Result<NativeTunnel, String> {
    NativeTunnel::start(cfg, cfg.port.parse().expect("port"))
}

fn error(cfg: &ConnectionConfig) -> String {
    match start(cfg) {
        Ok(_) => panic!("the tunnel should not open"),
        Err(e) => e,
    }
}

/// Kirim 1 MB lewat tunnel dan pastikan kembali utuh.
fn assert_echoes(port: u16) {
    let data: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut writer = socket.try_clone().expect("clone");
    let sent = data.clone();
    let sender = std::thread::spawn(move || {
        writer.write_all(&sent).expect("write");
        writer.shutdown(std::net::Shutdown::Write).expect("eof");
    });
    let mut back = Vec::new();
    if let Err(e) = socket.read_to_end(&mut back) {
        panic!(
            "read stopped after {} of {} bytes: {e}",
            back.len(),
            data.len()
        );
    }
    sender.join().expect("sender");
    assert!(back == data, "{} of {} bytes", back.len(), data.len());
}

fn wait_dead(tunnel: &NativeTunnel) {
    let until = Instant::now() + Duration::from_secs(8);
    while tunnel.check_alive().is_ok() {
        assert!(Instant::now() < until, "the tunnel is still reported alive");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn password_tunnel_carries_data_on_several_connections() {
    let ssh = serve(TestServer::default(), new_key());
    let tunnel = start(&config(ssh.port, echo_server())).expect("tunnel");
    std::thread::scope(|s| {
        // Dua arah penuh sekaligus: pernah macet ketika klien berhenti membaca saat menulis.
        for _ in 0..8 {
            s.spawn(|| assert_echoes(tunnel.local_port()));
        }
    });
    assert!(tunnel.check_alive().is_ok());
    let port = tunnel.local_port();
    drop(tunnel);
    let until = Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(Instant::now() < until, "the local port stays open");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn keyboard_interactive_answers_the_password_prompt() {
    let server = TestServer {
        interactive_only: true,
        ..Default::default()
    };
    let ssh = serve(server, new_key());
    let mut cfg = config(ssh.port, echo_server());
    assert_echoes(start(&cfg).expect("tunnel").local_port());
    cfg.ssh_password = "wrong".into();
    assert!(error(&cfg).contains("did not accept the SSH password"));
}

#[test]
fn key_text_signs_in_and_wrong_credentials_are_named() {
    let key = new_key();
    let server = TestServer {
        user_key: Some(key.public_key().to_openssh().expect("public")),
        ..Default::default()
    };
    let ssh = serve(server, new_key());
    let mut cfg = config(ssh.port, echo_server());
    cfg.ssh_auth_method = SshAuthMethod::Key;
    cfg.ssh_password.clear();
    cfg.ssh_private_key = pem(&key);
    assert_echoes(start(&cfg).expect("tunnel").local_port());

    cfg.ssh_private_key = pem(&new_key());
    assert!(error(&cfg).contains("did not accept the SSH key for user \"dev\""));
    cfg.ssh_private_key.clear();
    assert!(error(&cfg).contains("Add a private key"));
    cfg.ssh_private_key = "-----BEGIN OPENSSH PRIVATE KEY-----\nbroken".into();
    assert!(error(&cfg).contains("could not be read"));
}

#[test]
fn a_new_host_key_asks_first_and_a_changed_one_always_stops() {
    let (first, second) = (new_key(), new_key());
    let mut server = TestServer::default();
    let ssh = serve_on(&mut server, first.clone(), 0);
    let mut cfg = config(ssh.port, echo_server());
    cfg.ssh_accept_unknown_host_keys = false;
    cfg.id = Some(-75);
    let host = ssh_host_keys::host_id("127.0.0.1", ssh.port);

    assert!(error(&cfg).contains("is new"));
    let prompt = take_prompt_for(&host);
    assert_eq!(prompt.connection_id, Some(-75));
    assert_eq!(prompt.previous, None);
    ssh_host_keys::trust(&prompt.host, &prompt.key).expect("trust");
    drop(start(&cfg).expect("trusted now"));

    // Server yang sama, kunci lain: tetap berhenti walau kunci baru boleh diterima.
    let port = ssh.port;
    drop(ssh);
    let _ssh = restart_on(&mut server, second, port);
    cfg.ssh_accept_unknown_host_keys = true;
    assert!(error(&cfg).contains("has changed"));
    let prompt = take_prompt_for(&host);
    assert_ne!(prompt.previous.as_deref(), Some(prompt.key.as_str()));
    assert!(prompt.previous.is_some());
    assert!(
        error(&cfg).contains("has changed"),
        "never trusted by itself"
    );
}

fn take_prompt_for(host: &str) -> HostKeyPrompt {
    let mut others = Vec::new();
    let until = Instant::now() + Duration::from_secs(5);
    let found = loop {
        match ssh_host_keys::take_prompt() {
            Some(p) if p.host == host => break p,
            Some(p) => others.push(p),
            None => assert!(Instant::now() < until, "no prompt for {host}"),
        }
    };
    others.into_iter().for_each(ssh_host_keys::request);
    found
}

/// Port yang baru dilepas bisa belum bebas beberapa milidetik.
fn restart_on(server: &mut TestServer, key: PrivateKey, port: u16) -> Running {
    let until = Instant::now() + Duration::from_secs(5);
    while std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < until, "port {port} is still in use");
        std::thread::sleep(Duration::from_millis(20));
    }
    serve_on(server, key, port)
}

#[test]
fn a_jump_host_reaches_the_second_server() {
    let jump = serve(TestServer::default(), new_key());
    let ssh = serve(TestServer::default(), new_key());
    let mut cfg = config(ssh.port, echo_server());
    cfg.ssh_jump_host = format!("{USER}@127.0.0.1:{}", jump.port);
    let tunnel = start(&cfg).expect("tunnel");
    assert_echoes(tunnel.local_port());
    drop(jump);
    wait_dead(&tunnel);
}

#[test]
fn a_dropped_server_marks_the_tunnel_dead() {
    let ssh = serve(TestServer::default(), new_key());
    let tunnel = start(&config(ssh.port, echo_server())).expect("tunnel");
    tunnel.probe();
    std::thread::sleep(Duration::from_millis(200));
    assert!(tunnel.check_alive().is_ok(), "a healthy tunnel survives");
    drop(ssh);
    wait_dead(&tunnel);
}

/// Server yang diam (socket mati tanpa FIN, seperti setelah aplikasi ditangguhkan).
#[test]
fn a_silent_connection_is_found_by_the_probe() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let ssh = serve(TestServer::default(), new_key());
    let frozen = Arc::new(AtomicBool::new(false));
    let relay = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let relay_port = relay.local_addr().expect("addr").port();
    let (gate, target) = (frozen.clone(), ssh.port);
    std::thread::spawn(move || {
        let (client, _) = relay.accept().expect("accept");
        let server = std::net::TcpStream::connect(("127.0.0.1", target)).expect("connect");
        for (mut from, mut to) in [
            (client.try_clone().unwrap(), server.try_clone().unwrap()),
            (server, client),
        ] {
            let gate = gate.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    if !gate.load(Ordering::SeqCst) {
                        let _ = to.write_all(&buf[..n]);
                    }
                }
            });
        }
    });
    let tunnel = start(&config(relay_port, echo_server())).expect("tunnel");
    frozen.store(true, Ordering::SeqCst);
    assert!(tunnel.check_alive().is_ok(), "nobody noticed yet");
    tunnel.probe();
    wait_dead(&tunnel);
}

#[test]
fn unreachable_server_is_named() {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .expect("port")
        .port();
    let e = error(&config(port, 1));
    assert!(
        e.contains(&format!("Could not reach the SSH server 127.0.0.1:{port}")),
        "{e}"
    );
}

#[test]
fn jump_hosts_are_parsed() {
    let hop = |user: &str, host: &str, port| Hop {
        user: user.into(),
        host: host.into(),
        port,
    };
    for (text, want) in [
        ("bastion", hop("dev", "bastion", 22)),
        ("bastion:2222", hop("dev", "bastion", 2222)),
        (
            "ops@bastion.corp.com:22",
            hop("ops", "bastion.corp.com", 22),
        ),
        ("ssh://ops@bastion", hop("ops", "bastion", 22)),
        ("[fe80::1]:2200", hop("dev", "fe80::1", 2200)),
        ("fe80::1", hop("dev", "fe80::1", 22)),
    ] {
        assert_eq!(parse_hop(text, USER), Ok(want), "{text}");
    }
    for bad in ["bastion:port", "@bastion", "ops@", "[fe80::1", "host:99999"] {
        assert!(parse_hop(bad, USER).is_err(), "{bad}");
    }
    let mut cfg = config(2200, 5432);
    cfg.ssh_jump_host = "one, ops@two:23".into();
    let all: Vec<String> = hops(&cfg).unwrap().iter().map(Hop::id).collect();
    assert_eq!(all, ["one:22", "two:23", "127.0.0.1:2200"]);
}

#[test]
fn known_key_type_is_offered_first_and_sha1_never() {
    let names = |known: Option<&str>| -> Vec<String> {
        preferred(known).key.iter().map(|a| a.to_string()).collect()
    };
    assert_eq!(names(None)[0], "ssh-ed25519");
    assert!(names(Some("ssh-rsa AAAA"))[0].starts_with("rsa-sha2-"));
    assert_eq!(
        names(Some("ecdsa-sha2-nistp384 AAAA"))[0],
        "ecdsa-sha2-nistp384"
    );
    assert!(!names(None).contains(&"ssh-rsa".to_string()));
}

/// Registry `ssh_tunnel` memperlakukan tunnel ini seperti proses `ssh`.
#[test]
fn registry_entry_reports_and_terminates() {
    let ssh = serve(TestServer::default(), new_key());
    let cfg = config(ssh.port, echo_server());
    crate::ssh_tunnel::tests_support::native_roundtrip(&cfg, assert_echoes);
}

/// OpenSSH sungguhan: semua jenis kunci, dengan dan tanpa passphrase, dan jump host.
/// Jalankan dengan `TABULAR_TEST_SSHD=1` (butuh `/usr/sbin/sshd` dan `ssh-keygen`).
#[cfg(unix)]
#[test]
fn real_sshd() {
    if std::env::var_os("TABULAR_TEST_SSHD").is_none() {
        return;
    }
    use std::process::{Command, Stdio};
    let dir = std::env::temp_dir().join(format!("tabular-sshd-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |name: &str| dir.join(name).to_string_lossy().to_string();
    let keygen = |name: &str, args: &[&str], pass: &str| {
        let ok = Command::new("ssh-keygen")
            .args(["-q", "-f", &path(name), "-N", pass])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ssh-keygen {name}");
    };
    keygen("host_ed", &["-t", "ed25519"], "");
    keygen("host_rsa", &["-t", "rsa", "-b", "3072"], "");
    let kinds: [(&str, &[&str], &str); 7] = [
        ("ed", &["-t", "ed25519"], ""),
        ("ed_pass", &["-t", "ed25519"], "open sesame"),
        ("ec256", &["-t", "ecdsa", "-b", "256"], "pass phrase"),
        ("ec521", &["-t", "ecdsa", "-b", "521"], ""),
        ("rsa", &["-t", "rsa", "-b", "3072"], "pass phrase"),
        (
            "rsa_pem",
            &["-t", "rsa", "-b", "2048", "-m", "PEM"],
            "pass phrase",
        ),
        ("rsa_pkcs8", &["-t", "rsa", "-b", "2048", "-m", "PKCS8"], ""),
    ];
    let mut authorized = String::new();
    for (name, args, pass) in kinds {
        keygen(name, args, pass);
        authorized += &std::fs::read_to_string(path(&format!("{name}.pub"))).unwrap();
    }
    std::fs::write(path("authorized"), authorized).unwrap();
    let free = || {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let port = free();
    std::fs::write(
        path("config"),
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nHostKey {}\nAuthorizedKeysFile {}\n\
             StrictModes no\nUsePAM no\nPasswordAuthentication no\nPidFile none\nMaxStartups 50\n",
            path("host_ed"),
            path("host_rsa"),
            path("authorized")
        ),
    )
    .unwrap();
    let mut sshd = Command::new("/usr/sbin/sshd")
        .args(["-D", "-e", "-f", &path("config")])
        .stderr(Stdio::from(std::fs::File::create(path("log")).unwrap()))
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < until, "sshd did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    let run = std::panic::catch_unwind(|| {
        let mut cfg = config(port, echo_server());
        cfg.ssh_username = std::env::var("USER").unwrap();
        cfg.ssh_auth_method = SshAuthMethod::Key;
        for (name, _, pass) in kinds {
            cfg.ssh_private_key = std::fs::read_to_string(path(name)).unwrap();
            cfg.ssh_password = pass.into();
            let tunnel = start(&cfg).unwrap_or_else(|e| panic!("{name}: {e}"));
            // Beberapa koneksi sekaligus, seperti pool database.
            std::thread::scope(|s| {
                for _ in 0..6 {
                    s.spawn(|| assert_echoes(tunnel.local_port()));
                }
            });
            if !pass.is_empty() {
                cfg.ssh_password = "wrong".into();
                assert!(error(&cfg).contains("passphrase"), "{name}");
                cfg.ssh_password.clear();
                assert!(
                    error(&cfg).contains("has a passphrase"),
                    "{name}: {}",
                    error(&cfg)
                );
            }
        }
        // PKCS#8 dengan PBKDF2-SHA1: ditolak dengan petunjuk, bukan "passphrase salah".
        keygen("old", &["-t", "rsa", "-m", "PKCS8"], "pass phrase");
        cfg.ssh_private_key = std::fs::read_to_string(path("old")).unwrap();
        cfg.ssh_password = "pass phrase".into();
        if let Err(e) = start(&cfg) {
            assert!(e.contains("ssh-keygen -p"), "{e}");
        }
        cfg.ssh_private_key = path("ed");
        cfg.ssh_password.clear();
        cfg.ssh_jump_host = format!("127.0.0.1:{port}");
        assert_echoes(start(&cfg).expect("jump").local_port());
        // Sidik jari sama dengan `ssh-keygen -lf`.
        let host = ssh_host_keys::host_id("127.0.0.1", port);
        let known = ssh_host_keys::known_key(&host).unwrap().unwrap();
        let out = Command::new("ssh-keygen")
            .args(["-lf", &path("host_ed.pub")])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(
            listed.contains(&ssh_host_keys::fingerprint(&known)),
            "{listed}"
        );
    });
    let _ = sshd.kill();
    let _ = sshd.wait();
    if run.is_err() {
        eprintln!(
            "{}",
            std::fs::read_to_string(path("log")).unwrap_or_default()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = run {
        std::panic::resume_unwind(e);
    }
}
