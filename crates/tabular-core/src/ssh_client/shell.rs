//! Backend terminal di atas kanal SSH ber-PTY. Sambungan dibuat di latar;
//! ketikan dan ukuran sebelum tersambung ditahan lalu dikirim.

use std::future::Future;
use std::sync::{Arc, Mutex};

use russh::ChannelMsg;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use super::conn::channel_error;
use super::{SshConn, SshError};
use crate::terminal::session::{SessionFeed, SessionStatus, TermBackend};

/// Lama menunggu server mengakui penutupan kanal.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

enum Cmd {
    Write(Vec<u8>),
    Resize(u16, u16),
    Close,
}

#[derive(Default)]
struct End {
    status: Option<SessionStatus>,
    message: Option<String>,
}

struct SshBackend {
    tx: UnboundedSender<Cmd>,
    end: Arc<Mutex<End>>,
}

impl TermBackend for SshBackend {
    fn write(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(Cmd::Write(bytes));
    }
    fn resize(&self, rows: u16, cols: u16) {
        let _ = self.tx.send(Cmd::Resize(rows, cols));
    }
    fn poll_exit(&mut self) -> Option<SessionStatus> {
        self.end.try_lock().ok()?.status
    }
    fn kill(&mut self) {
        let _ = self.tx.send(Cmd::Close);
    }
    fn end_message(&self) -> Option<String> {
        self.end.lock().ok()?.message.clone()
    }
}

/// Mulai sesi terminal di latar: tunggu `connect`, lalu jalankan `command`
/// (`None` = login shell) di PTY.
pub fn spawn_terminal<F>(
    connect: F,
    command: Option<String>,
    rows: u16,
    cols: u16,
    feed: SessionFeed,
) -> Box<dyn TermBackend>
where
    F: Future<Output = Result<Arc<SshConn>, SshError>> + Send + 'static,
{
    let (tx, rx) = mpsc::unbounded_channel();
    let end = Arc::new(Mutex::new(End::default()));
    let shared = end.clone();
    let started = crate::runtime::spawn(async move {
        let res = run(connect, command, (rows, cols), rx, &feed).await;
        let (status, message) = match res {
            Ok(status) => (status, None),
            Err(SshError::Cancelled) => (SessionStatus::Exited(None), None),
            Err(e) => {
                log::warn!("[SSH] terminal session ended: {e}");
                (SessionStatus::Disconnected, Some(e.to_string()))
            }
        };
        if let Ok(mut e) = shared.lock() {
            *e = End {
                status: Some(status),
                message,
            };
        }
        feed.finished();
    });
    if !started && let Ok(mut e) = end.lock() {
        *e = End {
            status: Some(SessionStatus::Disconnected),
            message: Some("The background runtime is not available".into()),
        };
    }
    Box::new(SshBackend { tx, end })
}

async fn run(
    connect: impl Future<Output = Result<Arc<SshConn>, SshError>>,
    command: Option<String>,
    mut size: (u16, u16),
    mut rx: UnboundedReceiver<Cmd>,
    feed: &SessionFeed,
) -> Result<SessionStatus, SshError> {
    // Ketikan sebelum tersambung ditahan; ukuran cukup yang terakhir.
    let mut early = Vec::new();
    let conn = {
        tokio::pin!(connect);
        loop {
            tokio::select! {
                c = &mut connect => break c?,
                cmd = rx.recv() => match cmd {
                    Some(Cmd::Write(b)) => early.extend(b),
                    Some(Cmd::Resize(r, c)) => size = (r, c),
                    Some(Cmd::Close) | None => return Err(SshError::Cancelled),
                },
            }
        }
    };
    let channel = conn
        .handle
        .channel_open_session()
        .await
        .map_err(channel_error)?;
    let (rows, cols) = (u32::from(size.0), u32::from(size.1));
    channel
        .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
        .await
        .map_err(channel_error)?;
    // Supaya program di host memakai UTF-8; server boleh menolaknya.
    let _ = channel.set_env(false, "LANG", "en_US.UTF-8").await;
    match command {
        Some(c) => channel.exec(true, c).await,
        None => channel.request_shell(true).await,
    }
    .map_err(channel_error)?;
    let (mut read, write) = channel.split();
    // Penulis punya tugas sendiri: bila kirim menunggu jendela SSH, output
    // tetap dibaca (kalau tidak, keduanya saling menunggu).
    let writer = async move {
        if !early.is_empty() && write.data_bytes(early).await.is_err() {
            return;
        }
        while let Some(cmd) = rx.recv().await {
            let sent = match cmd {
                Cmd::Write(b) => write.data_bytes(b).await,
                Cmd::Resize(r, c) => write.window_change(u32::from(c), u32::from(r), 0, 0).await,
                Cmd::Close => break,
            };
            if sent.is_err() {
                return;
            }
        }
        let _ = write.close().await;
    };
    let reader = async {
        let mut status = None;
        while let Some(msg) = read.wait().await {
            match msg {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    if !feed.feed(&data) {
                        return Err(SshError::Cancelled);
                    }
                }
                ChannelMsg::ExitStatus { exit_status } => {
                    status = Some(SessionStatus::Exited(i32::try_from(exit_status).ok()));
                }
                ChannelMsg::ExitSignal { .. } => status = Some(SessionStatus::Exited(None)),
                ChannelMsg::Failure => {
                    return Err(SshError::Channel("no terminal or command allowed".into()));
                }
                ChannelMsg::Close => return Ok(status.unwrap_or(SessionStatus::Exited(None))),
                _ => {}
            }
        }
        status.ok_or(SshError::Lost)
    };
    tokio::pin!(writer, reader);
    tokio::select! {
        r = &mut reader => r,
        // Ditutup dari UI, atau kirim gagal: beri pembaca waktu sebentar untuk
        // menerima status akhirnya.
        () = &mut writer => tokio::time::timeout(CLOSE_WAIT, reader)
            .await
            .unwrap_or(Err(SshError::Lost)),
    }
}
