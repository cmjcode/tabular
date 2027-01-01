//! Backend PTY lokal: proses shell anak, thread pembaca yang mengisi parser
//! lewat [`SessionFeed`], dan thread penulis yang menerima byte input lewat
//! channel (thread UI tidak pernah menunggu PTY).
//!
//! Proses anak dimiliki aplikasi: `kill`, `Drop` sesi, dan [`shutdown_all`]
//! (saat quit) mematikannya lalu menunggu (`wait`) supaya tidak ada zombie.

use std::io::{Read, Write};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, Weak};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::session::{SessionFeed, SessionStatus, TermBackend, TerminalSession};
use super::{LaunchSpec, TerminalError};

/// Ukuran buffer baca PTY; satu baca bisa memuat banyak output sekaligus.
const READ_BUFFER: usize = 64 * 1024;
/// Batas waktu thread pembaca memanen proses setelah EOF.
const REAP_AFTER_EOF: std::time::Duration = std::time::Duration::from_secs(5);

type SharedChild = Arc<Mutex<Box<dyn Child + Send + Sync>>>;

/// Semua proses anak yang masih hidup, untuk [`shutdown_all`] saat quit.
static REGISTRY: Mutex<Vec<Weak<Mutex<Box<dyn Child + Send + Sync>>>>> = Mutex::new(Vec::new());

struct PtyBackend {
    master: Box<dyn MasterPty + Send>,
    tx: Sender<Vec<u8>>,
    child: SharedChild,
}

fn exit_code(status: &portable_pty::ExitStatus) -> Option<i32> {
    if status.signal().is_some() {
        None
    } else {
        i32::try_from(status.exit_code()).ok()
    }
}

/// Matikan lalu tunggu proses (tidak meninggalkan zombie). Bisa memblok
/// sampai ~250 ms (SIGHUP lalu SIGKILL), jadi dipanggil dari thread sendiri
/// kecuali saat quit.
fn kill_and_reap(child: &SharedChild) {
    let Ok(mut c) = child.lock() else {
        return;
    };
    if matches!(c.try_wait(), Ok(Some(_))) {
        return;
    }
    if let Err(e) = c.kill() {
        log::debug!("[TERMINAL] kill: {e}");
    }
    if let Err(e) = c.wait() {
        log::debug!("[TERMINAL] wait: {e}");
    }
}

impl TerminalSession {
    /// Jalankan program `spec` di PTY lokal.
    pub fn spawn(
        spec: &LaunchSpec,
        rows: u16,
        cols: u16,
        on_output: Box<dyn Fn() + Send>,
    ) -> Result<Self, TerminalError> {
        Self::with_backend(rows, cols, on_output, |feed, rows, cols| {
            PtyBackend::start(spec, rows, cols, feed)
        })
    }
}

impl PtyBackend {
    fn start(
        spec: &LaunchSpec,
        rows: u16,
        cols: u16,
        feed: SessionFeed,
    ) -> Result<Box<dyn TermBackend>, TerminalError> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&spec.cwd);
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| TerminalError::Spawn {
                shell: spec.program.clone(),
                reason: e.to_string(),
            })?;
        // Slave hanya dipegang anak; bila tetap dibuka di sini, pembaca tidak
        // pernah mendapat EOF setelah shell keluar.
        drop(pair.slave);
        let master = pair.master;
        let mut reader = master
            .try_clone_reader()
            .map_err(|e| TerminalError::Pty(e.to_string()))?;
        let mut writer = master
            .take_writer()
            .map_err(|e| TerminalError::Pty(e.to_string()))?;

        let child: SharedChild = Arc::new(Mutex::new(child));
        // Thread pembaca: selesai sendiri saat EOF, galat, atau sesi ditutup.
        // Setelah EOF ia juga memanen proses supaya tidak ada zombie walau
        // panel tersembunyi dan `poll_status` tidak dipanggil.
        {
            let child = Arc::clone(&child);
            std::thread::Builder::new()
                .name("terminal-reader".into())
                .spawn(move || {
                    let mut buf = vec![0u8; READ_BUFFER];
                    while let Ok(n) = reader.read(&mut buf) {
                        if n == 0 || !feed.feed(&buf[..n]) {
                            break;
                        }
                    }
                    reap_after_eof(&child);
                    feed.finished();
                })
                .map_err(|e| TerminalError::Pty(e.to_string()))?;
        }

        // Thread penulis: selesai saat channel ditutup (sesi di-drop).
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name("terminal-writer".into())
            .spawn(move || {
                for bytes in rx {
                    if writer
                        .write_all(&bytes)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|e| TerminalError::Pty(e.to_string()))?;

        if let Ok(mut reg) = REGISTRY.lock() {
            reg.retain(|w| w.strong_count() > 0);
            reg.push(Arc::downgrade(&child));
        }
        Ok(Box::new(PtyBackend { master, tx, child }))
    }

    /// Kirim SIGHUP ke grup proses foreground PTY (mis. `sleep` atau `vim`
    /// yang dijalankan shell), seperti terminal yang ditutup.
    fn hangup_foreground(&self) {
        #[cfg(unix)]
        if let Some(pgid) = self.master.process_group_leader() {
            // SAFETY: getpgrp/killpg hanya membaca/mengirim sinyal, tanpa
            // memori bersama. Grup milik aplikasi sendiri tidak pernah disinyal.
            unsafe {
                if pgid > 0 && pgid != libc::getpgrp() {
                    libc::killpg(pgid, libc::SIGHUP);
                }
            }
        }
    }
}

impl TermBackend for PtyBackend {
    fn write(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(bytes);
    }

    fn resize(&self, rows: u16, cols: u16) {
        if let Err(e) = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            log::debug!("[TERMINAL] resize: {e}");
        }
    }

    /// `try_wait` juga memanen proses yang keluar.
    fn poll_exit(&mut self) -> Option<SessionStatus> {
        // Bila kunci dipegang thread `kill`, proses belum selesai dipanen.
        let mut c = self.child.try_lock().ok()?;
        match c.try_wait() {
            Ok(Some(st)) => Some(SessionStatus::Exited(exit_code(&st))),
            _ => None,
        }
    }

    /// Hentikan shell di thread terpisah (SIGHUP, lalu SIGKILL bila perlu).
    fn kill(&mut self) {
        self.hangup_foreground();
        let child = Arc::clone(&self.child);
        let spawned = std::thread::Builder::new()
            .name("terminal-kill".into())
            .spawn(move || kill_and_reap(&child));
        if spawned.is_err() {
            kill_and_reap(&self.child);
        }
    }
}

/// Panen proses setelah PTY EOF tanpa memegang kunci lama: `try_wait`
/// berulang sampai [`REAP_AFTER_EOF`]. Status keluar tetap tersimpan di
/// `Child`, jadi `poll_status` masih bisa membacanya.
fn reap_after_eof(child: &SharedChild) {
    let end = std::time::Instant::now() + REAP_AFTER_EOF;
    while std::time::Instant::now() < end {
        if let Ok(mut c) = child.lock() {
            if !matches!(c.try_wait(), Ok(None)) {
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Matikan semua shell yang masih hidup (dipanggil saat quit). Memblok
/// sampai semuanya dipanen; dikerjakan paralel supaya total tetap singkat.
/// Mengembalikan jumlah proses yang dimatikan.
pub fn shutdown_all() -> usize {
    let children: Vec<SharedChild> = REGISTRY
        .lock()
        .map(|mut reg| {
            let live = reg.iter().filter_map(Weak::upgrade).collect();
            reg.clear();
            live
        })
        .unwrap_or_default();
    let count = children.len();
    let handles: Vec<_> = children
        .into_iter()
        .map(|c| std::thread::spawn(move || kill_and_reap(&c)))
        .collect();
    for h in handles {
        let _ = h.join();
    }
    count
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn spec(program: &str, args: &[&str]) -> LaunchSpec {
        LaunchSpec {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: std::env::temp_dir(),
            env: vec![("TERM".into(), "xterm-256color".into())],
            title: "test".into(),
        }
    }

    fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        f()
    }

    #[test]
    fn spawns_and_reads_output() {
        let _g = super::super::test_lock();
        let s = TerminalSession::spawn(
            &spec(
                "/bin/sh",
                &["-c", "printf 'hello\\033[1mbold'; exec sleep 1"],
            ),
            5,
            40,
            Box::new(|| {}),
        )
        .expect("spawn");
        assert!(
            wait_until(5, || s
                .with_screen(|sc| sc.contents().contains("hellobold"))),
            "{}",
            s.with_screen(|sc| sc.contents())
        );
        assert!(s.with_screen(|sc| sc.cell(0, 5).is_some_and(|c| c.bold())));
        assert!(s.with_screen(|sc| sc.cell(0, 4).is_some_and(|c| !c.bold())));
        assert!(s.output_seq() > 0);
    }

    #[test]
    fn exit_status_is_reported() {
        let _g = super::super::test_lock();
        let mut s =
            TerminalSession::spawn(&spec("/bin/sh", &["-c", "exit 3"]), 5, 40, Box::new(|| {}))
                .expect("spawn");
        assert!(wait_until(5, || *s.poll_status() == SessionStatus::Exited(Some(3))));
        let missing =
            TerminalSession::spawn(&spec("/nonexistent/shell", &[]), 5, 40, Box::new(|| {}));
        assert!(matches!(missing, Err(TerminalError::Spawn { .. })));
    }

    #[test]
    fn resize_changes_screen_size() {
        let _g = super::super::test_lock();
        let s = TerminalSession::spawn(
            &spec("/bin/sh", &["-c", "exec sleep 2"]),
            5,
            20,
            Box::new(|| {}),
        )
        .expect("spawn");
        s.resize(10, 40);
        assert_eq!(s.with_screen(|sc| sc.size()), (10, 40));
        let t = TerminalSession::spawn(
            &spec("/bin/sh", &["-c", "stty size; exec sleep 1"]),
            10,
            40,
            Box::new(|| {}),
        )
        .expect("spawn");
        assert!(
            wait_until(5, || t.with_screen(|sc| sc.contents().contains("10 40"))),
            "{}",
            t.with_screen(|sc| sc.contents())
        );
    }

    #[test]
    fn shutdown_all_kills_children() {
        let _g = super::super::test_lock();
        let mut s = TerminalSession::spawn(
            &spec("/bin/sh", &["-c", "exec sleep 30"]),
            5,
            40,
            Box::new(|| {}),
        )
        .expect("spawn");
        assert_eq!(*s.poll_status(), SessionStatus::Running);
        assert!(shutdown_all() >= 1);
        assert!(wait_until(2, || matches!(
            s.poll_status(),
            SessionStatus::Exited(_)
        )));
    }

    #[test]
    fn exited_shell_is_reaped_without_polling() {
        let _g = super::super::test_lock();
        let _s =
            TerminalSession::spawn(&spec("/bin/sh", &["-c", "exit 0"]), 5, 40, Box::new(|| {}))
                .expect("spawn");
        let pid = REGISTRY
            .lock()
            .ok()
            .and_then(|r| r.last().and_then(Weak::upgrade))
            .and_then(|c| c.lock().ok().and_then(|c| c.process_id()))
            .expect("pid");
        // Thread pembaca memanen proses; tanpa poll_status, tidak ada zombie.
        let reaped = wait_until(5, || {
            let out = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output();
            // Proses yang sudah dipanen hilang dari tabel proses.
            out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().is_empty())
        });
        assert!(reaped, "pid {pid} is still a zombie or alive");
    }

    #[test]
    fn kill_stops_the_shell() {
        let _g = super::super::test_lock();
        let mut s = TerminalSession::spawn(
            &spec("/bin/sh", &["-c", "exec sleep 30"]),
            5,
            40,
            Box::new(|| {}),
        )
        .expect("spawn");
        s.kill();
        assert!(wait_until(3, || matches!(
            s.poll_status(),
            SessionStatus::Exited(_)
        )));
    }
}
