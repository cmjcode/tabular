//! Satu sesi terminal: PTY + proses shell anak, thread pembaca yang
//! mengisi parser `vt100`, dan thread penulis yang menerima byte input lewat
//! channel (thread UI tidak pernah menunggu PTY).
//!
//! Proses anak dimiliki aplikasi: `kill`, `Drop`, dan [`shutdown_all`] (saat
//! quit) mematikannya lalu menunggu (`wait`) supaya tidak ada zombie.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, Weak};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::{LaunchSpec, SCROLLBACK_LINES, TerminalError};

/// Ukuran buffer baca PTY; satu baca bisa memuat banyak output sekaligus.
const READ_BUFFER: usize = 64 * 1024;

type SharedChild = Arc<Mutex<Box<dyn Child + Send + Sync>>>;

/// Semua proses anak yang masih hidup, untuk [`shutdown_all`] saat quit.
static REGISTRY: Mutex<Vec<Weak<Mutex<Box<dyn Child + Send + Sync>>>>> = Mutex::new(Vec::new());

/// Status proses shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Running,
    /// Kode keluar; `None` bila dihentikan sinyal.
    Exited(Option<i32>),
}

/// Menyimpan judul jendela yang dikirim program (`ESC ]2;judul BEL`).
#[derive(Default)]
pub struct TitleCallbacks {
    title: String,
}

impl vt100::Callbacks for TitleCallbacks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }
}

type Parser = vt100::Parser<TitleCallbacks>;

pub struct TerminalSession {
    master: Box<dyn MasterPty + Send>,
    tx: Option<Sender<Vec<u8>>>,
    child: SharedChild,
    parser: Arc<Mutex<Parser>>,
    dirty: Arc<AtomicBool>,
    status: SessionStatus,
    /// Ukuran terakhir: baris << 16 | kolom.
    size: AtomicU32,
}

fn pack(rows: u16, cols: u16) -> u32 {
    (u32::from(rows) << 16) | u32::from(cols)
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
    pub fn spawn(
        spec: &LaunchSpec,
        rows: u16,
        cols: u16,
        on_output: Box<dyn Fn() + Send>,
    ) -> Result<Self, TerminalError> {
        let rows = rows.max(1);
        let cols = cols.max(1);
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

        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
            rows,
            cols,
            SCROLLBACK_LINES,
            TitleCallbacks::default(),
        )));
        let dirty = Arc::new(AtomicBool::new(true));

        // Thread pembaca: selesai sendiri saat EOF atau galat (shell keluar).
        {
            let parser = Arc::clone(&parser);
            let dirty = Arc::clone(&dirty);
            std::thread::Builder::new()
                .name("terminal-reader".into())
                .spawn(move || {
                    let mut buf = vec![0u8; READ_BUFFER];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if let Ok(mut p) = parser.lock() {
                                    p.process(&buf[..n]);
                                }
                                dirty.store(true, Ordering::Release);
                                on_output();
                            }
                        }
                    }
                    dirty.store(true, Ordering::Release);
                    on_output();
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

        let child: SharedChild = Arc::new(Mutex::new(child));
        if let Ok(mut reg) = REGISTRY.lock() {
            reg.retain(|w| w.strong_count() > 0);
            reg.push(Arc::downgrade(&child));
        }
        Ok(TerminalSession {
            master,
            tx: Some(tx),
            child,
            parser,
            dirty,
            status: SessionStatus::Running,
            size: AtomicU32::new(pack(rows, cols)),
        })
    }

    /// Kirim byte ke shell tanpa menunggu.
    pub fn write(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(bytes);
        }
    }

    /// Ubah ukuran PTY dan parser; diabaikan bila sama.
    pub fn resize(&self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let packed = pack(rows, cols);
        if self.size.swap(packed, Ordering::AcqRel) == packed {
            return;
        }
        if let Err(e) = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            log::debug!("[TERMINAL] resize: {e}");
        }
        if let Ok(mut p) = self.parser.lock() {
            p.screen_mut().set_size(rows, cols);
        }
        self.dirty.store(true, Ordering::Release);
    }

    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        match self.parser.lock() {
            Ok(p) => f(p.screen()),
            Err(poisoned) => f(poisoned.into_inner().screen()),
        }
    }

    /// Judul yang diminta program lewat OSC 0/2 (kosong bila belum ada).
    pub fn title(&self) -> String {
        self.parser
            .lock()
            .map(|p| p.callbacks().title.clone())
            .unwrap_or_default()
    }

    /// Geser tampilan ke scrollback (0 = layar sekarang).
    pub fn set_scrollback(&self, offset: usize) {
        if let Ok(mut p) = self.parser.lock() {
            p.screen_mut().set_scrollback(offset);
        }
        self.dirty.store(true, Ordering::Release);
    }

    /// `true` bila ada output baru sejak panggilan terakhir.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// Status proses tanpa memblok (`try_wait` juga memanen proses yang keluar).
    pub fn poll_status(&mut self) -> &SessionStatus {
        if self.status == SessionStatus::Running {
            // Bila kunci dipegang thread `kill`, proses belum selesai dipanen.
            if let Ok(mut c) = self.child.try_lock() {
                if let Ok(Some(st)) = c.try_wait() {
                    self.status = SessionStatus::Exited(exit_code(&st));
                }
            }
        }
        &self.status
    }

    /// Hentikan shell di thread terpisah (SIGHUP, lalu SIGKILL bila perlu).
    pub fn kill(&mut self) {
        let child = Arc::clone(&self.child);
        let spawned = std::thread::Builder::new()
            .name("terminal-kill".into())
            .spawn(move || kill_and_reap(&child));
        if spawned.is_err() {
            kill_and_reap(&self.child);
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // Tutup channel agar thread penulis selesai.
        self.tx = None;
        if self.status == SessionStatus::Running {
            self.kill();
        }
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
            &spec("/bin/sh", &["-c", "printf 'hello\\033[1mbold'; sleep 1"]),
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
        assert!(s.take_dirty());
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
        let s =
            TerminalSession::spawn(&spec("/bin/sh", &["-c", "sleep 2"]), 5, 20, Box::new(|| {}))
                .expect("spawn");
        s.resize(10, 40);
        assert_eq!(s.with_screen(|sc| sc.size()), (10, 40));
        let t = TerminalSession::spawn(
            &spec("/bin/sh", &["-c", "stty size; sleep 1"]),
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
            &spec("/bin/sh", &["-c", "sleep 30"]),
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
    fn kill_stops_the_shell() {
        let _g = super::super::test_lock();
        let mut s = TerminalSession::spawn(
            &spec("/bin/sh", &["-c", "sleep 30"]),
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
