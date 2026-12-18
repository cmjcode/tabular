//! Pengaturan klien HTTP: timeout, redirect, proxy, aturan TLS per host, dan
//! penyimpanan cookie. Disimpan di `<data dir>/http_client.json`; kata sandi
//! proxy disimpan di secret store, JSON hanya berisi sentinel.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Nama entri secret store untuk kata sandi proxy.
pub const PROXY_SECRET: &str = "http_client:proxy_password";

/// Pengaturan klien HTTP yang dipakai setiap kirim request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientSettings {
    /// Batas waktu total per request dalam detik; 0 = tanpa batas.
    pub timeout_secs: u32,
    /// Batas waktu membuka koneksi dalam detik; 0 = tanpa batas.
    pub connect_timeout_secs: u32,
    pub follow_redirects: bool,
    pub max_redirects: u8,
    pub proxy: ProxySettings,
    /// Aturan per host; baris pertama yang cocok menang.
    pub hosts: Vec<HostRule>,
    /// false: jar cookie hanya hidup selama sesi aplikasi.
    pub keep_cookies: bool,
}

impl Default for ClientSettings {
    fn default() -> Self {
        Self {
            timeout_secs: 30,
            connect_timeout_secs: 10,
            follow_redirects: true,
            max_redirects: 10,
            proxy: ProxySettings::default(),
            hosts: Vec::new(),
            keep_cookies: false,
        }
    }
}

/// Proxy HTTP(S) eksplisit. SOCKS tidak didukung.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProxySettings {
    pub enabled: bool,
    pub url: String,
    pub username: String,
    /// Di JSON hanya sentinel secret store; nilai asli diisi saat load.
    pub password: String,
    /// Daftar host dipisah koma yang melewati proxy (format `NO_PROXY`).
    pub no_proxy: String,
}

/// Aturan TLS untuk host yang cocok dengan `pattern`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostRule {
    /// `api.example.com` (persis) atau `*.example.com` (subdomain saja).
    pub pattern: String,
    pub verify_tls: bool,
    /// Sertifikat klien PEM.
    pub client_cert: Option<PathBuf>,
    /// Kunci privat PEM tanpa enkripsi.
    pub client_key: Option<PathBuf>,
}

impl Default for HostRule {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            verify_tls: true,
            client_cert: None,
            client_key: None,
        }
    }
}

/// `<data dir>/http_client.json`.
pub fn settings_path() -> PathBuf {
    crate::directory::get_app_data_dir().join("http_client.json")
}

/// Buang port dari `host` (termasuk bentuk IPv6 `[::1]:8080`).
fn strip_port(host: &str) -> &str {
    let host = host.trim();
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match host.rsplit_once(':') {
        // Hanya satu titik dua = host:port; lebih dari satu = IPv6 polos.
        Some((h, port)) if !h.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    }
}

/// Cocokkan pola host. Huruf besar/kecil dan port diabaikan. `*.x.y` cocok
/// dengan host yang berakhiran `.x.y` dan punya minimal satu label lagi
/// (bukan `x.y` sendiri). Pola tanpa `*` harus sama persis; pola kosong tidak
/// pernah cocok.
pub fn host_matches(pattern: &str, host: &str) -> bool {
    let pattern = pattern.trim().to_ascii_lowercase();
    let host = strip_port(host).to_ascii_lowercase();
    if pattern.is_empty() || host.is_empty() {
        return false;
    }
    match pattern.strip_prefix("*.") {
        Some(suffix) if !suffix.is_empty() => host
            .strip_suffix(suffix)
            .and_then(|head| head.strip_suffix('.'))
            .is_some_and(|label| !label.is_empty()),
        _ => strip_port(&pattern) == host,
    }
}

impl ClientSettings {
    /// Aturan pertama yang cocok dengan `host`.
    pub fn rule_for(&self, host: &str) -> Option<&HostRule> {
        self.hosts.iter().find(|r| host_matches(&r.pattern, host))
    }

    /// Baca pengaturan dari `path`. File tidak ada → default tanpa
    /// peringatan; file rusak/tidak terbaca → default + `Some(pesan)`.
    /// `resolve_secret(nama, nilai_tersimpan)` mengembalikan kata sandi asli.
    pub fn load_from(
        path: &Path,
        resolve_secret: impl Fn(&str, &str) -> String,
    ) -> (Self, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                return (
                    Self::default(),
                    Some(format!(
                        "Could not read HTTP client settings {}: {e}. Using defaults.",
                        path.display()
                    )),
                );
            }
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut s) => {
                if !s.proxy.password.is_empty() {
                    s.proxy.password = resolve_secret(PROXY_SECRET, &s.proxy.password);
                }
                (s, None)
            }
            Err(e) => (
                Self::default(),
                Some(format!(
                    "HTTP client settings {} are damaged ({e}). Using defaults.",
                    path.display()
                )),
            ),
        }
    }

    /// Tulis ke `path` secara atomik. Kata sandi proxy diganti nilai dari
    /// `store_secret(nama, nilai)` (sentinel) sebelum ditulis.
    pub fn save_to(
        &self,
        path: &Path,
        store_secret: impl Fn(&str, &str) -> String,
    ) -> Result<(), String> {
        let mut persisted = self.clone();
        persisted.proxy.password = store_secret(PROXY_SECRET, &self.proxy.password);
        let json = serde_json::to_string_pretty(&persisted).map_err(|e| e.to_string())?;
        crate::directory::write_file_atomically(path, json.as_bytes())
            .map_err(|e| format!("Could not save {}: {e}", path.display()))
    }

    /// Baca dari [`settings_path`]. Peringatan dilaporkan lewat
    /// `persist_notice::report`, tidak pernah diam-diam.
    pub fn load() -> Self {
        let (s, warning) = Self::load_from(&settings_path(), crate::secrets::resolve_readonly);
        if let Some(msg) = warning {
            crate::persist_notice::report(
                "http_client_settings",
                crate::persist_notice::Level::Warning,
                msg,
            );
        }
        s
    }

    /// Simpan ke [`settings_path`]. Kata sandi proxy wajib masuk secret
    /// store; bila gagal, simpan dibatalkan (tidak pernah jatuh ke teks
    /// polos di JSON).
    pub fn save(&self) -> Result<(), String> {
        let password = &self.proxy.password;
        if password.is_empty() {
            crate::secrets::delete_secret(PROXY_SECRET);
        } else if password != crate::secrets::SECRET_SENTINEL
            && !crate::secrets::set_secret(PROXY_SECRET, password)
        {
            return Err("Could not store the proxy password in the secret store".to_string());
        }
        self.save_to(&settings_path(), |_, value| {
            if value.is_empty() {
                String::new()
            } else {
                crate::secrets::SECRET_SENTINEL.to_string()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir =
            std::env::temp_dir().join(crate::http_collection::unique_id("tabular-http-config"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_match_spec() {
        let s = ClientSettings::default();
        assert_eq!(s.timeout_secs, 30);
        assert_eq!(s.connect_timeout_secs, 10);
        assert!(s.follow_redirects);
        assert_eq!(s.max_redirects, 10);
        assert!(!s.keep_cookies);
        assert!(!s.proxy.enabled);
        assert!(s.hosts.is_empty());
    }

    #[test]
    fn host_pattern_matches_only_subdomains() {
        assert!(host_matches("*.dev.local", "api.dev.local"));
        assert!(host_matches("*.dev.local", "API.Dev.Local:8443"));
        assert!(host_matches("*.dev.local", "a.b.dev.local"));
        assert!(!host_matches("*.dev.local", "dev.local"));
        assert!(!host_matches("*.dev.local", "evil-dev.local"));
        assert!(!host_matches("*.dev.local", "dev.local.evil.com"));
        assert!(!host_matches("*.dev.local", ""));
        assert!(host_matches("localhost", "localhost:3000"));
        assert!(!host_matches("", "localhost"));
        assert!(!host_matches("localhost", "notlocalhost"));
    }

    #[test]
    fn rule_for_takes_first_match() {
        let s = ClientSettings {
            hosts: vec![
                HostRule {
                    pattern: "*.a.test".into(),
                    verify_tls: false,
                    ..Default::default()
                },
                HostRule {
                    pattern: "x.a.test".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(s.rule_for("x.a.test").unwrap().pattern, "*.a.test");
        assert!(s.rule_for("b.test").is_none());
    }

    #[test]
    fn corrupt_settings_fall_back_with_warning() {
        let path = temp_dir().join("http_client.json");
        std::fs::write(&path, "{not json").unwrap();
        let (s, warn) = ClientSettings::load_from(&path, |_, v| v.to_string());
        assert_eq!(s, ClientSettings::default());
        let msg = warn.expect("warning");
        assert!(msg.contains(&path.display().to_string()), "{msg}");
    }

    #[test]
    fn missing_file_is_defaults_without_warning() {
        let path = temp_dir().join("absent.json");
        let (s, warn) = ClientSettings::load_from(&path, |_, v| v.to_string());
        assert_eq!(s, ClientSettings::default());
        assert!(warn.is_none());
    }

    #[test]
    fn password_never_written_in_plaintext() {
        let path = temp_dir().join("http_client.json");
        let mut s = ClientSettings::default();
        s.proxy.enabled = true;
        s.proxy.url = "http://proxy.local:3128".into();
        s.proxy.username = "me".into();
        s.proxy.password = "hunter2-very-secret".into();
        s.timeout_secs = 5;
        s.save_to(&path, |name, value| {
            assert_eq!(name, PROXY_SECRET);
            assert_eq!(value, "hunter2-very-secret");
            "@secret".to_string()
        })
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("@secret"));
        let (back, warn) = ClientSettings::load_from(&path, |name, stored| {
            assert_eq!(name, PROXY_SECRET);
            assert_eq!(stored, "@secret");
            "hunter2-very-secret".to_string()
        });
        assert!(warn.is_none());
        assert_eq!(back, s);
    }

    #[test]
    fn save_to_unwritable_path_is_error() {
        let dir = temp_dir();
        let blocker = dir.join("file");
        std::fs::write(&blocker, "x").unwrap();
        // Induk path berupa file biasa, jadi tulis pasti gagal.
        let err = ClientSettings::default()
            .save_to(&blocker.join("http_client.json"), |_, v| v.to_string())
            .unwrap_err();
        assert!(!err.is_empty());
    }
}
