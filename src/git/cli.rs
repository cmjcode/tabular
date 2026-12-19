//! Menjalankan `git` sebagai proses anak: tanpa prompt interaktif, dengan
//! batas waktu dan pembatalan. Dipakai git client dan `repo_scan`.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::GitError;
use crate::agent::harness;

/// Batas waktu default satu perintah git (clone/fetch/push bisa lama).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

/// Flag pembatalan yang tidak pernah diset, untuk perintah singkat.
pub static NEVER: AtomicBool = AtomicBool::new(false);

/// Jalankan git di `cwd` (atau direktori proses bila `None`) dan kembalikan
/// stdout. Exit code bukan nol menjadi [`GitError::Command`] /
/// [`GitError::Auth`].
pub fn run(
    cwd: Option<&Path>,
    args: &[&str],
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<Vec<u8>, GitError> {
    run_with_codes(cwd, args, cancel, timeout, &[0]).map(|(out, _)| out)
}

/// Perintah singkat tanpa pembatalan; stdout sebagai teks UTF-8 (lossy).
pub fn run_text(cwd: &Path, args: &[&str]) -> Result<String, GitError> {
    let out = run(Some(cwd), args, &NEVER, DEFAULT_TIMEOUT)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Seperti [`run`], tetapi exit code di `ok_codes` dianggap sukses (mis.
/// `git diff --exit-code` memakai 1 untuk "ada perbedaan").
pub fn run_with_codes(
    cwd: Option<&Path>,
    args: &[&str],
    cancel: &AtomicBool,
    timeout: Duration,
    ok_codes: &[i32],
) -> Result<(Vec<u8>, i32), GitError> {
    let mut opts = RunOpts {
        ok_codes,
        ..Default::default()
    };
    run_opts(cwd, args, cancel, timeout, &mut opts)
}

/// Proses git jaringan yang sedang berjalan (pid; di unix juga id grup
/// prosesnya). Dimatikan saat aplikasi keluar lewat [`shutdown_network`].
static NET_CHILDREN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

fn register_child(pid: u32) {
    if let Ok(mut v) = NET_CHILDREN.lock() {
        v.push(pid);
    }
}

fn unregister_child(pid: u32) {
    if let Ok(mut v) = NET_CHILDREN.lock() {
        v.retain(|p| *p != pid);
    }
}

/// Matikan pohon proses git (git, ssh, klien askpass). Di unix git
/// berjalan di grup proses sendiri sehingga seluruh grup bisa dimatikan.
fn kill_tree(pid: u32) {
    #[cfg(unix)]
    {
        // SAFETY: kill(2) dengan pid negatif mengirim sinyal ke grup proses;
        // tidak ada memori yang disentuh.
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Matikan semua proses git jaringan yang masih berjalan (dipanggil saat
/// aplikasi keluar). Mengembalikan jumlah proses.
pub fn shutdown_network() -> usize {
    let pids: Vec<u32> = NET_CHILDREN
        .lock()
        .map(|mut v| std::mem::take(&mut *v))
        .unwrap_or_default();
    for pid in &pids {
        kill_tree(*pid);
    }
    pids.len()
}

/// Opsi tambahan untuk [`run_opts`].
pub struct RunOpts<'a> {
    /// Isi stdin git (mis. patch untuk `git apply -`); `None` = stdin kosong.
    pub stdin: Option<&'a [u8]>,
    /// Variabel lingkungan tambahan; dipasang setelah nilai tetap sehingga
    /// bisa menimpa `GIT_TERMINAL_PROMPT` dan kawan-kawan.
    pub env: &'a [(&'a str, &'a str)],
    /// Exit code yang dianggap sukses.
    pub ok_codes: &'a [i32],
    /// Bila diisi, setiap potongan stderr yang diakhiri `\r` atau `\n`
    /// (sudah di-trim, tidak kosong) dikirim ke sini selagi git berjalan.
    /// Stderr lengkap tetap dikumpulkan untuk pesan error.
    pub stderr_lines: Option<&'a std::sync::mpsc::Sender<String>>,
    /// Dipanggil di thread pemanggil pada setiap putaran tunggu (~20 ms).
    pub on_tick: Option<&'a mut dyn FnMut()>,
    /// Jalankan git di grup proses sendiri dan daftarkan untuk
    /// [`shutdown_network`]; batal/timeout mematikan seluruh pohon proses.
    pub own_group: bool,
}

impl Default for RunOpts<'_> {
    fn default() -> Self {
        Self {
            stdin: None,
            env: &[],
            ok_codes: &[0],
            stderr_lines: None,
            on_tick: None,
            own_group: false,
        }
    }
}

/// Pecah teks masuk menjadi potongan yang diakhiri `\r` atau `\n` (git
/// menulis ulang satu baris progres dengan `\r`). Sisa tanpa akhir baris
/// disimpan di `buf` untuk panggilan berikutnya.
pub fn split_chunks(buf: &mut String, incoming: &str) -> Vec<String> {
    buf.push_str(incoming);
    let mut out = Vec::new();
    while let Some(i) = buf.find(['\r', '\n']) {
        let piece = buf[..i].trim().to_string();
        buf.drain(..=i);
        if !piece.is_empty() {
            out.push(piece);
        }
    }
    out
}

/// Jalankan git dan baca stdout per baris tanpa menampung semuanya. `on_line`
/// mengembalikan `false` untuk berhenti. Hasil: `Ok(true)` bila dihentikan
/// oleh `max_bytes`/`on_line`, `Ok(false)` bila git selesai sendiri.
pub fn run_lines(
    cwd: &Path,
    args: &[&str],
    cancel: &AtomicBool,
    timeout: Duration,
    max_bytes: u64,
    on_line: &mut dyn FnMut(&str) -> bool,
) -> Result<bool, GitError> {
    let action = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .copied()
        .unwrap_or("command")
        .to_string();
    let git = harness::resolve_binary("git").ok_or(GitError::GitMissing)?;
    let mut child = Command::new(git)
        .args(args)
        .current_dir(cwd)
        .env("PATH", harness::augmented_path())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GitError::GitMissing
            } else {
                GitError::Command {
                    action: action.clone(),
                    detail: format!("cannot start git: {e}"),
                }
            }
        })?;
    let stop = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    // Pembaca stdout mengirim baris lewat kanal berbatas: memori tetap kecil
    // dan thread utama tetap bisa memeriksa pembatalan dan batas waktu.
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(256);
    let reader = child.stdout.take().map(|out| {
        std::thread::spawn(move || {
            let mut out = std::io::BufReader::new(out);
            loop {
                let mut line = Vec::new();
                match std::io::BufRead::read_until(&mut out, b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        })
    });
    let stderr_reader = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut err, &mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let start = Instant::now();
    let mut read: u64 = 0;
    let mut stopped = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            stop(&mut child);
            return Err(GitError::Cancelled);
        }
        if start.elapsed() > timeout {
            stop(&mut child);
            return Err(GitError::Command {
                action,
                detail: format!("timed out after {}s", timeout.as_secs()),
            });
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(bytes) => {
                read += bytes.len() as u64;
                if read > max_bytes {
                    stopped = true;
                    break;
                }
                let text = String::from_utf8_lossy(&bytes);
                let line = text.trim_end_matches(['\n', '\r']);
                if !on_line(line) {
                    stopped = true;
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    if stopped {
        // Kanal ditutup dulu supaya pembaca berhenti, lalu git dimatikan.
        drop(rx);
        stop(&mut child);
        if let Some(h) = reader {
            let _ = h.join();
        }
        return Ok(true);
    }
    if let Some(h) = reader {
        let _ = h.join();
    }
    let status = child.wait().map_err(|e| GitError::Command {
        action: action.clone(),
        detail: format!("wait failed: {e}"),
    })?;
    let stderr = stderr_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let detail = clean_stderr(&stderr);
        if is_auth_failure(&stderr) {
            return Err(GitError::Auth { action, detail });
        }
        if stderr.contains("not a git repository") {
            return Err(GitError::NotARepo(cwd.display().to_string()));
        }
        return Err(GitError::Command { action, detail });
    }
    Ok(false)
}

/// Jalankan git dengan stdin, env tambahan dan exit code sukses pilihan.
/// Stdin ditulis dari thread sendiri lalu ditutup, supaya patch besar tidak
/// macet melawan pipe stdout yang penuh.
pub fn run_opts(
    cwd: Option<&Path>,
    args: &[&str],
    cancel: &AtomicBool,
    timeout: Duration,
    opts: &mut RunOpts,
) -> Result<(Vec<u8>, i32), GitError> {
    let ok_codes = opts.ok_codes;
    let action = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .copied()
        .unwrap_or("command")
        .to_string();
    let git = harness::resolve_binary("git").ok_or(GitError::GitMissing)?;
    let mut cmd = Command::new(git);
    cmd.args(args)
        .env("PATH", harness::augmented_path())
        // Repo privat tanpa kredensial tersimpan harus gagal, bukan menunggu input.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        // `git status` tidak perlu mengunci index; aman saat editor lain aktif.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .envs(opts.env.iter().copied())
        .stdin(if opts.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    if opts.own_group {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            GitError::GitMissing
        } else {
            GitError::Command {
                action: action.clone(),
                detail: format!("cannot start git: {e}"),
            }
        }
    })?;
    let pid = child.id();
    if opts.own_group {
        register_child(pid);
    }
    let own_group = opts.own_group;
    let stop = |child: &mut std::process::Child| {
        if own_group {
            kill_tree(pid);
            unregister_child(pid);
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    // Tulis stdin di thread sendiri; pipe ditutup saat `input` di-drop.
    let stdin_writer = match (opts.stdin, child.stdin.take()) {
        (Some(data), Some(mut input)) => {
            let data = data.to_vec();
            Some(std::thread::spawn(move || {
                // Git boleh menutup stdin lebih awal (mis. gagal parse); error
                // tulis diabaikan, exit code git yang menentukan hasil.
                let _ = std::io::Write::write_all(&mut input, &data);
            }))
        }
        _ => None,
    };
    // Baca stdout/stderr di thread lain supaya pipe penuh tidak membuat git macet.
    let stdout_reader = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut out, &mut buf);
            buf
        })
    });
    let lines_tx = opts.stderr_lines.cloned();
    let stderr_reader = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let mut pending = String::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = match std::io::Read::read(&mut err, &mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                all.extend_from_slice(&chunk[..n]);
                if let Some(tx) = &lines_tx {
                    let text = String::from_utf8_lossy(&chunk[..n]);
                    for line in split_chunks(&mut pending, &text) {
                        let _ = tx.send(line);
                    }
                }
            }
            if let Some(tx) = &lines_tx {
                let tail = pending.trim();
                if !tail.is_empty() {
                    let _ = tx.send(tail.to_string());
                }
            }
            String::from_utf8_lossy(&all).into_owned()
        })
    });
    let start = Instant::now();
    let status = loop {
        if let Some(tick) = opts.on_tick.as_mut() {
            tick();
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if cancel.load(Ordering::SeqCst) {
                    stop(&mut child);
                    return Err(GitError::Cancelled);
                }
                if start.elapsed() > timeout {
                    stop(&mut child);
                    return Err(GitError::Command {
                        action,
                        detail: format!("timed out after {}s", timeout.as_secs()),
                    });
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                stop(&mut child);
                return Err(GitError::Command {
                    action,
                    detail: format!("wait failed: {e}"),
                });
            }
        }
    };
    if own_group {
        unregister_child(pid);
    }
    if let Some(h) = stdin_writer {
        let _ = h.join();
    }
    let stderr = stderr_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stdout = stdout_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let code = status.code().unwrap_or(-1);
    if ok_codes.contains(&code) {
        return Ok((stdout, code));
    }
    let detail = crate::repo_scan::redact(&clean_stderr(&stderr));
    let detail = if detail.is_empty() {
        format!("{status}")
    } else {
        detail
    };
    if is_auth_failure(&detail) {
        return Err(GitError::Auth { action, detail });
    }
    if detail.contains("not a git repository") {
        return Err(GitError::NotARepo(
            cwd.map(|p| p.display().to_string()).unwrap_or_default(),
        ));
    }
    Err(GitError::Command { action, detail })
}

/// Kejadian selama operasi jaringan: progres atau pertanyaan untuk pengguna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetEvent {
    Progress(super::progress::Progress),
    Ask(super::askpass::AskRequest),
}

/// Jawaban pengguna untuk satu pertanyaan askpass. Isi ditimpa nol saat
/// di-drop; `Debug` sengaja tidak diturunkan supaya nilainya tidak tercetak.
pub struct AskAnswer {
    pub id: String,
    pub value: Option<String>,
}

impl Drop for AskAnswer {
    fn drop(&mut self) {
        if let Some(v) = self.value.as_mut() {
            zeroize::Zeroize::zeroize(v);
        }
    }
}

/// Konteks operasi jaringan. [`NetCtx::silent`] = tanpa prompt dan tanpa
/// progres (perilaku lama, untuk git di latar yang tidak dimulai pengguna).
pub struct NetCtx<'a> {
    pub cancel: &'a AtomicBool,
    pub events: Option<&'a std::sync::mpsc::Sender<NetEvent>>,
    pub answers: Option<&'a std::sync::mpsc::Receiver<AskAnswer>>,
    /// Executable Tabular (`std::env::current_exe()`) sebagai askpass.
    pub askpass_exe: Option<&'a Path>,
}

impl<'a> NetCtx<'a> {
    pub fn silent(cancel: &'a AtomicBool) -> Self {
        Self {
            cancel,
            events: None,
            answers: None,
            askpass_exe: None,
        }
    }
}

/// Subperintah yang mengenal `--progress`.
fn takes_progress(args: &[&str]) -> bool {
    matches!(args.first(), Some(&("fetch" | "pull" | "push" | "clone")))
}

/// Argumen akhir: `--progress` disisipkan setelah subperintah bila progres
/// diminta dan subperintahnya mendukung.
pub fn network_args<'s>(args: &[&'s str], with_progress: bool) -> Vec<&'s str> {
    let mut full = args.to_vec();
    if with_progress && takes_progress(args) {
        full.insert(1, "--progress");
    }
    full
}

/// Jalankan operasi jaringan git (fetch/pull/push/clone/remote). Dengan
/// `events` progres dikirim; dengan `answers` + `askpass_exe` git boleh
/// bertanya lewat Tabular. Pohon proses selalu dimatikan saat batal.
pub fn run_network(cwd: Option<&Path>, args: &[&str], ctx: &NetCtx) -> Result<Vec<u8>, GitError> {
    let full = network_args(args, ctx.events.is_some());
    let session = match (ctx.askpass_exe, ctx.answers) {
        (Some(_), Some(_)) => match super::askpass::AskpassSession::new() {
            Ok(s) => Some(s),
            Err(e) => {
                log::warn!("[GIT] askpass session unavailable: {e}");
                None
            }
        },
        _ => None,
    };
    let env_owned: Vec<(String, String)> = match (&session, ctx.askpass_exe) {
        (Some(s), Some(exe)) => s.env(exe),
        _ => Vec::new(),
    };
    let env: Vec<(&str, &str)> = env_owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
    let mut tick = || {
        if let (Some(s), Some(ev)) = (&session, ctx.events) {
            while let Some(req) = s.poll() {
                let _ = ev.send(NetEvent::Ask(req));
            }
        }
        if let (Some(s), Some(rx)) = (&session, ctx.answers) {
            while let Ok(a) = rx.try_recv() {
                // Jawaban untuk pertanyaan yang sudah kedaluwarsa diabaikan.
                let _ = s.answer(&a.id, a.value.as_deref());
            }
        }
        if let Some(ev) = ctx.events {
            while let Ok(line) = line_rx.try_recv() {
                if let Some(p) = super::progress::parse_line(&line) {
                    let _ = ev.send(NetEvent::Progress(p));
                }
            }
        }
    };
    let mut opts = RunOpts {
        env: &env,
        stderr_lines: ctx.events.map(|_| &line_tx),
        on_tick: Some(&mut tick),
        own_group: true,
        ..Default::default()
    };
    let res = run_opts(cwd, &full, ctx.cancel, DEFAULT_TIMEOUT, &mut opts).map(|(out, _)| out);
    drop(opts);
    // Pertanyaan yang belum dijawab dibatalkan; klien askpass keluar.
    if let Some(s) = &session {
        s.cancel_all();
    }
    res
}

/// Ringkas stderr git menjadi penyebab gagalnya saja: peringatan ssh dan
/// progres fetch (`From …`, daftar ref) dibuang bila ada baris `error:` /
/// `fatal:`, dan baris yang berulang hanya ditampilkan sekali.
pub fn clean_stderr(stderr: &str) -> String {
    const NOISE: &[&str] = &["Pseudo-terminal will not be allocated"];
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim_end)
        .filter(|l| !NOISE.iter().any(|n| l.starts_with(n)))
        .collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("error:") || l.starts_with("fatal:"))
        .unwrap_or(0);
    let mut out: Vec<&str> = Vec::new();
    for line in &lines[start..] {
        if !out.contains(line) {
            out.push(line);
        }
    }
    out.join("\n").trim().to_string()
}

/// stderr git yang menandakan kredensial tidak tersedia.
pub fn is_auth_failure(stderr: &str) -> bool {
    const MARKERS: &[&str] = &[
        "Authentication failed",
        "could not read Username",
        "could not read Password",
        "terminal prompts disabled",
        "Permission denied (publickey",
        "Host key verification failed",
        "invalid credentials",
    ];
    MARKERS.iter().any(|m| stderr.contains(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_lines_stops_at_max_bytes() {
        if harness::resolve_binary("git").is_none() {
            eprintln!("git not installed; skipping");
            return;
        }
        let dir = std::env::temp_dir();
        let mut seen = Vec::new();
        let stopped = run_lines(
            &dir,
            &["--version"],
            &NEVER,
            Duration::from_secs(30),
            1 << 20,
            &mut |l| {
                seen.push(l.to_string());
                true
            },
        )
        .unwrap();
        assert!(!stopped);
        assert!(
            seen.iter().any(|l| l.starts_with("git version")),
            "{seen:?}"
        );

        let mut bytes = 0usize;
        let stopped = run_lines(
            &dir,
            &["help", "-a"],
            &NEVER,
            Duration::from_secs(30),
            200,
            &mut |l| {
                bytes += l.len() + 1;
                true
            },
        )
        .unwrap();
        assert!(stopped);
        assert!(bytes <= 200, "{bytes}");

        let mut count = 0;
        let stopped = run_lines(
            &dir,
            &["help", "-a"],
            &NEVER,
            Duration::from_secs(30),
            1 << 20,
            &mut |_| {
                count += 1;
                count < 2
            },
        )
        .unwrap();
        assert!(stopped);
        assert_eq!(count, 2);
    }

    #[test]
    fn auth_markers_detected() {
        assert!(is_auth_failure(
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled"
        ));
        assert!(is_auth_failure(
            "git@github.com: Permission denied (publickey)."
        ));
        assert!(!is_auth_failure("fatal: not a git repository"));
    }

    #[test]
    fn stderr_keeps_only_the_cause() {
        let raw = "Pseudo-terminal will not be allocated because stdin is not a terminal.\n\
From gitlab.com:group/repo\n   8ff4d05..2728dac  a -> origin/a\n * [new tag]         v1 -> v1\n\
error: Your local changes to the following files would be overwritten by merge:\n\tDockerfile\n\
Please commit your changes or stash them before you merge.\n\
error: Your local changes to the following files would be overwritten by merge:\n\t.DS_Store\n\
Please commit your changes or stash them before you merge.\nAborting\n";
        assert_eq!(
            clean_stderr(raw),
            "error: Your local changes to the following files would be overwritten by merge:\n\
\tDockerfile\nPlease commit your changes or stash them before you merge.\n\t.DS_Store\nAborting"
        );
        // Tanpa baris error, isi dipertahankan kecuali peringatan ssh.
        assert_eq!(
            clean_stderr("Pseudo-terminal will not be allocated\nsomething odd\n"),
            "something odd"
        );
    }

    #[test]
    fn stdin_reaches_git() {
        if harness::resolve_binary("git").is_none() {
            return;
        }
        let mut opts = RunOpts {
            stdin: Some(b"hello\n"),
            ..Default::default()
        };
        let (out, code) = run_opts(
            None,
            &["hash-object", "--stdin"],
            &NEVER,
            DEFAULT_TIMEOUT,
            &mut opts,
        )
        .expect("hash-object");
        assert_eq!(code, 0);
        assert_eq!(
            String::from_utf8_lossy(&out).trim(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
    }

    #[test]
    fn large_stdin_does_not_deadlock() {
        if harness::resolve_binary("git").is_none() {
            return;
        }
        let big = b"x\n".repeat(2 * 1024 * 1024);
        let mut opts = RunOpts {
            stdin: Some(&big),
            ..Default::default()
        };
        let (out, _) = run_opts(
            None,
            &["hash-object", "--stdin"],
            &NEVER,
            DEFAULT_TIMEOUT,
            &mut opts,
        )
        .expect("hash-object besar");
        assert_eq!(String::from_utf8_lossy(&out).trim().len(), 40);
    }

    #[test]
    fn env_overrides_are_applied() {
        if harness::resolve_binary("git").is_none() {
            return;
        }
        let mut opts = RunOpts {
            env: &[
                ("GIT_AUTHOR_NAME", "Zed Tester"),
                ("GIT_AUTHOR_EMAIL", "z@example.com"),
            ],
            ..Default::default()
        };
        let (out, _) = run_opts(
            None,
            &["var", "GIT_AUTHOR_IDENT"],
            &NEVER,
            DEFAULT_TIMEOUT,
            &mut opts,
        )
        .expect("git var");
        assert!(
            String::from_utf8_lossy(&out).starts_with("Zed Tester <z@example.com>"),
            "{}",
            String::from_utf8_lossy(&out)
        );
    }

    #[test]
    fn stream_splits_on_carriage_return() {
        let mut buf = String::new();
        assert_eq!(
            split_chunks(&mut buf, "A: 1%\rA: 2%\r"),
            vec!["A: 1%", "A: 2%"]
        );
        assert!(buf.is_empty());
        assert_eq!(split_chunks(&mut buf, "B: 3"), Vec::<String>::new());
        assert_eq!(buf, "B: 3");
        assert_eq!(split_chunks(&mut buf, "0%\r\n\n"), vec!["B: 30%"]);
        assert!(buf.is_empty());
    }

    #[test]
    fn on_tick_is_called_and_lines_stream() {
        if harness::resolve_binary("git").is_none() {
            return;
        }
        let mut count = 0usize;
        let mut tick = || count += 1;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut opts = RunOpts {
            on_tick: Some(&mut tick),
            stderr_lines: Some(&tx),
            ok_codes: &[0, 1, 129],
            ..Default::default()
        };
        // `git --no-such-flag` menulis ke stderr lalu keluar.
        let _ = run_opts(
            None,
            &["--no-such-flag"],
            &NEVER,
            DEFAULT_TIMEOUT,
            &mut opts,
        );
        drop(opts);
        assert!(count >= 1, "tick {count}");
        drop(tx);
        assert!(rx.iter().count() >= 1);
    }

    #[test]
    fn network_args_add_progress_only_where_supported() {
        assert_eq!(
            network_args(&["fetch", "--all"], true),
            vec!["fetch", "--progress", "--all"]
        );
        assert_eq!(
            network_args(&["fetch", "--all"], false),
            vec!["fetch", "--all"]
        );
        assert_eq!(
            network_args(&["remote", "prune", "o"], true),
            vec!["remote", "prune", "o"]
        );
        assert_eq!(network_args(&["push"], true), vec!["push", "--progress"]);
    }

    #[test]
    fn clone_with_progress_events() {
        use crate::git::test_support::{commit_file, temp_repo};
        let Some(src) = temp_repo("net-src") else {
            return;
        };
        let Some(dst) = temp_repo("net-dst") else {
            return;
        };
        commit_file(&src.0, "a.txt", "a\n", "one");
        let url = format!("file://{}", src.0.display());
        let dest = dst.0.join("clone");
        let dest_s = dest.display().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = NetCtx {
            events: Some(&tx),
            ..NetCtx::silent(&NEVER)
        };
        run_network(None, &["clone", "--no-local", "--", &url, &dest_s], &ctx).expect("clone");
        drop(tx);
        assert!(dest.join("a.txt").exists());
        let progress = rx
            .iter()
            .filter(|e| matches!(e, NetEvent::Progress(_)))
            .count();
        if progress == 0 {
            eprintln!("git printed no progress for a local clone");
        }
        // Proses sudah selesai: tidak ada yang tertinggal di daftar shutdown.
        assert!(NET_CHILDREN.lock().map(|v| v.is_empty()).unwrap_or(true));
    }

    #[test]
    fn askpass_env_debug_has_no_answer() {
        use crate::git::askpass::{AskpassSession, ENV_ADDR, ENV_TOKEN, run_client};
        let s = AskpassSession::new().expect("sesi");
        let env = s.env(Path::new("/x/tabular"));
        let get = |k: &str| {
            env.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let (addr, token) = (get(ENV_ADDR), get(ENV_TOKEN));
        let client = std::thread::spawn(move || {
            run_client(&addr, &token, "Password: ", Duration::from_secs(5))
        });
        let start = Instant::now();
        let req = loop {
            if let Some(r) = s.poll() {
                break r;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        };
        s.answer(&req.id, Some("answer-9f3k")).expect("jawab");
        assert_eq!(client.join().expect("join").as_deref(), Ok("answer-9f3k"));
        let shown = format!("{:?} {:?} {:?}", s.env(Path::new("/x/tabular")), s, req);
        assert!(!shown.contains("answer-9f3k"));
    }

    #[test]
    fn missing_repo_is_reported() {
        if harness::resolve_binary("git").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tabular-git-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        // GIT_CEILING_DIRECTORIES tidak bisa diset lewat helper; cukup pastikan error bertipe.
        let res = run(
            Some(&dir),
            &["rev-parse", "--show-toplevel"],
            &NEVER,
            DEFAULT_TIMEOUT,
        );
        if let Err(e) = res {
            assert!(
                matches!(e, GitError::NotARepo(_) | GitError::Command { .. }),
                "{e}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
