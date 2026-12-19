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

    /// Salinan siap simpan: kredensial di URL proxy (`user:pass@host`)
    /// dipindah ke kolom Username/Password agar kata sandi tidak tertulis
    /// polos di JSON. Galat bila bertentangan dengan isi kolom itu.
    pub fn normalized(&self) -> Result<Self, String> {
        let mut s = self.clone();
        let Ok(mut url) = reqwest::Url::parse(s.proxy.url.trim()) else {
            // URL tidak valid dilaporkan oleh `builder_for` saat kirim.
            return Ok(s);
        };
        let decode = |v: &str| {
            percent_encoding::percent_decode_str(v)
                .decode_utf8_lossy()
                .into_owned()
        };
        let user = decode(url.username());
        let pass = url.password().map(decode);
        if user.is_empty() && pass.is_none() {
            return Ok(s);
        }
        let user_conflict = !s.proxy.username.is_empty() && s.proxy.username != user;
        let pass_conflict =
            !s.proxy.password.is_empty() && pass.as_ref().is_some_and(|p| *p != s.proxy.password);
        if user_conflict || pass_conflict {
            return Err(
                "The proxy URL contains a sign-in that differs from the Username and Password fields. Keep it in the fields only."
                    .to_string(),
            );
        }
        let _ = url.set_username("");
        let _ = url.set_password(None);
        s.proxy.url = url.to_string();
        s.proxy.username = user;
        if let Some(p) = pass {
            s.proxy.password = p;
        }
        Ok(s)
    }

    /// Tulis ke `path` secara atomik. Kata sandi proxy diganti nilai dari
    /// `store_secret(nama, nilai)` (sentinel) sebelum ditulis.
    pub fn save_to(
        &self,
        path: &Path,
        store_secret: impl Fn(&str, &str) -> String,
    ) -> Result<(), String> {
        let mut persisted = self.normalized()?;
        persisted.proxy.password = store_secret(PROXY_SECRET, &persisted.proxy.password);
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
        let normalized = self.normalized()?;
        let password = &normalized.proxy.password;
        if password.is_empty() {
            crate::secrets::delete_secret(PROXY_SECRET);
        } else if password != crate::secrets::SECRET_SENTINEL
            && !crate::secrets::set_secret(PROXY_SECRET, password)
        {
            return Err("Could not store the proxy password in the secret store".to_string());
        }
        normalized.save_to(&settings_path(), |_, value| {
            if value.is_empty() {
                String::new()
            } else {
                crate::secrets::SECRET_SENTINEL.to_string()
            }
        })
    }
}

/// Keputusan TLS untuk satu host.
#[derive(Debug, Clone, PartialEq)]
pub struct TlsChoice {
    pub verify: bool,
    /// (sertifikat PEM, kunci PEM) bila host punya sertifikat klien.
    pub identity: Option<(PathBuf, PathBuf)>,
}

impl ClientSettings {
    /// TLS untuk `host` menurut aturan pertama yang cocok; tanpa aturan,
    /// sertifikat selalu diverifikasi.
    pub fn tls_choice(&self, host: &str) -> TlsChoice {
        match self.rule_for(host) {
            Some(rule) => TlsChoice {
                verify: rule.verify_tls,
                identity: match (&rule.client_cert, &rule.client_key) {
                    (Some(c), Some(k)) => Some((c.clone(), k.clone())),
                    _ => None,
                },
            },
            None => TlsChoice {
                verify: true,
                identity: None,
            },
        }
    }

    /// Seperti [`Self::builder_for`] tanpa batas waktu total, untuk stream
    /// (SSE) yang terbuka lama. Batas waktu koneksi tetap berlaku.
    pub fn builder_for_stream(&self, url: &str) -> Result<reqwest::ClientBuilder, String> {
        let mut no_total = self.clone();
        no_total.timeout_secs = 0;
        no_total.builder_for(url)
    }

    /// Builder dengan timeout, redirect, proxy, TLS per host untuk URL ini.
    /// Galat bila URL proxy tidak valid atau file sertifikat klien tidak
    /// terbaca; request belum terkirim sama sekali.
    pub fn builder_for(&self, url: &str) -> Result<reqwest::ClientBuilder, String> {
        let mut b = reqwest::Client::builder();
        if self.timeout_secs > 0 {
            b = b.timeout(std::time::Duration::from_secs(self.timeout_secs.into()));
        }
        if self.connect_timeout_secs > 0 {
            b = b.connect_timeout(std::time::Duration::from_secs(
                self.connect_timeout_secs.into(),
            ));
        }
        let host = reqwest::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let tls = self.tls_choice(&host);
        b = b.redirect(if self.follow_redirects {
            // Keputusan TLS (verifikasi, sertifikat klien) berlaku untuk
            // seluruh klien, jadi redirect ke host dengan aturan TLS lain
            // dihentikan agar cookie Secure dan sertifikat tidak sampai ke
            // host yang tidak diverifikasi.
            let limited = reqwest::redirect::Policy::limited(self.max_redirects.into());
            let rules = self.clone();
            let first_tls = tls.clone();
            let first_host = host.clone();
            reqwest::redirect::Policy::custom(move |attempt| {
                let next = attempt.url().host_str().unwrap_or_default().to_string();
                if rules.tls_choice(&next) != first_tls {
                    return attempt.error(RedirectTlsMismatch {
                        from: first_host.clone(),
                        to: next,
                    });
                }
                limited.redirect(attempt)
            })
        } else {
            reqwest::redirect::Policy::none()
        });

        if self.proxy.enabled && !self.proxy.url.trim().is_empty() {
            let mut proxy = reqwest::Proxy::all(self.proxy.url.trim())
                .map_err(|e| format!("Invalid proxy URL: {e}"))?;
            if !self.proxy.username.is_empty() {
                proxy = proxy.basic_auth(&self.proxy.username, &self.proxy.password);
            }
            proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&self.proxy.no_proxy));
            b = b.proxy(proxy);
        }

        if let Some(rule) = self.rule_for(&host)
            && rule.client_cert.is_some() != rule.client_key.is_some()
        {
            return Err(format!(
                "Client certificate for {} needs both a certificate and a key file",
                rule.pattern
            ));
        }
        b = b.tls_danger_accept_invalid_certs(!tls.verify);
        if let Some((cert, key)) = tls.identity {
            let mut pem = std::fs::read(&cert)
                .map_err(|e| format!("Cannot read client certificate {}: {e}", cert.display()))?;
            // Satu file gabungan (sertifikat + kunci) cukup dibaca sekali.
            if key != cert {
                let key_bytes = std::fs::read(&key)
                    .map_err(|e| format!("Cannot read client key {}: {e}", key.display()))?;
                pem.push(b'\n');
                pem.extend_from_slice(&key_bytes);
            }
            let identity = reqwest::Identity::from_pem(&pem).map_err(|e| {
                format!(
                    "Client certificate {} is not a PEM certificate with an unencrypted key: {e}",
                    cert.display()
                )
            })?;
            b = b.identity(identity);
        }
        Ok(b)
    }
}

/// Redirect dihentikan karena host tujuan punya aturan TLS berbeda.
#[derive(Debug)]
struct RedirectTlsMismatch {
    from: String,
    to: String,
}

impl std::fmt::Display for RedirectTlsMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Redirect from {} to {} was stopped: the hosts have different TLS settings (Preferences > HTTP Client > Hosts)",
            self.from, self.to
        )
    }
}

impl std::error::Error for RedirectTlsMismatch {}

/// Pesan galat kirim yang menyebut pengaturan yang relevan.
pub fn describe_send_error(e: &reqwest::Error, settings: &ClientSettings) -> String {
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        if let Some(m) = s.downcast_ref::<RedirectTlsMismatch>() {
            return m.to_string();
        }
        source = s.source();
    }
    if e.is_timeout() {
        if e.is_connect() && settings.connect_timeout_secs > 0 {
            format!(
                "Connection timed out after {} s (Preferences > HTTP Client)",
                settings.connect_timeout_secs
            )
        } else {
            format!(
                "Request timed out after {} s (Preferences > HTTP Client)",
                settings.timeout_secs
            )
        }
    } else if e.is_redirect() {
        format!("Too many redirects (limit {})", settings.max_redirects)
    } else {
        e.to_string()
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

    /// Server lokal yang melayani `conns` koneksi: tiap header request
    /// dikirim ke channel, lalu dibalas `reply(head)`.
    fn server(
        conns: usize,
        reply: impl Fn(&str) -> Vec<u8> + Send + 'static,
    ) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..conns {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let out = reply(&head);
                let _ = tx.send(head);
                let _ = writer.write_all(&out);
            }
        });
        (addr, rx)
    }

    fn ok_reply(_: &str) -> Vec<u8> {
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
    }

    fn redirect_reply(_: &str) -> Vec<u8> {
        b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec()
    }

    /// Kirim GET lewat klien dari `settings` dan jalur auth yang sama dengan
    /// UI; hasilnya status atau pesan galat.
    fn get(settings: &ClientSettings, url: &str) -> Result<u16, String> {
        let spec = crate::http_send::RequestSpec {
            url: url.to_string(),
            ..Default::default()
        };
        let client = settings
            .builder_for(url)?
            .build()
            .map_err(|e| e.to_string())?;
        let settings = settings.clone();
        crate::runtime::block_on(async move {
            crate::http_auth::execute(&client, &spec, &settings)
                .await
                .map(|r| r.response.status().as_u16())
        })
        .unwrap()
    }

    #[test]
    fn timeout_reports_after_configured_seconds() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let held = listener.accept();
            std::thread::sleep(std::time::Duration::from_secs(3));
            drop(held);
        });
        let settings = ClientSettings {
            timeout_secs: 1,
            ..Default::default()
        };
        let started = std::time::Instant::now();
        let err = get(&settings, &url).unwrap_err();
        assert!(err.contains("timed out after 1 s"), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_millis(2500));
    }

    #[test]
    fn redirects_not_followed_when_disabled() {
        let (addr, _rx) = server(1, redirect_reply);
        let settings = ClientSettings {
            follow_redirects: false,
            ..Default::default()
        };
        assert_eq!(get(&settings, &format!("http://{addr}/")), Ok(302));
    }

    #[test]
    fn redirect_limit_is_enforced() {
        let (addr, _rx) = server(10, redirect_reply);
        let settings = ClientSettings {
            max_redirects: 2,
            ..Default::default()
        };
        let err = get(&settings, &format!("http://{addr}/")).unwrap_err();
        assert!(err.contains("Too many redirects"), "{err}");
    }

    #[test]
    fn proxy_receives_absolute_form_request() {
        let (proxy, rx) = server(1, ok_reply);
        let mut settings = ClientSettings::default();
        settings.proxy.enabled = true;
        settings.proxy.url = format!("http://{proxy}");
        assert_eq!(get(&settings, "http://example.invalid/x"), Ok(200));
        let head = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(
            head.starts_with("GET http://example.invalid/x HTTP/1.1"),
            "{head}"
        );
    }

    #[test]
    fn no_proxy_host_bypasses_proxy() {
        let (proxy, proxy_rx) = server(1, ok_reply);
        let (target, target_rx) = server(1, ok_reply);
        let mut settings = ClientSettings::default();
        settings.proxy.enabled = true;
        settings.proxy.url = format!("http://{proxy}");
        settings.proxy.no_proxy = "127.0.0.1".into();
        assert_eq!(get(&settings, &format!("http://{target}/direct")), Ok(200));
        let head = target_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(head.starts_with("GET /direct HTTP/1.1"), "{head}");
        assert!(proxy_rx.try_recv().is_err());
    }

    #[test]
    fn invalid_proxy_url_is_error() {
        let mut settings = ClientSettings::default();
        settings.proxy.enabled = true;
        settings.proxy.url = "::not a url::".into();
        let err = settings.builder_for("http://a.test/").unwrap_err();
        assert!(err.starts_with("Invalid proxy URL"), "{err}");
    }

    #[test]
    fn tls_choice_follows_first_matching_rule() {
        let s = ClientSettings {
            hosts: vec![
                HostRule {
                    pattern: "*.a.test".into(),
                    verify_tls: false,
                    ..Default::default()
                },
                HostRule {
                    pattern: "x.a.test".into(),
                    verify_tls: true,
                    client_cert: Some("/c.pem".into()),
                    client_key: Some("/k.pem".into()),
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            s.tls_choice("x.a.test"),
            TlsChoice {
                verify: false,
                identity: None
            }
        );
        assert_eq!(
            s.tls_choice("other.test"),
            TlsChoice {
                verify: true,
                identity: None
            }
        );
    }

    #[test]
    fn missing_client_cert_names_path() {
        let missing = temp_dir().join("nope-cert.pem");
        let s = ClientSettings {
            hosts: vec![HostRule {
                pattern: "secure.test".into(),
                client_cert: Some(missing.clone()),
                client_key: Some(missing.with_file_name("nope-key.pem")),
                ..Default::default()
            }],
            ..Default::default()
        };
        let err = s.builder_for("https://secure.test/").unwrap_err();
        assert!(err.starts_with("Cannot read client certificate"), "{err}");
        assert!(err.contains(&missing.display().to_string()), "{err}");
        // Host lain tidak tersentuh aturan ini.
        assert!(s.builder_for("https://other.test/").is_ok());
    }

    /// Seperti [`get`] tetapi dengan spec lengkap (mis. auth OAuth 2.0).
    fn get_spec(
        settings: &ClientSettings,
        spec: crate::http_send::RequestSpec,
    ) -> Result<u16, String> {
        let client = settings
            .builder_for(&spec.full_url())?
            .build()
            .map_err(|e| e.to_string())?;
        let settings = settings.clone();
        crate::runtime::block_on(async move {
            crate::http_auth::execute(&client, &spec, &settings)
                .await
                .map(|r| r.response.status().as_u16())
        })
        .unwrap()
    }

    #[test]
    fn redirect_to_host_with_other_tls_rule_is_stopped() {
        let (target, target_rx) = server(1, ok_reply);
        let target_port = target.rsplit(':').next().unwrap().to_string();
        let location = format!("http://localhost:{target_port}/next");
        let (first, _rx) = server(1, move |_| {
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .into_bytes()
        });
        let settings = ClientSettings {
            hosts: vec![HostRule {
                pattern: "127.0.0.1".into(),
                verify_tls: false,
                ..Default::default()
            }],
            ..Default::default()
        };
        let err = get(&settings, &format!("http://{first}/")).unwrap_err();
        assert!(err.contains("different TLS settings"), "{err}");
        assert!(err.contains("localhost"), "{err}");
        assert!(
            target_rx
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "the unverified hop must not be contacted"
        );
    }

    #[test]
    fn redirect_within_same_tls_rule_is_followed() {
        let (addr, _rx) = server(2, |head| {
            if head.starts_with("GET /next") {
                ok_reply(head)
            } else {
                redirect_reply(head)
            }
        });
        let settings = ClientSettings {
            hosts: vec![HostRule {
                pattern: "127.0.0.1".into(),
                verify_tls: false,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(get(&settings, &format!("http://{addr}/")), Ok(200));
    }

    #[test]
    fn oauth_token_fetch_uses_token_host_rules() {
        let (addr, _rx) = server(1, ok_reply);
        let missing = temp_dir().join("token-cert.pem");
        let settings = ClientSettings {
            hosts: vec![HostRule {
                pattern: "token.invalid".into(),
                client_cert: Some(missing.clone()),
                client_key: Some(missing.clone()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut spec = crate::http_send::RequestSpec {
            url: format!("http://{addr}/api"),
            auth_type: crate::models::structs::HttpAuthType::OAuth2,
            ..Default::default()
        };
        spec.auth.oauth2_grant = crate::http_auth::OAuth2Grant::ClientCredentials;
        spec.auth.oauth2_token_url = "http://token.invalid/token".into();
        spec.auth.oauth2_client_id = format!("id-{}", crate::http_collection::unique_id("t"));
        let err = get_spec(&settings, spec).unwrap_err();
        assert!(err.contains("Cannot read client certificate"), "{err}");
    }

    #[test]
    fn proxy_url_credentials_move_to_fields() {
        let path = temp_dir().join("http_client.json");
        let mut s = ClientSettings::default();
        s.proxy.enabled = true;
        s.proxy.url = "http://me:p%40ss@proxy.local:3128".into();
        let stored = std::cell::RefCell::new(String::new());
        s.save_to(&path, |_, value| {
            *stored.borrow_mut() = value.to_string();
            "@secret".to_string()
        })
        .unwrap();
        assert_eq!(*stored.borrow(), "p@ss");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("p%40ss") && !text.contains("p@ss"), "{text}");
        let (back, _) = ClientSettings::load_from(&path, |_, _| "p@ss".to_string());
        assert!(!back.proxy.url.contains('@'), "{}", back.proxy.url);
        assert!(back.proxy.url.contains("proxy.local:3128"));
        assert_eq!(back.proxy.username, "me");
        assert_eq!(back.proxy.password, "p@ss");
    }

    #[test]
    fn proxy_url_credentials_conflicting_with_fields_are_refused() {
        let path = temp_dir().join("http_client.json");
        let mut s = ClientSettings::default();
        s.proxy.url = "http://me:pw@proxy.local:3128".into();
        s.proxy.username = "someone-else".into();
        let err = s.save_to(&path, |_, v| v.to_string()).unwrap_err();
        assert!(err.contains("Username and Password"), "{err}");
        assert!(!path.exists());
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
