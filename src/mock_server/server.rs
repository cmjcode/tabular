//! Listener HTTP mock di runtime bersama (hyper http1).
//!
//! Satu task accept per server; tiap koneksi di task sendiri dalam `JoinSet`
//! sehingga `stop` (atau drop handle) menutup listener dan memutus semua
//! koneksi yang masih terbuka — tidak ada listener tersisa.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::sync::oneshot;

use super::respond::{MockOptions, MockRequest, MockResponse, respond};
use super::routes::MockRoutes;

/// Jumlah entri log permintaan yang disimpan (yang lama dibuang).
pub const LOG_CAPACITY: usize = 500;
/// Batas body permintaan; lebih besar dijawab 413.
pub const MAX_REQUEST_BODY: usize = 10 * 1024 * 1024;
/// Batas koneksi bersamaan; koneksi berikutnya langsung ditutup.
const MAX_CONNECTIONS: usize = 256;
/// Batas jeda buatan.
const MAX_DELAY_MS: u64 = 60_000;
/// Klien yang tidak menyelesaikan header dalam waktu ini diputus.
const HEADER_TIMEOUT: Duration = Duration::from_secs(30);

/// Satu permintaan yang sudah dijawab (untuk log di tab).
#[derive(Clone, Debug, PartialEq)]
pub struct MockHit {
    pub at: chrono::DateTime<chrono::Local>,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub matched: Option<String>,
    pub example: Option<String>,
    pub millis: u64,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum MockError {
    #[error("Port {0} is in use. Pick another port.")]
    PortInUse(u16),
    #[error("Could not start the mock server: {0}")]
    Bind(String),
    #[error("The background runtime is not available")]
    NoRuntime,
}

/// Status bersama antara handle (UI) dan task server.
struct Shared {
    routes: RwLock<MockRoutes>,
    opts: RwLock<MockOptions>,
    log: Mutex<VecDeque<MockHit>>,
}

/// Server yang sedang berjalan. Drop = stop.
pub struct MockServerHandle {
    pub addr: SocketAddr,
    shared: Arc<Shared>,
    stop: Option<oneshot::Sender<()>>,
}

impl MockServerHandle {
    /// Ganti tabel route; permintaan berikutnya langsung memakainya.
    pub fn update_routes(&self, routes: MockRoutes) {
        *self
            .shared
            .routes
            .write()
            .unwrap_or_else(|e| e.into_inner()) = routes;
    }

    /// Ganti opsi CORS / jeda tanpa restart.
    pub fn update_options(&self, opts: MockOptions) {
        *self.shared.opts.write().unwrap_or_else(|e| e.into_inner()) = opts;
    }

    /// Salinan log, terbaru di akhir.
    pub fn log_snapshot(&self) -> Vec<MockHit> {
        self.shared
            .log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Kosongkan log.
    pub fn clear_log(&self) {
        self.shared
            .log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Hentikan server. Aman dipanggil berkali-kali.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
            log::info!("[MOCK] stopped {}", self.addr);
        }
    }

    pub fn is_running(&self) -> bool {
        self.stop.as_ref().is_some_and(|tx| !tx.is_closed())
    }
}

impl Drop for MockServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Mulai server di `bind:port` (port 0 = pilih bebas). Bind dilakukan
/// sinkron supaya port bentrok langsung jadi error.
pub fn start(
    bind: IpAddr,
    port: u16,
    routes: MockRoutes,
    opts: MockOptions,
) -> Result<MockServerHandle, MockError> {
    let rt = crate::runtime::shared().ok_or(MockError::NoRuntime)?;
    let std_listener = std::net::TcpListener::bind((bind, port)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            MockError::PortInUse(port)
        } else {
            MockError::Bind(e.to_string())
        }
    })?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| MockError::Bind(e.to_string()))?;
    let addr = std_listener
        .local_addr()
        .map_err(|e| MockError::Bind(e.to_string()))?;
    let listener = {
        let _guard = rt.enter();
        tokio::net::TcpListener::from_std(std_listener)
            .map_err(|e| MockError::Bind(e.to_string()))?
    };
    let shared = Arc::new(Shared {
        routes: RwLock::new(routes),
        opts: RwLock::new(opts),
        log: Mutex::new(VecDeque::new()),
    });
    let (tx, mut rx) = oneshot::channel::<()>();
    let task_shared = shared.clone();
    rt.spawn(async move {
        let mut conns = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                // Sinyal stop atau handle di-drop (sender tertutup).
                _ = &mut rx => break,
                accepted = listener.accept() => {
                    while conns.try_join_next().is_some() {}
                    let (stream, _peer) = match accepted {
                        Ok(v) => v,
                        Err(e) => {
                            log::warn!("[MOCK] accept failed on {addr}: {e}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                    };
                    if conns.len() >= MAX_CONNECTIONS {
                        drop(stream);
                        continue;
                    }
                    let conn_shared = task_shared.clone();
                    conns.spawn(async move {
                        let service = service_fn(move |req| handle(req, conn_shared.clone()));
                        let mut builder = http1::Builder::new();
                        builder.timer(TokioTimer::new()).header_read_timeout(HEADER_TIMEOUT);
                        if let Err(e) = builder.serve_connection(TokioIo::new(stream), service).await {
                            log::debug!("[MOCK] connection closed: {e}");
                        }
                    });
                }
            }
        }
        // Listener ditutup di sini; koneksi yang masih terbuka diputus.
        drop(listener);
        conns.shutdown().await;
    });
    log::info!("[MOCK] listening on {addr}");
    Ok(MockServerHandle {
        addr,
        shared,
        stop: Some(tx),
    })
}

async fn handle(
    req: Request<Incoming>,
    shared: Arc<Shared>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let started = Instant::now();
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).to_string(),
            )
        })
        .collect();
    // Content-Length di atas batas ditolak tanpa membaca body; body tanpa
    // panjang dibatasi saat dibaca.
    let declared = hyper::body::Body::size_hint(req.body()).lower();
    let body = if declared > MAX_REQUEST_BODY as u64 {
        Err(())
    } else {
        Limited::new(req.into_body(), MAX_REQUEST_BODY)
            .collect()
            .await
            .map(|_| ())
            .map_err(|_| ())
    };
    let opts = shared
        .opts
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mock_req = MockRequest {
        method: method.clone(),
        path: path.clone(),
        query,
        headers,
    };
    let resp = match body {
        Ok(_) => {
            let routes = shared.routes.read().unwrap_or_else(|e| e.into_inner());
            respond(&routes, &mock_req, &opts)
        }
        Err(_) => too_large(&mock_req, &opts),
    };
    if opts.delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(opts.delay_ms.min(MAX_DELAY_MS))).await;
    }
    let hit = MockHit {
        at: chrono::Local::now(),
        method,
        path,
        status: resp.status,
        matched: resp.matched.clone(),
        example: resp.example.clone(),
        millis: started.elapsed().as_millis() as u64,
    };
    {
        let mut log = shared.log.lock().unwrap_or_else(|e| e.into_inner());
        if log.len() >= LOG_CAPACITY {
            log.pop_front();
        }
        log.push_back(hit);
    }
    Ok(to_hyper(resp))
}

fn too_large(req: &MockRequest, opts: &MockOptions) -> MockResponse {
    // Lewat `respond` dengan tabel kosong hanya untuk header CORS, lalu
    // status dan body diganti.
    let mut resp = respond(&MockRoutes::default(), req, opts);
    resp.status = 413;
    resp.headers
        .retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
    resp.headers
        .push(("Content-Type".into(), "application/json".into()));
    resp.body = serde_json::to_vec(&serde_json::json!({
        "error": format!("Request body is larger than {} MB", MAX_REQUEST_BODY / (1024 * 1024)),
    }))
    .unwrap_or_default();
    resp.matched = None;
    resp
}

fn to_hyper(resp: MockResponse) -> Response<Full<Bytes>> {
    let mut out = Response::new(Full::new(Bytes::from(resp.body)));
    *out.status_mut() = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::OK);
    let headers = out.headers_mut();
    for (k, v) in resp.headers {
        // Header contoh yang tidak valid dilewati, bukan menggagalkan respons.
        if let (Ok(name), Ok(value)) = (
            hyper::header::HeaderName::from_bytes(k.trim().as_bytes()),
            hyper::header::HeaderValue::from_str(v.trim()),
        ) {
            headers.append(name, value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::{HttpWorkspace, SavedExample, SavedRequest};
    use crate::mock_server::routes::compile;
    use std::io::{Read, Write};
    use std::net::Ipv4Addr;

    fn routes(body: &str) -> MockRoutes {
        compile(&HttpWorkspace {
            id: "ws".into(),
            requests: vec![SavedRequest {
                id: "u".into(),
                name: "Users".into(),
                url: "{{base_url}}/users".into(),
                examples: vec![SavedExample {
                    name: "ok".into(),
                    status: 200,
                    body: body.into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    /// Kirim satu permintaan HTTP/1.1 mentah dan kembalikan respons utuh.
    fn raw(addr: SocketAddr, request: &str) -> String {
        let mut s = std::net::TcpStream::connect(addr).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        s.write_all(request.as_bytes()).expect("write");
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn get(addr: SocketAddr, path: &str) -> String {
        raw(
            addr,
            &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
        )
    }

    #[test]
    fn serves_example_over_http() {
        let mut h = start(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            routes("[1,2]"),
            MockOptions::default(),
        )
        .expect("start");
        let out = get(h.addr, "/users");
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");
        assert!(out.ends_with("[1,2]"), "{out}");
        assert!(
            out.to_ascii_lowercase()
                .contains("content-type: application/json")
        );
        // Content-Length di atas batas langsung ditolak tanpa membaca body.
        let out = raw(
            h.addr,
            &format!(
                "POST /users HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                MAX_REQUEST_BODY + 1
            ),
        );
        assert!(
            out.starts_with("HTTP/1.1 413"),
            "{}",
            &out[..out.len().min(200)]
        );
        let log = h.log_snapshot();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].matched.as_deref(), Some("GET /users"));
        assert_eq!(log[0].example.as_deref(), Some("ok"));
        assert_eq!(log[1].status, 413);
        h.stop();
        h.stop();
    }

    #[test]
    fn bind_conflict_is_an_error() {
        let h = start(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            MockRoutes::default(),
            MockOptions::default(),
        )
        .expect("start");
        let port = h.addr.port();
        let err = start(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
            MockRoutes::default(),
            MockOptions::default(),
        )
        .err();
        assert_eq!(err, Some(MockError::PortInUse(port)));
        assert_eq!(
            MockError::PortInUse(port).to_string(),
            format!("Port {port} is in use. Pick another port.")
        );
    }

    #[test]
    fn stop_frees_the_port() {
        let mut h = start(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            MockRoutes::default(),
            MockOptions::default(),
        )
        .expect("start");
        let addr = h.addr;
        h.stop();
        // Task server menutup listener secara asinkron; tunggu sebentar.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut rebound = None;
        while Instant::now() < deadline {
            if let Ok(again) = start(
                addr.ip(),
                addr.port(),
                MockRoutes::default(),
                MockOptions::default(),
            ) {
                rebound = Some(again);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            rebound.is_some(),
            "port {} still taken after stop",
            addr.port()
        );
        // Drop handle juga menghentikan server.
        drop(rebound);
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::net::TcpStream::connect(addr).is_ok() {
            assert!(Instant::now() < deadline, "listener still open after drop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn update_routes_applies_live() {
        let h = start(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            routes("first"),
            MockOptions::default(),
        )
        .expect("start");
        assert!(get(h.addr, "/users").ends_with("first"));
        h.update_routes(routes("second"));
        assert!(get(h.addr, "/users").ends_with("second"));
        assert!(h.is_running());
    }
}
