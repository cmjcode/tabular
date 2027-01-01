//! Satu sesi terminal: parser `vt100` yang diisi dari sebuah backend (PTY
//! lokal di `pty`, atau kanal SSH dari `tabular-core`). Backend hanya ujung
//! tulis dan kendali; byte output masuk lewat [`SessionFeed`].

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::{SCROLLBACK_LINES, TerminalError};

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use super::pty::shutdown_all;

/// Panjang maksimum judul dari program (OSC 0/2), dalam karakter.
pub const MAX_TITLE_CHARS: usize = 60;

/// Status sesi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Running,
    /// Kode keluar; `None` bila dihentikan sinyal.
    Exited(Option<i32>),
    /// Sambungan ke backend terputus atau tidak pernah terbentuk; alasannya di
    /// [`TerminalSession::end_message`].
    Disconnected,
}

/// Ujung tulis dan kendali sebuah sesi. Semua method tidak boleh memblok.
pub trait TermBackend: Send {
    fn write(&self, bytes: Vec<u8>);
    fn resize(&self, rows: u16, cols: u16);
    /// `Some` setelah sesi berakhir.
    fn poll_exit(&mut self) -> Option<SessionStatus>;
    fn kill(&mut self);
    /// Alasan sesi berakhir, bila bukan kode keluar proses.
    fn end_message(&self) -> Option<String> {
        None
    }
}

/// Pegangan pembaca: mengisi parser sesi dan meminta repaint.
pub struct SessionFeed {
    parser: Arc<Mutex<Parser>>,
    pending: Arc<AtomicBool>,
    watched: Arc<AtomicBool>,
    seq: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
    /// `Mutex` supaya pegangan ini bisa dipinjam melewati `await`.
    on_output: Mutex<Box<dyn Fn() + Send>>,
}

impl SessionFeed {
    /// Masukkan output ke layar. `false` = sesi sudah ditutup, berhenti membaca.
    pub fn feed(&self, bytes: &[u8]) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        if let Ok(mut p) = self.parser.lock() {
            p.process(bytes);
        }
        self.seq.fetch_add(1, Ordering::AcqRel);
        self.notify();
        true
    }

    /// Sesi berakhir: lukis ulang supaya statusnya terlihat.
    pub fn finished(&self) {
        self.pending.store(false, Ordering::Release);
        self.notify();
    }

    fn notify(&self) {
        if let Ok(f) = self.on_output.lock() {
            notify_output(&self.pending, &self.watched, &**f);
        }
    }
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
    backend: Box<dyn TermBackend>,
    parser: Arc<Mutex<Parser>>,
    /// Repaint sudah diminta dan belum dilukis (lihat [`notify_output`]).
    repaint_pending: Arc<AtomicBool>,
    /// UI sedang menampilkan sesi ini (tab aktif, panel terlihat).
    watched: Arc<AtomicBool>,
    /// Naik setiap ada output; UI membuang pilihan teks bila berubah.
    output_seq: Arc<AtomicU64>,
    /// Sesi ditutup: pembaca berhenti setelah output berikutnya.
    closed: Arc<AtomicBool>,
    status: SessionStatus,
    /// Ukuran terakhir: baris << 16 | kolom.
    size: AtomicU32,
}

fn pack(rows: u16, cols: u16) -> u32 {
    (u32::from(rows) << 16) | u32::from(cols)
}

impl TerminalSession {
    /// Sesi dengan backend dari `make`, yang menerima pegangan pembaca dan
    /// ukuran awal (baris, kolom).
    pub fn with_backend(
        rows: u16,
        cols: u16,
        on_output: Box<dyn Fn() + Send>,
        make: impl FnOnce(SessionFeed, u16, u16) -> Result<Box<dyn TermBackend>, TerminalError>,
    ) -> Result<Self, TerminalError> {
        let rows = rows.max(1);
        let cols = cols.max(1);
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
        let feed = SessionFeed {
            parser: Arc::clone(&parser),
            pending: Arc::clone(&repaint_pending),
            watched: Arc::clone(&watched),
            seq: Arc::clone(&output_seq),
            closed: Arc::clone(&closed),
            on_output: Mutex::new(on_output),
        };
        Ok(TerminalSession {
            backend: make(feed, rows, cols)?,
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
        if !bytes.is_empty() {
            self.backend.write(bytes);
        }
    }

    /// Ubah ukuran backend dan parser; diabaikan bila sama.
    pub fn resize(&self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let packed = pack(rows, cols);
        if self.size.swap(packed, Ordering::AcqRel) == packed {
            return;
        }
        self.backend.resize(rows, cols);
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

    /// Status sesi tanpa memblok.
    pub fn poll_status(&mut self) -> &SessionStatus {
        if self.status == SessionStatus::Running
            && let Some(ended) = self.backend.poll_exit()
        {
            self.status = ended;
        }
        &self.status
    }

    /// Alasan sesi berakhir, bila backend memberikannya.
    pub fn end_message(&self) -> Option<String> {
        self.backend.end_message()
    }

    /// Hentikan sesi; tidak menunggu sampai benar-benar berakhir.
    pub fn kill(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.backend.kill();
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if self.status == SessionStatus::Running {
            self.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Backend palsu: mencatat tulisan dan bisa diakhiri dari tes.
    #[derive(Default, Clone)]
    struct Fake {
        written: Arc<Mutex<Vec<u8>>>,
        sizes: Arc<Mutex<Vec<(u16, u16)>>>,
        ended: Arc<Mutex<Option<SessionStatus>>>,
    }

    impl TermBackend for Fake {
        fn write(&self, bytes: Vec<u8>) {
            self.written.lock().expect("lock").extend(bytes);
        }
        fn resize(&self, rows: u16, cols: u16) {
            self.sizes.lock().expect("lock").push((rows, cols));
        }
        fn poll_exit(&mut self) -> Option<SessionStatus> {
            *self.ended.lock().expect("lock")
        }
        fn kill(&mut self) {
            *self.ended.lock().expect("lock") = Some(SessionStatus::Exited(None));
        }
        fn end_message(&self) -> Option<String> {
            Some("Connection lost".into())
        }
    }

    fn fake_session(fake: &Fake) -> (TerminalSession, SessionFeed) {
        let mut slot = None;
        let backend = fake.clone();
        let s = TerminalSession::with_backend(0, 20, Box::new(|| {}), |feed, rows, cols| {
            assert_eq!((rows, cols), (1, 20));
            slot = Some(feed);
            Ok(Box::new(backend))
        })
        .expect("session");
        (s, slot.expect("feed"))
    }

    #[test]
    fn with_backend_feeds_parser() {
        let fake = Fake::default();
        let (mut s, feed) = fake_session(&fake);
        assert!(feed.feed("halo é".as_bytes()));
        assert_eq!(s.with_screen(|sc| sc.contents()), "halo é");
        assert_eq!(s.output_seq(), 1);
        s.write(b"ls\r".to_vec());
        s.write(Vec::new());
        assert_eq!(*fake.written.lock().expect("lock"), b"ls\r");
        s.resize(5, 30);
        s.resize(5, 30);
        assert_eq!(*fake.sizes.lock().expect("lock"), [(5, 30)]);
        s.kill();
        assert!(!feed.feed(b"late"), "sesi yang ditutup menolak output");
    }

    #[test]
    fn backend_exit_sets_status() {
        let fake = Fake::default();
        let (mut s, _feed) = fake_session(&fake);
        assert_eq!(*s.poll_status(), SessionStatus::Running);
        *fake.ended.lock().expect("lock") = Some(SessionStatus::Disconnected);
        assert_eq!(*s.poll_status(), SessionStatus::Disconnected);
        assert_eq!(s.end_message().as_deref(), Some("Connection lost"));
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
}
