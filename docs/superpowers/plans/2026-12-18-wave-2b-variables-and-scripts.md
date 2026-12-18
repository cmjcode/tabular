# Wave 2B: Dynamic Variables, Response Extraction and Declarative Request Scripts

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In the ad-hoc REST client, `{{$uuid}}`, `{{$timestamp}}` and similar dynamic variables work everywhere `{{var}}` works. A request can set variables before it is sent, save values from its response into variables (the suite's `Extract`), and check the response (the suite's `Assertion`). Variables saved this way are visible and reused by later requests of the same collection during the session.

**Architecture:**
- Dynamic variables live in a new headless module `src/http_vars.rs`. `http_tests::substitute` resolves `$`-names through it, so suites, database steps and the client all get them.
- A request gets an optional `script: RequestScript` with three declarative lists:
  - `before` (set variable from a template);
  - `extract` (reuses `http_tests::Extract`);
  - `assertions` (reuses `http_tests::Assertion`).
- A new headless module `src/http_script.rs` runs them with the suite's `read_target`/`evaluate`.
- Saved values go to an in-memory `RuntimeVars` store on `Tabular`, one map per collection, merged over the project environment variables on each frame.

**Tech Stack:** Rust 2024, eframe/egui 0.36, `rand` 0.10 and `chrono` (already direct deps), serde.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.2 item 4 ("Variabel dinamis dan ekstraksi variabel dari response di klien ad-hoc (pakai ulang `Extract` milik suite)") and item 8 ("Skrip pre/post-request. Keputusan terbuka … Rekomendasi: deklaratif dulu (set variabel, ekstrak, assert), skrip JS hanya bila pemakai memintanya"). Gap rows in §2.2: "Variabel dinamis …; ekstraksi variabel di klien ad-hoc" and "Skrip pre-request / post-response".

## Decision on item 8 (scripting)

This plan implements the **declarative** option the roadmap recommends. There is no JS engine.
- No script engine is in the tree. `wasmi` runs plugins, not user scripts.
- `rquickjs` would add a C library to every target, including the iOS `staticlib` and Windows. It would also need a sandbox (no file or network access) and a Postman-compatible `pm.*` API surface, which is a separate project.
- The three declarative lists cover the common Postman uses: set a timestamp or id, save a token, check the status or a field.

Task 6 records this as ADR 0016. A JS engine is revisited only when users ask for it; ADR 0016 names `rquickjs` as the candidate and lists what it must not do.

## Findings this plan is based on (verified 2026-12-18 on `wave-0` @ `7520c97`)

- `http_tests::substitute` (`src/http_tests.rs:685`) leaves unknown `{{name}}` in place. `unresolved_vars` (:714) reports every unknown name. It feeds `step_inputs` (:941) and the suite lint, so a plain implementation would flag `{{$uuid}}` as missing.
- `RequestSpec::with_vars` (`src/http_send.rs:193-213`) returns early when `vars` is empty (:194-196). Dynamic variables would be skipped for a tab without project variables.
- `Tabular::render_http_tab` (`src/window_egui/app_impl.rs:1562-1650`) sets `state.env_vars = http_env_vars` every frame (:1613), from `project_ui::http_vars_for_workspace` (`project_ui.rs:198`). A value saved into `env_vars` would be lost on the next frame. Test-step tabs add `step.vars` afterwards (`http_client.rs:173-178`).
- Reusable suite pieces:
  - `Extract { var, from }` (`http_tests.rs:119-124`);
  - `Assertion { target, op, value }` (:99) and `AssertOp::ALL` (:44);
  - `read_target(resp, target)` (:784): status, `time_ms`, body, `header:`, `cookie:`, `json:`;
  - `evaluate(resp, a, vars)` (:876) → `AssertResult { assertion, passed, actual }` (:866);
  - `display_var_value` (:1677), which masks names matching `sensitive_var` (:1666).
- The suite's row editors `extract_section` (`window_egui/integration_test_ui.rs:3798`) and `assertions_section` (:3871) take `&mut HttpTestStep`, but only touch `step.extract` and `step.assertions`.
- `SavedRequest` (`src/http_collection.rs:22-79`) has no script fields. Three things copy request fields and must learn the new one:
  - `apply_saved_request` (:914) and `update_request_from_state` (:970);
  - sync, whose encrypted blobs list fields by hand: `pack_request_details` (`src/sync/sync_http_requests.rs:415-447`) and `unpack_remote_request_with` (:465).
- Suite steps hold a `SavedRequest` (`HttpTestStep::request`, `http_tests.rs:182`) next to their own `extract`/`assertions` (:190-192). The runner (`run_step`, :1693-1750) uses only the step's lists.

## Global Constraints

- Branch `roadmap/wave-2b-variables-scripts` from `main` in `.worktrees/wave-0`. Merge into local `main` when done. Never `git stash`. Independent of Wave 2A; no shared code.
- Comments in Bahasa Indonesia; UI strings in English (`tests/ui_english_strings.rs`). Icons from `egui_icons::icons::ICON_*` (`ICON_DATA_OBJECT`, `ICON_RULE`, `ICON_FUNCTIONS`, `ICON_PLAYLIST_ADD_CHECK`, `ICON_DELETE_SWEEP` exist in 0.0.1). Spacing and colours from `style::tokens` / `style::Tone`.
- New user-facing actions: a `MENUS` entry plus `PALETTE_COMMANDS` and `NEW_COMMANDS` (`app_menu.rs:936`). Tab-scoped commands target `split_view::focused_tab_index(t)`.
- `http_vars` and `http_script` are headless: no `window_egui` import, no `&mut Tabular`.
- Saved variable values are session-only (never written to disk). Their display goes through `display_var_value`. They are never sent to the AI: the AI prompt builders in `http_ai.rs` keep using the redacted request.
- Backwards compatibility: old collection, state and session JSON without `script` must parse. `SavedRequest.script` is `#[serde(default, skip_serializing_if = "RequestScript::is_empty")]`, so files of users who never use scripts do not change.
- Gates per task: both clippy runs (`--all-targets`, and `--features collab`), `rustfmt --edition 2024 <files>`, the task's `cargo test --lib <filter>`; full `cargo test` at the end. UI tasks also run `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`.

## Review Focus

1. **Each occurrence of `{{$uuid}}` in one request gets its own value**, like Postman. A `before` variable set to `{{$uuid}}` gives one value that is reused everywhere `{{id}}` appears. Tests: `each_dynamic_occurrence_is_fresh`, `before_var_is_stable_within_request` (Tasks 1, 3).
2. **The suite lint and `step_inputs` never report `$uuid`, `$timestamp` and the rest as missing.** An unknown `{{$nope}}` stays in the text and is reported. Test: `dynamic_names_are_not_unresolved` (Task 1).
3. **An extract that finds nothing does not overwrite the previous value.** It is reported as a failed check, the same rule as suites (`http_tests.rs:1736-1749`). Test: `missing_extract_keeps_old_value_and_fails` (Task 3).
4. **Saved variables are scoped per collection.** A token saved by a request in collection A is not visible to collection B or to loose tabs. Test: `runtime_vars_scoped_by_collection` (Task 4).
5. **A request with a script inside a suite step behaves exactly as before.** The suite runner ignores `request.script`. Test: `suite_runner_ignores_request_script` (Task 3).

---

### Task 1: Dynamic variables

**Files:**
- Create: `src/http_vars.rs` (register in `src/lib.rs` next to `pub mod http_send;` :102)
- Modify: `src/http_tests.rs` (`substitute` :685, `unresolved_vars` :714), `src/http_send.rs` (`with_vars` :193-196)
- Test: `src/http_vars.rs`, `src/http_tests.rs`, `src/http_send.rs`

**Interfaces:**
- Produces:
  ```rust
  /// Nama variabel dinamis yang dikenal (tanpa `$`), untuk autocomplete dan dokumentasi.
  pub const DYNAMIC_VARS: &[(&str, &str)] = &[
      ("$uuid", "Random UUID v4"), ("$guid", "Same as $uuid"), ("$randomUUID", "Same as $uuid"),
      ("$timestamp", "Unix time in seconds"), ("$timestampMs", "Unix time in milliseconds"),
      ("$isoTimestamp", "Current UTC time, ISO 8601"), ("$randomInt", "Random integer 0-1000"),
      ("$randomString", "16 random letters and digits"), ("$randomEmail", "Random address at example.com"),
  ];
  /// Nilai baru untuk nama dinamis; None bila bukan nama dinamis yang dikenal.
  pub fn dynamic_value(name: &str) -> Option<String>;
  pub fn is_dynamic(name: &str) -> bool;
  ```
- Value formats:
  - UUID v4 is 16 bytes from `rand` with the version and variant bits set, written `8-4-4-4-12` in lowercase hex. No new crate.
  - `$isoTimestamp` is `chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)`.
  - `$randomEmail` is `user_<8 alnum>@example.com`.
- `substitute`: when `vars.get(name)` is `None` and `dynamic_value(name)` is `Some(v)`, push `v`. A user variable named `$uuid` still wins.
- `unresolved_vars` skips names where `is_dynamic` is true.
- `with_vars` no longer returns early. The early return is replaced by a check that the text contains `"{{"`; `substitute` already short-circuits on that.

- [ ] **Step 1: Write failing tests:**
  - `uuid_has_v4_shape`: 36 chars, `[14] == '4'`, `[19]` in `89ab`.
  - `each_dynamic_occurrence_is_fresh`: `substitute("{{$uuid}} {{$uuid}}", &empty)` gives two different UUIDs.
  - `user_var_named_like_dynamic_wins`.
  - `dynamic_names_are_not_unresolved`: `unresolved_vars("{{$uuid}} {{$nope}} {{x}}") == ["$nope", "x"]`.
  - `with_vars_expands_dynamic_without_env` in `http_send.rs`: state URL `http://h/{{$timestamp}}`, empty vars → the URL has no `{{`.
- [ ] **Step 2:** `cargo test --lib -- http_vars http_tests::tests::dynamic http_send::tests::with_vars` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --lib http_tests` passes unchanged.
- [ ] **Step 5:** Commit `feat(http): dynamic variables like {{$uuid}} and {{$timestamp}}`.

### Task 2: `RequestScript` model and plumbing

**Files:**
- Create: `src/http_script.rs` (model only in this task; register in `src/lib.rs`)
- Modify:
  - `src/http_collection.rs`: `SavedRequest` :22-79, `apply_saved_request` :914, `update_request_from_state` :970;
  - `src/models/structs.rs`: `HttpClientState` :143 and `Default` :289;
  - `src/sync/sync_http_requests.rs`: `pack_request_details` :415 `body_data`, `unpack_remote_request_with` :465.
- Test: `src/http_script.rs`, `src/http_collection.rs`, `src/sync/sync_http_requests.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
  #[serde(default)]
  pub struct SetVar { pub var: String, pub value: String, pub enabled: bool }
  #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
  #[serde(default)]
  pub struct RequestScript {
      /// Diisi sebelum kirim; `value` adalah template (`{{$uuid}}`, `{{a}}-x`).
      pub before: Vec<SetVar>,
      pub extract: Vec<crate::http_tests::Extract>,
      pub assertions: Vec<crate::http_tests::Assertion>,
  }
  impl RequestScript { pub fn is_empty(&self) -> bool; }   // ketiga daftar kosong
  // SavedRequest: #[serde(default, skip_serializing_if = "RequestScript::is_empty")] pub script: RequestScript
  // HttpClientState: #[serde(default)] pub script: RequestScript
  ```
- Sync: `body_data` gains `"script": req.script`. Unpack reads it with `serde_json::from_value(..).unwrap_or_default()`, so a remote blob without it gives an empty script.
- `SetVar.enabled` defaults to `false` through `#[serde(default)]`. The UI creates new rows with `enabled: true`.

- [ ] **Step 1: Write failing tests:**
  - `old_saved_request_json_parses_with_empty_script` (`http_collection`).
  - `empty_script_is_not_serialized`: the JSON of a default `SavedRequest` has no `"script"`.
  - `apply_and_update_copy_script`: `apply_saved_request` then `update_request_from_state` round-trip the script.
  - `script_survives_sync_pack_roundtrip` (`sync_http_requests`): the file has no test module yet; add one. Pack with `SymKey::generate()` (`sync/vault_crypto.rs:50`), build a `RemoteHttpRequest` (`sync/api_client.rs:1148`) from the three blobs, and unpack with `unpack_remote_request` → equal script.
  - `unpack_remote_request_with` builds `SavedRequest` as an exhaustive literal (:469-494). Add `script: Default::default()` there, then fill it from `body_data`.
- [ ] **Step 2:** `cargo test --lib -- http_script http_collection sync_http_requests` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): request script model (before, extract, checks)`.

### Task 3: Script runner (headless)

**Files:**
- Modify: `src/http_script.rs`
- Test: `src/http_script.rs`, `src/http_tests.rs`

**Interfaces:**
- Consumes: `http_tests::{substitute, read_target, evaluate, Extract, Assertion, AssertResult}`.
- Produces:
  ```rust
  /// Nilai `before` yang aktif, dievaluasi berurutan (baris kedua boleh memakai baris pertama).
  pub fn run_before(script: &RequestScript, vars: &HashMap<String, String>) -> Vec<(String, String)>;
  #[derive(Clone, Debug, Default, PartialEq)]
  pub struct ScriptOutcome {
      pub set: Vec<(String, String)>,       // hasil extract yang ditemukan
      pub missing: Vec<String>,             // nama variabel yang tidak ditemukan
      pub assertions: Vec<crate::http_tests::AssertResult>,
  }
  impl ScriptOutcome { pub fn failed(&self) -> usize; }   // assertion gagal + extract hilang
  pub fn run_after(script: &RequestScript, resp: &HttpClientResponse, vars: &HashMap<String, String>) -> ScriptOutcome;
  ```
- `run_after` rules:
  - It does nothing when `resp.error.is_some()`, and returns an empty outcome.
  - Extracts are evaluated first. Assertions then see `vars` plus the extracted values.
  - Every missing extract adds a failed `AssertResult` with `AssertOp::Exists`, the same shape as `http_tests.rs:1739-1749`.
  - Rows with an empty `var` or `target` are skipped.

- [ ] **Step 1: Write failing tests**, with a hand-built `HttpClientResponse`:
  - `before_var_is_stable_within_request`: rows `id = {{$uuid}}` and `ref = order-{{id}}` → `ref` ends with the same UUID.
  - `disabled_before_rows_are_skipped`.
  - `extract_then_assert_uses_new_value`: body `{"token":"t1","n":2}`, extract `tok` from `json:$.token`, assertion `json:$.n equals 2` and `body contains {{tok}}` → both pass, and `set == [("tok","t1")]`.
  - `missing_extract_keeps_old_value_and_fails`: extract `tok` from `json:$.nope` → `set` empty, `missing == ["tok"]`, `failed() == 1`.
  - `error_response_runs_nothing`.
  - `suite_runner_ignores_request_script` (in `http_tests.rs`): `run_step` on a step whose `request.script.extract` would set `x`, using a fake `send` → `vars` has no `x`.
- [ ] **Step 2:** `cargo test --lib -- http_script http_tests::tests::suite_runner_ignores` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): run request scripts against responses`.

### Task 4: Session variables per collection and send wiring

**Files:**
- Modify:
  - `src/http_script.rs` (`RuntimeVars`);
  - `src/models/structs.rs`: `HttpClientState` transient fields `last_script: Option<ScriptOutcome>` and `pending_vars: Vec<(String, String)>`, both `#[serde(skip)]`;
  - `src/http_client.rs`: `execute_request` :3585 applies `run_before`; `apply_response` :3608 applies `run_after`;
  - `src/window_egui/mod.rs`: field next to `yaak_workspaces` :1176; `src/window_egui/init.rs` :878;
  - `src/window_egui/app_impl.rs`: `render_http_tab` :1585-1613 merges the variables; after render it drains `pending_vars`.
- Test: `src/http_script.rs`, `src/http_client.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Default, Debug, Clone)]
  pub struct RuntimeVars { by_scope: HashMap<String, HashMap<String, String>> }
  pub const LOOSE_SCOPE: &str = "loose";
  pub fn scope_key(workspace_id: Option<&str>) -> String;          // None/"" → LOOSE_SCOPE
  impl RuntimeVars {
      pub fn apply(&mut self, scope: &str, updates: &[(String, String)]);
      /// env project ditimpa nilai sesi (nilai terbaru menang).
      pub fn merged(&self, scope: &str, env: &HashMap<String, String>) -> HashMap<String, String>;
      pub fn vars(&self, scope: &str) -> Vec<(String, String)>;     // urut nama
      pub fn clear(&mut self, scope: &str);
  }
  // Tabular: pub http_runtime_vars: crate::http_script::RuntimeVars
  ```
- Order inside `execute_request`:
  1. `before = run_before(&state.script, &state.env_vars)`.
  2. `state.env_vars.extend(before.clone())` and `state.pending_vars.extend(before)`.
  3. Then build the spec as today.
- In `apply_response`, `run_after(&state.script, &resp, &state.env_vars)` runs before the body is beautified, so `read_target` sees the raw body. Then:
  - `outcome.set` is pushed to `pending_vars` and into `state.env_vars`;
  - `state.last_script = Some(outcome)`.
- Test-step tabs (`state.test_step.is_some()`) skip `run_before`/`run_after`. The step editor owns extract and assertions there.

- [ ] **Step 1: Write failing tests:**
  - `runtime_vars_scoped_by_collection`: `apply("A", tok=1)` → `merged("B", env)` has no `tok` and `merged("A", env)` has it.
  - `session_value_overrides_env`.
  - `clear_removes_only_scope`.
  - `apply_response_runs_script_and_queues_vars` (`http_client.rs` test module): a state with an extract `tok` from `json:$.t` and `apply_response` with body `{"t":"x"}` → `pending_vars == [("tok","x")]`, and `last_script` has 0 failures.
- [ ] **Step 2:** `cargo test --lib -- http_script http_client::tests::apply_response_runs` → FAIL.
- [ ] **Step 3:** Implement. Pass the merged variables from `render_http_tab` (`self.http_runtime_vars.merged(&scope_key(ws_id), &vars)`).
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): session variables per collection from request scripts`.

### Task 5: Scripts request tab and Checks response tab

**Files:**
- Create: `src/window_egui/http_rules_ui.rs`. It holds the shared row editors moved out of `integration_test_ui.rs`.
- Modify:
  - `src/window_egui/integration_test_ui.rs`: `extract_section` :3798 and `assertions_section` :3871 call the shared editors;
  - `src/models/structs.rs`: `HttpRequestTab::Scripts` :70-76, `HttpResponseTab::Checks` :79-86;
  - `src/http_client.rs`: `render_request_panel` :1937-2047, response tabs :3114-3230.
- Test: `src/window_egui/http_rules_ui.rs`

**Interfaces:**
- Produces:
  ```rust
  pub(crate) fn extract_rows(ui: &mut egui::Ui, id_salt: &str, rows: &mut Vec<Extract>) -> bool;
  pub(crate) fn assertion_rows(ui: &mut egui::Ui, id_salt: &str, rows: &mut Vec<Assertion>, results: Option<&[AssertResult]>) -> bool;
  pub(crate) fn set_var_rows(ui: &mut egui::Ui, id_salt: &str, rows: &mut Vec<SetVar>) -> bool;
  pub(crate) fn results_summary(outcome: &ScriptOutcome) -> (usize /*passed*/, usize /*failed*/);
  ```
- Request tab "Scripts":
  - The tab dot is set when the script is not empty.
  - Section "Before send" (`ICON_FUNCTIONS`): rows Variable / Value. The value hint is "{{$uuid}}, {{$timestamp}}, text with {{vars}}".
  - Section "Save from response" (`ICON_DATA_OBJECT`): rows Variable / From. The From hint is "json:$.token, header:Location, cookie:session, status".
  - Section "Checks" (`ICON_RULE`): rows target / operator / value, with the same operator combo as suites.
  - In a test-step tab, the tab shows the note "This request is a test step; edit its extract and checks in the suite." and no editors.
- Response tab "Checks":
  - The badge counts failures, and the dot shows when any check failed.
  - Each row has a `Tone::Success`/`Tone::Danger` icon (`ICON_CHECK_CIRCLE`/`ICON_ERROR`), the assertion text from `Assertion::describe`, and the actual value via `display_var_value`.
  - "Saved variables" lists `outcome.set` with masking.
  - The empty state reads "Add checks in the Scripts tab to verify each response."

- [ ] **Step 1: Write failing tests:** `results_summary_counts_missing_extracts_as_failed`. The suite editor moved to the shared rows; the existing integration-test tests still pass.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. UI gates are green. Manual check: a login request with "Save from response" `token` from `json:$.token`, then a second request in the same collection with `Bearer {{token}}`. The second request is sent with the token.
- [ ] **Step 5:** Commit `feat(http): Scripts tab and response checks in the REST client`.

### Task 6: Variables popover, commands, ADR and docs

**Files:**
- Modify: `src/http_client.rs` (`render_url_bar` :652 gets a Variables button next to the environment popover), `src/window_egui/app_menu.rs`, `docs/HTTP_API_REPOSITORY.md`, `docs/WHATS_NEW.md`, roadmap §3.2 items 4 and 8 (mark done, with item 8 "declarative")
- Create: `docs/adr/0016-declarative-request-scripts.md` (in Indonesian, like ADR 0011)
- Test: `src/window_egui/app_menu.rs`

**Interfaces:**
- Popover "Variables" (`ICON_DATA_OBJECT`) has three groups:
  - "Session (this collection)": `RuntimeVars::vars(scope)`, with a delete icon per row and "Clear Session Variables";
  - "Environment": project variables, read-only;
  - "Dynamic": `DYNAMIC_VARS` with descriptions.

  Clicking a name copies `{{name}}`. Values are masked through `display_var_value`.
- The popover writes through `state.pending_vars_clear: bool` (`#[serde(skip)]`), drained in `render_http_tab`, the same pattern as `pending_vars`.
- Menu: Tools →
  - "Show HTTP Variables" with key `"HTTP: Show Variables"`. It opens the popover on the focused HTTP tab, or shows the toast "Open an HTTP request tab first".
  - "Clear HTTP Session Variables" with key `"HTTP: Clear Session Variables"`. It clears the focused tab's scope.
- ADR 0016 covers:
  - the context (§3.2 item 8);
  - the decision (declarative lists, session-only values, the suite runner ignores request scripts);
  - the rejected option (`rquickjs`: C build on iOS/Windows, sandbox, `pm.*` compatibility);
  - when to revisit;
  - what a future JS engine must never get: the file system, network beyond the request, and secrets from the keychain.

- [ ] **Step 1: Write failing tests:** `show_variables_command_needs_http_tab` and `clear_session_variables_command_clears_scope`. Add both keys to `NEW_COMMANDS`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement and write the ADR and docs.
- [ ] **Step 4:** Full gates: both clippy runs, `cargo fmt --all --check`, `cargo test`.
- [ ] **Step 5:** Commit `feat(http): variables popover; ADR 0016 declarative request scripts`. Merge into local `main`.

## Out of scope (and why)

- **JavaScript pre/post-request scripts.** See the decision above and ADR 0016.
- **Persisting session variables across restarts.** They often hold tokens. Persisting them would need the secret store and an expiry policy. Users who need a fixed value put it in the project environment.
- **Applying request scripts inside suites.** Suites already have step-level extract and assertions. Running both would double-extract. Copying a request's script into a new step when it is added to a suite can come with Wave 6.
