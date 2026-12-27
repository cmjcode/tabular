//! Pub/Sub Monitor Redis (headless). Satu task latar per tab memegang
//! koneksi `redis::aio::PubSub` khusus (bukan manager bersama, karena
//! koneksi yang berlangganan tidak bisa menjalankan command lain).
//!
//! - Pesan dikirim ke UI lewat `std::sync::mpsc` lalu `wake()` (repaint).
//! - Langganan diubah lewat channel command tanpa memutus koneksi.
//! - `PubSubHandle` di-drop (tab ditutup) = task di-abort dan koneksi lepas.
//! - Koneksi putus = event `Disconnected` sekali, lalu task selesai; tidak
//!   ada retry diam-diam. UI menawarkan Reconnect.

use std::collections::{BTreeSet, VecDeque};

use futures_util::StreamExt;

/// Pesan paling banyak yang disimpan per tab (ring buffer).
pub const PUBSUB_BUFFER: usize = 2000;

/// Batas payload yang disimpan untuk tampilan.
pub const PAYLOAD_LIMIT: usize = 64 * 1024;

/// Penanda payload yang dipotong.
pub const TRUNCATED_SUFFIX: &str = " [truncated]";

#[derive(Clone, Debug)]
pub struct PubSubMessage {
    pub at: chrono::DateTime<chrono::Local>,
    pub channel: String,
    pub pattern: Option<String>,
    /// UTF-8 lossy, paling banyak [`PAYLOAD_LIMIT`] byte (+ penanda).
    pub payload: String,
}

#[derive(Clone, Debug)]
pub enum PubSubEvent {
    Message(PubSubMessage),
    /// Langganan aktif setelah perubahan terakhir.
    Subscribed {
        channels: Vec<String>,
        patterns: Vec<String>,
    },
    Disconnected(String),
}

#[derive(Clone, Debug)]
pub enum PubSubCommand {
    Subscribe(Vec<String>),
    PSubscribe(Vec<String>),
    Unsubscribe(Vec<String>),
    PUnsubscribe(Vec<String>),
}

/// Pegangan task langganan. Drop = task di-abort.
pub struct PubSubHandle {
    pub events: std::sync::mpsc::Receiver<PubSubEvent>,
    commands: tokio::sync::mpsc::UnboundedSender<PubSubCommand>,
    abort: Option<tokio::task::AbortHandle>,
}

impl std::fmt::Debug for PubSubHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PubSubHandle").finish_non_exhaustive()
    }
}

impl PubSubHandle {
    /// Kirim perubahan langganan. `false` bila task sudah berhenti.
    pub fn send(&self, command: PubSubCommand) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Task masih berjalan.
    pub fn is_running(&self) -> bool {
        self.abort.as_ref().is_some_and(|a| !a.is_finished())
    }
}

impl Drop for PubSubHandle {
    fn drop(&mut self) {
        if let Some(abort) = &self.abort {
            abort.abort();
        }
    }
}

/// Ring buffer pesan: pesan tertua dibuang setelah [`PUBSUB_BUFFER`].
#[derive(Clone, Debug, Default)]
pub struct MessageRing {
    items: VecDeque<PubSubMessage>,
}

impl MessageRing {
    pub fn push(&mut self, m: PubSubMessage) {
        if self.items.len() >= PUBSUB_BUFFER {
            self.items.pop_front();
        }
        self.items.push_back(m);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &PubSubMessage> {
        self.items.iter()
    }

    pub fn get(&self, index: usize) -> Option<&PubSubMessage> {
        self.items.get(index)
    }
}

/// Payload untuk tampilan: UTF-8 lossy, dipotong di [`PAYLOAD_LIMIT`] byte.
pub fn display_payload(bytes: &[u8]) -> String {
    if bytes.len() <= PAYLOAD_LIMIT {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut text = String::from_utf8_lossy(&bytes[..PAYLOAD_LIMIT]).into_owned();
    // Karakter multi-byte yang terpotong menjadi U+FFFD; buang.
    while text.ends_with('\u{FFFD}') {
        text.pop();
    }
    text.push_str(TRUNCATED_SUFFIX);
    text
}

fn to_message(msg: &redis::Msg) -> PubSubMessage {
    PubSubMessage {
        at: chrono::Local::now(),
        channel: msg.get_channel_name().to_string(),
        pattern: if msg.from_pattern() {
            msg.get_pattern::<String>().ok()
        } else {
            None
        },
        payload: display_payload(msg.get_payload_bytes()),
    }
}

/// Mulai task langganan untuk `client`. `wake` dipanggil setiap ada event
/// (biasanya `ctx.request_repaint()`).
pub fn start(client: redis::Client, wake: impl Fn() + Send + Sync + 'static) -> PubSubHandle {
    let (events_tx, events) = std::sync::mpsc::channel();
    let (commands, commands_rx) = tokio::sync::mpsc::unbounded_channel();
    let abort = match crate::runtime::shared() {
        Some(rt) => Some(
            rt.spawn(run(client, events_tx, commands_rx, wake))
                .abort_handle(),
        ),
        None => {
            let _ = events_tx.send(PubSubEvent::Disconnected(
                "Background runtime is not available".to_string(),
            ));
            wake();
            None
        }
    };
    PubSubHandle {
        events,
        commands,
        abort,
    }
}

async fn run(
    client: redis::Client,
    events: std::sync::mpsc::Sender<PubSubEvent>,
    mut commands: tokio::sync::mpsc::UnboundedReceiver<PubSubCommand>,
    wake: impl Fn() + Send + Sync + 'static,
) {
    let send = |event: PubSubEvent| {
        let _ = events.send(event);
        wake();
    };
    let timeout = crate::connection::pool::DRIVER_TIMEOUT;
    let pubsub = match tokio::time::timeout(timeout, client.get_async_pubsub()).await {
        Ok(Ok(pubsub)) => pubsub,
        Ok(Err(e)) => {
            send(PubSubEvent::Disconnected(format!("Cannot connect: {e}")));
            return;
        }
        Err(_) => {
            send(PubSubEvent::Disconnected(format!(
                "Connection timed out after {}s",
                timeout.as_secs()
            )));
            return;
        }
    };
    let (mut sink, mut stream) = pubsub.split();
    let mut channels: BTreeSet<String> = BTreeSet::new();
    let mut patterns: BTreeSet<String> = BTreeSet::new();
    send(PubSubEvent::Subscribed {
        channels: Vec::new(),
        patterns: Vec::new(),
    });
    loop {
        tokio::select! {
            command = commands.recv() => {
                // Pengirim di-drop (handle dilepas): selesai.
                let Some(command) = command else { return };
                let result = match &command {
                    PubSubCommand::Subscribe(names) => {
                        let r = sink.subscribe(names).await;
                        if r.is_ok() {
                            channels.extend(names.iter().cloned());
                        }
                        r
                    }
                    PubSubCommand::PSubscribe(names) => {
                        let r = sink.psubscribe(names).await;
                        if r.is_ok() {
                            patterns.extend(names.iter().cloned());
                        }
                        r
                    }
                    PubSubCommand::Unsubscribe(names) => {
                        let r = sink.unsubscribe(names).await;
                        if r.is_ok() {
                            names.iter().for_each(|n| { channels.remove(n); });
                        }
                        r
                    }
                    PubSubCommand::PUnsubscribe(names) => {
                        let r = sink.punsubscribe(names).await;
                        if r.is_ok() {
                            names.iter().for_each(|n| { patterns.remove(n); });
                        }
                        r
                    }
                };
                if let Err(e) = result {
                    send(PubSubEvent::Disconnected(format!("Subscription failed: {e}")));
                    return;
                }
                send(PubSubEvent::Subscribed {
                    channels: channels.iter().cloned().collect(),
                    patterns: patterns.iter().cloned().collect(),
                });
            }
            message = stream.next() => {
                match message {
                    Some(msg) => send(PubSubEvent::Message(to_message(&msg))),
                    None => {
                        send(PubSubEvent::Disconnected("Connection closed".to_string()));
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(payload: &str) -> PubSubMessage {
        PubSubMessage {
            at: chrono::Local::now(),
            channel: "c".into(),
            pattern: None,
            payload: payload.into(),
        }
    }

    #[test]
    fn ring_drops_oldest_after_capacity() {
        let mut ring = MessageRing::default();
        for i in 0..PUBSUB_BUFFER + 5 {
            ring.push(msg(&i.to_string()));
        }
        assert_eq!(ring.len(), PUBSUB_BUFFER);
        assert_eq!(ring.iter().next().unwrap().payload, "5");
        assert_eq!(
            ring.iter().last().unwrap().payload,
            (PUBSUB_BUFFER + 4).to_string()
        );
    }

    #[test]
    fn payload_is_truncated_to_64k() {
        let small = display_payload(b"hello");
        assert_eq!(small, "hello");
        let big = vec![b'a'; PAYLOAD_LIMIT + 100];
        let shown = display_payload(&big);
        assert!(shown.ends_with(TRUNCATED_SUFFIX));
        assert_eq!(shown.len(), PAYLOAD_LIMIT + TRUNCATED_SUFFIX.len());
        // Karakter multi-byte di batas tidak menjadi U+FFFD.
        let mut multi = vec![b'a'; PAYLOAD_LIMIT - 1];
        multi.extend("é".repeat(10).as_bytes());
        let shown = display_payload(&multi);
        assert!(!shown.contains('\u{FFFD}'));
        assert!(shown.len() <= PAYLOAD_LIMIT + TRUNCATED_SUFFIX.len());
    }

    /// Port 1 tidak didengarkan: `Disconnected` datang, lalu drop handle
    /// menghentikan task (tidak ada retry diam-diam).
    #[test]
    fn pubsub_task_stops_on_handle_drop() {
        let client = redis::Client::open("redis://127.0.0.1:1/").expect("client");
        let handle = start(client, || {});
        let event = handle
            .events
            .recv_timeout(
                crate::connection::pool::DRIVER_TIMEOUT + std::time::Duration::from_secs(5),
            )
            .expect("an event arrives");
        assert!(matches!(event, PubSubEvent::Disconnected(_)), "{event:?}");
        let abort = handle.abort.clone().expect("task started");
        drop(handle);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !abort.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(abort.is_finished());
    }
}
