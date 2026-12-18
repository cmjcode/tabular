# Wave 6F: Scheduled Audits, Audit Trend and Team Sync of Suites, Checks and Audits Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Run the Security Audit on a daily schedule while the app is open, show findings per severity as a trend across runs, and share test suites, data checks and audit results with the team through the existing encrypted project sync.

**Architecture:** The schedule reuses `data_checks::CheckSchedule` and `data_checks::schedule_due` (one scheduling rule for checks and audits). A GUI scheduler next to the Data Health one starts `security_audit::run::run_and_save` on a background thread, rules only. The trend is a pure function over saved `AuditRun`s, drawn with `egui_plot`. Team sync extends `sync::sync_projects::SharedProject` with three optional fields (suites, data checks, audit), each with a sanitiser on the way out and a "newest wins, never delete" merge on the way in, following the `business_flows` pattern (`should_replace_flows` / `apply_pulled_flows`).

**Tech Stack:** Rust, egui/eframe, `egui_plot 0.37` (already in Cargo.toml), serde, chrono. No new crates.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.6 item 7 ("scheduled audits + trend across runs; sync suites, data checks, audit results to team"). Also read `docs/SECURITY_AUDIT.md`, ADR 0015, ADR 0013 (business flows sync, the model for this one).

**Depends on:** nothing in Waves 6A–6E is required. If 6E (active API tests) is merged first, Task 1 and Task 6 must also keep `Scope::ActiveApi` and its consent out of schedules and payloads (tests below cover it either way by asserting on the field names that exist).

## Findings (current code)

- `src/data_checks.rs:112` `CheckSchedule { enabled, daily_at: "HH:MM", environment: Option<String> }`; `:613` `schedule_due(schedule, now: NaiveDateTime, last: Option<NaiveDateTime>) -> bool`. `:138` `DataCheckSet { project_id, checks, schedule }` has **no** `updated_at`. `save_set :250` / `save_set_in :254`, `load_set_in :237`.
- `src/window_egui/data_health_ui.rs:853` `tick_scheduler(t, ctx)` (private, called from `render` at `:217`, which `app_impl.rs:5782` calls every frame). It keeps a `Scheduler` in `ctx.data_mut` temp storage and reads run files from disk on the UI thread once a minute. The audit scheduler must not copy that disk read (AGENTS.md: no I/O on render paths); it loads its inputs in a background job.
- `src/security_audit/model.rs:399` `AuditSettings { project_id, accepted: Vec<Accepted>, use_ai, setup: Option<AuditSetup> }`; `:387` `Accepted { fingerprint, reason, at }`; `:328` `RunDiff { new, fixed, remaining, unverified }` and `:338` `diff(previous, current)`; `:208` `AuditRun` (has `operator`, `started_at`, `findings`, `counts`); `:246` `incomplete()`; `:288` `open_findings(&settings)`.
- `src/security_audit/store.rs:41` `load_settings_in`, `:58` `save_settings_in`, `:72` `save_run_in`, `:121` `load_runs_in(dir, project_id, limit)`.
- `src/security_audit/run.rs:454` `run_and_save(req, ai, ai_code, progress, cancel) -> Result<AuditRun, String>`; `AuditRequest :28`; production probes stay off unless `allow_production_probes` (`:280-299`).
- `src/window_egui/security_audit_ui.rs:394` `begin_load` loads only 2 runs (`load_runs_in(&dir, &project.id, 2)` at `:401`).
- `src/sync/sync_projects.rs:29` `SharedProject { project, memory, business_flows }`; `:49` `build_shared(app_dir, project)`; `:69` `should_replace_flows`; `:75` `apply_pulled_flows`; `:98` `checksum`. Wired in `src/window_egui/project_ui.rs` `apply_pulled` around `:1907-1935` with `persist_notice::report` on failure.
- `src/http_tests.rs:297` `HttpTestSuite` (`updated_at: String` RFC 3339 `:315`, `project_id :318`, `variables :307`, `steps :309`); `HttpTestStep::request: SavedRequest`; `save_suite_in :629`, `load_suites_in :643`, `suites_revision :559`; `sensitive_var :1666` is private.
- `src/security_audit/api.rs:293` `has_literal_secret(&SavedRequest) -> bool` is private.
- `src/engram.rs:517` `ActivityKind` (`Test` fits audits), `:550` `record(kind, project, text)`.
- Menu: `src/window_egui/app_menu.rs:131` "Project: Security Audit" (`:252`, `:771`).

## Global Constraints

- Comments and doc comments in Bahasa Indonesia; UI strings and docs in English (`tests/ui_english_strings.rs`).
- Icons only from `egui_icons::icons::ICON_*` (verified present: `ICON_SCHEDULE`, `ICON_TRENDING_UP`, `ICON_CLOUD_SYNC`); no emoji (`tests/ui_glyph_coverage.rs`).
- No network, database or disk call from a render path; background job + placeholder.
- Scheduled audits are rules only: never call the AI, never run Active API tests, `allow_production_probes = false` always.
- Never send to the team: secrets, sensitive variable values, `{{login_password}}` values, row values, response bodies, `AuditSettings::use_ai`, `AuditSettings::setup`, any schedule, any active-test consent.
- Never report a failed write as success: `persist_notice::report` from background code, toast in UI.
- A pulled item never deletes a local item; newest `updated_at` wins per id.
- New user-facing feature gets a menu bar entry (and so a palette command).
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all --check` stay clean.

## Review Focus

- Clock skew between teammates: a remote suite with an `updated_at` in the future must not lock out local edits forever. Expected: compare parsed timestamps; a remote value more than 1 day ahead of `now` is clamped to `now` before comparison (test in Task 5).
- The app was closed at the scheduled time and opens at 09:00 for a 06:00 schedule. Expected: exactly one run starts that day (follows `schedule_due` semantics), not one per missed day (test in Task 2).
- An audit is already running (manual) when the schedule comes due. Expected: the scheduled run waits, no second concurrent run for the same project (test in Task 2).
- A shared suite whose step has a literal bearer token. Expected: the suite is not shared, a warning names the suite, the other suites still sync (test in Task 5).
- Two teammates accept the same finding with different reasons. Expected: both machines converge on the entry with the newest `at`; an un-accept on one machine is not undone by a pull of an older accept (test in Task 7).

---

### Task 1: Audit schedule in settings

**Files:**
- Modify: `src/security_audit/model.rs:399-408` (`AuditSettings`)
- Test: inline `#[cfg(test)]` in `src/security_audit/model.rs`

**Interfaces:**
- Consumes: `crate::data_checks::{CheckSchedule, schedule_due}`.
- Produces: `AuditSettings::schedule: Option<CheckSchedule>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`); `pub fn audit_due(settings: &AuditSettings, now: chrono::NaiveDateTime, last_started: Option<chrono::NaiveDateTime>) -> bool` in `model.rs`; `pub fn scheduled_request_setup(settings: &AuditSettings) -> AuditSetup` returning `settings.setup` (or default) with `environment` overridden by `schedule.environment` when set.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn old_settings_without_schedule_still_load() {
    let s: AuditSettings = serde_json::from_str(r#"{"project_id":"p"}"#).unwrap();
    assert!(s.schedule.is_none());
}

#[test]
fn audit_due_follows_data_check_rule() {
    let mut s = AuditSettings::new("p"); // constructor if present, else struct literal
    s.schedule = Some(CheckSchedule { enabled: true, daily_at: "06:00".into(), environment: None });
    let at = |h, m| chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap().and_hms_opt(h, m, 0).unwrap();
    assert!(!audit_due(&s, at(5, 59), None));
    assert!(audit_due(&s, at(9, 0), None));
    assert!(!audit_due(&s, at(9, 0), Some(at(6, 1))));
    s.schedule.as_mut().unwrap().enabled = false;
    assert!(!audit_due(&s, at(9, 0), None));
}

#[test]
fn scheduled_setup_uses_schedule_environment() {
    let mut s = AuditSettings::new("p");
    s.setup = Some(AuditSetup { environment: Some("Staging".into()), ..Default::default() });
    s.schedule = Some(CheckSchedule { enabled: true, daily_at: "06:00".into(), environment: Some("QA".into()) });
    assert_eq!(scheduled_request_setup(&s).environment.as_deref(), Some("QA"));
}
```

(If `AuditSetup` has no `Default`, add one matching its serde defaults: everything `true`, environment `None`.)

- [ ] **Step 2: Run** `cargo test --lib security_audit::model` — Expected: FAIL (no field `schedule`).
- [ ] **Step 3: Implement** the field and the two functions; `audit_due` delegates to `data_checks::schedule_due`.
- [ ] **Step 4: Run** `cargo test --lib security_audit::model` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(audit): daily schedule in audit settings`

### Task 2: Background audit scheduler in the GUI

**Files:**
- Create: `src/window_egui/security_audit_schedule.rs` (scheduler state, pure decision function, job spawn)
- Modify: `src/window_egui/mod.rs` (module), `src/window_egui/app_impl.rs:~5782` (call `security_audit_schedule::tick(self, ctx)` next to `data_health_ui::render`), `src/window_egui/security_audit_ui.rs` (expose `pub(crate) fn is_running(t, project_id) -> bool` from its run state so the scheduler can skip a busy project)
- Test: inline tests in `security_audit_schedule.rs`

**Interfaces:**
- Consumes: Task 1 `audit_due`, `scheduled_request_setup`; `store::{load_settings_in, load_runs_in, save_run_in}`; `run::run_and_save`; `model::diff`; `engram::record(ActivityKind::Test, ..)`.
- Produces:
  - `pub(crate) struct ScheduleInputs { project_id: String, settings: AuditSettings, last_started: Option<NaiveDateTime> }` loaded by a background job every 60 s for every project (`Tabular::spawn_then` or a `Mutex<Option<_>>` slot like `data_health_ui::Scheduler`).
  - `pub(crate) fn due_projects(inputs: &[ScheduleInputs], now: NaiveDateTime, running: &dyn Fn(&str) -> bool) -> Vec<String>` (pure).
  - `pub(crate) fn notice_text(project_name: &str, diff: &RunDiff, run: &AuditRun, settings: &AuditSettings) -> Option<String>`: `Some` only when `diff.new` contains an open finding of severity High or Critical; text `"Scheduled audit of {project}: {n} new High/Critical finding(s)"`.
  - `pub(crate) fn tick(t: &mut Tabular, ctx: &egui::Context)`.
  - `AuditRequest::scheduled: bool` (`run.rs:28`, default `false` at every existing construction site) copied by `run_audit` into new `AuditRun::scheduled: bool` (`#[serde(default)]`).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn due_once_per_day_and_never_while_running() {
    // input with schedule 06:00, last_started None, now 09:00 -> ["p"]
    // same input with running("p") == true -> []
    // last_started 06:05 same day -> []
}

#[test]
fn notice_only_for_new_high_or_critical() {
    // diff.new holds a Medium -> None; holds a High that is accepted in settings -> None;
    // holds a Critical -> Some(text contains "1 new High/Critical")
}
```

Write them with concrete `AuditRun`/`Finding` values (reuse the finding builders in `model.rs` tests if they exist; else build `Finding` literals).

- [ ] **Step 2: Run** `cargo test --lib window_egui::security_audit_schedule` — Expected: FAIL (module missing).
- [ ] **Step 3: Implement.** `tick` does three things, none of them blocking: (a) if no load job is in flight and 60 s have passed, spawn one that reads every project's settings and newest run (`load_runs_in(.., 1)`), parse `started_at` as RFC 3339 → local naive; (b) with the last loaded inputs, call `due_projects` and spawn one `run_and_save` thread per due project with `ai = None`, `ai_code = None`, the request built from `scheduled_request_setup`, scopes from the setup (`Database`/`Api`/`Code` only, never `ActiveApi`), `allow_production_probes: false`; mark the project as started in the scheduler state so the next tick does not start it again before the inputs reload; (c) collect finished jobs, compute `diff(previous, &run)` (previous loaded inside the job before the run), show `toasts.warning(notice)` when `notice_text` is `Some`, `engram::record(ActivityKind::Test, Some(&project_id), "Scheduled security audit: <verdict>, <n> open findings")` (no finding targets, no values), and on `Err` show `toasts.error("Scheduled audit of {project} failed: {e}")`.
- [ ] **Step 4: Run** `cargo test --lib window_egui::security_audit_schedule` and `cargo test --test no_block_on_in_ui` — Expected: PASS (no new `block_on` in `window_egui`).
- [ ] **Step 5: Commit** `feat(audit): run scheduled audits in the background`

### Task 3: Schedule controls in the audit window

**Files:**
- Modify: `src/window_egui/security_audit_ui.rs` (`setup_panel ~:794`: a "Schedule" row), `src/window_egui/app_menu.rs:131, :252, :771` (new item "Audit Schedule…" → command "Project: Security Audit Schedule", opens the audit window with the schedule row focused)
- Test: `tests/ui_english_strings.rs` and `tests/ui_glyph_coverage.rs` run unchanged; add one inline test for the pure validator.

**Interfaces:**
- Consumes: Task 1 field.
- Produces: `pub(crate) fn validate_daily_at(s: &str) -> Result<String, &'static str>` (accepts `H:MM`/`HH:MM`, returns normalised `HH:MM`; error `"Use HH:MM, for example 06:00"`).

- [ ] **Step 1: Write the failing test** `validate_daily_at("6:00") == Ok("06:00")`, `validate_daily_at("24:00").is_err()`, `validate_daily_at("ab").is_err()`.
- [ ] **Step 2: Run** `cargo test --lib window_egui::security_audit_ui::tests::validate_daily_at` — Expected: FAIL.
- [ ] **Step 3: Implement** the row: `ICON_SCHEDULE` label "Run daily at", checkbox "Enabled", text field `HH:MM`, environment combo (project environments, "Active environment" = `None`), and a muted line "Rules only, no AI. Runs while Tabular is open; use `tabular audit` from cron when it is closed." Save through the existing settings save path (background write, toast on error). Add the menu item and palette command.
- [ ] **Step 4: Run** `cargo test --lib window_egui::security_audit_ui` `cargo test --test ui_english_strings --test ui_glyph_coverage` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(audit): schedule controls and menu entry`

### Task 4: Trend across runs

**Files:**
- Create: `src/security_audit/trend.rs`
- Modify: `src/security_audit/mod.rs` (`pub mod trend;`), `src/window_egui/security_audit_ui.rs` (`begin_load :394`: load up to `TREND_RUNS` runs instead of 2, the first two still feed the current view; new collapsible section "Trend" with `ICON_TRENDING_UP`)
- Test: inline in `trend.rs`

**Interfaces:**
- Consumes: `AuditRun`, `AuditSettings::open_findings`, `model::diff`.
- Produces:
  - `pub const TREND_RUNS: usize = 50;`
  - `pub struct TrendPoint { pub at: String, pub run_id: String, pub by_severity: [usize; 5], pub new: usize, pub fixed: usize, pub incomplete: bool, pub scheduled: bool }` (index order = `Severity::Critical, High, Medium, Low, Info`).
  - `pub fn series(runs_newest_first: &[AuditRun], settings: &AuditSettings) -> Vec<TrendPoint>` returning oldest first; counts are **open** findings (accepted excluded) from rule findings only (AI suggestions vary per run, same rule as `diff`).
  - Consumes `AuditRun::scheduled` from Task 2 (hollow vs filled marker in the plot is for `incomplete`; scheduled runs get a small `ICON_SCHEDULE` in the hover label).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn series_is_oldest_first_and_counts_open_rule_findings() {
    // run A (older): 1 High rule, 1 High AI suggestion; run B (newer): same High + 1 Critical
    // settings accept nothing -> points[0].by_severity == [0,1,0,0,0], points[1] == [1,1,0,0,0]
    // points[1].new == 1, points[1].fixed == 0
}

#[test]
fn accepted_findings_drop_out_of_every_point() { /* accept the High fingerprint -> High column 0 everywhere */ }

#[test]
fn incomplete_runs_are_flagged_not_dropped() { /* run with a skipped scope -> incomplete == true */ }
```

- [ ] **Step 2: Run** `cargo test --lib security_audit::trend` — Expected: FAIL.
- [ ] **Step 3: Implement** `series`, then the UI: an `egui_plot::Plot` (height 160, no drag/zoom) with one line per severity Critical/High/Medium (Low/Info toggled by a checkbox), colours from `style::tone_color`, x = run index with run date in the hover label, incomplete runs drawn as hollow points; under the plot a one-line summary "Last 30 days: {new} new, {fixed} fixed". When fewer than 2 runs: muted text "Run the audit at least twice to see a trend."
- [ ] **Step 4: Run** `cargo test --lib security_audit` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(audit): severity trend across runs`

### Task 5: Share test suites with the team

**Files:**
- Create: `src/sync/sync_suites.rs` (sanitiser + merge, headless)
- Modify: `src/sync/mod.rs` (module), `src/sync/sync_projects.rs:29` (`SharedProject::test_suites: Vec<HttpTestSuite>`, `#[serde(default, skip_serializing_if = "Vec::is_empty")]`), `:49` `build_shared` (fill it), `src/http_tests.rs:1666` (`sensitive_var` → `pub(crate)`), `src/security_audit/api.rs:293` (`has_literal_secret` → `pub(crate)`)
- Test: inline in `sync_suites.rs`

**Interfaces:**
- Consumes: `http_tests::{load_suites_in, save_suite_in, suites_dir, sensitive_var}`, `security_audit::api::has_literal_secret`, `http_test_quick::LOGIN_PASSWORD_VAR`.
- Produces:
  - `pub struct Refused { pub suite: String, pub reason: &'static str }`
  - `pub fn shareable_suites(suites: &[HttpTestSuite], project_id: &str) -> (Vec<HttpTestSuite>, Vec<Refused>)`: only suites with `project_id == Some(project_id)`; sensitive variable values (`sensitive_var(name)` or `LOGIN_PASSWORD_VAR`) emptied; a suite with any step where `has_literal_secret(&step.request)` is refused (`reason: "a step holds a literal secret"`); if Wave 6A is merged, inline data-set rows with sensitive column names are refused the same way and `data.file` paths are dropped.
  - `pub fn newer(remote: &str, local: &str, now: chrono::DateTime<Utc>) -> bool` (RFC 3339; remote clamped to `now` when more than 1 day ahead; unparsable remote → `false`).
  - `pub fn apply_pulled_suites(dir: &Path, project_id: &str, remote: &[HttpTestSuite], now: DateTime<Utc>) -> Result<usize, String>`: per suite id, insert when absent, replace when `newer`; when replacing, keep the local values of sensitive variables (the remote has them empty); always save with `project_id = Some(local id)`; never deletes; returns count written.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn sensitive_values_are_emptied() { /* var ("api_token","abc") -> ("api_token","") ; ("base_url","x") kept */ }
#[test] fn literal_bearer_refuses_only_that_suite() { /* 2 suites, one with bearer_token "abc" -> 1 shared, 1 Refused naming it */ }
#[test] fn other_projects_are_not_shared() { /* project_id Some("q") excluded */ }
#[test] fn newer_clamps_future_remote() {
    // now 2026-12-18T00:00Z; remote 2027-01-01 vs local 2026-12-18T00:00:01Z -> false (clamped to now, not newer)
    // remote 2026-12-18T00:00:02Z vs local ...01Z -> true
}
#[test] fn pull_keeps_local_secret_values_and_never_deletes() {
    // local suite S1 with ("api_token","mine"), local S2; remote S1 newer with ("api_token","") + changed step
    // -> S1 has the new step and ("api_token","mine"); S2 still present
}
```

- [ ] **Step 2: Run** `cargo test --lib sync::sync_suites` — Expected: FAIL.
- [ ] **Step 3: Implement**; `build_shared` calls `shareable_suites(&load_suites_in(&app_dir.join(<suites dir name>)), &project.id)` and logs each `Refused` with `log::warn!("[SYNC] ...")` plus `persist_notice::report("sync_suites", Level::Warning, "Suite \"{name}\" was not shared: {reason}. Move the secret into a variable.")`. Use the directory `http_tests::suites_dir()` resolves to, relative to `app_dir`, so tests can use a temp dir.
- [ ] **Step 4: Run** `cargo test --lib sync::` — Expected: PASS (existing `checksum` tests still pass: the new field is skipped when empty, so old payloads hash the same).
- [ ] **Step 5: Commit** `feat(sync): share project test suites without secrets`

### Task 6: Share data checks with the team

**Files:**
- Modify: `src/data_checks.rs:138` (`DataCheckSet::updated_at: String`, `#[serde(default)]`; `pub fn touch(&mut self)` sets RFC 3339 UTC now), `src/window_egui/data_health_ui.rs:~705` (call `touch()` before every save), `src/agent/test_tools.rs` (the `save_data_check` path: `touch()` before saving), `src/sync/sync_suites.rs` (data check half), `src/sync/sync_projects.rs` (`SharedProject::data_checks: Option<DataCheckSet>`, skip when `None`)
- Test: inline in `sync_suites.rs`, plus one in `data_checks.rs`

**Interfaces:**
- Consumes: Task 5 `newer`.
- Produces: `pub fn shareable_checks(set: DataCheckSet) -> Option<DataCheckSet>` (schedule removed, `None` when no checks); `pub fn apply_pulled_checks(dir: &Path, project_id: &str, remote: &DataCheckSet, now) -> Result<bool, String>` (whole set replaced when `newer`, local `schedule` kept, `project_id` set to local).

- [ ] **Step 1: Write the failing tests** `touch_sets_updated_at` (non-empty, parses as RFC 3339); `shared_checks_never_carry_schedule`; `pulled_checks_keep_local_schedule`; `older_remote_checks_are_ignored`.
- [ ] **Step 2: Run** `cargo test --lib sync::sync_suites data_checks::` — Expected: FAIL.
- [ ] **Step 3: Implement**; old files without `updated_at` load as `""`, which is older than any remote value.
- [ ] **Step 4: Run** the same — Expected: PASS.
- [ ] **Step 5: Commit** `feat(sync): share data checks, keep schedules personal`

### Task 7: Share audit acceptances and the latest audit run

**Files:**
- Create: `src/sync/sync_audit.rs`
- Modify: `src/sync/mod.rs`, `src/sync/sync_projects.rs` (`SharedProject::audit: Option<SharedAudit>`, skip when `None`; filled in `build_shared`)
- Test: inline in `sync_audit.rs`

**Interfaces:**
- Consumes: `store::{load_settings_in, save_settings_in, load_runs_in, save_run_in}`, `Accepted`.
- Produces:
  - `#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)] pub struct SharedAudit { pub accepted: Vec<Accepted>, #[serde(default)] pub unaccepted: Vec<Tombstone>, pub latest_run: Option<AuditRun> }` with `pub struct Tombstone { pub fingerprint: String, pub at: String }`.
  - `AuditSettings::unaccepted: Vec<Tombstone>` (`#[serde(default)]`); `AuditSettings::unaccept` (model.rs:510) records a tombstone with `at = now`; `accept` removes a tombstone for that fingerprint.
  - `pub fn shareable_audit(settings: &AuditSettings, latest: Option<AuditRun>) -> Option<SharedAudit>` — copies only `accepted`, `unaccepted`, run; never `use_ai`, `setup`, `schedule` (or 6E consent).
  - `pub fn merge_accepted(local: &AuditSettings, remote: &SharedAudit) -> AuditSettings`: per fingerprint the newest event (accept `at` vs tombstone `at`) wins; equal times → accept kept.
  - `pub fn apply_pulled_audit(dir: &Path, project_id: &str, remote: &SharedAudit) -> Result<bool, String>`: saves merged settings when changed; saves `latest_run` (with `project_id` set to local) only when no local run has the same `run_id`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn payload_never_holds_personal_settings() {
    // settings with use_ai=false, setup Some, schedule Some -> serde_json::to_string(&shareable_audit(..))
    // does not contain "use_ai", "setup", "schedule", "daily_at", "consent"
}
#[test] fn newest_accept_reason_wins() { /* same fp, reasons "a"@t1 and "b"@t2 -> "b" */ }
#[test] fn older_accept_does_not_undo_newer_unaccept() { /* local tombstone@t2, remote accept@t1 -> not accepted */ }
#[test] fn remote_run_saved_once() { /* apply twice -> one run file */ }
```

- [ ] **Step 2: Run** `cargo test --lib sync::sync_audit` — Expected: FAIL.
- [ ] **Step 3: Implement.** Runs already hold no secret, row value or response body (ADR 0015); the shared run does carry `operator` (the teammate's name), which is intended so the team sees who ran it.
- [ ] **Step 4: Run** `cargo test --lib sync:: security_audit::` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(sync): share audit acceptances and the latest run`

### Task 8: Apply pulled suites, checks and audits in the app

**Files:**
- Modify: `src/window_egui/project_ui.rs` `apply_pulled` (`~:1907-1935`, right after the business flows block, same condition: project exists locally or will be created)
- Test: inline headless test in `src/sync/sync_projects.rs` for a helper `pub fn apply_pulled_extras(app_dir: &Path, project_id: &str, shared: &SharedProject, now) -> Vec<Result<usize, String>>` that calls Tasks 5–7 in turn; the UI only reports.

**Interfaces:**
- Consumes: `apply_pulled_suites`, `apply_pulled_checks`, `apply_pulled_audit`.
- Produces: `apply_pulled_extras` as above; UI side effects: `changed += n`, `http_tests` revision bumped when suites were written (so open Integration Test tabs reload, `integration_test_ui.rs:924` already compares `suites_revision()`), each `Err` → `persist_notice::report("team_sync", Level::Warning, "Could not save the team's {suites|data checks|audit}: {e}")`.

- [ ] **Step 1: Write the failing test** `apply_extras_writes_all_three_into_temp_dir` (temp app dir; shared payload with one suite, one check set, one audit → suites file, `data_checks/<id>.json`, audit settings exist; a second call writes nothing).
- [ ] **Step 2: Run** `cargo test --lib sync::sync_projects` — Expected: FAIL.
- [ ] **Step 3: Implement** the helper and the call in `apply_pulled`. Confirm `save_suite_in` bumps the revision; if it does not, call the bump function after writing.
- [ ] **Step 4: Run** `cargo test --lib sync::` and `cargo clippy --all-targets --features collab -- -D warnings` — Expected: PASS, no warnings.
- [ ] **Step 5: Commit** `feat(sync): apply the team's suites, data checks and audits on pull`

### Task 9: Documentation

**Files:**
- Modify: `docs/SECURITY_AUDIT.md` (sections "Scheduled audits" and "Trend"; "Shared with your team" listing exactly what is and is not shared), `docs/HTTP_API_REPOSITORY.md` (suites shared with the project; literal secrets block sharing), `docs/PROJECT_HOME.md` / `docs/USER_GUIDE.md` Data Health section (find it with `grep -n "Data Health" docs/*.md`; note that the schedule stays personal), `docs/WHATS_NEW.md` (current version section), `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.6 item 7 marked done, `AGENTS.md` Security Audit row (schedule + trend + sync in one clause)

- [ ] **Step 1:** Write the sections; include the cron example `0 6 * * * tabular audit --project "<name>" --format md --out audit.md` checked against `src/security_audit_cli.rs` `parse_args` flags (use only flags that exist).
- [ ] **Step 2: Run** `cargo test --lib in_app_docs` (bundled guides still parse) — Expected: PASS.
- [ ] **Step 3: Commit** `docs: scheduled audits, trend and team sharing`

---

## Self-review notes

- Spec coverage: scheduled audits (Tasks 1–3), trend (Task 4), sync suites (5), data checks (6), audit results (7), wiring (8), docs (9).
- Type consistency: `newer` (Task 5) reused in 6; `Tombstone` defined in 7 and used by `AuditSettings`; `AuditRun::scheduled` defined in Task 2, read in Task 4.
