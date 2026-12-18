//! Riwayat respons per request tersimpan (headless).
//!
//! Setiap request yang disimpan di collection punya berkas
//! `<data dir>/http_history/<request id>.json` berisi array JSON 20 respons
//! terakhir, terbaru di depan. Isi yang disimpan selalu disamarkan: header
//! lewat [`crate::http_tests::redact_headers`], URL lewat
//! [`crate::http_ai::redact_url`], body lewat [`crate::http_tests::redact_body`]
//! lalu dipotong di [`MAX_BODY`]. Respons hidup di tab tidak disamarkan.
//!
//! Fungsi `*_in`/`*_to`/`*_from` menerima folder eksplisit supaya bisa dites
//! tanpa menyentuh data dir user; pemanggil UI memakai [`history_dir`] dan
//! menjalankannya di luar thread UI.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::structs::HttpClientResponse;

/// Banyak respons yang disimpan per request.
pub const MAX_ENTRIES: usize = 20;
/// Batas body yang disimpan per entri (byte).
pub const MAX_BODY: usize = 1024 * 1024;

/// Kunci baca-ubah-tulis berkas riwayat dalam satu proses.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Satu respons dalam riwayat, sudah disamarkan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at_ms: i64,
    pub method: String,
    /// URL setelah `redact_url` (tanpa password/token di query).
    pub url: String,
    pub status: u16,
    pub error: Option<String>,
    pub time_ms: u128,
    pub size_bytes: usize,
    /// Header setelah `redact_headers`.
    pub headers: Vec<(String, String)>,
    /// Body setelah `redact_body`, maksimal [`MAX_BODY`] byte.
    pub body: String,
    pub body_truncated: bool,
}

/// Potong `s` paling banyak `max` byte di batas karakter.
fn cut_at_char_boundary(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Bangun entri riwayat yang aman disimpan dari respons hidup.
pub fn entry_from(method: &str, url: &str, resp: &HttpClientResponse, at_ms: i64) -> HistoryEntry {
    let redacted = crate::http_tests::redact_body(&resp.body);
    let body = cut_at_char_boundary(&redacted, MAX_BODY);
    let body_truncated = body.len() < redacted.len() || resp.truncated;
    HistoryEntry {
        at_ms,
        method: method.to_string(),
        url: crate::http_ai::redact_url(url),
        status: resp.status,
        error: resp.error.clone(),
        time_ms: resp.time_ms,
        size_bytes: resp.size_bytes,
        headers: crate::http_tests::redact_headers(&resp.headers),
        body: body.to_string(),
        body_truncated,
    }
}

/// Folder riwayat: `<data dir>/http_history`.
pub fn history_dir() -> PathBuf {
    crate::directory::get_app_data_dir().join("http_history")
}

fn file_in(dir: &Path, request_id: &str) -> PathBuf {
    dir.join(format!(
        "{}.json",
        crate::http_tests::safe_file_id(request_id)
    ))
}

/// Muat riwayat satu request. Berkas belum ada → daftar kosong; berkas rusak
/// → `Err` yang menyebut path (pemanggil tidak boleh menimpanya).
pub fn load_from(dir: &Path, request_id: &str) -> Result<Vec<HistoryEntry>, String> {
    let path = file_in(dir, request_id);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Cannot read {}: {e}", path.display())),
    };
    serde_json::from_slice(&bytes).map_err(|e| {
        format!(
            "Response history file {} is unreadable: {e}",
            path.display()
        )
    })
}

/// Sisipkan entri di depan dan buang yang melebihi [`MAX_ENTRIES`].
pub fn push_capped(list: &mut Vec<HistoryEntry>, e: HistoryEntry) {
    list.insert(0, e);
    list.truncate(MAX_ENTRIES);
}

/// Tambah entri ke berkas riwayat dan kembalikan daftar baru (terbaru di
/// depan). Gagal baca (mis. berkas rusak) atau gagal tulis → `Err`.
pub fn append_to(
    dir: &Path,
    request_id: &str,
    e: HistoryEntry,
) -> Result<Vec<HistoryEntry>, String> {
    // Dua kiriman cepat berturut-turut tidak boleh saling menimpa entri.
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut list = load_from(dir, request_id)?;
    push_capped(&mut list, e);
    let path = file_in(dir, request_id);
    let json = serde_json::to_vec(&list).map_err(|e| e.to_string())?;
    crate::directory::write_file_atomically(&path, &json)
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(list)
}

/// Hapus riwayat satu request. Berkas yang memang tidak ada bukan error.
pub fn clear_in(dir: &Path, request_id: &str) -> Result<(), String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = file_in(dir, request_id);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot delete {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(crate::http_collection::unique_id("tabular-history"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn resp(body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status: 200,
            status_text: "OK".into(),
            body: body.into(),
            headers: vec![
                ("Set-Cookie".into(), "sid=1; Path=/".into()),
                ("Content-Type".into(), "application/json".into()),
            ],
            time_ms: 12,
            size_bytes: body.len(),
            ..Default::default()
        }
    }

    #[test]
    fn entry_is_redacted_and_capped() {
        let e = entry_from(
            "POST",
            "https://u:p@h/x?token=t",
            &resp(r#"{"access_token":"abc","n":1}"#),
            1,
        );
        assert!(!e.body.contains("abc"), "{}", e.body);
        assert!(e.body.contains("\"n\": 1"), "{}", e.body);
        let cookie = &e.headers.iter().find(|(k, _)| k == "Set-Cookie").unwrap().1;
        assert!(!cookie.contains("sid=1"), "{cookie}");
        assert!(!e.url.contains(":p@"), "{}", e.url);
        assert!(!e.url.contains("token=t"), "{}", e.url);
        assert!(!e.body_truncated);

        // 2 MB, dengan karakter multi-byte supaya potongan harus di batas char.
        let big = "é".repeat(1024 * 1024);
        let e = entry_from("GET", "https://h/", &resp(&big), 2);
        assert!(e.body.len() <= MAX_BODY);
        assert!(e.body.len() > MAX_BODY - 4);
        assert!(e.body_truncated);
    }

    #[test]
    fn append_keeps_last_20() {
        let dir = temp_dir();
        let mut last = Vec::new();
        for i in 0..21 {
            last = append_to(&dir, "r/1", entry_from("GET", "https://h/", &resp("x"), i)).unwrap();
        }
        assert_eq!(last.len(), MAX_ENTRIES);
        assert_eq!(last[0].at_ms, 20);
        assert_eq!(last[MAX_ENTRIES - 1].at_ms, 1);
        assert_eq!(load_from(&dir, "r/1").unwrap(), last);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_file_is_an_error_not_reset() {
        let dir = temp_dir();
        let path = file_in(&dir, "r1");
        std::fs::write(&path, b"{not json").unwrap();
        let err = load_from(&dir, "r1").unwrap_err();
        assert!(err.contains("r1.json"), "{err}");
        assert!(append_to(&dir, "r1", entry_from("GET", "h", &resp("x"), 1)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{not json");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clear_removes_file() {
        let dir = temp_dir();
        append_to(&dir, "r1", entry_from("GET", "h", &resp("x"), 1)).unwrap();
        assert!(file_in(&dir, "r1").exists());
        clear_in(&dir, "r1").unwrap();
        assert!(!file_in(&dir, "r1").exists());
        assert_eq!(load_from(&dir, "r1").unwrap(), Vec::new());
        clear_in(&dir, "r1").unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
