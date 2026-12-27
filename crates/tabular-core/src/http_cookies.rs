//! Jar cookie per koleksi HTTP. Membungkus `cookie_store::CookieStore`
//! (pencocokan RFC 6265) sebagai `reqwest::cookie::CookieStore`, satu jar per
//! koleksi. Nilai cookie tidak pernah ditulis ke log dan tidak dikirim ke AI.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// Kunci jar untuk request di luar koleksi.
pub const SCRATCH_JAR: &str = "scratch";

/// Kunci jar dari id koleksi; `None`/kosong → [`SCRATCH_JAR`].
pub fn jar_key(workspace_id: Option<&str>) -> String {
    match workspace_id.map(str::trim) {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => SCRATCH_JAR.to_string(),
    }
}

/// Nama entri secret store untuk jar `key` yang disimpan permanen.
pub fn secret_name(key: &str) -> String {
    format!("http_cookies:{key}")
}

/// Satu baris cookie untuk tampilan.
#[derive(Clone, Debug, PartialEq)]
pub struct CookieRow {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    /// Waktu kedaluwarsa (UTC) untuk cookie permanen.
    pub expires: Option<String>,
    pub secure: bool,
    pub http_only: bool,
    /// Cookie sesi: hilang saat aplikasi ditutup.
    pub session: bool,
}

/// Jar cookie satu koleksi.
pub struct CollectionJar(Mutex<cookie_store::CookieStore>);

impl Default for CollectionJar {
    fn default() -> Self {
        Self::new()
    }
}

fn format_expiry(at: &cookie_store::CookieExpiration) -> Option<String> {
    match at {
        cookie_store::CookieExpiration::AtUtc(t) => {
            chrono::DateTime::from_timestamp(t.unix_timestamp(), 0)
                .map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        }
        cookie_store::CookieExpiration::SessionEnd => None,
    }
}

fn row_of(c: &cookie_store::Cookie<'_>) -> CookieRow {
    let expires = format_expiry(&c.expires);
    CookieRow {
        domain: c
            .domain
            .as_cow()
            .map(|d| d.into_owned())
            .unwrap_or_default(),
        path: String::from(&c.path),
        name: c.name().to_string(),
        value: c.value().to_string(),
        session: expires.is_none(),
        expires,
        secure: c.secure().unwrap_or(false),
        http_only: c.http_only().unwrap_or(false),
    }
}

impl CollectionJar {
    pub fn new() -> Self {
        Self(Mutex::new(cookie_store::CookieStore::new()))
    }

    /// Kunci store; mutex yang teracuni panic di thread lain dipulihkan.
    fn lock(&self) -> MutexGuard<'_, cookie_store::CookieStore> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Cookie yang belum kedaluwarsa, urut domain, path, nama.
    pub fn rows(&self) -> Vec<CookieRow> {
        let store = self.lock();
        let mut rows: Vec<CookieRow> = store.iter_unexpired().map(row_of).collect();
        rows.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));
        rows
    }

    /// Hapus satu cookie; true bila ada yang terhapus.
    pub fn remove(&self, domain: &str, path: &str, name: &str) -> bool {
        self.lock().remove(domain, path, name).is_some()
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    /// JSON cookie permanen yang belum kedaluwarsa (tanpa cookie sesi).
    pub fn persistent_json(&self) -> Result<String, String> {
        let mut buf = Vec::new();
        cookie_store::serde::json::save(&self.lock(), &mut buf).map_err(|e| e.to_string())?;
        String::from_utf8(buf).map_err(|e| e.to_string())
    }

    /// Kebalikan [`Self::persistent_json`].
    pub fn from_json(json: &str) -> Result<Self, String> {
        let store = cookie_store::serde::json::load(std::io::Cursor::new(json.as_bytes()))
            .map_err(|e| format!("Stored cookies are damaged: {e}"))?;
        Ok(Self(Mutex::new(store)))
    }
}

impl reqwest::cookie::CookieStore for CollectionJar {
    fn set_cookies(
        &self,
        cookie_headers: &mut dyn Iterator<Item = &reqwest::header::HeaderValue>,
        url: &url::Url,
    ) {
        let parsed = cookie_headers.filter_map(|v| {
            let text = v.to_str().ok()?;
            cookie_store::RawCookie::parse(text.to_string()).ok()
        });
        self.lock().store_response_cookies(parsed, url);
    }

    fn cookies(&self, url: &url::Url) -> Option<reqwest::header::HeaderValue> {
        let line = self
            .lock()
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        if line.is_empty() {
            return None;
        }
        reqwest::header::HeaderValue::from_str(&line).ok()
    }
}

/// Semua jar yang dikenal dalam sesi ini, per kunci koleksi.
#[derive(Default)]
pub struct CookieJars {
    jars: Mutex<HashMap<String, Arc<CollectionJar>>>,
    /// Kunci yang sudah dicoba dimuat dari secret store sesi ini.
    loaded: Mutex<std::collections::HashSet<String>>,
}

impl CookieJars {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<CollectionJar>>> {
        self.jars
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Jar untuk `key`; dibuat kosong bila belum ada.
    pub fn jar(&self, key: &str) -> Arc<CollectionJar> {
        self.lock()
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(CollectionJar::new()))
            .clone()
    }

    /// Pasang jar hasil muat dari disk (menggantikan yang ada).
    pub fn insert(&self, key: &str, jar: CollectionJar) {
        self.lock().insert(key.to_string(), Arc::new(jar));
    }

    pub fn keys(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }
}

impl CollectionJar {
    pub fn is_empty(&self) -> bool {
        self.lock().iter_any().next().is_none()
    }

    /// Isi jar dari JSON tersimpan bila jar masih kosong; cookie yang sudah
    /// diterima sesi ini lebih baru dan tidak ditimpa.
    fn load_json_if_empty(&self, json: &str) -> Result<(), String> {
        let loaded = Self::from_json(json)?;
        let mut store = self.lock();
        if store.iter_any().next().is_none() {
            *store = loaded
                .0
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        Ok(())
    }
}

impl CookieJars {
    /// Muat jar `key` dari penyimpanan sekali per sesi. `read(nama_secret)`
    /// membaca JSON tersimpan. Dipanggil dari thread latar, bukan render.
    pub fn ensure_loaded(
        &self,
        key: &str,
        read: impl FnOnce(&str) -> Option<String>,
    ) -> Result<(), String> {
        {
            let mut loaded = self
                .loaded
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !loaded.insert(key.to_string()) {
                return Ok(());
            }
        }
        match read(&secret_name(key)) {
            Some(json) if !json.trim().is_empty() => self.jar(key).load_json_if_empty(&json),
            _ => Ok(()),
        }
    }
}

/// Muat jar `key` dari secret store (sekali per sesi).
pub fn load_stored(jars: &CookieJars, key: &str) -> Result<(), String> {
    jars.ensure_loaded(key, crate::secrets::get_secret)
}

/// Tulis cookie permanen `jar` ke entri `name`; tanpa cookie permanen,
/// entrinya dihapus.
fn write_jar(
    name: &str,
    jar: &CollectionJar,
    set: impl Fn(&str, &str) -> bool,
    delete: impl Fn(&str),
) -> Result<(), String> {
    if !jar.rows().iter().any(|r| !r.session) {
        delete(name);
        return Ok(());
    }
    let json = jar.persistent_json()?;
    if set(name, &json) {
        Ok(())
    } else {
        Err("Could not store cookies in the secret store".to_string())
    }
}

/// Simpan cookie permanen jar `key` ke secret store.
pub fn persist(key: &str, jar: &CollectionJar) -> Result<(), String> {
    write_jar(
        &secret_name(key),
        jar,
        crate::secrets::set_secret,
        crate::secrets::delete_secret,
    )
}

/// Cookie yang dihapus dari jendela Cookie Jar.
#[derive(Clone, Debug)]
pub enum Removal {
    One {
        domain: String,
        path: String,
        name: String,
    },
    All,
}

/// Samakan jar tersimpan `key` dengan penghapusan pengguna. Keep cookies
/// aktif: jar sesi (yang sudah memuat data tersimpan) ditulis ulang. Keep
/// nonaktif: cookie tetap dihapus dari data tersimpan bila ada, supaya
/// pengguna selalu bisa menghapusnya.
pub fn update_stored_after_removal(
    key: &str,
    jar: &CollectionJar,
    keep: bool,
    removal: &Removal,
    get: impl Fn(&str) -> Option<String>,
    set: impl Fn(&str, &str) -> bool,
    delete: impl Fn(&str),
) -> Result<(), String> {
    let name = secret_name(key);
    if keep {
        return write_jar(&name, jar, set, delete);
    }
    let Some(stored) = get(&name) else {
        return Ok(());
    };
    match removal {
        Removal::All => {
            delete(&name);
            Ok(())
        }
        Removal::One {
            domain,
            path,
            name: cookie,
        } => {
            let left = CollectionJar::from_json(&stored)?;
            left.remove(domain, path, cookie);
            write_jar(&name, &left, set, delete)
        }
    }
}

/// Nilai cookie yang ditampilkan tersamar penuh; panjangnya pun tidak
/// terlihat.
pub fn masked_value(_value: &str) -> &'static str {
    "********"
}

/// [`persist`] dari kode latar; kegagalan dilaporkan, tidak pernah diam.
pub fn persist_or_report(key: &str, jar: &CollectionJar) {
    if let Err(e) = persist(key, jar) {
        crate::persist_notice::report("http_cookies", crate::persist_notice::Level::Warning, e);
    }
}

/// Cookie dari header `Set-Cookie` sebuah respons, untuk tab Cookies.
/// Header yang tidak bisa diurai dilewati. Domain/Path kosong bila server
/// tidak mengirim atribut itu.
pub fn response_cookies(headers: &[(String, String)]) -> Vec<CookieRow> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, v)| cookie_store::RawCookie::parse(v.trim().to_string()).ok())
        .filter(|c| !c.name().is_empty())
        .map(|c| {
            let expires = match (c.max_age(), c.expires_datetime()) {
                (Some(age), _) => Some(format!("in {} s", age.whole_seconds())),
                (None, Some(at)) => chrono::DateTime::from_timestamp(at.unix_timestamp(), 0)
                    .map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string()),
                (None, None) => None,
            };
            CookieRow {
                domain: c.domain().unwrap_or_default().to_string(),
                path: c.path().unwrap_or_default().to_string(),
                name: c.name().to_string(),
                value: c.value().to_string(),
                session: expires.is_none(),
                expires,
                secure: c.secure().unwrap_or(false),
                http_only: c.http_only().unwrap_or(false),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::cookie::CookieStore as _;
    use reqwest::header::HeaderValue;

    fn url(s: &str) -> url::Url {
        url::Url::parse(s).unwrap()
    }

    fn set(jar: &CollectionJar, at: &str, headers: &[&str]) {
        let values: Vec<HeaderValue> = headers
            .iter()
            .map(|h| HeaderValue::from_str(h).unwrap())
            .collect();
        jar.set_cookies(&mut values.iter(), &url(at));
    }

    fn sent(jar: &CollectionJar, at: &str) -> Option<String> {
        jar.cookies(&url(at))
            .map(|v| v.to_str().unwrap().to_string())
    }

    #[test]
    fn jar_isolated_per_collection_and_host() {
        let jars = CookieJars::default();
        let a = jars.jar("A");
        set(&a, "http://a.test/", &["sid=1"]);
        assert!(sent(&a, "http://a.test/x").unwrap().contains("sid=1"));
        assert_eq!(sent(&a, "http://b.test/"), None);
        let b = jars.jar("B");
        assert!(b.rows().is_empty());
        assert_eq!(sent(&b, "http://a.test/x"), None);
        // Jar yang sama dikembalikan untuk kunci yang sama.
        assert!(std::sync::Arc::ptr_eq(&a, &jars.jar("A")));
        let mut keys = jars.keys();
        keys.sort();
        assert_eq!(keys, vec!["A".to_string(), "B".to_string()]);
    }

    #[test]
    fn secure_cookie_not_sent_over_http() {
        let jar = CollectionJar::new();
        set(&jar, "https://s.test/", &["tok=1; Secure"]);
        assert!(sent(&jar, "https://s.test/").unwrap().contains("tok=1"));
        assert_eq!(sent(&jar, "http://s.test/"), None);
    }

    #[test]
    fn expired_cookie_not_sent() {
        let jar = CollectionJar::new();
        set(&jar, "http://e.test/", &["old=1; Max-Age=0"]);
        assert_eq!(sent(&jar, "http://e.test/"), None);
    }

    #[test]
    fn json_roundtrip_drops_session_cookies() {
        let jar = CollectionJar::new();
        set(
            &jar,
            "http://p.test/",
            &["sess=1; Path=/", "keep=2; Path=/; Max-Age=3600"],
        );
        assert_eq!(jar.rows().len(), 2);
        let json = jar.persistent_json().unwrap();
        assert!(!json.contains("sess"));
        let back = CollectionJar::from_json(&json).unwrap();
        let rows = back.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "keep");
        assert_eq!(rows[0].value, "2");
        assert!(!rows[0].session);
        assert!(rows[0].expires.is_some());
        assert!(CollectionJar::from_json("{not json").is_err());
    }

    #[test]
    fn remove_and_clear() {
        let jar = CollectionJar::new();
        set(&jar, "http://r.test/app/", &["a=1; Path=/", "b=2; Path=/"]);
        let rows = jar.rows();
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(rows[0].domain, "r.test");
        assert_eq!(rows[0].path, "/");
        assert!(jar.remove("r.test", "/", "a"));
        assert!(!jar.remove("r.test", "/", "a"));
        assert_eq!(jar.rows().len(), 1);
        jar.clear();
        assert!(jar.rows().is_empty());
    }

    #[test]
    fn ensure_loaded_reads_once_and_keeps_live_cookies() {
        let stored = CollectionJar::new();
        set(&stored, "http://p.test/", &["keep=2; Path=/; Max-Age=3600"]);
        let json = stored.persistent_json().unwrap();

        let jars = CookieJars::default();
        let calls = std::cell::Cell::new(0);
        let read = |name: &str| {
            calls.set(calls.get() + 1);
            assert_eq!(name, "http_cookies:ws");
            Some(json.clone())
        };
        jars.ensure_loaded("ws", read).unwrap();
        jars.ensure_loaded("ws", read).unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(jars.jar("ws").rows()[0].name, "keep");

        // Jar yang sudah berisi cookie sesi ini tidak ditimpa data lama.
        let live = jars.jar("other");
        set(&live, "http://p.test/", &["fresh=1"]);
        jars.ensure_loaded("other", |_| Some(json.clone())).unwrap();
        let names: Vec<String> = live.rows().into_iter().map(|r| r.name).collect();
        assert_eq!(names, vec!["fresh".to_string()]);

        // Data rusak: galat, jar tetap kosong.
        assert!(jars.ensure_loaded("bad", |_| Some("{x".into())).is_err());
        assert!(jars.jar("bad").rows().is_empty());
    }

    #[test]
    fn response_cookies_parses_attributes() {
        let headers = vec![
            ("Content-Type".to_string(), "text/plain".to_string()),
            (
                "Set-Cookie".to_string(),
                "sid=1; Path=/; Secure; HttpOnly".to_string(),
            ),
            ("set-cookie".to_string(), "=;;garbage".to_string()),
        ];
        let rows = response_cookies(&headers);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let r = &rows[0];
        assert_eq!((r.name.as_str(), r.value.as_str()), ("sid", "1"));
        assert_eq!(r.path, "/");
        assert!(r.secure && r.http_only && r.session);
        let aged = response_cookies(&[("Set-Cookie".into(), "a=b; Max-Age=60".into())]);
        assert_eq!(aged[0].expires.as_deref(), Some("in 60 s"));
        assert!(!aged[0].session);
    }

    /// Secret store tiruan untuk tes.
    #[derive(Default)]
    struct FakeStore(std::cell::RefCell<HashMap<String, String>>);

    impl FakeStore {
        fn get(&self, k: &str) -> Option<String> {
            self.0.borrow().get(k).cloned()
        }
        fn set(&self, k: &str, v: &str) -> bool {
            self.0.borrow_mut().insert(k.to_string(), v.to_string());
            true
        }
        fn delete(&self, k: &str) {
            self.0.borrow_mut().remove(k);
        }
    }

    fn stored_jar() -> String {
        let jar = CollectionJar::new();
        set(
            &jar,
            "http://p.test/",
            &["a=1; Path=/; Max-Age=3600", "b=2; Path=/; Max-Age=3600"],
        );
        jar.persistent_json().unwrap()
    }

    #[test]
    fn delete_with_keep_off_removes_cookie_from_store() {
        let store = FakeStore::default();
        store.set("http_cookies:ws", &stored_jar());
        // Jar sesi ini kosong: cookie tersimpan tidak dimuat saat Keep off.
        let live = CollectionJar::new();
        update_stored_after_removal(
            "ws",
            &live,
            false,
            &Removal::One {
                domain: "p.test".into(),
                path: "/".into(),
                name: "a".into(),
            },
            |k| store.get(k),
            |k, v| store.set(k, v),
            |k| store.delete(k),
        )
        .unwrap();
        let left = CollectionJar::from_json(&store.get("http_cookies:ws").unwrap()).unwrap();
        let names: Vec<String> = left.rows().into_iter().map(|r| r.name).collect();
        assert_eq!(names, vec!["b".to_string()]);
    }

    #[test]
    fn clear_all_with_keep_off_deletes_stored_secret() {
        let store = FakeStore::default();
        store.set("http_cookies:ws", &stored_jar());
        update_stored_after_removal(
            "ws",
            &CollectionJar::new(),
            false,
            &Removal::All,
            |k| store.get(k),
            |k, v| store.set(k, v),
            |k| store.delete(k),
        )
        .unwrap();
        assert!(store.get("http_cookies:ws").is_none());
    }

    #[test]
    fn removal_with_keep_on_rewrites_or_deletes_store() {
        let store = FakeStore::default();
        store.set("http_cookies:ws", &stored_jar());
        let live = CollectionJar::from_json(&stored_jar()).unwrap();
        live.clear();
        update_stored_after_removal(
            "ws",
            &live,
            true,
            &Removal::All,
            |k| store.get(k),
            |k, v| store.set(k, v),
            |k| store.delete(k),
        )
        .unwrap();
        assert!(store.get("http_cookies:ws").is_none());
    }

    #[test]
    fn cookie_values_are_fully_masked() {
        let masked = masked_value("abcdef-secret-value-1234");
        assert_eq!(masked, "********");
        assert_eq!(masked_value("x"), "********");
    }

    #[test]
    fn jar_key_and_secret_name() {
        assert_eq!(jar_key(None), SCRATCH_JAR);
        assert_eq!(jar_key(Some("")), SCRATCH_JAR);
        assert_eq!(jar_key(Some("ws1")), "ws1");
        assert_eq!(secret_name("ws1"), "http_cookies:ws1");
    }
}
