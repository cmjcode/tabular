//! Load test untuk langkah suite: profil durasi, ramp-up, virtual user dan
//! target RPS opsional. Modul headless; UI hanya menerima ringkasan per detik.
//!
//! Aturan keamanan:
//! - load tidak pernah berjalan di environment Production (`load_allowed`);
//! - hanya request baca (GET, HEAD, OPTIONS) yang boleh punya profil load;
//! - run biasa melewati langkah load; hanya `RunScope::include_load` yang
//!   menjalankannya (MCP tidak pernah menyetelnya).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::http_send::RequestSpec;
use crate::http_tests::{HttpTestStep, HttpTestSuite, RunIo, StepResult, TestEvent};
use crate::models::structs::HttpClientResponse;

/// Batas durasi satu profil (detik).
pub const MAX_DURATION_S: u32 = 600;
/// Batas virtual user (thread pengirim).
pub const MAX_VUS: u32 = 200;
/// Batas target request per detik.
pub const MAX_RPS: u32 = 2_000;
/// RPS per virtual user di atas angka ini memicu peringatan lint.
pub const RPS_PER_VU_WARNING: u32 = 50;

/// Profil load satu langkah.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadProfile {
    pub duration_s: u32,
    #[serde(default)]
    pub ramp_up_s: u32,
    pub vus: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_rps: Option<u32>,
}

impl Default for LoadProfile {
    fn default() -> Self {
        Self {
            duration_s: 30,
            ramp_up_s: 5,
            vus: 10,
            target_rps: None,
        }
    }
}

impl LoadProfile {
    /// Profil dengan nilai dijepit ke batas (dipakai runner dan parser AI).
    pub fn clamped(self) -> Self {
        let duration_s = self.duration_s.clamp(1, MAX_DURATION_S);
        Self {
            duration_s,
            ramp_up_s: self.ramp_up_s.min(duration_s),
            vus: self.vus.clamp(1, MAX_VUS),
            target_rps: self.target_rps.map(|r| r.clamp(1, MAX_RPS)),
        }
    }

    /// Perkiraan jumlah request (untuk konfirmasi dan petunjuk UI). Tanpa
    /// target RPS diasumsikan 10 request per detik per VU aktif.
    pub fn estimated_requests(&self) -> u64 {
        let p = self.clamped();
        match p.target_rps {
            Some(rps) => rps as u64 * p.duration_s as u64,
            None => {
                // Selama ramp-up rata-rata separuh VU aktif.
                let full = (p.duration_s - p.ramp_up_s) as u64 * p.vus as u64;
                let ramp = p.ramp_up_s as u64 * p.vus.div_ceil(2) as u64;
                (full + ramp) * 10
            }
        }
    }
}

/// Langkah aktif yang membawa profil load.
pub fn is_load_step(step: &HttpTestStep) -> bool {
    step.enabled && step.load.is_some()
}

/// Suite punya setidaknya satu langkah load yang aktif.
pub fn has_load_steps(suite: &HttpTestSuite) -> bool {
    suite.steps.iter().any(is_load_step)
}

/// Err berisi alasan English bila suite tidak boleh menjalankan load di
/// environment ini. Satu-satunya tempat keputusan ini dibuat (GUI, CLI, MCP).
pub fn load_allowed(suite: &HttpTestSuite, production: bool) -> Result<(), String> {
    if production && has_load_steps(suite) {
        return Err("Load tests never run on a Production environment.".into());
    }
    if let Some(step) = suite
        .steps
        .iter()
        .find(|s| is_load_step(s) && (s.mutates() || s.is_db()))
    {
        return Err(format!(
            "Load profiles run only on GET, HEAD and OPTIONS requests: '{}'",
            step.name
        ));
    }
    Ok(())
}

/// Nama target assertion yang berlaku untuk langkah load.
pub const LOAD_TARGETS: [&str; 7] = [
    "load:requests",
    "load:rps",
    "load:error_rate",
    "load:p50_ms",
    "load:p95_ms",
    "load:p99_ms",
    "load:max_ms",
];

/// Target assertion `load:*` yang dikenal.
pub fn is_load_target(target: &str) -> bool {
    LOAD_TARGETS.contains(&target.trim())
}

/// Masalah profil load satu langkah (pesan English, level Error).
pub fn load_step_issues(step: &HttpTestStep) -> Vec<String> {
    let mut out = Vec::new();
    if step.load.is_none() {
        for a in &step.assertions {
            if is_load_target(&a.target) {
                out.push(format!(
                    "Target '{}' needs a load profile on this step",
                    a.target
                ));
            }
        }
        return out;
    }
    if step.is_db() {
        out.push("A load profile does not apply to a database step".into());
    } else if step.mutates() {
        out.push(format!(
            "Load profiles run only on GET, HEAD and OPTIONS requests; this step uses {}",
            step.request.method.label()
        ));
    }
    if step.concurrency.is_some() {
        out.push("A step cannot have both a load profile and concurrency".into());
    }
    for a in &step.assertions {
        if !is_load_target(&a.target) {
            out.push(format!(
                "Target '{}' does not apply to a load step; use {}",
                a.target,
                LOAD_TARGETS.join(", ")
            ));
        }
    }
    out
}

/// Peringatan profil load (bukan error): target RPS yang butuh lebih dari
/// 50 request per detik per virtual user.
pub fn load_step_warnings(step: &HttpTestStep) -> Vec<String> {
    let Some(p) = step.load else {
        return Vec::new();
    };
    let p = p.clamped();
    match p.target_rps {
        Some(rps) if rps > p.vus * RPS_PER_VU_WARNING => vec![format!(
            "Target {rps} RPS with {} virtual users: each virtual user would need more than {RPS_PER_VU_WARNING} requests per second",
            p.vus
        )],
        _ => Vec::new(),
    }
}

// ─── Engine ─────────────────────────────────────────────────────────────────

/// Ringkasan satu detik run load (untuk grafik live dan laporan).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SecondBucket {
    /// 0-based sejak mulai.
    pub second: u32,
    pub sent: u32,
    /// Tanpa error transport dan status < 400.
    pub ok: u32,
    pub failed: u32,
    pub active_vus: u32,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub p99_ms: u64,
}

/// Hasil satu langkah load. Tidak pernah berisi body respons atau rahasia.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadSummary {
    pub profile: Option<LoadProfile>,
    pub requests: u64,
    pub ok: u64,
    pub failed: u64,
    /// Persen 0..=100; 0 bila tidak ada request.
    pub error_rate: f64,
    /// Request per detik (semua request) selama durasi nyata.
    pub rps: f64,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub p99_ms: u64,
    pub max_ms: u64,
    pub seconds: Vec<SecondBucket>,
    /// (status, jumlah); 0 = error transport.
    pub status_counts: Vec<(u16, u64)>,
    pub stopped_early: bool,
    pub elapsed_ms: u64,
}

impl LoadSummary {
    /// Status yang paling sering muncul (0 bila tidak ada request).
    pub fn most_frequent_status(&self) -> u16 {
        self.status_counts
            .iter()
            .max_by_key(|(s, n)| (*n, std::cmp::Reverse(*s)))
            .map(|(s, _)| *s)
            .unwrap_or(0)
    }

    /// Satu baris ringkasan English untuk CLI dan laporan.
    pub fn one_line(&self) -> String {
        format!(
            "{} requests, {:.1} rps, p50 {} ms, p95 {} ms, p99 {} ms, errors {:.1}%{}",
            group_thousands(self.requests),
            self.rps,
            self.p50_ms,
            self.p95_ms,
            self.p99_ms,
            self.error_rate,
            if self.stopped_early {
                " (stopped early)"
            } else {
                ""
            }
        )
    }
}

/// `1234567` → `1,234,567`.
pub fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Jumlah VU aktif pada `elapsed_ms`: naik linear selama ramp-up, minimal 1.
pub fn active_vus(elapsed_ms: u64, p: &LoadProfile) -> u32 {
    let p = p.clamped();
    let ramp_ms = p.ramp_up_s as u64 * 1000;
    if ramp_ms == 0 || elapsed_ms >= ramp_ms {
        return p.vus;
    }
    ((p.vus as u64 * elapsed_ms / ramp_ms) as u32).clamp(1, p.vus)
}

/// Satu sampel: (detik ke-, latensi ms, status, gagal?).
pub type LoadSample = (u32, u32, u16, bool);

fn bucket_of(
    second: u32,
    latencies: &mut [u32],
    ok: u32,
    failed: u32,
    p: &LoadProfile,
) -> SecondBucket {
    latencies.sort_unstable();
    let pct = |q| crate::http_test_report::percentile(latencies, q) as u64;
    SecondBucket {
        second,
        sent: ok + failed,
        ok,
        failed,
        active_vus: active_vus(second as u64 * 1000 + 999, p),
        p50_ms: pct(50.0),
        p95_ms: pct(95.0),
        p99_ms: pct(99.0),
    }
}

/// Ringkas sampel (detik ke-, latensi ms, status, gagal?).
pub fn summarize(
    samples: &[LoadSample],
    p: &LoadProfile,
    stopped_early: bool,
    elapsed_ms: u64,
) -> LoadSummary {
    let p = p.clamped();
    let requests = samples.len() as u64;
    let failed = samples.iter().filter(|s| s.3).count() as u64;
    let ok = requests - failed;
    let error_rate = if requests == 0 {
        0.0
    } else {
        failed as f64 * 100.0 / requests as f64
    };
    let rps = if requests == 0 || elapsed_ms == 0 {
        0.0
    } else {
        requests as f64 * 1000.0 / elapsed_ms as f64
    };
    let mut all: Vec<u32> = samples.iter().map(|s| s.1).collect();
    all.sort_unstable();
    let pct = |q| crate::http_test_report::percentile(&all, q) as u64;
    // Detik yang dilalui run: sampai detik terakhir yang punya sampel atau
    // waktu nyata, tidak lebih dari durasi profil.
    let by_time = elapsed_ms.div_ceil(1000).min(p.duration_s as u64) as u32;
    let by_samples = samples.iter().map(|s| s.0 + 1).max().unwrap_or(0);
    let n_seconds = by_time.max(by_samples) as usize;
    let mut per: Vec<SecondAcc> = vec![(Vec::new(), 0, 0); n_seconds];
    for s in samples {
        record(&mut per, *s);
    }
    let seconds = per
        .into_iter()
        .enumerate()
        .map(|(i, (mut lat, ok, failed))| bucket_of(i as u32, &mut lat, ok, failed, &p))
        .collect();
    let mut counts: std::collections::BTreeMap<u16, u64> = Default::default();
    for s in samples {
        *counts.entry(s.2).or_default() += 1;
    }
    LoadSummary {
        profile: Some(p),
        requests,
        ok,
        failed,
        error_rate,
        rps,
        p50_ms: pct(50.0),
        p95_ms: pct(95.0),
        p99_ms: pct(99.0),
        max_ms: all.last().copied().unwrap_or(0) as u64,
        seconds,
        status_counts: counts.into_iter().collect(),
        stopped_early,
        elapsed_ms,
    }
}

/// Bucket per detik selama run: (latensi, ok, gagal).
type SecondAcc = (Vec<u32>, u32, u32);

/// Sampel dari satu respons. Gagal = error transport atau status >= 400.
fn sample_of(second: u32, sent_at: Instant, resp: &HttpClientResponse) -> LoadSample {
    let latency = sent_at.elapsed().as_millis().min(u32::MAX as u128) as u32;
    let status = if resp.error.is_some() { 0 } else { resp.status };
    (second, latency, status, status == 0 || status >= 400)
}

fn record(per: &mut [SecondAcc], s: LoadSample) {
    let b = &mut per[s.0 as usize];
    b.0.push(s.1);
    if s.3 {
        b.2 += 1;
    } else {
        b.1 += 1;
    }
}

/// Panggil `tick` untuk setiap detik `< upto` yang belum dilaporkan.
fn emit_ticks(
    upto: u32,
    per: &mut [SecondAcc],
    next_tick: &mut u32,
    p: &LoadProfile,
    tick: &mut dyn FnMut(&SecondBucket),
) {
    while *next_tick < upto.min(per.len() as u32) {
        let b = &per[*next_tick as usize];
        let mut lat = b.0.clone();
        tick(&bucket_of(*next_tick, &mut lat, b.1, b.2, p));
        *next_tick += 1;
    }
}

/// Tidur sampai `until`, dipecah per 20 ms supaya `stop` cepat terbaca.
fn sleep_until(until: Instant, stop: &AtomicBool) {
    loop {
        let now = Instant::now();
        if now >= until || stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep((until - now).min(Duration::from_millis(20)));
    }
}

/// Jeda setelah `errs` error transport berturut-turut: 100 ms, 200 ms,
/// 400 ms, ... paling lama 1 detik. 0 = tanpa jeda.
fn transport_backoff(errs: u32) -> Duration {
    if errs == 0 {
        return Duration::ZERO;
    }
    let ms = 100u64.saturating_mul(1u64 << (errs - 1).min(10));
    Duration::from_millis(ms.min(1_000))
}

/// Jalankan profil. `tick` dipanggil sekali per detik selesai (dari thread
/// pemanggil). Worker berhenti mengirim begitu `cancel` atau batas waktu
/// tercapai; request yang sedang berjalan diselesaikan dan tetap dihitung.
pub fn run_load(
    spec: &RequestSpec,
    p: &LoadProfile,
    send: &(dyn Fn(RequestSpec) -> HttpClientResponse + Sync),
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(&SecondBucket),
) -> LoadSummary {
    let p = p.clamped();
    let start = Instant::now();
    let duration = Duration::from_secs(p.duration_s as u64);
    let deadline = start + duration;
    let duration_ns = duration.as_nanos() as u64;
    // Tanpa target, MAX_RPS tetap menjadi batas pacing global supaya 200 VU
    // tidak berputar tanpa jeda.
    let interval_ns = 1_000_000_000 / p.target_rps.unwrap_or(MAX_RPS).max(1) as u64;
    // Slot kirim berikutnya (ns sejak mulai) untuk pacing global.
    let next_slot = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel::<LoadSample>();
    let mut samples: Vec<LoadSample> = Vec::new();
    let mut stopped_early = false;
    std::thread::scope(|s| {
        for k in 0..p.vus {
            let tx = tx.clone();
            let (stop, next_slot, spec) = (&stop, &next_slot, spec);
            s.spawn(move || {
                // Error transport berturut-turut di VU ini (untuk back-off).
                let mut transport_errs: u32 = 0;
                loop {
                    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        return;
                    }
                    let elapsed = now - start;
                    if k >= active_vus(elapsed.as_millis() as u64, &p) {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    {
                        // Ambil slot: tidak pernah lebih awal dari sekarang, jadi
                        // server yang lambat tidak memicu ledakan susulan.
                        let step_ns = interval_ns;
                        let now_ns = elapsed.as_nanos() as u64;
                        let slot = next_slot
                            .try_update(Ordering::SeqCst, Ordering::SeqCst, |prev| {
                                Some(prev.max(now_ns) + step_ns)
                            })
                            .map(|prev| prev.max(now_ns))
                            .unwrap_or(now_ns);
                        if slot >= duration_ns {
                            return;
                        }
                        sleep_until(start + Duration::from_nanos(slot), stop);
                        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                            return;
                        }
                    }
                    let sent_at = Instant::now();
                    if sent_at >= deadline {
                        return;
                    }
                    let second = ((sent_at - start).as_secs() as u32).min(p.duration_s - 1);
                    let sample = sample_of(second, sent_at, &send(spec.clone()));
                    if tx.send(sample).is_err() {
                        return;
                    }
                    transport_errs = if sample.2 == 0 {
                        transport_errs.saturating_add(1)
                    } else {
                        0
                    };
                    let pause = transport_backoff(transport_errs);
                    if !pause.is_zero() {
                        sleep_until((Instant::now() + pause).min(deadline), stop);
                    }
                }
            });
        }
        drop(tx);
        // Agregasi di thread pemanggil; tick per detik yang sudah lewat.
        let mut per: Vec<SecondAcc> = vec![(Vec::new(), 0, 0); p.duration_s as usize];
        let mut next_tick: u32 = 0;
        loop {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(sample) => {
                    record(&mut per, sample);
                    samples.push(sample);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if cancel.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
                stopped_early = true;
                stop.store(true, Ordering::Relaxed);
            }
            if !stop.load(Ordering::Relaxed) {
                let done = (start.elapsed().as_millis() / 1000) as u32;
                emit_ticks(done, &mut per, &mut next_tick, &p, tick);
            }
        }
        let elapsed_ms = start.elapsed().as_millis() as u64;
        let last = if stopped_early {
            elapsed_ms.div_ceil(1000) as u32
        } else {
            p.duration_s
        };
        emit_ticks(last, &mut per, &mut next_tick, &p, tick);
    });
    let elapsed_ms = start.elapsed().as_millis() as u64;
    summarize(&samples, &p, stopped_early, elapsed_ms.max(1))
}

/// Varian [`run_load`] tanpa thread: satu VU berurutan di thread pemanggil.
/// Dipakai bila runner tidak punya pengirim paralel (mis. tes unit).
pub fn run_load_serial(
    spec: &RequestSpec,
    p: &LoadProfile,
    send: &dyn Fn(RequestSpec) -> HttpClientResponse,
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(&SecondBucket),
) -> LoadSummary {
    let p = LoadProfile {
        vus: 1,
        ramp_up_s: 0,
        ..p.clamped()
    };
    let start = Instant::now();
    let deadline = start + Duration::from_secs(p.duration_s as u64);
    let interval =
        Duration::from_nanos(1_000_000_000 / p.target_rps.unwrap_or(MAX_RPS).max(1) as u64);
    let mut transport_errs: u32 = 0;
    let mut samples: Vec<LoadSample> = Vec::new();
    let mut per: Vec<SecondAcc> = vec![(Vec::new(), 0, 0); p.duration_s as usize];
    let mut next_tick = 0u32;
    let mut next_send = start;
    let stopped_early = loop {
        if cancel.load(Ordering::Relaxed) {
            break true;
        }
        sleep_until(next_send.min(deadline), cancel);
        next_send = next_send.max(Instant::now()) + interval;
        let sent_at = Instant::now();
        if sent_at >= deadline || cancel.load(Ordering::Relaxed) {
            break cancel.load(Ordering::Relaxed);
        }
        let second = ((sent_at - start).as_secs() as u32).min(p.duration_s - 1);
        let sample = sample_of(second, sent_at, &send(spec.clone()));
        record(&mut per, sample);
        samples.push(sample);
        transport_errs = if sample.2 == 0 {
            transport_errs.saturating_add(1)
        } else {
            0
        };
        let pause = transport_backoff(transport_errs);
        if !pause.is_zero() {
            next_send = next_send.max((Instant::now() + pause).min(deadline));
        }
        let done = ((start.elapsed().as_millis() / 1000) as u32).min(p.duration_s);
        emit_ticks(done, &mut per, &mut next_tick, &p, tick);
    };
    let elapsed_ms = start.elapsed().as_millis() as u64;
    let last = if stopped_early {
        (elapsed_ms.div_ceil(1000) as u32).min(p.duration_s)
    } else {
        p.duration_s
    };
    emit_ticks(last, &mut per, &mut next_tick, &p, tick);
    summarize(&samples, &p, stopped_early, elapsed_ms.max(1))
}

// ─── Langkah load di runner ─────────────────────────────────────────────────

/// Nilai target assertion langkah load: load:requests, load:rps,
/// load:error_rate, load:p50_ms, load:p95_ms, load:p99_ms, load:max_ms.
pub fn read_load_target(s: &LoadSummary, target: &str) -> Option<String> {
    let v = match target.trim() {
        "load:requests" => s.requests.to_string(),
        "load:rps" => format!("{:.2}", s.rps),
        "load:error_rate" => format!("{:.2}", s.error_rate),
        "load:p50_ms" => s.p50_ms.to_string(),
        "load:p95_ms" => s.p95_ms.to_string(),
        "load:p99_ms" => s.p99_ms.to_string(),
        "load:max_ms" => s.max_ms.to_string(),
        _ => return None,
    };
    Some(v)
}

/// Jalankan langkah load: kirim request langkah sesuai profil, evaluasi
/// assertion `load:*`, dan kirim `TestEvent::LoadTick` per detik. Body
/// respons tidak disimpan; hanya status, latensi dan tanda gagal.
pub fn run_load_step(
    index: usize,
    step: &HttpTestStep,
    vars: &HashMap<String, String>,
    io: &RunIo,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(TestEvent),
) -> StepResult {
    let mut result = StepResult::not_run(index, step, false, String::new());
    result.skipped = false;
    result.note = None;
    let Some(profile) = step.load.map(LoadProfile::clamped) else {
        result.error = Some("Step has no load profile".into());
        return result;
    };
    if step.is_db() || step.mutates() {
        result.error = Some(format!(
            "Load profiles run only on GET, HEAD and OPTIONS requests; this step uses {}",
            step.method_label()
        ));
        return result;
    }
    let req = crate::http_tests::resolve_request(&step.request, vars);
    let spec = RequestSpec::from_saved(&req);
    result.url = crate::http_ai::redact_url(&spec.full_url());
    let mut tick = |b: &SecondBucket| {
        emit(TestEvent::LoadTick {
            index,
            bucket: b.clone(),
        })
    };
    // Satu klien per langkah, dibangun sebelum thread VU mulai, supaya
    // koneksi dipakai ulang dan pengaturan/keychain tidak dibaca per request.
    let shared = match io.load_ctx {
        Some(ctx) => match crate::http_send::SharedClient::build(ctx, &spec.full_url()) {
            Ok(c) => Some(c),
            Err(e) => {
                result.error = Some(e);
                return result;
            }
        },
        None => None,
    };
    let summary = match (&shared, io.send_parallel) {
        (Some(client), _) => {
            let par = |s: RequestSpec| client.send_blocking(s);
            run_load(&spec, &profile, &par, cancel, &mut tick)
        }
        (None, Some(par)) => run_load(&spec, &profile, par, cancel, &mut tick),
        // `io.send` tidak `Sync`: tanpa pengirim paralel profil berjalan
        // berurutan di thread run (satu VU).
        (None, None) => run_load_serial(&spec, &profile, io.send, cancel, &mut tick),
    };
    result.assertions = step
        .assertions
        .iter()
        .map(|a| crate::http_tests::evaluate_actual(read_load_target(&summary, &a.target), a, vars))
        .collect();
    result.status = summary.most_frequent_status();
    result.time_ms = summary.elapsed_ms as u128;
    let transport_failures = summary
        .status_counts
        .iter()
        .find(|(s, _)| *s == 0)
        .map(|(_, n)| *n)
        .unwrap_or(0);
    if summary.requests > 0 && transport_failures == summary.requests {
        result.error = Some(format!(
            "All {} load requests failed before a response arrived",
            summary.requests
        ));
    } else if summary.requests == 0 && !cancel.load(Ordering::SeqCst) {
        result.error = Some("The load step sent no requests".into());
    }
    if summary.stopped_early {
        result.note = Some("Load run stopped early".into());
    }
    result.body_preview = String::new();
    result.load = Some(summary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::SavedRequest;
    use crate::models::structs::HttpMethod;

    pub fn load_step(name: &str, method: HttpMethod, p: LoadProfile) -> HttpTestStep {
        HttpTestStep {
            id: name.into(),
            name: name.into(),
            request: SavedRequest {
                method,
                url: "http://127.0.0.1:1/x".into(),
                ..Default::default()
            },
            load: Some(p),
            enabled: true,
            ..Default::default()
        }
    }

    fn suite(steps: Vec<HttpTestStep>) -> HttpTestSuite {
        HttpTestSuite {
            steps,
            ..Default::default()
        }
    }

    #[test]
    fn clamps_profile() {
        let p = LoadProfile {
            duration_s: 0,
            ramp_up_s: 900,
            vus: 1000,
            target_rps: Some(0),
        }
        .clamped();
        assert_eq!(
            p,
            LoadProfile {
                duration_s: 1,
                ramp_up_s: 1,
                vus: 200,
                target_rps: Some(1),
            }
        );
        let p = LoadProfile {
            duration_s: 10,
            ramp_up_s: 50,
            vus: 5,
            target_rps: Some(99_999),
        }
        .clamped();
        assert_eq!(p.ramp_up_s, 10);
        assert_eq!(p.target_rps, Some(MAX_RPS));
        assert!(p.ramp_up_s <= p.duration_s);
    }

    #[test]
    fn load_allowed_rules() {
        let get = load_step("list", HttpMethod::GET, LoadProfile::default());
        let err = load_allowed(&suite(vec![get.clone()]), true).unwrap_err();
        assert!(err.contains("never run on a Production"), "{err}");
        assert!(load_allowed(&suite(vec![get.clone()]), false).is_ok());
        let mut off = get.clone();
        off.enabled = false;
        assert!(load_allowed(&suite(vec![off]), true).is_ok());
        let post = load_step("create order", HttpMethod::POST, LoadProfile::default());
        let err = load_allowed(&suite(vec![post]), false).unwrap_err();
        assert!(err.contains("'create order'"), "{err}");
        assert!(err.contains("GET, HEAD and OPTIONS"), "{err}");
    }

    fn ok_after(ms: u64) -> impl Fn(RequestSpec) -> HttpClientResponse + Sync {
        move |_| {
            std::thread::sleep(Duration::from_millis(ms));
            HttpClientResponse {
                status: 200,
                ..Default::default()
            }
        }
    }

    fn profile(duration_s: u32, ramp_up_s: u32, vus: u32, target_rps: Option<u32>) -> LoadProfile {
        LoadProfile {
            duration_s,
            ramp_up_s,
            vus,
            target_rps,
        }
    }

    #[test]
    fn ramp_is_linear() {
        let p = profile(10, 4, 8, None);
        assert_eq!(active_vus(0, &p), 1);
        assert_eq!(active_vus(2000, &p), 4);
        assert_eq!(active_vus(4000, &p), 8);
        assert_eq!(active_vus(9000, &p), 8);
        let flat = profile(10, 0, 8, None);
        assert!([0, 1500, 9999].iter().all(|&t| active_vus(t, &flat) == 8));
    }

    #[test]
    fn summarize_percentiles_and_rates() {
        let samples: Vec<LoadSample> = (1..=100u32)
            .map(|l| (0, l, if l <= 10 { 500 } else { 200 }, l <= 10))
            .collect();
        let s = summarize(&samples, &profile(1, 0, 1, None), false, 1000);
        assert_eq!((s.p50_ms, s.p95_ms, s.p99_ms, s.max_ms), (50, 95, 99, 100));
        assert_eq!(s.error_rate, 10.0);
        assert_eq!((s.requests, s.ok, s.failed), (100, 90, 10));
        assert_eq!(s.rps, 100.0);
        assert_eq!(s.status_counts, vec![(200, 90), (500, 10)]);
        assert_eq!(s.seconds.len(), 1);
        assert_eq!(s.seconds[0].sent, 100);
        assert_eq!(s.seconds[0].p95_ms, 95);
    }

    #[test]
    fn all_errors_summary_has_no_nan() {
        let samples: Vec<LoadSample> = (0..40).map(|i| (i % 2, 30_000, 0, true)).collect();
        let s = summarize(&samples, &profile(2, 0, 4, None), false, 2000);
        assert_eq!(s.error_rate, 100.0);
        assert!(s.rps.is_finite());
        assert_eq!(s.ok, 0);
        assert_eq!(s.status_counts, vec![(0, 40)]);
        let empty = summarize(&[], &profile(2, 0, 4, None), true, 0);
        assert_eq!(empty.error_rate, 0.0);
        assert_eq!(empty.rps, 0.0);
        assert!(empty.seconds.is_empty());
        assert_eq!(empty.most_frequent_status(), 0);
        // Engine dengan server yang selalu gagal transport.
        let dead = |_: RequestSpec| HttpClientResponse {
            error: Some("connection refused".into()),
            ..Default::default()
        };
        let mut ticks = 0;
        let s = run_load(
            &RequestSpec::default(),
            &profile(1, 0, 2, Some(50)),
            &dead,
            &AtomicBool::new(false),
            &mut |_| ticks += 1,
        );
        assert!(s.requests > 0);
        assert_eq!(s.error_rate, 100.0);
        assert!(s.rps.is_finite() && !s.error_rate.is_nan());
        assert_eq!(s.status_counts, vec![(0, s.requests)]);
        assert_eq!(ticks, 1);
    }

    #[test]
    fn pacing_never_exceeds_target() {
        let send = ok_after(2);
        let s = run_load(
            &RequestSpec::default(),
            &profile(2, 0, 4, Some(20)),
            &send,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!((30..=40).contains(&s.requests), "{}", s.requests);
        // Server lebih lambat dari target: tidak ada antrean, RPS nyata dilaporkan.
        let slow = ok_after(200);
        let s = run_load(
            &RequestSpec::default(),
            &profile(1, 0, 2, Some(2_000)),
            &slow,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(s.requests <= 2_000);
        assert!(s.requests <= 12, "{}", s.requests);
        assert!(s.rps < 2_000.0);
    }

    #[test]
    fn cancel_stops_workers_quickly() {
        let send = ok_after(5);
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let s = std::thread::scope(|sc| {
            sc.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::SeqCst);
            });
            run_load(
                &RequestSpec::default(),
                &profile(30, 0, 8, None),
                &send,
                &cancel,
                &mut |_| {},
            )
        });
        assert!(started.elapsed() < Duration::from_millis(1_300));
        assert!(s.stopped_early);
        assert!(s.requests > 0);
        assert_eq!(s.seconds.len(), 1);
    }

    #[test]
    fn ticks_once_per_second() {
        let send = ok_after(5);
        let mut seen = Vec::new();
        let s = run_load(
            &RequestSpec::default(),
            &profile(2, 0, 2, None),
            &send,
            &AtomicBool::new(false),
            &mut |b| seen.push(b.second),
        );
        assert_eq!(seen, vec![0, 1]);
        assert!(!s.stopped_early);
        assert_eq!(s.seconds.len(), 2);
        assert!(s.seconds.iter().all(|b| b.sent > 0 && b.active_vus == 2));
    }

    #[test]
    fn serial_fallback_runs_one_vu() {
        let calls = std::cell::Cell::new(0u32);
        let send = |_: RequestSpec| {
            calls.set(calls.get() + 1);
            HttpClientResponse {
                status: 204,
                ..Default::default()
            }
        };
        let mut ticks = 0;
        let s = run_load_serial(
            &RequestSpec::default(),
            &profile(1, 0, 50, Some(10)),
            &send,
            &AtomicBool::new(false),
            &mut |_| ticks += 1,
        );
        assert_eq!(s.requests as u32, calls.get());
        // Batas atas = target 10 rps selama 1 s. Batas bawah bergantung penjadwal
        // (runner CI macOS sempat hanya 7), jadi cukup dipastikan VU benar-benar jalan.
        assert!((1..=10).contains(&s.requests), "{}", s.requests);
        assert_eq!(ticks, 1);
        assert_eq!(s.most_frequent_status(), 204);
    }

    #[test]
    fn unpaced_run_is_capped_at_max_rps() {
        let s = run_load(
            &RequestSpec::default(),
            &profile(1, 0, 8, None),
            &ok_after(0),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(s.requests > 0);
        assert!(s.requests <= MAX_RPS as u64 + 8, "{}", s.requests);
    }

    #[test]
    fn transport_errors_back_off() {
        assert_eq!(transport_backoff(0), Duration::ZERO);
        assert_eq!(transport_backoff(1), Duration::from_millis(100));
        assert_eq!(transport_backoff(2), Duration::from_millis(200));
        assert_eq!(transport_backoff(5), Duration::from_secs(1));
        assert_eq!(transport_backoff(60), Duration::from_secs(1));
        let dead = |_: RequestSpec| HttpClientResponse {
            error: Some("connection refused".into()),
            ..Default::default()
        };
        // Tanpa back-off 4 VU akan mengirim ~2.000 request dalam 1 detik.
        let s = run_load(
            &RequestSpec::default(),
            &profile(1, 0, 4, None),
            &dead,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(s.requests > 0);
        assert!(s.requests <= 40, "{}", s.requests);
        let s = run_load_serial(
            &RequestSpec::default(),
            &profile(1, 0, 1, None),
            &dead,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(s.requests <= 10, "{}", s.requests);
    }

    #[test]
    fn load_step_with_context_uses_one_shared_client() {
        // Port 1 di loopback menolak koneksi: tanpa jaringan nyata.
        let step = load_step("list", HttpMethod::GET, profile(1, 0, 2, Some(10)));
        let fake_calls = std::sync::atomic::AtomicUsize::new(0);
        let fake = |_: RequestSpec| {
            fake_calls.fetch_add(1, Ordering::SeqCst);
            HttpClientResponse {
                status: 200,
                ..Default::default()
            }
        };
        let ctx = crate::http_send::SendContext::default();
        let io = RunIo {
            send_parallel: Some(&fake),
            load_ctx: Some(&ctx),
            ..RunIo::http(&fake)
        };
        let r = run_load_step(
            0,
            &step,
            &HashMap::new(),
            &io,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(fake_calls.load(Ordering::SeqCst), 0);
        let summary = r.load.expect("load summary");
        assert!(summary.requests > 0);
        assert_eq!(summary.status_counts, vec![(0, summary.requests)]);
        // Tanpa konteks, pengirim palsu tetap dipakai.
        let io = RunIo {
            send_parallel: Some(&fake),
            ..RunIo::http(&fake)
        };
        let r = run_load_step(
            0,
            &step,
            &HashMap::new(),
            &io,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(fake_calls.load(Ordering::SeqCst) > 0);
        assert_eq!(r.load.expect("load summary").most_frequent_status(), 200);
    }

    #[test]
    fn one_line_groups_thousands() {
        assert_eq!(group_thousands(1_234_567), "1,234,567");
        assert_eq!(group_thousands(12), "12");
        let s = LoadSummary {
            requests: 1234,
            rps: 41.1,
            p50_ms: 12,
            p95_ms: 48,
            p99_ms: 90,
            error_rate: 0.3,
            ..Default::default()
        };
        assert_eq!(
            s.one_line(),
            "1,234 requests, 41.1 rps, p50 12 ms, p95 48 ms, p99 90 ms, errors 0.3%"
        );
    }
}
