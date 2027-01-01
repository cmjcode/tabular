//! Klien SSH melawan server sungguhan (`test_server`) di 127.0.0.1.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::test_server::{PASSWORD, TempDir, TestServer, ask_with, new_key};
use super::*;
use crate::terminal::session::{SessionStatus, TerminalSession};

const LONG: Duration = Duration::from_secs(10);

async fn open(s: &TestServer, known: &TempDir) -> Result<SshConn, SshError> {
    let (ask, _) = ask_with(true, &[]);
    connect(s.target(), known.path().to_path_buf(), ask).await
}

fn error_of(r: Result<SshConn, SshError>) -> SshError {
    r.err().expect("connection should fail")
}

#[tokio::test]
async fn exec_returns_code_and_output() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let conn = open(&s, &known).await.expect("connect");
    let go = AtomicBool::new(false);
    let out = conn
        .exec("printf hi; printf bad >&2; exit 3", None, &go, LONG)
        .await
        .expect("exec");
    assert_eq!(
        out,
        ExecOutput {
            code: Some(3),
            stdout: "hi".into(),
            stderr: "bad".into(),
            truncated: false
        }
    );
    let out = conn
        .exec("cat", Some("isi é\n".as_bytes()), &go, LONG)
        .await
        .expect("exec");
    assert!(out.success());
    assert_eq!(out.stdout, "isi é\n");
}

#[tokio::test]
async fn exec_output_is_capped() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let conn = open(&s, &known).await.expect("connect");
    let out = conn
        .exec(
            "head -c 3000000 /dev/zero | tr '\\0' x",
            None,
            &AtomicBool::new(false),
            LONG,
        )
        .await
        .expect("exec");
    assert!(out.truncated && out.success());
    assert_eq!(out.stdout.len(), 1024 * 1024);
}

#[tokio::test]
async fn exec_times_out_and_cancels() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let conn = open(&s, &known).await.expect("connect");
    let go = AtomicBool::new(false);
    let r = conn
        .exec("sleep 5", None, &go, Duration::from_millis(200))
        .await;
    assert!(matches!(r, Err(SshError::Timeout(_))), "{r:?}");
    let (r, ()) = tokio::join!(conn.exec("sleep 5", None, &go, LONG), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        go.store(true, Ordering::SeqCst);
    });
    assert_eq!(r, Err(SshError::Cancelled));
}

#[tokio::test]
async fn host_key_is_asked_once_then_remembered() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let (ask, log) = ask_with(true, &[]);
    for _ in 0..2 {
        connect(s.target(), known.path().to_path_buf(), ask.clone())
            .await
            .expect("connect");
    }
    let seen = log.lock().expect("lock").clone();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].starts_with("SHA256:"), "{seen:?}");
}

#[tokio::test]
async fn refused_or_changed_host_key_stops_before_login() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let (no, _) = ask_with(false, &[]);
    let e = error_of(connect(s.target(), known.path().to_path_buf(), no).await);
    assert_eq!(e, SshError::HostKeyRejected("127.0.0.1".into()));
    // Kunci tersimpan berbeda: ditolak tanpa bertanya.
    let other = new_key().public_key().to_openssh().expect("key");
    let file = known.path().join(crate::ssh_host_keys::FILE_NAME);
    let id = crate::ssh_host_keys::host_id("127.0.0.1", s.port);
    crate::ssh_host_keys::trust_in(&file, &id, &other).expect("trust");
    let (yes, log) = ask_with(true, &[]);
    let e = error_of(connect(s.target(), known.path().to_path_buf(), yes).await);
    assert!(matches!(e, SshError::HostKeyChanged { .. }), "{e}");
    assert!(log.lock().expect("lock").is_empty());
}

#[tokio::test]
async fn wrong_password_is_auth_error() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let (ask, _) = ask_with(true, &[]);
    let target = s.target_with(SshAuth::Password("s3cret-typo".to_string().into()));
    let e = error_of(connect(target, known.path().to_path_buf(), ask).await);
    assert_eq!(e, SshError::Auth("127.0.0.1".into()));
    assert!(!e.to_string().contains("s3cret"));
}

#[tokio::test]
async fn unreachable_host_is_connect_error() {
    let known = TempDir::new();
    let (ask, _) = ask_with(true, &[]);
    let target = SshTarget {
        host: "127.0.0.1".into(),
        port: 1,
        username: "ann".into(),
        auth: SshAuth::Password(PASSWORD.to_string().into()),
    };
    let e = error_of(connect(target, known.path().to_path_buf(), ask).await);
    assert!(matches!(e, SshError::Connect { .. }), "{e}");
}

#[tokio::test]
async fn encrypted_key_asks_for_its_passphrase() {
    use russh::keys::ssh_key::LineEnding;
    let key = new_key();
    let (s, known) = (
        TestServer::start(new_key(), Some(&key)).await,
        TempDir::new(),
    );
    let pem = key
        .encrypt(&mut rand::rng(), "open sesame")
        .expect("encrypt")
        .to_openssh(LineEnding::LF)
        .expect("pem");
    let with = |passphrase: Option<&str>| {
        s.target_with(SshAuth::Key {
            pem: pem.to_string().into(),
            passphrase: passphrase.map(|p| p.to_string().into()),
        })
    };
    let target = || with(None);
    let (ask, log) = ask_with(true, &["wrong", "open sesame"]);
    connect(target(), known.path().to_path_buf(), ask)
        .await
        .expect("connect");
    assert_eq!(
        log.lock().expect("lock")[1..],
        ["passphrase retry=false", "passphrase retry=true"]
    );
    // Passphrase dari profil dipakai tanpa bertanya; yang salah ditanyakan.
    let (ask, log) = ask_with(true, &["open sesame"]);
    connect(
        with(Some("open sesame")),
        known.path().to_path_buf(),
        ask.clone(),
    )
    .await
    .expect("saved passphrase");
    assert!(log.lock().expect("lock").is_empty());
    connect(with(Some("stale")), known.path().to_path_buf(), ask)
        .await
        .expect("asked");
    assert_eq!(log.lock().expect("lock").len(), 1);
    // Dialog dibatalkan.
    let (ask, _) = ask_with(true, &[]);
    let e = error_of(connect(target(), known.path().to_path_buf(), ask).await);
    assert_eq!(e, SshError::Cancelled);
}

/// Sesi terminal di atas server tes.
fn terminal(s: &TestServer, known: &TempDir, command: &str) -> TerminalSession {
    let (ask, _) = ask_with(true, &[]);
    let (target, dir) = (s.target(), known.path().to_path_buf());
    TerminalSession::with_backend(24, 80, Box::new(|| {}), |feed, rows, cols| {
        let conn = async move { connect(target, dir, ask).await.map(Arc::new) };
        Ok(spawn_terminal(
            conn,
            Some(command.to_string()),
            rows,
            cols,
            feed,
        ))
    })
    .expect("session")
}

async fn until(mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + LONG;
    while Instant::now() < end {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    f()
}

#[tokio::test]
async fn shell_echo_roundtrip_and_resize() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let mut term = terminal(&s, &known, "read a; echo got:$a; read b; exit 7");
    // Ditulis sebelum tersambung: ditahan, lalu dikirim.
    term.write(b"halo\n".to_vec());
    term.resize(30, 100);
    assert!(until(|| term.with_screen(|x| x.contents().contains("got:halo"))).await);
    term.resize(40, 120);
    let sizes = s.sizes.clone();
    assert!(until(|| sizes.lock().expect("lock").last() == Some(&(120, 40))).await);
    assert_eq!(sizes.lock().expect("lock")[0], (100, 30));
    assert_eq!(*term.poll_status(), SessionStatus::Running);
    term.write(b"x\n".to_vec());
    assert!(until(|| *term.poll_status() == SessionStatus::Exited(Some(7))).await);
}

#[tokio::test]
async fn big_paste_while_output_flows_does_not_deadlock() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let mut term = terminal(&s, &known, "head -c 6000000 | wc -c; exit 0");
    let chunk = vec![b'x'; 1_000_000];
    for _ in 0..6 {
        term.write(chunk.clone());
    }
    assert!(until(|| *term.poll_status() == SessionStatus::Exited(Some(0))).await);
    assert!(term.with_screen(|x| x.contents().contains("6000000")));
}

#[tokio::test]
async fn lost_connection_is_reported() {
    let known = TempDir::new();
    let s = TestServer::start(new_key(), None).await;
    let mut term = terminal(&s, &known, "echo ready; sleep 30");
    assert!(until(|| term.with_screen(|x| x.contents().contains("ready"))).await);
    drop(s);
    assert!(until(|| *term.poll_status() == SessionStatus::Disconnected).await);
    assert_eq!(term.end_message().as_deref(), Some("Connection lost"));
}

#[tokio::test]
async fn failed_login_ends_the_terminal_with_the_reason() {
    let (s, known) = (TestServer::start(new_key(), None).await, TempDir::new());
    let (ask, _) = ask_with(true, &[]);
    let target = s.target_with(SshAuth::Password("no".to_string().into()));
    let dir = known.path().to_path_buf();
    let repaints = Arc::new(Mutex::new(0));
    let n = repaints.clone();
    let mut term = TerminalSession::with_backend(
        24,
        80,
        Box::new(move || *n.lock().expect("lock") += 1),
        |feed, r, c| {
            let conn = async move { connect(target, dir, ask).await.map(Arc::new) };
            Ok(spawn_terminal(conn, None, r, c, feed))
        },
    )
    .expect("session");
    assert!(until(|| *term.poll_status() == SessionStatus::Disconnected).await);
    assert!(term.end_message().expect("reason").contains("refused"));
    assert!(until(|| *repaints.lock().expect("lock") > 0).await);
}
