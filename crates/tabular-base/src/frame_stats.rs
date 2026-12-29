//! Anggaran waktu frame UI: statistik bergulir (p50/p95/maks) dan laporan
//! frame lambat yang dibatasi frekuensinya. Headless supaya bisa diuji tanpa
//! jendela; GUI mengukur `App::ui` lalu memanggil [`FrameStats::record`].

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Anggaran satu update UI. Di atas ini interaksi terasa tersendat (di bawah
/// ~20 fps); frame seperti itu dicatat sebagai lambat.
pub const FRAME_BUDGET_MS: f32 = 50.0;
/// Jumlah frame yang disimpan untuk statistik (~4 detik pada 60 fps).
const WINDOW: usize = 240;
/// Frame awal (startup, muat font, sesi) tidak dihitung.
const WARMUP_FRAMES: u64 = 30;
/// Paling sering satu laporan frame lambat per interval ini.
const REPORT_INTERVAL: Duration = Duration::from_secs(10);

/// Ringkasan untuk overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameSummary {
    pub last_ms: f32,
    pub p50_ms: f32,
    pub p95_ms: f32,
    pub max_ms: f32,
    /// Frame lambat sejak aplikasi dibuka (setelah pemanasan).
    pub slow_total: u64,
}

/// Frame lambat yang perlu dilaporkan ke log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlowFrame {
    pub ms: f32,
    /// Frame lambat lain yang tidak dilaporkan sejak laporan terakhir.
    pub suppressed: u64,
}

#[derive(Debug, Default)]
pub struct FrameStats {
    samples: VecDeque<f32>,
    frames: u64,
    slow_total: u64,
    suppressed: u64,
    last_report: Option<Instant>,
}

impl FrameStats {
    /// Catat satu frame berdurasi `elapsed` pada waktu `now`. Mengembalikan
    /// laporan bila frame melewati anggaran dan interval laporan sudah lewat.
    pub fn record(&mut self, elapsed: Duration, now: Instant) -> Option<SlowFrame> {
        self.frames += 1;
        if self.frames <= WARMUP_FRAMES {
            return None;
        }
        let ms = elapsed.as_secs_f32() * 1000.0;
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(ms);
        if ms <= FRAME_BUDGET_MS {
            return None;
        }
        self.slow_total += 1;
        let due = self
            .last_report
            .is_none_or(|t| now.duration_since(t) >= REPORT_INTERVAL);
        if !due {
            self.suppressed += 1;
            return None;
        }
        self.last_report = Some(now);
        let suppressed = std::mem::take(&mut self.suppressed);
        Some(SlowFrame { ms, suppressed })
    }

    pub fn summary(&self) -> FrameSummary {
        let mut sorted: Vec<f32> = self.samples.iter().copied().collect();
        sorted.sort_by(f32::total_cmp);
        let pick = |q: f32| -> f32 {
            if sorted.is_empty() {
                return 0.0;
            }
            let idx = ((sorted.len() - 1) as f32 * q).round() as usize;
            sorted[idx.min(sorted.len() - 1)]
        };
        FrameSummary {
            last_ms: self.samples.back().copied().unwrap_or(0.0),
            p50_ms: pick(0.5),
            p95_ms: pick(0.95),
            max_ms: sorted.last().copied().unwrap_or(0.0),
            slow_total: self.slow_total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn warmed() -> (FrameStats, Instant) {
        let mut s = FrameStats::default();
        let t = Instant::now();
        for _ in 0..WARMUP_FRAMES {
            assert_eq!(s.record(ms(500), t), None, "warm-up frames are ignored");
        }
        (s, t)
    }

    #[test]
    fn warmup_frames_do_not_count() {
        let (s, _) = warmed();
        assert_eq!(s.summary(), FrameSummary::default());
    }

    #[test]
    fn percentiles_over_the_window() {
        let (mut s, t) = warmed();
        for v in 1..=100 {
            s.record(ms(v), t);
        }
        let sum = s.summary();
        assert_eq!(sum.last_ms.round(), 100.0);
        assert!((sum.p50_ms - 50.0).abs() <= 1.0, "{sum:?}");
        assert!((sum.p95_ms - 95.0).abs() <= 1.0, "{sum:?}");
        assert_eq!(sum.max_ms.round(), 100.0);
        // 51..=100 ms melewati anggaran 50 ms.
        assert_eq!(sum.slow_total, 50);
    }

    #[test]
    fn window_drops_old_samples() {
        let (mut s, t) = warmed();
        s.record(ms(400), t);
        for _ in 0..WINDOW {
            s.record(ms(5), t);
        }
        assert_eq!(s.summary().max_ms.round(), 5.0);
        assert_eq!(s.summary().slow_total, 1, "the total keeps counting");
    }

    #[test]
    fn slow_frames_are_reported_at_most_once_per_interval() {
        let (mut s, t) = warmed();
        assert_eq!(s.record(ms(10), t), None);
        let first = s.record(ms(120), t).expect("first slow frame is reported");
        assert_eq!(first.suppressed, 0);
        assert_eq!(s.record(ms(90), t + Duration::from_secs(1)), None);
        assert_eq!(s.record(ms(80), t + Duration::from_secs(2)), None);
        let next = s
            .record(ms(70), t + REPORT_INTERVAL + Duration::from_secs(1))
            .expect("reported again after the interval");
        assert_eq!(next.suppressed, 2);
        assert!((next.ms - 70.0).abs() < 0.5);
    }
}
