//! Rincian waktu satu request HTTP: DNS, connect + TLS, menunggu header
//! pertama (TTFB), dan unduh body. DNS diukur lewat pembungkus
//! `reqwest::dns::Resolve`; connect + TLS lewat layer konektor `tower`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

/// Rincian waktu satu request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequestTiming {
    /// None = tidak ada lookup (IP literal atau koneksi tidak dibuka).
    pub dns: Option<Duration>,
    /// TCP + TLS digabung; reqwest tidak memisahkannya.
    pub connect_tls: Option<Duration>,
    /// Koneksi siap → header pertama (TTFB).
    pub wait: Duration,
    /// Header → body selesai.
    pub download: Duration,
    pub total: Duration,
}

#[derive(Default)]
struct Marks {
    dns: Option<Duration>,
    connect_start: Option<Instant>,
    connect_end: Option<Instant>,
}

/// Pencatat waktu untuk satu klien. Untuk auth bolak-balik (Digest, NTLM,
/// token OAuth) yang tersimpan adalah koneksi terakhir.
#[derive(Clone, Default)]
pub(crate) struct TimingProbe(Arc<Mutex<Marks>>);

impl TimingProbe {
    fn marks(&self) -> MutexGuard<'_, Marks> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Resolver DNS yang mencatat lama lookup.
    pub(crate) fn resolver(&self) -> TimingResolver {
        TimingResolver {
            probe: self.clone(),
        }
    }

    /// Layer konektor yang mencatat awal dan akhir pembukaan koneksi.
    pub(crate) fn layer(&self) -> ConnectTimingLayer {
        ConnectTimingLayer {
            probe: self.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_marks_for_test(&self, dns: Option<Duration>, start: Instant, end: Instant) {
        let mut m = self.marks();
        m.dns = dns;
        m.connect_start = Some(start);
        m.connect_end = Some(end);
    }
}

/// Pembungkus `tokio::net::lookup_host` yang mencatat durasinya.
#[derive(Clone)]
pub(crate) struct TimingResolver {
    probe: TimingProbe,
}

impl reqwest::dns::Resolve for TimingResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let probe = self.probe.clone();
        let host = name.as_str().to_string();
        Box::pin(async move {
            let started = Instant::now();
            let result = tokio::net::lookup_host((host.as_str(), 0)).await;
            probe.marks().dns = Some(started.elapsed());
            let addrs: reqwest::dns::Addrs = Box::new(result?.collect::<Vec<_>>().into_iter());
            Ok(addrs)
        })
    }
}

/// Layer `tower` untuk konektor reqwest.
#[derive(Clone)]
pub(crate) struct ConnectTimingLayer {
    probe: TimingProbe,
}

impl<S: Clone> tower_layer::Layer<S> for ConnectTimingLayer {
    type Service = ConnectTiming<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ConnectTiming {
            inner,
            probe: self.probe.clone(),
        }
    }
}

/// Konektor yang dibungkus [`ConnectTimingLayer`].
#[derive(Clone)]
pub(crate) struct ConnectTiming<S> {
    inner: S,
    probe: TimingProbe,
}

impl<S, Req> tower_service::Service<Req> for ConnectTiming<S>
where
    S: tower_service::Service<Req>,
    S::Future: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Req) -> Self::Future {
        {
            // Koneksi baru: lupakan catatan koneksi sebelumnya.
            let mut m = self.probe.marks();
            m.dns = None;
            m.connect_start = Some(Instant::now());
            m.connect_end = None;
        }
        let probe = self.probe.clone();
        let fut = self.inner.call(req);
        Box::pin(async move {
            let out = fut.await;
            probe.marks().connect_end = Some(Instant::now());
            out
        })
    }
}

/// Susun rincian dari catatan probe dan tiga titik waktu kirim. Konektor
/// reqwest menjalankan DNS di dalamnya, jadi connect + TLS = waktu konektor
/// dikurangi DNS. `wait` dihitung dari akhir konektor (atau dari awal kirim
/// bila tidak ada koneksi baru).
pub(crate) fn finish(
    probe: &TimingProbe,
    started: Instant,
    headers_at: Instant,
    done_at: Instant,
) -> RequestTiming {
    let m = probe.marks();
    let connector = match (m.connect_start, m.connect_end) {
        (Some(s), Some(e)) if e >= s && e <= headers_at => Some((s, e)),
        _ => None,
    };
    let (dns, connect_tls, ready_at) = match connector {
        Some((s, e)) => {
            let dns = m.dns;
            let conn = (e - s).saturating_sub(dns.unwrap_or_default());
            (dns, Some(conn), e)
        }
        None => (None, None, started),
    };
    RequestTiming {
        dns,
        connect_tls,
        wait: headers_at.saturating_duration_since(ready_at),
        download: done_at.saturating_duration_since(headers_at),
        total: done_at.saturating_duration_since(started),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn finish_parts_sum_to_total() {
        let t0 = Instant::now();
        let probe = TimingProbe::default();
        probe.set_marks_for_test(
            Some(Duration::from_millis(5)),
            t0 + Duration::from_millis(1),
            t0 + Duration::from_millis(21),
        );
        let headers = t0 + Duration::from_millis(50);
        let done = t0 + Duration::from_millis(80);
        let t = finish(&probe, t0, headers, done);
        assert_eq!(t.dns, Some(Duration::from_millis(5)));
        assert_eq!(t.connect_tls, Some(Duration::from_millis(15)));
        assert_eq!(t.wait, Duration::from_millis(29));
        assert_eq!(t.download, Duration::from_millis(30));
        assert_eq!(t.total, Duration::from_millis(80));
        assert!(t.dns.unwrap() + t.connect_tls.unwrap() + t.wait + t.download <= t.total);
    }

    #[test]
    fn finish_without_connection_measures_wait_from_start() {
        let t0 = Instant::now();
        let probe = TimingProbe::default();
        let t = finish(
            &probe,
            t0,
            t0 + Duration::from_millis(10),
            t0 + Duration::from_millis(12),
        );
        assert_eq!(t.dns, None);
        assert_eq!(t.connect_tls, None);
        assert_eq!(t.wait, Duration::from_millis(10));
        assert_eq!(t.download, Duration::from_millis(2));
    }

    fn ok_server() -> u16 {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let _ = writer
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        });
        port
    }

    fn timed_get(url: String) -> RequestTiming {
        let resp = crate::http_send::send_blocking_with(
            &crate::http_send::SendContext::default(),
            crate::http_send::RequestSpec {
                url,
                ..Default::default()
            },
        );
        assert_eq!(resp.error, None);
        resp.timing.expect("timing")
    }

    #[test]
    fn localhost_request_has_breakdown() {
        let port = ok_server();
        let t = timed_get(format!("http://localhost:{port}/"));
        assert!(t.dns.is_some(), "{t:?}");
        assert!(t.connect_tls.is_some(), "{t:?}");
        assert!(t.total >= t.wait);
    }

    #[test]
    fn ip_literal_has_no_dns() {
        let port = ok_server();
        let t = timed_get(format!("http://127.0.0.1:{port}/"));
        assert_eq!(t.dns, None, "{t:?}");
        assert!(t.connect_tls.is_some(), "{t:?}");
    }
}
