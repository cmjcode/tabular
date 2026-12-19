//! Riwayat respons per request tersimpan (headless).
//!
//! Setiap request yang disimpan di collection punya berkas
//! `<data dir>/http_history/<request id>.json` berisi array JSON 20 respons
//! terakhir, terbaru di depan. Isi yang disimpan selalu disamarkan: header
//! (cookie, auth, URL di Location/Link), URL, pesan error (URL dibuang), dan
//! body (JSON per kunci; form/teks/JSON rusak lewat pola JWT, Bearer,
//! `kunci=nilai`), lalu dipotong di [`MAX_BODY`]. Respons hidup di tab tidak
//! disamarkan.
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

// ─── Penyamaran ─────────────────────────────────────────────────────────────

use crate::http_ai::REDACTED;

/// Nama parameter (query, fragment, form) yang nilainya rahasia. Lebih luas
/// dari kunci JSON: `code` di sini adalah kode otorisasi OAuth.
pub fn is_sensitive_param(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    n == "code" || crate::http_client_widgets::is_sensitive_key(&n)
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

fn is_b64url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'=' || b == b'+' || b == b'/'
}

/// Panjang JWT (`eyJ….….…`) yang dimulai di `bytes[i..]`, bila ada.
fn jwt_len(bytes: &[u8], i: usize) -> Option<usize> {
    if !bytes[i..].starts_with(b"eyJ") {
        return None;
    }
    let mut j = i;
    let mut segments = 1;
    loop {
        let start = j;
        while j < bytes.len() && is_b64url_byte(bytes[j]) && bytes[j] != b'.' {
            j += 1;
        }
        if j - start < 2 && segments < 3 {
            return None;
        }
        if segments == 3 || j >= bytes.len() || bytes[j] != b'.' {
            break;
        }
        j += 1;
        segments += 1;
    }
    (segments == 3).then_some(j - i)
}

/// Samarkan rahasia yang dikenali dari polanya di teks apa pun:
/// JWT, `Bearer <token>`, `kunci=nilai` dengan kunci sensitif (query, form,
/// teks), dan `"kunci": "nilai"` (JSON yang tidak bisa di-parse/terpotong).
pub fn mask_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    // `copied` = byte terakhir yang sudah disalin ke `out`.
    let mut copied = 0;
    while i < bytes.len() {
        let b = bytes[i];
        // JWT di mana pun (awal token: bukan lanjutan identifier).
        if b == b'e' && (i == 0 || !is_b64url_byte(bytes[i - 1])) {
            if let Some(len) = jwt_len(bytes, i) {
                out.push_str(&text[copied..i]);
                out.push_str(REDACTED);
                i += len;
                copied = i;
                continue;
            }
        }
        // "Bearer <token>"
        if (b == b'B' || b == b'b')
            && bytes.len() - i > 7
            && bytes[i..i + 7].eq_ignore_ascii_case(b"bearer ")
            && (i == 0 || !is_ident_byte(bytes[i - 1]))
        {
            let mut j = i + 7;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            let start = j;
            while j < bytes.len()
                && !bytes[j].is_ascii_whitespace()
                && !b"\"',;<>".contains(&bytes[j])
            {
                j += 1;
            }
            if j > start {
                out.push_str(&text[copied..start]);
                out.push_str(REDACTED);
                i = j;
                copied = j;
                continue;
            }
        }
        // kunci=nilai
        if b == b'=' && i > 0 && is_ident_byte(bytes[i - 1]) {
            let mut k = i;
            while k > 0 && is_ident_byte(bytes[k - 1]) {
                k -= 1;
            }
            let key = &text[k..i];
            if is_sensitive_param(key) {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len()
                    && !bytes[j].is_ascii_whitespace()
                    && !b"&#\"'<>;,".contains(&bytes[j])
                {
                    j += 1;
                }
                if j > start {
                    out.push_str(&text[copied..start]);
                    out.push_str(REDACTED);
                    i = j;
                    copied = j;
                    continue;
                }
            }
        }
        // "kunci": "nilai"
        if b == b'"' && i > 0 {
            if let Some(end) = json_pair_value(text, i) {
                out.push_str(&text[copied..end.0]);
                out.push_str(REDACTED);
                i = end.1;
                copied = i;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// Bila `text[q..]` adalah kutip penutup kunci sensitif yang diikuti
/// `: "nilai"`, kembalikan (awal nilai, akhir nilai) tanpa kutip.
fn json_pair_value(text: &str, q: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    // Cari kutip pembuka kunci (paling jauh 64 byte ke belakang).
    let lo = q.saturating_sub(64);
    let open = (lo..q).rev().find(|&k| bytes[k] == b'"')?;
    let key = text.get(open + 1..q)?;
    if key.is_empty()
        || !key.bytes().all(is_ident_byte)
        || !crate::http_tests::is_sensitive_var(key)
    {
        return None;
    }
    let mut j = q + 1;
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if bytes.get(j) != Some(&b':') {
        return None;
    }
    j += 1;
    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    let start = j + 1;
    let mut k = start;
    while k < bytes.len() && bytes[k] != b'"' {
        if bytes[k] == b'\\' {
            k += 1;
        }
        k += 1;
    }
    Some((start, k.min(bytes.len())))
}

/// Teks berbentuk URL (absolut, atau path dengan query/fragment).
fn looks_like_url(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("http://")
        || t.starts_with("https://")
        || (t.starts_with('/') && (t.contains('?') || t.contains('#')))
}

/// Ganti setiap URL di teks (mis. pesan error reqwest "for url (…)") dengan
/// skema/host/path saja; query dan fragment dibuang.
pub fn strip_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let pos = [rest.find("http://"), rest.find("https://")]
            .into_iter()
            .flatten()
            .min();
        let Some(p) = pos else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..p]);
        let tail = &rest[p..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '<' | '>'))
            .unwrap_or(tail.len());
        let url = &tail[..end];
        let base = url.split(['?', '#']).next().unwrap_or(url);
        out.push_str(&crate::http_ai::redact_url(base));
        if base.len() < url.len() {
            out.push('?');
            out.push_str(REDACTED);
        }
        rest = &tail[end..];
    }
    mask_text(&out)
}

/// Samarkan nilai JSON: kunci sensitif, string berbentuk URL, dan pola
/// rahasia di string lain.
fn mask_json(v: &mut serde_json::Value) {
    use serde_json::Value;
    match v {
        Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                if crate::http_tests::is_sensitive_var(k)
                    && !val.is_null()
                    && !val.is_object()
                    && !val.is_array()
                {
                    *val = Value::String(REDACTED.to_string());
                } else {
                    mask_json(val);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_json),
        Value::String(s) => {
            let masked = if looks_like_url(s) {
                mask_text(&crate::http_ai::redact_url(s))
            } else {
                mask_text(s)
            };
            if masked != *s {
                *s = masked;
            }
        }
        _ => {}
    }
}

/// Body untuk disimpan: JSON utuh disamarkan per kunci/nilai; selain itu
/// (form, teks, JSON rusak atau terpotong) lewat [`mask_text`]. Hasil ≤
/// [`MAX_BODY`] byte; `true` = dipotong.
pub fn mask_body(body: &str, read_truncated: bool) -> (String, bool) {
    // Body sangat besar tidak di-parse: potong dulu, lalu samarkan polanya.
    if read_truncated || body.len() > 8 * MAX_BODY {
        let cut = cut_at_char_boundary(body, MAX_BODY);
        let masked = mask_text(cut);
        let capped = cut_at_char_boundary(&masked, MAX_BODY).to_string();
        return (capped, true);
    }
    let trimmed = body.trim_start();
    let masked = if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(mut v) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        mask_json(&mut v);
        serde_json::to_string_pretty(&v).unwrap_or_default()
    } else {
        mask_text(body)
    };
    let capped = cut_at_char_boundary(&masked, MAX_BODY);
    let truncated = capped.len() < masked.len();
    (capped.to_string(), truncated)
}

/// Header untuk disimpan: `redact_headers`, lalu nilai berbentuk URL
/// (Location, Link, …) lewat `redact_url` dan pola rahasia lain disamarkan.
pub fn mask_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    crate::http_tests::redact_headers(headers)
        .into_iter()
        .map(|(k, v)| {
            let v = if looks_like_url(&v) {
                mask_text(&crate::http_ai::redact_url(v.trim()))
            } else {
                mask_text(&v)
            };
            (k, v)
        })
        .collect()
}

/// Bangun entri riwayat yang aman disimpan dari respons hidup. Dipanggil di
/// thread kirim (body bisa besar).
pub fn entry_from(method: &str, url: &str, resp: &HttpClientResponse, at_ms: i64) -> HistoryEntry {
    let (body, body_truncated) = mask_body(&resp.body, resp.truncated);
    HistoryEntry {
        at_ms,
        method: method.to_string(),
        url: mask_text(&crate::http_ai::redact_url(url)),
        status: resp.status,
        error: resp.error.as_deref().map(strip_urls),
        time_ms: resp.time_ms,
        size_bytes: resp.size_bytes,
        headers: mask_headers(&resp.headers),
        body,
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
pub fn push_capped<T>(list: &mut Vec<T>, e: T) {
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
    // 0600: riwayat hanya untuk user ini, walau sudah disamarkan.
    crate::directory::write_file_atomically_with_mode(&path, &json, Some(0o600))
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

/// Pindahkan berkas riwayat yang rusak ke `<id>.json.corrupt` supaya
/// request bisa mencatat riwayat baru tanpa kehilangan berkas lama.
pub fn move_aside_in(dir: &Path, request_id: &str) -> Result<PathBuf, String> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = file_in(dir, request_id);
    let target = path.with_extension("json.corrupt");
    std::fs::rename(&path, &target)
        .map_err(|e| format!("Cannot move {} aside: {e}", path.display()))?;
    Ok(target)
}

/// Hapus riwayat beberapa request sekaligus (request/folder/collection
/// dihapus). Mengembalikan error pertama, setelah mencoba semuanya.
pub fn remove_many_in(dir: &Path, request_ids: &[String]) -> Result<(), String> {
    let mut first_err = None;
    for id in request_ids {
        if let Err(e) = clear_in(dir, id) {
            first_err.get_or_insert(e);
        }
    }
    first_err.map_or(Ok(()), Err)
}

/// Umur minimal berkas yatim sebelum disapu saat startup: collection yang
/// sesaat gagal dimuat tidak langsung kehilangan riwayatnya.
pub const ORPHAN_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// Hapus berkas riwayat yang id-nya tidak dikenal lagi dan lebih tua dari
/// `min_age`. `known` kosong → tidak melakukan apa pun (collection belum
/// termuat). Mengembalikan jumlah berkas yang dihapus.
pub fn sweep_orphans_in(
    dir: &Path,
    known: &std::collections::HashSet<String>,
    min_age: std::time::Duration,
) -> usize {
    if known.is_empty() {
        return 0;
    }
    let safe: std::collections::HashSet<String> = known
        .iter()
        .map(|id| crate::http_tests::safe_file_id(id))
        .collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(stem) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        if safe.contains(stem) {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= min_age);
        if old_enough && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Id semua request di dalam folder (termasuk sub-folder).
pub fn ids_in_folder(folder: &crate::http_collection::HttpFolder) -> Vec<String> {
    let mut out: Vec<String> = folder.requests.iter().map(|r| r.id.clone()).collect();
    for child in &folder.children {
        out.extend(ids_in_folder(child));
    }
    out
}

/// Id semua request di collection.
pub fn ids_in_workspace(ws: &crate::http_collection::HttpWorkspace) -> Vec<String> {
    let mut out: Vec<String> = ws.requests.iter().map(|r| r.id.clone()).collect();
    for f in &ws.folders {
        out.extend(ids_in_folder(f));
    }
    out
}

/// Cari folder `folder_id` di pohon folder.
pub fn find_folder<'a>(
    folders: &'a [crate::http_collection::HttpFolder],
    folder_id: &str,
) -> Option<&'a crate::http_collection::HttpFolder> {
    for f in folders {
        if f.id == folder_id {
            return Some(f);
        }
        if let Some(found) = find_folder(&f.children, folder_id) {
            return Some(found);
        }
    }
    None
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

    fn resp_with(body: &str, headers: &[(&str, &str)], truncated: bool) -> HttpClientResponse {
        HttpClientResponse {
            status: 200,
            body: body.into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            truncated,
            ..Default::default()
        }
    }

    #[test]
    fn form_encoded_token_response_is_masked() {
        let e = entry_from(
            "POST",
            "https://h/token",
            &resp_with(
                "access_token=abc123&token_type=bearer&expires_in=3600&code=oauthcode",
                &[("Content-Type", "application/x-www-form-urlencoded")],
                false,
            ),
            1,
        );
        assert!(!e.body.contains("abc123"), "{}", e.body);
        assert!(!e.body.contains("oauthcode"), "{}", e.body);
        assert!(e.body.contains("expires_in=3600"), "{}", e.body);
    }

    #[test]
    fn text_plain_jwt_and_bearer_are_masked() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJlX3h5eg";
        let body = format!("Your token: {jwt}\nUse: Bearer sk_live_123 next");
        let e = entry_from(
            "GET",
            "https://h/",
            &resp_with(&body, &[("Content-Type", "text/plain")], false),
            1,
        );
        assert!(!e.body.contains("eyJzdWIi"), "{}", e.body);
        assert!(!e.body.contains("sk_live_123"), "{}", e.body);
        assert!(e.body.contains("Your token:"), "{}", e.body);
        assert!(e.body.contains("next"), "{}", e.body);
    }

    #[test]
    fn truncated_or_broken_json_is_masked() {
        let body = r#"{"access_token":"abc","items":[{"refresh_token": "def"}, 1, 2"#;
        for truncated in [true, false] {
            let e = entry_from(
                "GET",
                "https://h/",
                &resp_with(body, &[("Content-Type", "application/json")], truncated),
                1,
            );
            assert!(!e.body.contains("abc"), "{}", e.body);
            assert!(!e.body.contains("def"), "{}", e.body);
            assert!(e.body.contains("items"), "{}", e.body);
            assert_eq!(e.body_truncated, truncated);
        }
    }

    #[test]
    fn error_text_loses_urls() {
        let mut r = resp_with("", &[], false);
        r.error = Some(
            "error sending request for url (https://h/x?api_key=REAL&sig=S2): timed out".into(),
        );
        let e = entry_from("GET", "https://h/x?api_key=REAL", &r, 1);
        let err = e.error.unwrap();
        assert!(!err.contains("REAL"), "{err}");
        assert!(!err.contains("S2"), "{err}");
        assert!(err.contains("https://h/x"), "{err}");
        assert!(err.contains("timed out"), "{err}");
        assert!(!e.url.contains("REAL"), "{}", e.url);
    }

    #[test]
    fn url_values_and_wider_keys_are_masked() {
        let body = r#"{"next":"https://h/cb?code=XYZ&page=2","pin":"1234","key":"k1","author":"Ann","otp":"9","signature":"s"}"#;
        let e = entry_from(
            "GET",
            "https://h/cb#access_token=FRAG&state=ok",
            &resp_with(
                body,
                &[
                    ("Location", "https://h/cb?code=LOC#access_token=FRAG2"),
                    ("Content-Type", "application/json"),
                ],
                false,
            ),
            1,
        );
        for secret in ["XYZ", "1234", "k1", "\"9\"", "\"s\""] {
            assert!(!e.body.contains(secret), "{secret} in {}", e.body);
        }
        assert!(e.body.contains("page=2"), "{}", e.body);
        assert!(e.body.contains("Ann"), "{}", e.body);
        let loc = &e.headers.iter().find(|(k, _)| k == "Location").unwrap().1;
        assert!(!loc.contains("LOC") && !loc.contains("FRAG2"), "{loc}");
        assert!(!e.url.contains("FRAG"), "{}", e.url);
        assert!(e.url.contains("state=ok"), "{}", e.url);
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
    fn corrupt_file_can_be_moved_aside_or_cleared() {
        let dir = temp_dir();
        std::fs::write(file_in(&dir, "r1"), b"{not json").unwrap();
        let target = move_aside_in(&dir, "r1").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"{not json");
        assert_eq!(load_from(&dir, "r1").unwrap(), Vec::new());
        assert!(append_to(&dir, "r1", entry_from("GET", "h", &resp("x"), 1)).is_ok());

        std::fs::write(file_in(&dir, "r2"), b"[broken").unwrap();
        assert!(load_from(&dir, "r2").is_err());
        clear_in(&dir, "r2").unwrap();
        assert_eq!(load_from(&dir, "r2").unwrap(), Vec::new());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn history_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        append_to(&dir, "r1", entry_from("GET", "h", &resp("x"), 1)).unwrap();
        let mode = std::fs::metadata(file_in(&dir, "r1"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deleted_requests_and_orphans_are_removed() {
        let dir = temp_dir();
        for id in ["keep", "gone1", "gone2", "orphan"] {
            append_to(&dir, id, entry_from("GET", "h", &resp("x"), 1)).unwrap();
        }
        remove_many_in(&dir, &["gone1".to_string(), "gone2".to_string()]).unwrap();
        assert!(!file_in(&dir, "gone1").exists() && !file_in(&dir, "gone2").exists());

        let known: std::collections::HashSet<String> = ["keep".to_string()].into();
        // Belum cukup tua: tidak disapu.
        assert_eq!(sweep_orphans_in(&dir, &known, ORPHAN_MIN_AGE), 0);
        assert!(file_in(&dir, "orphan").exists());
        // Daftar id kosong (collection belum termuat): tidak menyapu apa pun.
        assert_eq!(
            sweep_orphans_in(&dir, &Default::default(), std::time::Duration::ZERO),
            0
        );
        assert_eq!(sweep_orphans_in(&dir, &known, std::time::Duration::ZERO), 1);
        assert!(!file_in(&dir, "orphan").exists());
        assert!(file_in(&dir, "keep").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ids_of_folder_and_workspace() {
        use crate::http_collection::{HttpFolder, HttpWorkspace, SavedRequest};
        let req = |id: &str| SavedRequest {
            id: id.into(),
            ..Default::default()
        };
        let ws = HttpWorkspace {
            requests: vec![req("a")],
            folders: vec![HttpFolder {
                id: "f1".into(),
                requests: vec![req("b")],
                children: vec![HttpFolder {
                    id: "f2".into(),
                    requests: vec![req("c")],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(ids_in_workspace(&ws), vec!["a", "b", "c"]);
        let f1 = find_folder(&ws.folders, "f2").unwrap();
        assert_eq!(ids_in_folder(f1), vec!["c"]);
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
