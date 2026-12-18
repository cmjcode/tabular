//! Kerja latar yang hasilnya diterapkan di thread UI.
//!
//! `spawn_then` menjalankan future di runtime bersama; closure `then`
//! dikirim balik lewat channel dan dijalankan pada frame berikutnya oleh
//! `poll_ui_tasks`. Dipakai untuk menggantikan `block_on` di jalur UI: hasil
//! selalu diterapkan ke target asalnya (id tab, key), bukan ke tab aktif.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, mpsc};

use super::Tabular;
use crate::models::enums::DatabasePool;
use crate::models::structs::ConnectionConfig;

type Apply = Box<dyn FnOnce(&mut Tabular) + Send>;

/// State antrian hasil kerja latar milik `Tabular`.
#[derive(Default)]
pub(crate) struct UiTasks {
    channel: Option<(mpsc::Sender<Apply>, mpsc::Receiver<Apply>)>,
    running: HashSet<String>,
}

/// Sumber pool untuk dipakai di dalam task: pool yang sudah ada (langsung
/// atau hasil pembuatan latar), atau pool baru dari config.
pub(crate) struct PoolSource {
    conn: ConnectionConfig,
    direct: Option<DatabasePool>,
    shared: Arc<Mutex<HashMap<i64, DatabasePool>>>,
}

impl PoolSource {
    pub(crate) async fn pool(self) -> Result<DatabasePool, String> {
        if let Some(pool) = self.direct {
            return Ok(pool);
        }
        let id = self.conn.id.unwrap_or_default();
        let shared = crate::connection::pool::lock_or_recover(&self.shared)
            .get(&id)
            .cloned();
        if let Some(pool) = shared {
            return Ok(pool);
        }
        crate::connection::pool::create_connection_pool_for_config(&self.conn).await
    }
}

impl Tabular {
    /// Jalankan `fut` di runtime bersama; `then` dijalankan di thread UI pada
    /// frame berikutnya dengan hasilnya.
    pub(crate) fn spawn_then<T, F, C>(&mut self, fut: F, then: C)
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
        C: FnOnce(&mut Tabular, T) + Send + 'static,
    {
        let sender = self
            .ui_tasks
            .channel
            .get_or_insert_with(mpsc::channel)
            .0
            .clone();
        let wake = self.result_wake_hook();
        self.get_runtime().spawn(async move {
            let value = fut.await;
            let apply: Apply = Box::new(move |t: &mut Tabular| then(t, value));
            let _ = sender.send(apply);
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    /// Seperti [`Self::spawn_then`], tetapi ditolak (`false`) bila task dengan
    /// `key` yang sama masih berjalan (mis. klik ganda).
    pub(crate) fn spawn_then_once<T, F, C>(&mut self, key: String, fut: F, then: C) -> bool
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
        C: FnOnce(&mut Tabular, T) + Send + 'static,
    {
        if !self.ui_tasks.running.insert(key.clone()) {
            return false;
        }
        self.spawn_then(fut, move |t, value| {
            t.ui_tasks.running.remove(&key);
            then(t, value);
        });
        true
    }

    pub(crate) fn ui_task_running(&self, key: &str) -> bool {
        self.ui_tasks.running.contains(key)
    }

    /// Terapkan hasil task yang sudah selesai. Dipanggil tiap frame.
    pub(crate) fn poll_ui_tasks(&mut self) {
        let Some((_, receiver)) = &self.ui_tasks.channel else {
            return;
        };
        let done: Vec<Apply> = receiver.try_iter().collect();
        for apply in done {
            apply(self);
        }
    }

    /// Sumber pool untuk `connection_id`, untuk dibawa ke dalam task.
    pub(crate) fn pool_source(&self, connection_id: i64) -> Option<PoolSource> {
        let conn = self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
            .cloned()?;
        Some(PoolSource {
            conn,
            direct: self.connection_pools.get(&connection_id).cloned(),
            shared: self.shared_connection_pools.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn poll_until(t: &mut Tabular, done: impl Fn(&Tabular) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(t) && Instant::now() < deadline {
            t.poll_ui_tasks();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn spawn_then_applies_result_on_poll() {
        let mut t = Tabular::new();
        t.spawn_then(async { 41 + 1 }, |t, v| t.query_message = v.to_string());
        poll_until(&mut t, |t| t.query_message == "42");
        assert_eq!(t.query_message, "42");
    }

    #[test]
    fn second_drop_while_running_is_ignored() {
        let mut t = Tabular::new();
        let gate = Arc::new(tokio::sync::Notify::new());
        let wait = gate.clone();
        assert!(
            t.spawn_then_once("k".into(), async move { wait.notified().await }, |t, _| t
                .query_message =
                "first".into(),)
        );
        assert!(
            !t.spawn_then_once("k".into(), async {}, |t, _| t.query_message =
                "second".into())
        );
        assert!(t.ui_task_running("k"));
        gate.notify_one();
        poll_until(&mut t, |t| !t.ui_task_running("k"));
        assert!(!t.ui_task_running("k"));
        assert_eq!(t.query_message, "first");
    }
}
