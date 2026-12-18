//! Satu sesi terminal: PTY + proses shell anak, thread pembaca yang
//! mengisi parser `vt100`, dan thread penulis yang menerima byte input lewat
//! channel (thread UI tidak pernah menunggu PTY).
//!
//! Proses anak dimiliki aplikasi: `kill`, `Drop`, dan [`shutdown_all`] (saat
//! quit) mematikannya lalu menunggu (`wait`) supaya tidak ada zombie.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, Weak};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::{LaunchSpec, SCROLLBACK_LINES, TerminalError};

/// Ukuran buffer baca PTY; satu baca bisa memuat banyak output sekaligus.
const READ_BUFFER: usize = 64 * 1024;
/// Panjang maksimum judul dari program (OSC 0/2), dalam karakter.
pub const MAX_TITLE_CHARS: usize = 60;
/// Batas waktu thread pembaca memanen proses setelah EOF.
const REAP_AFTER_EOF: std::time::Duration = std::time::Duration::from_secs(5);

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
        self.title = sanitize_title(title);
    }
}

/// Judul dari program tidak dipercaya: karakter kontrol dibuang, spasi di
/// tepi dipangkas, panjang dibatasi [`MAX_TITLE_CHARS`].
pub fn sanitize_title(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect()
}

/// Minta repaint untuk output baru: hanya bila UI sedang menampilkan sesi
/// ini (`watched`) dan belum ada permintaan yang menunggu dilukis
/// (`pending` berubah false → true). UI mengosongkan `pending` sebelum
/// membaca layar. Mengembalikan `true` bila `request` dipanggil.
pub fn notify_output(pending: &AtomicBool, watched: &AtomicBool, request: &dyn Fn()) -> bool {
    if !watched.load(Ordering::Acquire) {
        return false;
    }
    if pending.swap(true, Ordering::AcqRel) {
        return false;
    }
    request();
    true
}

type Parser = vt100::Parser<TitleCallbacks>;

pub struct TerminalSession {
    master: Box<dyn MasterPty + Send>,
    tx: Option<Sender<Vec<u8>>>,
    child: SharedChild,
    parser: Arc<Mutex<Parser>>,
    /// Repaint sudah diminta dan belum dilukis (lihat [`notify_output`]).
    repaint_pending: Arc<AtomicBool>,
    /// UI sedang menampilkan sesi ini (tab aktif, panel terlihat).
    watched: Arc<AtomicBool>,
    /// Naik setiap ada output; UI membuang pilihan teks bila berubah.
    output_seq: Arc<AtomicU64>,
    /// Sesi ditutup: thread pembaca berhenti setelah baca berikutnya.
    closed: Arc<AtomicBool>,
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
        let repaint_pending = Arc::new(AtomicBool::new(false));
        let watched = Arc::new(AtomicBool::new(true));
        let output_seq = Arc::new(AtomicU64::new(0));
        let closed = Arc::new(AtomicBool::new(false));
        let child: SharedChild = Arc::new(Mutex::new(child));

        // Thread pembaca: selesai sendiri saat EOF, galat, atau sesi ditutup.
        // Setelah EOF ia juga memanen proses supaya tidak ada zombie walau
        // panel tersembunyi dan `poll_status` tidak dipanggil.
        {
            let parser = Arc::clone(&parser);
            let pending = Arc::clone(&repaint_pending);
            let watched = Arc::clone(&watched);
            let seq = Arc::clone(&output_seq);
            let closed = Arc::clone(&closed);
            let child = Arc::clone(&child);
            std::thread::Builder::new()
                .name("terminal-reader".into())
                .spawn(move || {
                    let mut buf = vec![0u8; READ_BUFFER];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if closed.load(Ordering::Acquire) {
                                    break;
                                }
                                if let Ok(mut p) = parser.lock() {
                                    p.process(&buf[..n]);
                                }
                                seq.fetch_add(1, Ordering::AcqRel);
                                notify_output(&pending, &watched, &*on_output);
                            }
                        }
                    }
                    reap_after_eof(&child);
                    // Status "Process exited" perlu dilukis.
                    pending.store(false, Ordering::Release);
                    notify_output(&pending, &watched, &*on_output);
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
        Ok(TerminalSession {
            master,
            tx: Some(tx),
            child,
            parser,
            repaint_pending,
            watched,
            output_seq,
            closed,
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
    }

    /// Dipanggil UI sebelum membaca layar: output yang tiba sesudahnya
    /// meminta repaint baru.
    pub fn begin_paint(&self) {
        self.repaint_pending.store(false, Ordering::Release);
    }

    /// Tandai apakah UI sedang menampilkan sesi ini; sesi yang tidak
    /// terlihat tidak meminta repaint.
    pub fn set_watched(&self, watched: bool) {
        self.watched.store(watched, Ordering::Release);
    }

    /// Penghitung output; berubah setiap kali thread pembaca menerima byte.
    pub fn output_seq(&self) -> u64 {
        self.output_seq.load(Ordering::Acquire)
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

    /// Hentikan shell di thread terpisah (SIGHUP, lalu SIGKILL bila perlu).
    pub fn kill(&mut self) {
        self.closed.store(true, Ordering::Release);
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

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // Tutup channel agar thread penulis selesai.
        self.tx = None;
        if self.status == SessionStatus::Running {
            self.kill();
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
    fn title_is_sanitized_and_bounded() {
        let mut raw = b"  build\x07\x1b[31m\x9b ".to_vec();
        raw.extend(std::iter::repeat_n(b'x', 200));
        let t = sanitize_title(&raw);
        assert!(t.chars().all(|c| !c.is_control()), "{t:?}");
        assert!(t.chars().count() <= MAX_TITLE_CHARS);
        assert!(t.starts_with("build[31m"), "{t:?}");
        assert_eq!(sanitize_title("vim ~/a.rs".as_bytes()), "vim ~/a.rs");
    }

    #[test]
    fn repaint_requested_once_until_painted() {
        use std::sync::atomic::AtomicUsize;
        let calls = AtomicUsize::new(0);
        let request = || {
            calls.fetch_add(1, Ordering::SeqCst);
        };
        let pending = AtomicBool::new(false);
        let watched = AtomicBool::new(true);
        assert!(notify_output(&pending, &watched, &request));
        // Output berikutnya sebelum UI melukis: tidak ada permintaan baru.
        assert!(!notify_output(&pending, &watched, &request));
        assert!(!notify_output(&pending, &watched, &request));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // UI melukis (begin_paint) → output baru meminta lagi.
        pending.store(false, Ordering::Release);
        assert!(notify_output(&pending, &watched, &request));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // Sesi yang tidak terlihat tidak pernah meminta repaint.
        pending.store(false, Ordering::Release);
        watched.store(false, Ordering::Release);
        assert!(!notify_output(&pending, &watched, &request));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn exited_shell_is_reaped_without_polling() {
        let _g = super::super::test_lock();
        let s = TerminalSession::spawn(&spec("/bin/sh", &["-c", "exit 0"]), 5, 40, Box::new(|| {}))
            .expect("spawn");
        let pid = s
            .child
            .lock()
            .ok()
            .and_then(|c| c.process_id())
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
