//! Sumber log: tail file dengan polling ukuran (tanpa `notify`), tahan rotasi
//! (file diganti nama lalu dibuat baru) dan pemotongan (`> app.log`).
//!
//! Thread pembaca mengirim [`Chunk`] lewat channel dan berhenti saat flag
//! `stop` diset atau penerima sudah ditutup (tab log ditutup).

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// Selang polling ukuran file.
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Bagian akhir file yang dibaca saat dibuka.
pub const INITIAL_TAIL_BYTES: u64 = 10 * 1024 * 1024;
/// Ukuran satu halaman "Load earlier".
pub const EARLIER_PAGE_BYTES: u64 = 2 * 1024 * 1024;
/// Ukuran blok baca.
const READ_BLOCK: usize = 256 * 1024;
/// Batas satu chunk teks yang dikirim ke UI.
const MAX_CHUNK_BYTES: usize = 1024 * 1024;
/// Langkah tidur agar flag stop cepat terbaca.
const STOP_CHECK: Duration = Duration::from_millis(50);

/// Pesan dari sumber log ke tab.
#[derive(Debug, Clone, PartialEq)]
pub enum Chunk {
    /// Tail dimulai; `start` = offset byte pertama yang dibaca (> 0 berarti
    /// ada isi lebih awal untuk "Load earlier").
    Started { start: u64, size: u64 },
    /// Teks baru (UTF-8 lossy, berakhir di batas baris bila memungkinkan).
    Text(String),
    /// File dipotong; pembacaan diulang dari awal.
    Truncated,
    /// File dirotasi; mengikuti file baru dari awal.
    Rotated,
    /// File belum ada / hilang sementara.
    Missing,
    /// Kesalahan baca (pesan untuk user). Tail tetap mencoba lagi.
    Error(String),
    /// Sumber selesai (stream container ditutup).
    Ended,
}

/// Pegangan tail yang berjalan. Saat di-drop, thread diminta berhenti.
#[derive(Debug)]
pub struct TailHandle {
    stop: Arc<AtomicBool>,
    pub rx: Receiver<Chunk>,
}

impl TailHandle {
    /// Pegangan untuk sumber lain (stream log container dari Wave 7E):
    /// pengirim menulis ke `tx` dan memeriksa `stop`.
    pub fn from_parts(rx: Receiver<Chunk>, stop: Arc<AtomicBool>) -> Self {
        Self { stop, rx }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Salinan flag berhenti (pengirim stream memeriksanya).
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

impl Drop for TailHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Mulai tail `path` di thread latar.
pub fn spawn_tail(path: PathBuf, from_end_bytes: u64) -> io::Result<TailHandle> {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("log-tail".into())
        .spawn(move || tail_file(&path, from_end_bytes, tx, flag, POLL_INTERVAL))?;
    Ok(TailHandle { stop, rx })
}

/// Identitas file untuk deteksi rotasi: (device, inode) di Unix, (volume serial,
/// file index) di Windows. `None` bila platform tidak memberi identitas.
///
/// Waktu pembuatan tidak bisa dipakai di Windows: "file tunneling" NTFS memberi
/// file baru bernama sama (dalam ±15 detik setelah rename) waktu pembuatan file
/// lama, sehingga rotasi terbaca sebagai truncate dan isi lama dibaca berulang.
fn file_identity(file: &File) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().ok()?;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        // SAFETY: struct POD yang diisi API; handle milik `file` dan hidup
        // selama panggilan.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
        if ok == 0 {
            return None;
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Some((u64::from(info.dwVolumeSerialNumber), index))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        None
    }
}

/// Identitas file yang sekarang ditunjuk `path` (`meta` dari `metadata(path)`).
fn path_identity(path: &Path, meta: &Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        // Windows: identitas hanya dari handle. `File::open` std berbagi
        // read/write/delete, jadi penulis dan rename tidak terhalang.
        let _ = meta;
        file_identity(&File::open(path).ok()?)
    }
}

/// Byte → teks; sisa setelah newline terakhir ditahan di `pending` agar
/// karakter multi-byte dan baris tidak terbelah antar chunk.
fn take_text(pending: &mut Vec<u8>, force: bool) -> Option<String> {
    if pending.is_empty() {
        return None;
    }
    let cut = match pending.iter().rposition(|b| *b == b'\n') {
        Some(i) => i + 1,
        None if force || pending.len() >= MAX_CHUNK_BYTES => pending.len(),
        None => return None,
    };
    let rest = pending.split_off(cut);
    let text = String::from_utf8_lossy(pending).into_owned();
    *pending = rest;
    Some(text)
}

/// Tidur `dur` dengan pengecekan `stop`; `true` bila diminta berhenti.
fn sleep_or_stop(stop: &AtomicBool, dur: Duration) -> bool {
    let mut left = dur;
    while !left.is_zero() {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        let step = left.min(STOP_CHECK);
        std::thread::sleep(step);
        left = left.saturating_sub(step);
    }
    stop.load(Ordering::SeqCst)
}

/// Buka file dan posisikan di `len - from_end_bytes`, lompat ke awal baris.
fn open_at_tail(path: &Path, from_end_bytes: u64) -> io::Result<(File, u64, u64)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut start = size.saturating_sub(from_end_bytes);
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
        // Buang baris yang terpotong di awal jendela.
        let mut probe = [0u8; 4096];
        'outer: loop {
            let n = file.read(&mut probe)?;
            if n == 0 {
                break;
            }
            for (i, b) in probe[..n].iter().enumerate() {
                if *b == b'\n' {
                    start += i as u64 + 1;
                    break 'outer;
                }
            }
            start += n as u64;
        }
        file.seek(SeekFrom::Start(start))?;
    }
    Ok((file, start, size))
}

/// Baca semua byte baru dari `file` ke `pending`, kirim per chunk.
/// `Err(())` bila penerima sudah ditutup.
fn drain(
    file: &mut File,
    pos: &mut u64,
    pending: &mut Vec<u8>,
    tx: &Sender<Chunk>,
    stop: &AtomicBool,
) -> Result<(), ()> {
    let mut buf = vec![0u8; READ_BLOCK];
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(());
        }
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                *pos += n as u64;
                pending.extend_from_slice(&buf[..n]);
                if pending.len() >= MAX_CHUNK_BYTES
                    && let Some(text) = take_text(pending, false)
                {
                    tx.send(Chunk::Text(text)).map_err(|_| ())?;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                tx.send(Chunk::Error(e.to_string())).map_err(|_| ())?;
                break;
            }
        }
    }
    if let Some(text) = take_text(pending, false) {
        tx.send(Chunk::Text(text)).map_err(|_| ())?;
    }
    Ok(())
}

/// Loop tail (memblok). Berhenti saat `stop` diset atau `tx` ditutup.
pub fn tail_file(
    path: &Path,
    from_end_bytes: u64,
    tx: Sender<Chunk>,
    stop: Arc<AtomicBool>,
    poll: Duration,
) {
    let _ = run_tail(path, from_end_bytes, &tx, &stop, poll);
    log::debug!("[LOG_VIEW] tail stopped: {}", path.display());
}

fn run_tail(
    path: &Path,
    from_end_bytes: u64,
    tx: &Sender<Chunk>,
    stop: &AtomicBool,
    poll: Duration,
) -> Result<(), ()> {
    // Tunggu file ada.
    let (mut file, mut pos, size) = loop {
        match open_at_tail(path, from_end_bytes) {
            Ok(v) => break v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                tx.send(Chunk::Missing).map_err(|_| ())?;
            }
            Err(e) => {
                tx.send(Chunk::Error(format!("Cannot open {}: {e}", path.display())))
                    .map_err(|_| ())?;
            }
        }
        if sleep_or_stop(stop, poll) {
            return Err(());
        }
    };
    let mut ident = file_identity(&file);
    tx.send(Chunk::Started { start: pos, size })
        .map_err(|_| ())?;
    let mut pending: Vec<u8> = Vec::new();
    let mut missing_reported = false;
    loop {
        drain(&mut file, &mut pos, &mut pending, tx, stop)?;
        if sleep_or_stop(stop, poll) {
            return Err(());
        }
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => {
                // Dirotasi tapi file baru belum dibuat: terus baca handle lama.
                if !missing_reported {
                    missing_reported = true;
                    tx.send(Chunk::Missing).map_err(|_| ())?;
                }
                continue;
            }
        };
        missing_reported = false;
        let now_ident = path_identity(path, &meta);
        if now_ident.is_some() && now_ident != ident {
            // Rotasi: habiskan sisa file lama, lalu ikuti file baru dari awal.
            drain(&mut file, &mut pos, &mut pending, tx, stop)?;
            if let Some(text) = take_text(&mut pending, true) {
                tx.send(Chunk::Text(text)).map_err(|_| ())?;
            }
            match File::open(path) {
                Ok(f) => {
                    file = f;
                    pos = 0;
                    ident = file_identity(&file);
                    tx.send(Chunk::Rotated).map_err(|_| ())?;
                }
                Err(e) => {
                    tx.send(Chunk::Error(e.to_string())).map_err(|_| ())?;
                }
            }
            continue;
        }
        if meta.len() < pos {
            // Dipotong: mulai lagi dari awal file yang sama.
            pending.clear();
            if file.seek(SeekFrom::Start(0)).is_ok() {
                pos = 0;
                tx.send(Chunk::Truncated).map_err(|_| ())?;
            }
        }
    }
}

/// Baca halaman sebelum `before` ("Load earlier"): hasil = (offset awal
/// halaman, baris utuh). Baris pertama yang terpotong dibuang bila halaman
/// tidak dimulai di awal file.
pub fn read_earlier(path: &Path, before: u64, max_bytes: u64) -> io::Result<(u64, Vec<String>)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let end = before.min(size);
    let mut start = end.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))?;
    let len = usize::try_from(end - start)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "page too large"))?;
    let mut bytes = vec![0u8; len];
    file.read_exact(&mut bytes)?;
    let mut body: &[u8] = &bytes;
    if start > 0 {
        match body.iter().position(|b| *b == b'\n') {
            Some(i) => {
                start += i as u64 + 1;
                body = &body[i + 1..];
            }
            None => return Ok((end, Vec::new())),
        }
    }
    let text = String::from_utf8_lossy(body);
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    Ok((start, lines))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Instant;

    const FAST: Duration = Duration::from_millis(20);

    fn start(path: &Path, from_end: u64) -> (Receiver<Chunk>, Arc<AtomicBool>) {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let p = path.to_path_buf();
        std::thread::spawn(move || tail_file(&p, from_end, tx, flag, FAST));
        (rx, stop)
    }

    /// Kumpulkan pesan sampai teks gabungan memuat `needle` (maks 5 detik).
    fn collect_until(rx: &Receiver<Chunk>, needle: &str) -> (String, Vec<Chunk>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut text = String::new();
        let mut events = Vec::new();
        while Instant::now() < deadline && !text.contains(needle) {
            if let Ok(c) = rx.recv_timeout(Duration::from_millis(50)) {
                if let Chunk::Text(t) = &c {
                    text.push_str(t);
                }
                events.push(c);
            }
        }
        (text, events)
    }

    fn append(path: &Path, s: &str) {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .expect("open for append");
        f.write_all(s.as_bytes()).expect("append");
        f.flush().expect("flush");
    }

    #[test]
    fn follows_appends() {
        let dir = super::super::TestDir::new();
        let path = dir.path().join("app.log");
        append(&path, "one\ntwo\n");
        let (rx, stop) = start(&path, INITIAL_TAIL_BYTES);
        let (text, events) = collect_until(&rx, "two\n");
        assert_eq!(text, "one\ntwo\n");
        assert!(matches!(events[0], Chunk::Started { start: 0, size: 8 }));
        append(&path, "three\nfour");
        let (text, _) = collect_until(&rx, "three\n");
        assert_eq!(text, "three\n", "partial line is held back");
        append(&path, "\n");
        let (text, _) = collect_until(&rx, "four\n");
        assert_eq!(text, "four\n");
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn initial_window_skips_partial_first_line() {
        let dir = super::super::TestDir::new();
        let path = dir.path().join("big.log");
        append(&path, "aaaaaaaaaa\nbbbb\ncccc\n");
        let (rx, stop) = start(&path, 8);
        let (text, events) = collect_until(&rx, "cccc\n");
        assert_eq!(text, "cccc\n");
        assert!(matches!(events[0], Chunk::Started { start: 16, .. }));
        stop.store(true, Ordering::SeqCst);
        let (page_start, lines) = read_earlier(&path, 16, 9).expect("earlier");
        assert_eq!(lines, vec!["bbbb".to_string()]);
        assert_eq!(page_start, 11);
        let (first, lines) = read_earlier(&path, 11, 1024).expect("earlier");
        assert_eq!((first, lines), (0, vec!["aaaaaaaaaa".to_string()]));
    }

    #[test]
    fn handles_truncation() {
        let dir = super::super::TestDir::new();
        let path = dir.path().join("app.log");
        append(&path, "old line 1\nold line 2\n");
        let (rx, stop) = start(&path, INITIAL_TAIL_BYTES);
        collect_until(&rx, "old line 2\n");
        // `> app.log` lalu tulis isi baru yang lebih pendek.
        std::fs::write(&path, "").expect("truncate");
        std::thread::sleep(FAST * 4);
        append(&path, "new\n");
        let (text, events) = collect_until(&rx, "new\n");
        assert!(events.contains(&Chunk::Truncated), "{events:?}");
        assert_eq!(text, "new\n", "no duplicates of the old content");
        stop.store(true, Ordering::SeqCst);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn handles_rotation() {
        let dir = super::super::TestDir::new();
        let path = dir.path().join("app.log");
        append(&path, "before\n");
        let (rx, stop) = start(&path, INITIAL_TAIL_BYTES);
        collect_until(&rx, "before\n");
        // Penulis lama menulis satu baris terakhir, lalu logrotate.
        append(&path, "last old\n");
        std::fs::rename(&path, dir.path().join("app.log.1")).expect("rotate");
        #[cfg(windows)]
        std::thread::sleep(Duration::from_millis(50));
        append(&path, "fresh\n");
        let (text, events) = collect_until(&rx, "fresh\n");
        assert!(events.contains(&Chunk::Rotated), "{events:?}");
        assert_eq!(text.matches("last old").count(), 1, "{text}");
        assert!(!text.contains("before"), "no duplicates: {text}");
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn stops_when_flag_set_or_receiver_dropped() {
        let dir = super::super::TestDir::new();
        let path = dir.path().join("app.log");
        append(&path, "x\n");
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let p = path.clone();
        let t = std::thread::spawn(move || tail_file(&p, 1024, tx, flag, FAST));
        collect_until(&rx, "x\n");
        stop.store(true, Ordering::SeqCst);
        t.join().expect("tail thread ends");

        let (tx, rx) = channel();
        let p = path.clone();
        let t = std::thread::spawn(move || {
            tail_file(&p, 1024, tx, Arc::new(AtomicBool::new(false)), FAST)
        });
        drop(rx);
        t.join()
            .expect("tail thread ends when the receiver is gone");
    }

    #[test]
    fn take_text_keeps_split_utf8() {
        let mut pending = "a\nb".as_bytes().to_vec();
        pending.extend_from_slice(&"é".as_bytes()[..1]);
        assert_eq!(take_text(&mut pending, false).as_deref(), Some("a\n"));
        pending.extend_from_slice(&"é".as_bytes()[1..]);
        pending.push(b'\n');
        assert_eq!(take_text(&mut pending, false).as_deref(), Some("bé\n"));
    }
}
