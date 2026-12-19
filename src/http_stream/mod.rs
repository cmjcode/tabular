//! Request stream tanpa UI: WebSocket dan Server-Sent Events. Sesi berjalan
//! di runtime tokio bersama dan berkomunikasi dengan UI lewat channel:
//! event dari sesi ke UI (`std::sync::mpsc`, dibaca `try_recv` di render),
//! perintah dari UI ke sesi (`tokio::sync::mpsc`). `Drop` pada
//! `StreamHandle` menghentikan task, jadi menutup tab menutup koneksi.

pub mod sse;

pub use sse::{SseEvent, SseParser};

use std::collections::VecDeque;

use crate::http_send::{RequestSpec, SendContext};
use crate::models::structs::{HttpAuthType, RequestKind};

/// Pesan terbanyak di log satu tab; yang tertua dibuang.
pub const MAX_LOG: usize = 2_000;
/// Event terbanyak yang diambil dari channel per frame.
pub const MAX_DRAIN_PER_FRAME: usize = 500;
/// Teks satu pesan yang disimpan untuk ditampilkan (1 MB).
pub const MAX_MESSAGE_TEXT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamEvent {
    Opened {
        status: Option<u16>,
        headers: Vec<(String, String)>,
    },
    Message {
        dir: Direction,
        text: String,
        /// Panjang pesan biner (teks berisi pratinjau hex).
        binary_len: Option<usize>,
        /// Tipe event SSE.
        event: Option<String>,
        /// Id event SSE.
        id: Option<String>,
        /// Waktu (epoch milidetik).
        at_ms: i64,
    },
    Closed {
        code: Option<u16>,
        reason: String,
    },
    Error(String),
}

pub enum StreamCommand {
    SendText(String),
    Ping,
    Close,
}

/// Pegangan satu sesi stream yang berjalan di latar.
pub struct StreamHandle {
    pub events: std::sync::mpsc::Receiver<StreamEvent>,
    commands: tokio::sync::mpsc::UnboundedSender<StreamCommand>,
    abort: tokio::task::AbortHandle,
}

impl StreamHandle {
    /// Kirim perintah ke sesi; galat bila sesi sudah berhenti.
    pub fn send(&self, c: StreamCommand) -> Result<(), String> {
        self.commands
            .send(c)
            .map_err(|_| "The connection is closed".to_string())
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        // Task dihentikan; socket ikut ditutup saat future-nya di-drop.
        self.abort.abort();
    }
}

impl std::fmt::Debug for StreamHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamHandle")
    }
}

type EventTx = std::sync::mpsc::Sender<StreamEvent>;
type CommandRx = tokio::sync::mpsc::UnboundedReceiver<StreamCommand>;

/// Jalankan `session` di runtime bersama dan kembalikan pegangannya.
fn spawn_session<F, Fut>(session: F) -> Result<StreamHandle, String>
where
    F: FnOnce(EventTx, CommandRx) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let rt = crate::runtime::shared().ok_or("Could not start the background runtime")?;
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let task = rt.spawn(session(ev_tx, cmd_rx));
    Ok(StreamHandle {
        events: ev_rx,
        commands: cmd_tx,
        abort: task.abort_handle(),
    })
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Header statis yang bisa dipakai stream; Err untuk auth yang butuh handshake.
pub fn stream_headers(spec: &RequestSpec) -> Result<Vec<(String, String)>, String> {
    let unsupported = match spec.auth_type {
        HttpAuthType::DigestAuth => Some("Digest Auth"),
        HttpAuthType::NtlmAuth => Some("NTLM Auth"),
        HttpAuthType::AwsSignature => Some("AWS Signature"),
        HttpAuthType::OAuth1 => Some("OAuth 1.0"),
        HttpAuthType::OAuth2 if spec.auth.oauth2_access_token.trim().is_empty() => {
            Some("OAuth 2.0 without an access token")
        }
        _ => None,
    };
    if let Some(label) = unsupported {
        return Err(format!(
            "{label} is not supported for WebSocket and SSE requests; use a token or header"
        ));
    }
    let mut headers = spec.headers.clone();
    headers.extend(crate::http_auth::static_headers(spec)?);
    Ok(headers)
}

/// Buka stream SSE. Galat konfigurasi (auth, proxy, sertifikat) muncul di
/// sini, sebelum ada koneksi.
pub fn open_sse(
    ctx: &SendContext,
    spec: RequestSpec,
    last_event_id: Option<String>,
) -> Result<StreamHandle, String> {
    let headers = stream_headers(&spec)?;
    let url = spec.full_url();
    let mut builder = ctx.settings.builder_for_stream(&url)?;
    if let Some(jar) = &ctx.jar {
        builder = builder.cookie_provider(jar.clone());
    }
    let client = builder
        .build()
        .map_err(|e| format!("Could not build the HTTP client: {e}"))?;
    let mut req = client.get(&url);
    // `Accept: */*` bawaan tab diganti; Accept lain dari pengguna dihormati.
    let custom_accept = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("accept") && v.trim() != "*/*");
    for (k, v) in &headers {
        if k.eq_ignore_ascii_case("accept") && !custom_accept {
            continue;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    if !custom_accept {
        req = req.header("Accept", "text/event-stream");
    }
    req = req.header("Cache-Control", "no-cache");
    if let Some(id) = last_event_id.filter(|id| !id.is_empty()) {
        req = req.header("Last-Event-ID", id);
    }
    spawn_session(move |tx, cmds| sse_session(req, tx, cmds))
}

/// Tunggu perintah `Close` (atau UI hilang); perintah lain diabaikan.
async fn wait_close(cmds: &mut CommandRx) {
    loop {
        match cmds.recv().await {
            Some(StreamCommand::Close) | None => return,
            Some(_) => {}
        }
    }
}

fn closed(tx: &EventTx, code: Option<u16>, reason: &str) {
    let _ = tx.send(StreamEvent::Closed {
        code,
        reason: reason.to_string(),
    });
}

/// Pesan galat reqwest lengkap dengan penyebabnya.
fn describe(e: &reqwest::Error) -> String {
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    msg
}

/// Potong teks di batas karakter.
fn cap_text(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut cut = max;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

async fn sse_session(req: reqwest::RequestBuilder, tx: EventTx, mut cmds: CommandRx) {
    let sent = tokio::select! {
        r = req.send() => r,
        _ = wait_close(&mut cmds) => {
            closed(&tx, None, "Disconnected");
            return;
        }
    };
    let mut resp = match sent {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(describe(&e)));
            closed(&tx, None, "Connection failed");
            return;
        }
    };
    let status = resp.status();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    if !status.is_success() {
        // Cuplikan body untuk pesan galat, paling banyak 2 KB.
        let mut body = Vec::new();
        while body.len() < 2048 {
            match resp.chunk().await {
                Ok(Some(c)) => body.extend_from_slice(&c),
                _ => break,
            }
        }
        body.truncate(2048);
        let _ = tx.send(StreamEvent::Error(format!(
            "Server answered {}: {}",
            status.as_u16(),
            String::from_utf8_lossy(&body).trim()
        )));
        closed(
            &tx,
            Some(status.as_u16()),
            &format!("Server answered {}", status.as_u16()),
        );
        return;
    }
    let content_type = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    if !content_type
        .to_ascii_lowercase()
        .starts_with("text/event-stream")
    {
        let shown = if content_type.is_empty() {
            "none".to_string()
        } else {
            content_type
        };
        let _ = tx.send(StreamEvent::Error(format!(
            "The server did not send an event stream (Content-Type: {shown})"
        )));
        closed(&tx, None, "Not an event stream");
        return;
    }
    let _ = tx.send(StreamEvent::Opened {
        status: Some(status.as_u16()),
        headers,
    });
    let mut parser = SseParser::default();
    loop {
        tokio::select! {
            chunk = resp.chunk() => match chunk {
                Ok(Some(bytes)) => {
                    for ev in parser.push(&bytes) {
                        let msg = StreamEvent::Message {
                            dir: Direction::Received,
                            text: cap_text(ev.data, MAX_MESSAGE_TEXT),
                            binary_len: None,
                            event: ev.event,
                            id: ev.id,
                            at_ms: now_ms(),
                        };
                        if tx.send(msg).is_err() {
                            return; // UI sudah tidak mendengar
                        }
                    }
                }
                Ok(None) => {
                    closed(&tx, None, "Server closed the stream");
                    return;
                }
                Err(e) => {
                    let _ = tx.send(StreamEvent::Error(describe(&e)));
                    closed(&tx, None, "Connection lost");
                    return;
                }
            },
            cmd = cmds.recv() => match cmd {
                Some(StreamCommand::Close) | None => {
                    closed(&tx, None, "Disconnected");
                    return;
                }
                // SSE satu arah: kirim pesan dan ping tidak berlaku.
                Some(_) => {}
            }
        }
    }
}

// ─── State UI per tab (headless supaya bisa dites) ──────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub enum StreamStatus {
    #[default]
    Idle,
    Connecting,
    Open,
    Closed(String),
    Failed(String),
}

/// State stream satu tab. Log hanya di memori: tidak pernah ditulis ke disk,
/// ke sesi, atau dikirim ke AI.
#[derive(Debug)]
pub struct StreamUiState {
    pub handle: Option<StreamHandle>,
    /// Jenis request saat koneksi dibuka; berganti jenis memutus koneksi.
    pub handle_kind: Option<RequestKind>,
    pub status: StreamStatus,
    pub log: VecDeque<StreamEvent>,
    /// Pesan lama yang dibuang karena log penuh.
    pub dropped: usize,
    pub filter: String,
    pub composer: String,
    /// Composer berformat JSON (highlight dan cek).
    pub composer_json: bool,
    pub autoscroll: bool,
    pub last_event_id: Option<String>,
    /// Koneksi ke Production sudah dikonfirmasi pengguna.
    pub prod_confirmed: bool,
    /// Indeks baris log yang dibuka.
    pub expanded: Option<usize>,
}

impl Default for StreamUiState {
    fn default() -> Self {
        Self {
            handle: None,
            handle_kind: None,
            status: StreamStatus::Idle,
            log: VecDeque::new(),
            dropped: 0,
            filter: String::new(),
            composer: String::new(),
            composer_json: false,
            autoscroll: true,
            last_event_id: None,
            prod_confirmed: false,
            expanded: None,
        }
    }
}

/// Salinan state tanpa koneksi: koneksi hanya milik tab aslinya.
impl Clone for StreamUiState {
    fn clone(&self) -> Self {
        let status = if self.handle.is_some() {
            StreamStatus::Idle
        } else {
            self.status.clone()
        };
        Self {
            handle: None,
            handle_kind: None,
            status,
            log: self.log.clone(),
            dropped: self.dropped,
            filter: self.filter.clone(),
            composer: self.composer.clone(),
            composer_json: self.composer_json,
            autoscroll: self.autoscroll,
            last_event_id: self.last_event_id.clone(),
            prod_confirmed: false,
            expanded: self.expanded,
        }
    }
}

impl StreamUiState {
    /// Koneksi masih terbuka atau sedang dibuka.
    pub fn is_live(&self) -> bool {
        self.handle.is_some()
            && matches!(self.status, StreamStatus::Connecting | StreamStatus::Open)
    }

    /// Putuskan koneksi (drop handle) dan tandai tertutup.
    pub fn disconnect(&mut self, reason: &str) {
        if self.handle.take().is_some() && self.is_status_live() {
            self.status = StreamStatus::Closed(reason.to_string());
        }
        self.handle_kind = None;
        self.prod_confirmed = false;
    }

    fn is_status_live(&self) -> bool {
        matches!(self.status, StreamStatus::Connecting | StreamStatus::Open)
    }

    /// Masukkan satu event ke log dan perbarui status.
    pub fn apply_event(&mut self, ev: StreamEvent) {
        match &ev {
            StreamEvent::Opened { .. } => self.status = StreamStatus::Open,
            StreamEvent::Closed { reason, .. } => {
                if !matches!(self.status, StreamStatus::Failed(_)) {
                    self.status = StreamStatus::Closed(reason.clone());
                }
            }
            StreamEvent::Error(e) => self.status = StreamStatus::Failed(e.clone()),
            StreamEvent::Message { id: Some(id), .. } if !id.is_empty() => {
                self.last_event_id = Some(id.clone());
            }
            StreamEvent::Message { .. } => {}
        }
        if self.log.len() >= MAX_LOG {
            self.log.pop_front();
            self.dropped += 1;
            self.expanded = self.expanded.and_then(|i| i.checked_sub(1));
        }
        self.log.push_back(ev);
    }

    pub fn clear_log(&mut self) {
        self.log.clear();
        self.dropped = 0;
        self.expanded = None;
    }
}

/// Ambil event dari sesi, paling banyak `MAX_DRAIN_PER_FRAME`. Mengembalikan
/// jumlah yang diambil. Sesi yang berhenti melepas handle-nya.
pub fn drain(state: &mut StreamUiState) -> usize {
    let mut batch = Vec::new();
    let mut gone = false;
    if let Some(h) = &state.handle {
        while batch.len() < MAX_DRAIN_PER_FRAME {
            match h.events.try_recv() {
                Ok(ev) => batch.push(ev),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
    }
    let n = batch.len();
    for ev in batch {
        state.apply_event(ev);
    }
    if gone {
        state.handle = None;
        state.handle_kind = None;
        if state.is_status_live() {
            state.status = StreamStatus::Closed("Disconnected".into());
        }
    }
    n
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::time::Duration;

    pub(crate) const WAIT: Duration = Duration::from_secs(5);

    pub(crate) fn next(h: &StreamHandle) -> StreamEvent {
        h.events.recv_timeout(WAIT).expect("stream event")
    }

    /// Server HTTP mentah: baca head request, kirim head ke channel, tulis
    /// `parts` (dengan jeda), lalu tutup.
    fn serve(parts: Vec<(Duration, Vec<u8>)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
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
            let _ = tx.send(head);
            for (pause, bytes) in parts {
                std::thread::sleep(pause);
                if writer.write_all(&bytes).is_err() {
                    return;
                }
                let _ = writer.flush();
            }
        });
        (url, rx)
    }

    const SSE_HEAD: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";

    fn spec(url: &str) -> RequestSpec {
        RequestSpec {
            url: url.to_string(),
            ..Default::default()
        }
    }

    fn ctx_with_timeout(secs: u32) -> SendContext {
        SendContext {
            settings: std::sync::Arc::new(crate::http_client_config::ClientSettings {
                timeout_secs: secs,
                ..Default::default()
            }),
            jar: None,
        }
    }

    fn message_data(ev: &StreamEvent) -> (Option<String>, String) {
        match ev {
            StreamEvent::Message { event, text, .. } => (event.clone(), text.clone()),
            other => panic!("expected a message, got {other:?}"),
        }
    }

    #[test]
    fn sse_session_delivers_events() {
        let (url, _) = serve(vec![
            (Duration::ZERO, SSE_HEAD.to_vec()),
            (Duration::ZERO, b"event: a\ndata: 1\n\ndata: 2\n\n".to_vec()),
        ]);
        let h = open_sse(&SendContext::default(), spec(&url), None).unwrap();
        assert!(matches!(
            next(&h),
            StreamEvent::Opened {
                status: Some(200),
                ..
            }
        ));
        assert_eq!(message_data(&next(&h)), (Some("a".into()), "1".into()));
        assert_eq!(message_data(&next(&h)), (None, "2".into()));
        assert_eq!(
            next(&h),
            StreamEvent::Closed {
                code: None,
                reason: "Server closed the stream".into()
            }
        );
    }

    #[test]
    fn sse_non_2xx_is_error() {
        let (url, _) = serve(vec![(
            Duration::ZERO,
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 6\r\nConnection: close\r\n\r\nno way"
                .to_vec(),
        )]);
        let h = open_sse(&SendContext::default(), spec(&url), None).unwrap();
        match next(&h) {
            StreamEvent::Error(e) => assert_eq!(e, "Server answered 403: no way"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            next(&h),
            StreamEvent::Closed {
                code: Some(403),
                ..
            }
        ));
    }

    #[test]
    fn sse_wrong_content_type_is_error() {
        let (url, _) = serve(vec![(
            Duration::ZERO,
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec(),
        )]);
        let h = open_sse(&SendContext::default(), spec(&url), None).unwrap();
        match next(&h) {
            StreamEvent::Error(e) => assert!(e.contains("application/json"), "{e}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(next(&h), StreamEvent::Closed { .. }));
    }

    #[test]
    fn sse_is_not_cut_by_request_timeout() {
        let (url, _) = serve(vec![
            (Duration::ZERO, SSE_HEAD.to_vec()),
            (Duration::ZERO, b"data: first\n\n".to_vec()),
            (Duration::from_secs(2), b"data: second\n\n".to_vec()),
        ]);
        let h = open_sse(&ctx_with_timeout(1), spec(&url), None).unwrap();
        assert!(matches!(next(&h), StreamEvent::Opened { .. }));
        assert_eq!(message_data(&next(&h)).1, "first");
        assert_eq!(message_data(&next(&h)).1, "second");
        assert!(matches!(next(&h), StreamEvent::Closed { .. }));
    }

    #[test]
    fn last_event_id_header_is_sent() {
        let (url, heads) = serve(vec![(Duration::ZERO, SSE_HEAD.to_vec())]);
        let mut s = spec(&url);
        s.headers = vec![("Accept".into(), "*/*".into())];
        let _h = open_sse(&SendContext::default(), s, Some("42".into())).unwrap();
        let head = heads.recv_timeout(WAIT).unwrap().to_ascii_lowercase();
        assert!(head.contains("last-event-id: 42"), "{head}");
        assert!(head.contains("accept: text/event-stream"), "{head}");
        assert!(!head.contains("accept: */*"), "{head}");
        assert!(head.contains("cache-control: no-cache"), "{head}");
    }

    #[test]
    fn unsupported_auth_fails_before_connect() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let mut s = spec(&url);
        s.auth_type = HttpAuthType::DigestAuth;
        let err = open_sse(&SendContext::default(), s, None).unwrap_err();
        assert_eq!(
            err,
            "Digest Auth is not supported for WebSocket and SSE requests; use a token or header"
        );
        let mut s = spec(&url);
        s.auth_type = HttpAuthType::OAuth2;
        assert!(open_sse(&SendContext::default(), s, None).is_err());
        std::thread::sleep(Duration::from_millis(300));
        assert!(listener.accept().is_err(), "no connection may be made");
    }

    #[test]
    fn dropping_handle_closes_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(SSE_HEAD);
            let _ = stream.write_all(b"data: hi\n\n");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let started = std::time::Instant::now();
            // read() == 0 berarti klien menutup koneksi.
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
            let _ = tx.send(started.elapsed());
        });
        let h = open_sse(&SendContext::default(), spec(&url), None).unwrap();
        assert!(matches!(next(&h), StreamEvent::Opened { .. }));
        let _ = next(&h);
        let dropped_at = std::time::Instant::now();
        drop(h);
        let _ = rx
            .recv_timeout(WAIT)
            .expect("server saw the connection end");
        assert!(dropped_at.elapsed() < Duration::from_secs(2));
    }

    /// Handle uji dengan channel buatan sendiri.
    pub(crate) fn fake_handle() -> (std::sync::mpsc::Sender<StreamEvent>, StreamHandle) {
        let rt = crate::runtime::shared().unwrap();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let task = rt.spawn(std::future::pending::<()>());
        (
            ev_tx,
            StreamHandle {
                events: ev_rx,
                commands: cmd_tx,
                abort: task.abort_handle(),
            },
        )
    }

    #[test]
    fn log_is_capped_and_counts_dropped() {
        let (tx, h) = fake_handle();
        for i in 0..2_600 {
            tx.send(StreamEvent::Message {
                dir: Direction::Received,
                text: i.to_string(),
                binary_len: None,
                event: None,
                id: None,
                at_ms: 0,
            })
            .unwrap();
        }
        let mut state = StreamUiState {
            handle: Some(h),
            status: StreamStatus::Open,
            ..Default::default()
        };
        assert_eq!(drain(&mut state), MAX_DRAIN_PER_FRAME);
        while drain(&mut state) > 0 {}
        assert_eq!(state.log.len(), MAX_LOG);
        assert_eq!(state.dropped, 600);
        assert_eq!(message_data(state.log.front().unwrap()).1, "600");
        // Pengirim hilang: handle dilepas, status tertutup.
        drop(tx);
        drain(&mut state);
        assert!(state.handle.is_none());
        assert_eq!(state.status, StreamStatus::Closed("Disconnected".into()));
    }

    #[test]
    fn clone_never_carries_the_connection() {
        let (_tx, h) = fake_handle();
        let state = StreamUiState {
            handle: Some(h),
            status: StreamStatus::Open,
            ..Default::default()
        };
        let copy = state.clone();
        assert!(copy.handle.is_none());
        assert_eq!(copy.status, StreamStatus::Idle);
        assert!(state.handle.is_some());
    }
}
