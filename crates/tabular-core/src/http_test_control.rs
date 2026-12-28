//! Kendali alur langkah integration test: `skip_if` dan retry terkonfigurasi.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::http_tests::{HttpTestStep, HttpTestSuite, StepResult};

/// Nilai target kondisi; `None` = variabel belum ada / langkah belum dijalankan.
pub fn condition_value(
    target: &str,
    vars: &HashMap<String, String>,
    suite: &HttpTestSuite,
    results: &[Option<StepResult>],
) -> Option<String> {
    let t = target.trim();
    if let Some(name) = t.strip_prefix("var:") {
        return vars.get(name.trim()).cloned();
    }
    let (id, field) = t.strip_prefix("step:")?.rsplit_once('.')?;
    let idx = suite.steps.iter().position(|s| s.id == id.trim())?;
    let r = results.get(idx)?.as_ref()?;
    match field.trim() {
        "outcome" => Some(r.outcome().label().to_ascii_lowercase()),
        // Langkah tanpa response tidak punya status.
        "status" => r.executed().then(|| r.status.to_string()),
        _ => None,
    }
}

/// Target `skip_if` yang dikenali: `var:<nama>`, `step:<id>.outcome`, `step:<id>.status`.
/// Mengembalikan id langkah untuk target `step:`.
pub fn parse_condition_target(target: &str) -> Result<Option<&str>, String> {
    let t = target.trim();
    if let Some(name) = t.strip_prefix("var:") {
        return if name.trim().is_empty() {
            Err("skip_if target 'var:' needs a variable name".into())
        } else {
            Ok(None)
        };
    }
    if let Some(rest) = t.strip_prefix("step:")
        && let Some((id, field)) = rest.rsplit_once('.')
        && matches!(field.trim(), "outcome" | "status")
        && !id.trim().is_empty()
    {
        return Ok(Some(id.trim()));
    }
    Err(format!(
        "skip_if target '{t}' is not var:<name>, step:<id>.outcome or step:<id>.status"
    ))
}

/// `Some(alasan)` bila langkah harus dilewati.
pub fn skip_reason(
    step: &HttpTestStep,
    vars: &HashMap<String, String>,
    suite: &HttpTestSuite,
    results: &[Option<StepResult>],
) -> Option<String> {
    let cond = step.skip_if.as_ref()?;
    if cond.target.trim().is_empty() {
        return None;
    }
    let actual = condition_value(&cond.target, vars, suite, results);
    crate::http_tests::evaluate_actual(actual, cond, vars)
        .passed
        .then(|| format!("Skipped: {}", cond.describe()))
}

/// Pemicu percobaan ulang.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryOn {
    /// Tidak ada response (koneksi, timeout).
    Error,
    #[serde(rename = "status_5xx", alias = "status5xx", alias = "5xx")]
    Status5xx,
    #[serde(rename = "status_429", alias = "status429", alias = "429")]
    Status429,
    AssertionFailed,
}

fn one_f32() -> f32 {
    1.0
}

fn default_retry_on() -> Vec<RetryOn> {
    vec![RetryOn::Error]
}

/// Kebijakan percobaan ulang satu langkah HTTP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// Percobaan tambahan, 1..=10.
    pub attempts: u8,
    /// Jeda sebelum percobaan pertama, 0..=60_000 ms.
    #[serde(default)]
    pub delay_ms: u64,
    /// Pengali jeda tiap percobaan, 1.0..=4.0 (default 1.0).
    #[serde(default = "one_f32")]
    pub backoff: f32,
    /// Default `[Error]`.
    #[serde(default = "default_retry_on")]
    pub on: Vec<RetryOn>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 1,
            delay_ms: 0,
            backoff: 1.0,
            on: default_retry_on(),
        }
    }
}

pub const MAX_RETRY_DELAY_MS: u64 = 60_000;
/// Batas percobaan tambahan.
pub const MAX_RETRY_ATTEMPTS: u8 = 10;

pub fn should_retry(policy: &RetryPolicy, result: &StepResult) -> bool {
    let on = |t: RetryOn| policy.on.contains(&t);
    if result.skipped || result.blocked {
        return false;
    }
    if result.error.is_some() {
        return on(RetryOn::Error);
    }
    (result.status == 429 && on(RetryOn::Status429))
        || ((500..600).contains(&result.status) && on(RetryOn::Status5xx))
        || (!result.passed() && on(RetryOn::AssertionFailed))
}

/// Jeda sebelum percobaan ke-`attempt` (1-based), dibatasi MAX_RETRY_DELAY_MS.
pub fn retry_delay(policy: &RetryPolicy, attempt: u8) -> Duration {
    let base = policy.delay_ms.min(MAX_RETRY_DELAY_MS) as f64;
    let backoff = if policy.backoff.is_finite() {
        f64::from(policy.backoff.clamp(1.0, 4.0))
    } else {
        1.0
    };
    let exp = i32::from(attempt.max(1) - 1);
    let ms = (base * backoff.powi(exp)).min(MAX_RETRY_DELAY_MS as f64);
    Duration::from_millis(ms.round() as u64)
}

/// Tidur dalam potongan 50 ms; `false` bila `cancel` menyala.
pub fn sleep_unless_cancelled(d: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + d;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(50)));
    }
}

/// Jalankan langkah HTTP biasa dengan kebijakan retry-nya (bila ada).
/// `retries` pada hasil = jumlah percobaan ulang yang dipakai.
pub fn run_with_retry(
    policy: Option<&RetryPolicy>,
    cancel: &AtomicBool,
    mut run: impl FnMut() -> StepResult,
) -> StepResult {
    let mut r = run();
    let Some(p) = policy else {
        return r;
    };
    let mut used = 0u8;
    while used < p.attempts.min(MAX_RETRY_ATTEMPTS) && should_retry(p, &r) {
        if !sleep_unless_cancelled(retry_delay(p, used + 1), cancel) {
            break;
        }
        used += 1;
        r = run();
    }
    r.retries = used;
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::SavedRequest;
    use crate::http_send::RequestSpec;
    use crate::http_tests::{
        AssertOp, Assertion, Extract, RunScope, RunSummary, StepOutcome, StepPhase, TestEvent,
        initial_vars, run_suite,
    };
    use crate::models::structs::{HttpClientResponse, HttpMethod};
    use std::cell::RefCell;

    fn resp(status: u16, body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status,
            body: body.to_string(),
            ..Default::default()
        }
    }

    fn step(id: &str, method: HttpMethod, url: &str) -> HttpTestStep {
        HttpTestStep {
            id: id.into(),
            name: id.into(),
            request: SavedRequest {
                method,
                url: url.into(),
                ..Default::default()
            },
            assertions: vec![Assertion {
                target: "status".into(),
                op: AssertOp::LessThan,
                value: "300".into(),
            }],
            enabled: true,
            ..Default::default()
        }
    }

    fn cond(target: &str, value: &str) -> Option<Assertion> {
        Some(Assertion {
            target: target.into(),
            op: AssertOp::Equals,
            value: value.into(),
        })
    }

    fn suite(steps: Vec<HttpTestStep>) -> HttpTestSuite {
        HttpTestSuite {
            id: "s".into(),
            name: "S".into(),
            variables: vec![("base".into(), "http://h".into())],
            steps,
            ..Default::default()
        }
    }

    fn run(
        suite: &HttpTestSuite,
        extra: &[(&str, &str)],
        send: &dyn Fn(RequestSpec) -> HttpClientResponse,
    ) -> RunSummary {
        let mut vars = initial_vars(suite);
        for (k, v) in extra {
            vars.insert(k.to_string(), v.to_string());
        }
        let no = AtomicBool::new(false);
        let abort = AtomicBool::new(false);
        run_suite(
            suite,
            &RunScope::default(),
            vars,
            send,
            &no,
            &abort,
            &mut |_e: TestEvent| {},
        )
    }

    #[test]
    fn skip_if_var_condition_skips_and_blocks_dependents() {
        let mut s1 = step("s1", HttpMethod::GET, "{{base}}/a");
        s1.skip_if = cond("var:mode", "offline");
        s1.extract.push(Extract {
            var: "id".into(),
            from: "json:$.id".into(),
        });
        let s2 = step("s2", HttpMethod::GET, "{{base}}/b/{{id}}");
        let suite = suite(vec![s1, s2]);
        let sent = RefCell::new(0);
        let send = |_spec: RequestSpec| {
            *sent.borrow_mut() += 1;
            resp(200, r#"{"id":7}"#)
        };
        let out = run(&suite, &[("mode", "offline")], &send);
        assert_eq!(out.results[0].outcome(), StepOutcome::Skipped);
        assert!(
            out.results[0]
                .note
                .as_deref()
                .is_some_and(|n| n.starts_with("Skipped:")),
            "{:?}",
            out.results[0].note
        );
        assert_eq!(out.results[1].outcome(), StepOutcome::Blocked);
        assert_eq!(*sent.borrow(), 0);

        let out = run(&suite, &[("mode", "online")], &send);
        assert!(out.results.iter().all(StepResult::passed));
        assert_eq!(*sent.borrow(), 2);
    }

    #[test]
    fn skip_if_step_outcome() {
        let s1 = step("s1", HttpMethod::GET, "{{base}}/a");
        let mut s2 = step("s2", HttpMethod::GET, "{{base}}/b");
        s2.skip_if = cond("step:s1.outcome", "failed");
        let suite = suite(vec![s1, s2]);
        let failing = |spec: RequestSpec| {
            if spec.url.ends_with("/a") {
                resp(500, "")
            } else {
                resp(200, "")
            }
        };
        let out = run(&suite, &[], &failing);
        assert_eq!(out.results[1].outcome(), StepOutcome::Skipped);
        let ok = |_spec: RequestSpec| resp(200, "");
        let out = run(&suite, &[], &ok);
        assert_eq!(out.results[1].outcome(), StepOutcome::Passed);
        // Status langkah sebelumnya juga bisa jadi kondisi.
        let mut by_status = suite.clone();
        by_status.steps[1].skip_if = cond("step:s1.status", "500");
        let out = run(&by_status, &[], &failing);
        assert_eq!(out.results[1].outcome(), StepOutcome::Skipped);
    }

    #[test]
    fn skipped_cleanup_reports_residue() {
        let mut create = step("create", HttpMethod::POST, "{{base}}/items");
        create.extract.push(Extract {
            var: "id".into(),
            from: "json:$.id".into(),
        });
        let mut del = step("del", HttpMethod::DELETE, "{{base}}/items/{{id}}");
        del.phase = StepPhase::Cleanup;
        del.cleanup_for = Some("create".into());
        del.skip_if = cond("var:keep", "yes");
        let suite = suite(vec![create, del]);
        let sent = RefCell::new(Vec::new());
        let send = |spec: RequestSpec| {
            sent.borrow_mut().push(spec.method.label().to_string());
            resp(201, r#"{"id":"9"}"#)
        };
        let out = run(&suite, &[("keep", "yes")], &send);
        assert_eq!(out.residue.len(), 1, "{:?}", out.residue);
        assert!(out.residue[0].reason.contains("'del'"), "{:?}", out.residue);
        assert_eq!(*sent.borrow(), vec!["POST"]);
        assert_eq!(out.results[1].outcome(), StepOutcome::Skipped);
    }

    #[test]
    fn skipped_cleanup_without_target_reports_residue() {
        let create = step("create", HttpMethod::POST, "{{base}}/items");
        // Cleanup umum tanpa `cleanup_for` dan tanpa variabel dari langkah lain.
        let mut wipe = step("wipe", HttpMethod::DELETE, "{{base}}/items/all");
        wipe.phase = StepPhase::Cleanup;
        wipe.skip_if = cond("var:keep", "yes");
        let suite = suite(vec![create, wipe]);
        let send = |_spec: RequestSpec| resp(201, r#"{"id":"9"}"#);
        let out = run(&suite, &[("keep", "yes")], &send);
        assert_eq!(out.results[1].outcome(), StepOutcome::Skipped);
        assert_eq!(out.residue.len(), 1, "{:?}", out.residue);
        assert!(
            out.residue[0].reason.contains("'wipe'"),
            "{:?}",
            out.residue
        );
        // Tanpa mutasi yang berjalan, tidak ada sisa data.
        let ok = |_spec: RequestSpec| resp(500, "");
        let out = run(&suite, &[("keep", "yes")], &ok);
        assert!(out.residue.is_empty(), "{:?}", out.residue);
    }

    fn with_retry(policy: RetryPolicy) -> HttpTestSuite {
        let mut s = step("s1", HttpMethod::GET, "{{base}}/a");
        s.retry = Some(policy);
        suite(vec![s])
    }

    #[test]
    fn retries_until_success_and_counts() {
        let suite = with_retry(RetryPolicy {
            attempts: 3,
            delay_ms: 0,
            backoff: 1.0,
            on: vec![RetryOn::Status5xx],
        });
        let n = RefCell::new(0);
        let send = |_spec: RequestSpec| {
            *n.borrow_mut() += 1;
            if *n.borrow() < 3 {
                resp(503, "")
            } else {
                resp(200, "")
            }
        };
        let out = run(&suite, &[], &send);
        assert_eq!(out.results[0].outcome(), StepOutcome::Passed);
        assert_eq!(out.results[0].retries, 2);
        assert_eq!(*n.borrow(), 3);
    }

    #[test]
    fn default_policy_only_retries_transport_errors() {
        let policy: RetryPolicy = serde_json::from_str(r#"{"attempts":2}"#).unwrap();
        assert_eq!(policy.on, vec![RetryOn::Error]);
        let suite = with_retry(policy);
        let n = RefCell::new(0);
        let server_error = |_spec: RequestSpec| {
            *n.borrow_mut() += 1;
            resp(500, "")
        };
        run(&suite, &[], &server_error);
        assert_eq!(*n.borrow(), 1);
        *n.borrow_mut() = 0;
        let down = |_spec: RequestSpec| {
            *n.borrow_mut() += 1;
            HttpClientResponse {
                error: Some("connection refused".into()),
                ..Default::default()
            }
        };
        let out = run(&suite, &[], &down);
        assert_eq!(*n.borrow(), 3);
        assert_eq!(out.results[0].retries, 2);
        assert_eq!(out.results[0].outcome(), StepOutcome::Error);
    }

    #[test]
    fn retry_delay_backoff_and_cap() {
        let p = RetryPolicy {
            attempts: 3,
            delay_ms: 1000,
            backoff: 2.0,
            on: vec![RetryOn::Error],
        };
        assert_eq!(retry_delay(&p, 1), Duration::from_secs(1));
        assert_eq!(retry_delay(&p, 2), Duration::from_secs(2));
        assert_eq!(retry_delay(&p, 3), Duration::from_secs(4));
        let big = RetryPolicy {
            delay_ms: 50_000,
            backoff: 4.0,
            ..p
        };
        assert_eq!(retry_delay(&big, 3), Duration::from_secs(60));
    }

    #[test]
    fn retry_delay_respects_cancel() {
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            flag.store(true, Ordering::SeqCst);
        });
        let start = Instant::now();
        let finished = sleep_unless_cancelled(Duration::from_secs(10), &cancel);
        let took = start.elapsed();
        t.join().unwrap();
        assert!(!finished);
        // Polling per 50 ms; batas longgar untuk runner CI yang sibuk. Yang diuji:
        // batal dihormati, bukan menunggu penuh 10 s.
        assert!(took < Duration::from_secs(2), "{took:?}");
    }
}
