# Wave 6C: Load Testing (Duration, Ramp-up, RPS, Percentiles, Throughput and Error Charts)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let a suite step carry a load profile (duration, ramp-up, virtual users, optional target RPS) and report p50/p95/p99 latency, throughput and error rate, with per-second charts in the app and in reports, while keeping load away from Production and away from accidental runs.

**Architecture:** A headless engine `src/http_test_load.rs` drives N worker threads with a linear ramp and an optional global pacing clock, collects one latency sample per request into per-second buckets, and summarizes with the nearest-rank percentile already used by reports (`http_test_report::percentile`). The runner treats a step with `load: Some(..)` as a load step: it is skipped in ordinary runs and executed only when `RunScope::include_load` is set (GUI "Run load test", CLI `--load`). Assertions on load steps use new `load:*` targets evaluated by the existing `evaluate_actual`. A new `TestEvent::LoadTick` streams one bucket per second to the GUI chart (`egui_plot` 0.37, already a dependency).

**Tech Stack:** Rust 2024, std threads + `std::sync::mpsc`, `egui_plot` 0.37, `http_send::send_blocking`. No new crate.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.6 item 3 ("Load test: profil durasi/ramp-up/RPS, persentil p50/p95/p99, grafik throughput dan error"); gap table §2.5 ("Load test … `src/http_tests.rs:223` (burst untuk race, maks 50)").

**Depends on:** Wave 6A merged (retry is ignored on load steps; lint rules extend 6A's).

## Findings this plan is based on (read 2026-12-18)

- Concurrency today is a race burst, not load: `Concurrency { count (2..=50), barrier, rounds (1..=20) }` (`src/http_tests.rs:218-253`); `send_burst` (`:1952`) spawns `count` scoped threads behind a `Barrier`; `run_concurrent_step` (`:1986`) evaluates assertions per round with `count:`/`any:`/`all:` targets (`evaluate_burst`, `:1886`).
- `RunIo::send_parallel` (`:2106`) is the `Sync` sender; `run_with_session_as` sets it to `http_send::send_blocking` (`:2602-2606`).
- `http_test_report::percentile(sorted: &[u128], p: f64)` (`src/http_test_report.rs:84`) is nearest-rank and private; `Latency` (`:74`) reports p95/max of step times.
- `TestEvent` (`http_tests.rs:1602`) is matched in `integration_test_jobs.rs:1342-1348` (exhaustive) and with `_ => {}` in `http_test_cli.rs:266-273`.
- `egui_plot` is already used by `src/result_chart.rs`, `src/dba_monitor.rs` and `src/window_egui/query_stats_ui.rs` (follow `query_stats_ui.rs` for `Plot`/`Line` usage).
- Production: the CLI refuses Production unless `--allow-production` (`http_test_cli.rs:220-226`); MCP `run_test_suite` requires `allow_production` plus approval (`src/agent/test_tools.rs:489-520`).

## Global Constraints

- Branch `roadmap/wave-6c-load-testing` from `main`, worktree `.worktrees/wave-0`. Commit per task; merge to `main` at the end. Never `git stash`.
- Comments in Bahasa Indonesia; UI strings, CLI output and docs in English. Icons `ICON_*` (`ICON_SPEED` verified); tokens and `Tone` from `style`.
- **Load never runs against Production**: a suite with an enabled load step is refused on a Production environment in the GUI, the CLI (even with `--allow-production`) and MCP. One headless function decides: `http_test_load::load_allowed`.
- **Load is read-only**: a load profile on a step whose method mutates (`HttpTestStep::mutates`) is a lint Error and the runner refuses it (no data that cleanup cannot keep up with).
- **Load never runs by accident**: ordinary runs skip load steps (Skipped, note "Load step: use Run load test"); only `RunScope::include_load` runs them. MCP never sets it.
- Limits: duration 1..=600 s, ramp-up 0..=duration, virtual users 1..=200, target RPS 1..=2,000.
- Response bodies are not kept for load requests: only status, latency and error flag.
- The engine runs in the run thread; the UI only receives `LoadTick` buckets.
- Gates per task: `cargo clippy --all-targets -- -D warnings`, `rustfmt --edition 2024 <changed files>`, the task's tests. Full gates at the end.

## Review Focus

1. **Stop mid-run** ends all workers within one second and still yields a summary marked `stopped_early`, with buckets up to the stop. Test: `cancel_stops_workers_quickly` (Task 2).
2. **A server that never answers** (every request times out or errors) gives error rate 100 %, zero RPS of successes, no division by zero and no NaN in the report. Test: `all_errors_summary_has_no_nan` (Task 2).
3. **Target RPS above what the server can do**: the engine does not queue unbounded work; sent ≤ target × duration and the summary reports the achieved RPS. Test: `pacing_never_exceeds_target` (Task 2).
4. **Production with `--allow-production`**: still refused for load steps, with a message saying load tests never run on Production. Test: `cli_refuses_load_on_production` (Task 4).
5. **A load step in a normal run or via MCP** is Skipped, never executed. Test: `ordinary_runs_skip_load_steps` (Task 3).

---

### Task 1: Load profile model, limits and lint

**Files:**
- Create: `src/http_test_load.rs`
- Modify: `src/http_tests.rs` (`HttpTestStep` new field; `lint` `:1138`; `step_kind_issues` `:1316`)
- Modify: `src/lib.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
  pub struct LoadProfile {
      pub duration_s: u32,
      #[serde(default)]
      pub ramp_up_s: u32,
      pub vus: u32,
      #[serde(default, skip_serializing_if = "Option::is_none")]
      pub target_rps: Option<u32>,
  }
  pub const MAX_DURATION_S: u32 = 600;
  pub const MAX_VUS: u32 = 200;
  pub const MAX_RPS: u32 = 2_000;
  impl LoadProfile {
      /// Profil dengan nilai dijepit ke batas (dipakai runner dan parser AI).
      pub fn clamped(self) -> Self;
  }
  /// Err berisi alasan English bila suite tidak boleh menjalankan load di environment ini.
  pub fn load_allowed(suite: &HttpTestSuite, production: bool) -> Result<(), String>;
  pub fn has_load_steps(suite: &HttpTestSuite) -> bool; // langkah aktif dengan `load`
  ```
  `HttpTestStep::load: Option<LoadProfile>` (`skip_serializing_if = "Option::is_none"`).
- `load_allowed`: `Err("Load tests never run on a Production environment.")` when `production && has_load_steps`; `Err("Load profiles run only on GET, HEAD and OPTIONS requests: '<step>'")` for a mutating load step.
- Lint (English): Error for a load profile on a mutating step, on a DB step, or together with `concurrency`; Error for an assertion target on a load step that is not a `load:` target (Task 3 lists them); Warning when `target_rps` > `vus` × 50 ("each virtual user would need more than 50 requests per second").

- [ ] **Step 1: Write failing tests** in `http_test_load.rs`:
  - `clamps_profile`: `{duration_s: 0, ramp_up_s: 900, vus: 1000, target_rps: Some(0)}` → `{1, 1, 200, Some(1)}`; ramp-up never exceeds duration.
  - `load_allowed_rules`: Production + enabled load step → Err containing `"never run on a Production"`; disabled load step on Production → Ok; POST load step → Err naming the step.
  - In `http_tests::tests`: `lint_rejects_bad_load_steps`.
- [ ] **Step 2:** `cargo test --lib http_test_load http_tests::tests::lint_rejects_bad_load` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(tests): load profiles on read-only steps, never on Production`.

### Task 2: Load engine

**Files:**
- Modify: `src/http_test_load.rs`
- Modify: `src/http_test_report.rs` (make `percentile` `pub(crate)`, `:84`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
  pub struct SecondBucket {
      pub second: u32,      // 0-based sejak mulai
      pub sent: u32,
      pub ok: u32,          // tanpa error transport dan status < 400
      pub failed: u32,
      pub active_vus: u32,
      pub p50_ms: u64,
      pub p95_ms: u64,
      pub p99_ms: u64,
  }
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
  /// Jumlah VU aktif pada `elapsed_ms`: naik linear selama ramp-up, minimal 1.
  pub fn active_vus(elapsed_ms: u64, p: &LoadProfile) -> u32;
  /// Ringkas sampel (detik ke-, latensi ms, status, gagal?).
  pub fn summarize(samples: &[(u32, u32, u16, bool)], p: &LoadProfile, stopped_early: bool, elapsed_ms: u64) -> LoadSummary;
  /// Jalankan profil. `tick` dipanggil sekali per detik selesai (dari thread pemanggil).
  pub fn run_load(
      spec: &RequestSpec, p: &LoadProfile,
      send: &(dyn Fn(RequestSpec) -> HttpClientResponse + Sync),
      cancel: &AtomicBool, tick: &mut dyn FnMut(&SecondBucket),
  ) -> LoadSummary;
  ```
- Engine: `std::thread::scope` with `p.vus` workers; worker k works only while `k < active_vus(elapsed)` (idle workers sleep 20 ms and re-check). With `target_rps`, workers take slots from a shared `AtomicU64` "next send time" advanced by `1e9 / rps` ns per request and sleep until their slot; a worker whose slot is already later than the end time stops (no queue growth). Each response sends `(second, latency_ms as u32, status, failed)` over an `mpsc` channel; the calling thread aggregates, emits `tick` per completed second, and stops at duration or cancel (workers check `cancel` and the deadline before every send). A request in flight at the deadline is still counted in its second. Failed = transport error or status ≥ 400. Latencies are kept as `u32` (at most 600 s × 2,000 RPS = 1.2 M samples, ~5 MB).

- [ ] **Step 1: Write failing tests** (fake `send` sleeps a few ms and returns 200; tests use 1-2 s profiles):
  - `ramp_is_linear`: `{duration 10, ramp 4, vus 8}` → `active_vus(0)=1`, `(2000)=4`, `(4000)=8`, `(9000)=8`; ramp 0 → always 8.
  - `summarize_percentiles_and_rates`: 100 samples with latency 1..=100, 10 failed → p50 50, p95 95, p99 99, max 100, error_rate 10.0.
  - `all_errors_summary_has_no_nan`: every sample failed with status 0 → error_rate 100.0, `rps.is_finite()`, `status_counts == [(0, n)]`; zero samples → error_rate 0.0, rps 0.0.
  - `pacing_never_exceeds_target`: `{duration 2, vus 4, target_rps 20}` → requests in `30..=42`.
  - `cancel_stops_workers_quickly`: `{duration 30, vus 8}`, cancel after 300 ms → returns within 1,300 ms, `stopped_early`.
  - `ticks_once_per_second`: `{duration 2, vus 2}` → `tick` called 2 times with `second` 0 and 1.
- [ ] **Step 2:** `cargo test --lib http_test_load` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS (run twice; the timing tests must not flake under `cargo test` load. If they do, widen only the time bounds, never the counting logic).
- [ ] **Step 5:** Commit `feat(tests): load engine with ramp-up, pacing and per-second percentiles`.

### Task 3: Load steps in the runner

**Files:**
- Modify: `src/http_tests.rs` (`RunScope` `:2231` new `include_load: bool`; `exec_step` `:2123`; `StepResult` new field `load`; `TestEvent` `:1602` new variant; `run_suite_with` main loop: skip rule)
- Modify: `src/http_test_load.rs` (`read_load_target`, `run_load_step`)
- Modify: `src/window_egui/integration_test_jobs.rs` (`:1342-1348` match arm for the new event)

**Interfaces:**
- `StepResult::load: Option<http_test_load::LoadSummary>` (`skip_serializing_if = "Option::is_none"`).
- `TestEvent::LoadTick { index: usize, bucket: SecondBucket }`.
- Produces:
  ```rust
  /// Target assertion langkah load: load:requests, load:rps, load:error_rate,
  /// load:p50_ms, load:p95_ms, load:p99_ms, load:max_ms.
  pub fn read_load_target(s: &LoadSummary, target: &str) -> Option<String>;
  pub fn is_load_target(target: &str) -> bool;
  pub(crate) fn run_load_step(index: usize, step: &HttpTestStep, vars: &HashMap<String, String>, io: &RunIo, cancel: &AtomicBool, emit: &mut dyn FnMut(TestEvent)) -> StepResult;
  ```
- Runner: in `run_suite_with`, a step with `load` and `!scope.include_load` → `StepResult::not_run(i, step, false, "Load step: use Run load test".into())`. With `include_load`, `exec_step` calls `run_load_step` (needs `emit`, so thread `emit` into `exec_step` as a new parameter). `run_load_step` resolves the request with `resolve_request`, refuses a mutating method (result `error`), uses `io.send_parallel` (falls back to `io.send` wrapped in a `Mutex` when `None`), evaluates assertions with `evaluate_actual(read_load_target(..))`, sets `status` to the most frequent status, `time_ms` to `elapsed_ms`, `error` when every request failed at transport level, and `body_preview` empty.
- `RunScope::include_load` is set only by the GUI "Run load test" action and the CLI `--load` flag; `agent/test_tools.rs` keeps the default `false` (add an assertion comment there).

- [ ] **Step 1: Write failing tests** in `http_tests::tests`:
  - `ordinary_runs_skip_load_steps`: a suite with a GET load step, default scope → the step is Skipped and the fake `send` is never called.
  - `load_step_runs_with_include_load_and_evaluates_targets`: `{duration 1, vus 2}`, assertions `load:error_rate < 1` and `load:requests > 0` → Passed; `LoadTick` events received; `result.load.is_some()`.
  - `load_step_refuses_writes_at_runtime`: POST with a profile and `include_load` → outcome Error, nothing sent.
- [ ] **Step 2:** `cargo test --lib http_tests::tests::ordinary_runs_skip_load http_tests::tests::load_step` → FAIL.
- [ ] **Step 3:** Implement; add the `LoadTick` arm in `integration_test_jobs.rs` (store the bucket per step index on the job for Task 5).
- [ ] **Step 4:** → PASS; `cargo test --lib http_tests` → PASS.
- [ ] **Step 5:** Commit `feat(tests): run load steps on request with load assertions`.

### Task 4: CLI and reports

**Files:**
- Modify: `src/http_test_cli.rs` (`USAGE`, `RunOptions`/`parse_run`: `--load`; `run_suite` `:211` and the portable runner from Wave 6B if merged: call `load_allowed`; `print_step` `:186`: print a load line)
- Modify: `src/http_test_report.rs` (`write_db_and_burst_sections` `:818` → also a "Load" section; `to_html`; `to_json` includes `load`; `to_junit` adds a `<system-out>` line with the load summary)
- Modify: `src/agent/test_tools.rs` (`run_test_suite`, `:489-520`: refuse Production when `has_load_steps`; keep `include_load = false`)

**Interfaces:**
- CLI: `--load` sets `scope.include_load`. Before running: `if opts.load { http_test_load::load_allowed(&suite, production)? }`. A Production environment with `--allow-production --load` → Err from `load_allowed`.
- `print_step` for a load result: `            load: 1,234 requests, 41.1 rps, p50 12 ms, p95 48 ms, p99 90 ms, errors 0.3%`.
- Markdown "Load" section: one table per load step with the summary numbers and a per-second table (second, sent, failed, p95) capped at 120 rows (note "N more seconds in the JSON report").

- [ ] **Step 1: Write failing tests**:
  - `http_test_cli::tests::parses_load_flag`.
  - `cli_refuses_load_on_production`: a unit test of the extracted check `fn check_load(suite, production, load_flag) -> Result<(), String>` → Err containing `"never run on a Production"` with `production = true` even though `--allow-production` was parsed.
  - `http_test_report::tests::markdown_has_load_section`: a run with one `LoadSummary` → output contains `"| p95"` and the requests count.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(tests): load results in the CLI and in every report format`.

### Task 5: Load profile editor and live charts

**Files:**
- Modify: `src/window_egui/integration_test_extras.rs` (from 6A): `load_section`, `load_chart`
- Modify: `src/window_egui/integration_test_ui.rs` (right panel after `concurrency_section` `:3554`; `run_buttons` `:1738`: "Run load test" when the selected step or group has load steps; result evidence `result_evidence` `:3615`: chart for load results)
- Modify: `src/window_egui/integration_test_jobs.rs` (start path: `include_load` for the load action; refuse via `load_allowed` with the project environment's Production flag and show a toast)
- Modify: `src/window_egui/app_menu.rs` (palette/menu: Project > "Run Load Test" → `"Tests: Run Load Test"`, description "Run the load steps of the active test suite (never on Production)")

**Interfaces:**
- `pub(crate) fn load_section(ui: &mut egui::Ui, step: &mut HttpTestStep) -> bool`: "Load profile" collapsing header with an enable checkbox (disabled with a hover reason for mutating steps), DragValues for duration, ramp-up, virtual users, an optional target RPS, and a hint line "≈ N requests" computed from the profile.
- `pub(crate) fn load_chart(ui: &mut egui::Ui, id: &str, buckets: &[SecondBucket])`: one `egui_plot::Plot` (height 160) with three lines: requests/s (`Tone::Info`), failed/s (`Tone::Danger`), p95 ms on a second plot below (`Tone::Warning`), x = seconds. Used live (buckets from `LoadTick`) and after the run (`StepResult::load.seconds`).
- "Run load test" asks for confirmation with `style::confirm_dialog_with` (`ConfirmTone::Neutral`), body "Sends about N requests to <origin> over D seconds."

- [ ] **Step 1:** Record the UI test baseline (`ui_english_strings`, `ui_glyph_coverage`, `ui_design_system`, `no_block_on_in_ui`).
- [ ] **Step 2:** Implement.
- [ ] **Step 3:** UI tests → PASS.
- [ ] **Step 4:** Visual check against a local server (temporary example with a tiny `TcpListener` server answering 200 after 5 ms; scratch `HOME`/`TABULAR_DATA_DIR`): profile editor, live chart during a 10 s run, final chart. Delete the example.
- [ ] **Step 5:** Commit `feat(tests): load profile editor and live throughput, error and latency charts`.

### Task 6: Documentation

**Files:**
- Modify: `docs/HTTP_API_REPOSITORY.md` (new "Load tests" section after "Concurrent steps", with how it differs from bursts), `docs/WHATS_NEW.md`, roadmap §3.6 item 3 (`*Selesai (Wave 6C): …*`)

- [ ] **Step 1:** Write: profile fields and limits, read-only rule, never on Production, `load:` targets with an example (`load:p95_ms < 300`, `load:error_rate < 1`), `--load` in CLI and the CI note "load in CI hits your staging server".
- [ ] **Step 2:** Full gates; merge to `main`.
- [ ] **Step 3:** Commit `docs(tests): load tests`.

## Left for later

- Load profiles on write requests with per-request cleanup (needs a cleanup design for thousands of records): open decision in the report.
- Multi-step scenarios under load (a whole group per virtual user) and distributed load generation.
