# Wave 6A: Suite Engine (Data Iteration, skip_if, Configurable Retry, Full JSONPath, JSON Schema Assertions)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make an integration test suite expressive enough for CI without scripting:
- run the whole suite once per row of a CSV/JSON data set;
- skip a step when a condition holds (`skip_if`);
- retry a step with a configurable count, delay, backoff and trigger;
- query JSON with full JSONPath (wildcards, recursive descent, slices, unions, filters);
- assert a value against a JSON Schema.

**Architecture:** New behaviour lives in new headless modules next to `src/http_tests.rs` (5,434 lines, do not grow it beyond wiring): `src/http_test_jsonpath.rs`, `src/json_schema_check.rs` (shared with Wave 6B contract tests), `src/http_test_control.rs` (skip and retry), `src/http_test_data.rs` (data sets and the iteration runner). `http_tests.rs` only gains serde fields and calls into them. Every new suite and step field is `#[serde(default, skip_serializing_if = …)]`, so old suite files load unchanged and `suite_fingerprint` stays identical for suites that do not use the new fields. The UI goes into a new `src/window_egui/integration_test_extras.rs` (ADR 0012: new UI code goes in separate modules, `integration_test_ui.rs` is already 5,823 lines).

**Tech Stack:** Rust 2024, `serde_json`, `regex` 1.13, `csv` 1.4 (already in `Cargo.toml`), eframe/egui 0.36. No new crate.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.6 item 1 ("Suite: iterasi data CSV/JSON, `skip_if`, retry terkonfigurasi, JSONPath penuh, assertion JSON Schema"), gap table §2.5 rows 1-4.

## Findings this plan is based on (read on `roadmap/wave-1-split-view`, 2026-12-18)

- `AssertOp` has 10 operators (`src/http_tests.rs:27-91`); `AssertOp::ALL` is iterated by the operator combo in `integration_test_ui.rs:3949` and `op_text` (`:3401`).
- `json_lookup` (`http_tests.rs:751`) understands only `$.a.b[0].c`, `a.b.0.c` and `a[0]`: no `*`, `..`, slices, unions or filters. `read_target` (`:784`) routes `json:`, `body.` and `$…` targets to it; `extract` uses the same `read_target` (`run_step`, `:1720`; concurrent extract `:2072`).
- Retry exists only for cleanup: one retry after 300 ms on a transport error, hard-coded inside `run_suite_with` (`:2452-2460`). `StepResult::retries: u8` is documented "hanya cleanup" (`:1460`).
- No skip condition: only `HttpTestStep::enabled` (`:194`). Steps whose variables are missing become Blocked (`missing_vars`, `:2168`; used at `:2334` and `:2425`).
- No data iteration: `run_suite_with` (`:2290`) runs once; `initial_vars_with` (`:2141`) seeds `run_id`. All real runs (GUI, CLI, validation, MCP) go through `run_with_session_as` (`:2562`).
- No JSON Schema or JSONPath crate in `Cargo.toml`; `schemars = "1"` only generates schemas. `csv = "1.4"` is present.
- `suite_fingerprint` (`:2882`) hashes `(&suite.steps, &suite.variables)`.
- AI hygiene points: `suite_outline` (`:3417`) and `parse_step` (`:3548`) feed and parse the AI.
- Report: `http_test_report::to_junit` (`src/http_test_report.rs:1124`), `to_markdown` (`:503`), `compute` (`:223`).

## Global Constraints

- Branch `roadmap/wave-6a-suite-engine` from `main`, worktree `.worktrees/wave-0`. Commit per task; at the end of the wave merge to `main` locally. Never `git stash` (other agents work in parallel). Keep edits to `http_tests.rs` and `integration_test_ui.rs` local to the named lines; never reformat whole files.
- Comments and doc comments in Bahasa Indonesia; UI strings and user docs in English (`tests/ui_english_strings.rs`).
- Icons from `egui_icons::icons::ICON_*` (check the constant exists: `grep -n "pub const ICON_X:" ~/.cargo/registry/src/*/egui_icons-0.0.1/src/icons.rs`); spacing/text/radius from `style::tokens`, colours from `style::Tone` / `style::tone_color`.
- Headless modules never import `window_egui` and never take `&mut Tabular`.
- No disk or network access in a render path. Data-file previews load through a background job (`Tabular::spawn_then`, `src/window_egui/ui_tasks.rs`).
- Database steps keep binding values (`http_test_db::bind_vars`); nothing in this wave builds SQL text.
- Data-set values, variable values with sensitive names, and response bodies never reach an AI prompt. Prompts list data-set column names only.
- Old suite files load unchanged; a suite that uses none of the new fields has the same `suite_fingerprint` as before.
- Gates per task: `cargo clippy --all-targets -- -D warnings` clean; `rustfmt --edition 2024 <changed files>` (never `cargo fmt -- file`); the task's tests. Full gates at the end of the wave: `cargo clippy --all-targets --features collab -- -D warnings`, `cargo fmt --all --check`, `cargo test`. `perf_big_document` is load-sensitive; rerun it alone before calling it a regression.
- Disk is nearly full: if `target/debug/incremental` is over ~10 GB and no cargo process runs, delete it before building.

## Review Focus

1. **A JSONPath target on a body that is not JSON, or a path that matches nothing** returns `None` (the assertion fails, the extract is reported missing), never panics. `$..*` on a large body stops at 10,000 matches and depth 128. Test: `jsonpath_non_json_and_limits` (Task 2).
2. **Retrying a write**: a POST with `on: [assertion_failed]` can create duplicates; lint warns, and `retries` is recorded on the result. Stop during a retry delay ends the wait within 100 ms. Tests: `lint_warns_on_retrying_writes` (Task 9), `retry_delay_respects_cancel` (Task 6).
3. **Malformed data files**: a UTF-8 BOM is stripped, quoted commas parse, a row with a different field count fails with its line number, a JSON file that is not an array of objects fails with a clear message. Test: `csv_and_json_edge_cases` (Task 7).
4. **Data values never leave the run**: a data column `password` with value `S3cret!` appears in no `StepResult`, `TestRun` JSON, report or AI prompt. Tests: `run_file_never_contains_data_values` (Task 8), `outline_lists_columns_not_values` (Task 9).
5. **Abort in iteration k**: iterations before k cleaned up fully; only k reports residue; later iterations do not start. Test: `abort_in_second_iteration_stops_and_reports_its_residue` (Task 8).

---

### Task 1: JSONPath engine

**Files:**
- Create: `src/http_test_jsonpath.rs`
- Modify: `src/lib.rs` (`pub mod http_test_jsonpath;`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct JsonPathError(pub String); // pesan English, menyebut posisi karakter
  pub const MAX_MATCHES: usize = 10_000;
  pub const MAX_DEPTH: usize = 128;
  /// Evaluasi path RFC 9535 (subset). `$` opsional di depan.
  pub fn query<'a>(root: &'a serde_json::Value, path: &str) -> Result<Vec<&'a serde_json::Value>, JsonPathError>;
  /// Path tunggal: tanpa `*`, `..`, slice, union, atau filter.
  pub fn is_singular(path: &str) -> bool;
  ```
- Grammar (RFC 9535 subset, no functions): root `$`; child `.name`, `['name']`, `["name"]`; index `[n]` incl. negative; wildcard `.*` / `[*]`; descendant `..name`, `..*`, `..[n]`; slice `[start:end:step]` (Python semantics, step ≠ 0); union `[0,2]`, `['a','b']`; filter `[?expr]` and `[?(expr)]` where `expr` is `@.path`/`$.path` operands, literals (number, single/double-quoted string, `true`, `false`, `null`), comparison `== != < <= > >=`, `&&`, `||`, `!`, parentheses, and existence test `@.x`. Comparisons follow RFC 9535: numbers numerically, strings by code point, mismatched types are false except `!=`.
- Descendant traversal stops at `MAX_DEPTH`; collection stops at `MAX_MATCHES` (no error, truncated).

- [ ] **Step 1: Write failing tests** in a `#[cfg(test)] mod tests` of the new file, on this fixture:
  ```json
  {"store":{"book":[{"t":"A","p":8.95,"isbn":"1"},{"t":"B","p":12.99},{"t":"C","p":8.99,"isbn":"3"},{"t":"D","p":22.99}],"bike":{"p":19.95}}}
  ```
  - `wildcard_and_descendant`: `$.store.book[*].t` → `["A","B","C","D"]`; `$..p` has 5 matches; `$.store.*` has 2.
  - `slices_unions_negative`: `$.store.book[-1].t` → `"D"`; `$.store.book[0:2].t` → A,B; `$.store.book[::2].t` → A,C; `$.store.book[0,3].t` → A,D; `$['store']['bike']['p']` → 19.95.
  - `filters`: `$.store.book[?(@.p < 10)].t` → A,C; `$.store.book[?@.isbn].t` → A,C; `$.store.book[?@.p > 10 && @.t != 'D'].t` → B; `$.store.book[?!(@.p < 10)].t` → B,D.
  - `errors_name_the_position`: `$.store.book[?(@.p <)]` → `Err` whose message contains `"position"`; `$.a[1:2:0]` → `Err` (step 0).
  - `singular_detection`: `is_singular("$.a.b[0]")` and `is_singular("a.b.0")` are true; `$.a[*]`, `$..a`, `$.a[0:1]`, `$.a[0,1]`, `$.a[?@.x]` are false.
- [ ] **Step 2:** `cargo test --lib http_test_jsonpath` → FAIL (module missing).
- [ ] **Step 3:** Implement a tokenizer + recursive-descent parser into a `Vec<Segment>` and an evaluator over `&Value`. Keep it in this one file.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(tests): JSONPath engine with wildcards, slices, unions and filters`.

### Task 2: Use JSONPath for assertion targets and extracts

**Files:**
- Modify: `src/http_tests.rs` (`read_target`, `:784-819`; doc of `Assertion`, `:93-97`)

**Interfaces:**
- Consumes: `http_test_jsonpath::{query, is_singular}` (Task 1).
- Behaviour of `read_target` for `json:` / `body.` / `$…` targets:
  - singular path → unchanged: `json_lookup` (keeps `a.b.0.c` and `items[0]` working);
  - non-singular path → `query`; zero matches or a query error → `None`; otherwise `Some(serde_json::to_string(&Value::Array(matches.cloned())))` (compact JSON array).
- `Exists`/`NotExists` therefore mean "at least one / no match"; `Contains` works on the array text. Extracting a non-singular path stores the JSON array text.

- [ ] **Step 1: Write failing tests** in `http_tests::tests`:
  - `json_targets_accept_full_jsonpath`: with `resp(200, r#"{"items":[{"id":1,"ok":true},{"id":2,"ok":false}]}"#)`: `read_target(&r, "json:$.items[*].id") == Some("[1,2]")`; `read_target(&r, "json:$.items[?@.ok == false].id") == Some("[2]")`; `read_target(&r, "json:$.items[?@.id > 5]") == None`.
  - `jsonpath_non_json_and_limits`: `read_target(&resp(200, "<html>"), "json:$..a") == None`; a body of 20,000 numbers queried with `$..*` returns an array of exactly 10,000 elements (parse the `Some` text).
  - The existing `looks_up_json_paths` and `run_step_extracts_and_substitutes` stay green unchanged.
- [ ] **Step 2:** `cargo test --lib http_tests::tests::json_targets` → FAIL.
- [ ] **Step 3:** Implement the branch in `read_target`; update the `Assertion` doc comment to mention wildcards and filters.
- [ ] **Step 4:** `cargo test --lib http_tests` → PASS.
- [ ] **Step 5:** Commit `feat(tests): assertion targets and extracts accept full JSONPath`.

### Task 3: JSON Schema validator (shared with contract tests)

**Files:**
- Create: `src/json_schema_check.rs`
- Modify: `src/lib.rs`

**Interfaces:**
- Produces (Wave 6B consumes the same API):
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
  pub enum Dialect { #[default] Draft2020, OpenApi30 }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct SchemaError {
      /// Lokasi di instance, gaya JSONPath: `$.items[0].price`.
      pub path: String,
      /// Pesan English tanpa nilai instance, mis. "expected integer, got string".
      pub message: String,
  }
  pub const MAX_ERRORS: usize = 20;
  /// `root` = dokumen tempat `$ref` lokal (`#/...`) di-resolve.
  pub fn validate(schema: &Value, instance: &Value, root: &Value, dialect: Dialect) -> Vec<SchemaError>;
  /// Ringkasan satu baris untuk `AssertResult::actual`.
  pub fn summarize(errors: &[SchemaError]) -> String; // "2 schema errors: $.id: expected integer, got string; $: missing required property \"name\""
  ```
- Keywords: `type` (string or array; `integer` accepts whole floats), `enum`, `const`, `properties`, `required`, `additionalProperties` (bool or schema), `patternProperties`, `items` (schema; and `prefixItems` for Draft2020), `minItems`, `maxItems`, `uniqueItems`, `minLength`, `maxLength` (chars), `pattern` (`regex`, unanchored as the spec says), `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`, `minProperties`, `maxProperties`, `allOf`, `anyOf`, `oneOf`, `not`, `$ref` (local JSON pointer only, `~0`/`~1` unescaped), and `format` asserted only for `date-time` (RFC 3339 via `chrono`), `date`, `email` (contains one `@` with text both sides), `uuid`. Unknown keywords are ignored.
- `OpenApi30`: `nullable: true` allows `null`; boolean `exclusiveMinimum`/`exclusiveMaximum` modify `minimum`/`maximum`.
- Limits: recursion depth 64 (deeper → one error "schema nesting too deep"); a remote `$ref` (not starting with `#`) → one error "remote $ref is not supported"; a `$ref` cycle is cut by the depth limit. Error messages never contain instance values (enum mismatch says "value is not one of the 3 allowed values").

- [ ] **Step 1: Write failing tests** in the new file:
  - `types_required_and_additional`: schema `{"type":"object","required":["id","name"],"properties":{"id":{"type":"integer"},"name":{"type":"string","minLength":1}},"additionalProperties":false}`; `{"id":1,"name":"a"}` → no errors; `{"id":"1","extra":true}` → 3 errors at `$.id`, `$` (missing `name`), `$.extra`.
  - `refs_and_combinators`: root `{"components":{"schemas":{"Id":{"type":"integer","minimum":1}}}}`, schema `{"oneOf":[{"$ref":"#/components/schemas/Id"},{"type":"string","format":"uuid"}]}`: `5` ok, `"0b8a…"` valid uuid ok, `0` → error at `$`.
  - `openapi30_nullable`: `{"type":"string","nullable":true}` accepts `null` with `Dialect::OpenApi30`, rejects with `Draft2020`.
  - `messages_never_contain_values`: instance `{"secret":"hunter2-value"}` against `{"properties":{"secret":{"enum":["a","b"]}}}` → the joined messages do not contain `hunter2-value`.
  - `limits`: remote `$ref` → exactly one error mentioning "remote"; a self-referencing `$ref` schema does not overflow the stack; 100 failing array items yield `MAX_ERRORS` errors.
- [ ] **Step 2:** `cargo test --lib json_schema_check` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(tests): headless JSON Schema validator (Draft 2020-12 subset and OpenAPI 3.0 schemas)`.

### Task 4: `matches schema` assertion operator

**Files:**
- Modify: `src/http_tests.rs` (`AssertOp`, `ALL`, `label`, `parse`, `evaluate_actual` `:899-936`)
- Modify: `src/window_egui/integration_test_ui.rs` (`op_text` `:3401`; value editor in `assertions_section` `:3863`)

**Interfaces:**
- Consumes: `json_schema_check::{validate, summarize, Dialect::Draft2020}` (Task 3).
- `AssertOp::MatchesSchema`, label `"matches schema"`, parsed from `"schema"`, `"matches_schema"`, `"json_schema"`. `ALL` becomes `[AssertOp; 11]`.
- Evaluation: the assertion value is the schema JSON text, **not** variable-substituted (a schema is a literal). `actual` (from `read_target`) is parsed with `serde_json::from_str`; on failure it is treated as `Value::String(actual)`. Passed = no errors. `AssertResult::actual` = `Some(summarize(&errors))` on failure, `Some("valid")` on success. An unparsable schema → failed with `actual = Some("invalid schema: <serde error>")`. `None` actual → failed.
- `Assertion::describe` for this op prints `"<target> matches schema"` (the schema text would flood reports).
- UI: when the op is `MatchesSchema`, the value field becomes a monospace multi-line `TextEdit` (6 rows, max 64 KiB); below it, a small `Tone::Danger` label with the serde error when the text is not JSON (parsing a ≤ 64 KiB string per frame is CPU-only and allowed).

- [ ] **Step 1: Write failing tests** in `http_tests::tests`:
  - `schema_assertion_passes_and_fails_without_values`: body `{"id":"7"}`, assertion `json:$` matches `{"properties":{"id":{"type":"integer"}}}` → failed, `actual` contains `"$.id"` and `"expected integer"` and not `"7"`; with `{"type":"object"}` → passed.
  - `schema_assertion_rejects_bad_schema`: value `{not json` → failed, actual starts with `"invalid schema"`.
  - `assert_op_parse_roundtrip`: every op in `AssertOp::ALL` parses back from its serde name.
- [ ] **Step 2:** `cargo test --lib http_tests::tests::schema_assertion` → FAIL.
- [ ] **Step 3:** Implement model and UI.
- [ ] **Step 4:** → PASS; `cargo test --test ui_english_strings --test ui_glyph_coverage` → PASS.
- [ ] **Step 5:** Commit `feat(tests): assert a response value against a JSON Schema`.

### Task 5: `skip_if` conditions

**Files:**
- Create: `src/http_test_control.rs`
- Modify: `src/http_tests.rs` (`HttpTestStep` `:160-198`: new field; `run_suite_with` main loop `:2327-2353` and cleanup loop `:2399-2424`)
- Modify: `src/lib.rs`

**Interfaces:**
- New field on `HttpTestStep`:
  ```rust
  /// Lewati langkah bila kondisi ini lulus. Target: `var:<nama>`,
  /// `step:<id>.outcome` (passed|failed|error|blocked|skipped), `step:<id>.status`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub skip_if: Option<Assertion>,
  ```
- In `http_test_control.rs`:
  ```rust
  /// Nilai target kondisi; `None` = variabel belum ada / langkah belum dijalankan.
  pub fn condition_value(target: &str, vars: &HashMap<String, String>, suite: &HttpTestSuite, results: &[Option<StepResult>]) -> Option<String>;
  /// `Some(alasan)` bila langkah harus dilewati.
  pub fn skip_reason(step: &HttpTestStep, vars: &HashMap<String, String>, suite: &HttpTestSuite, results: &[Option<StepResult>]) -> Option<String>; // "Skipped: var:env equals staging"
  ```
  The condition is evaluated with `http_tests::evaluate_actual`. Outcome values are lowercase `StepOutcome::label()`.
- Runner order per step: `enabled` → cancelled → halt → **skip_if** → missing variables → execute. A skipped step yields `StepResult::not_run(i, step, false, reason)` (outcome Skipped), so it never halts the run, and dependents of its extracted variables become Blocked as today. In the cleanup loop, `skip_if` is checked after `needed`; a skipped cleanup whose target created data adds a `Residue` with reason `"Cleanup '<name>' skipped by its condition"`.
- `StepResult::not_run` is private (`:1552`); make it `pub(crate)`.

- [ ] **Step 1: Write failing tests** in `http_test_control.rs` (use a two-step suite and a fake `send` like `http_tests::tests::run_with`, `:4466`):
  - `skip_if_var_condition_skips_and_blocks_dependents`: step 1 `skip_if = var:mode equals offline`, extracts `id`; step 2 uses `{{id}}`. With `mode=offline`: step 1 Skipped (note starts with `"Skipped:"`), step 2 Blocked, nothing sent. With `mode=online`: both Passed.
  - `skip_if_step_outcome`: step 2 `skip_if = step:s1.outcome equals failed`; s1 answers 500 → s2 Skipped; s1 answers 200 → s2 runs.
  - `skipped_cleanup_reports_residue`: a creating step with a cleanup step whose `skip_if` holds → `summary.residue` has one entry naming the cleanup.
- [ ] **Step 2:** `cargo test --lib http_test_control` → FAIL.
- [ ] **Step 3:** Implement and wire into both loops of `run_suite_with`.
- [ ] **Step 4:** → PASS; `cargo test --lib http_tests` → PASS unchanged.
- [ ] **Step 5:** Commit `feat(tests): skip a step when a condition on variables or earlier outcomes holds`.

### Task 6: Configurable retry

**Files:**
- Modify: `src/http_test_control.rs`
- Modify: `src/http_tests.rs` (`HttpTestStep` new field; `exec_step` `:2123`; cleanup `run_once` `:2453-2462`; `StepResult::retries` doc `:1460`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(rename_all = "snake_case")]
  pub enum RetryOn { Error, Status5xx, Status429, AssertionFailed }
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
  pub const MAX_RETRY_DELAY_MS: u64 = 60_000;
  pub fn should_retry(policy: &RetryPolicy, result: &StepResult) -> bool;
  /// Jeda sebelum percobaan ke-`attempt` (1-based), dibatasi MAX_RETRY_DELAY_MS.
  pub fn retry_delay(policy: &RetryPolicy, attempt: u8) -> std::time::Duration;
  /// Tidur dalam potongan 50 ms; `false` bila `cancel` menyala.
  pub fn sleep_unless_cancelled(d: std::time::Duration, cancel: &AtomicBool) -> bool;
  ```
  `HttpTestStep::retry: Option<RetryPolicy>` (`skip_serializing_if = "Option::is_none"`).
- `exec_step`: for plain HTTP steps with a policy, repeat `run_step` while `should_retry` and attempts remain and the sleep was not cancelled; `result.retries` = retries used. Concurrent, load (Wave 6C) and DB steps ignore `retry` (DB steps have `wait_until_ms`).
- Cleanup keeps today's behaviour (one retry after 300 ms on `Error`) when `retry` is `None`; with a policy it uses the policy, still stopping on `abort`.
- `StepResult::retries` doc becomes "Jumlah percobaan ulang yang dipakai".

- [ ] **Step 1: Write failing tests** in `http_test_control.rs`:
  - `retries_until_success_and_counts`: fake send answers 503, 503, 200; policy `{attempts: 3, delay_ms: 0, on: [Status5xx]}` → Passed, `retries == 2`, 3 sends.
  - `default_policy_only_retries_transport_errors`: policy `{attempts: 2, on: default}`; a 500 answer is not retried (1 send); an `error: Some(..)` answer is retried.
  - `retry_delay_backoff_and_cap`: `{delay_ms: 1000, backoff: 2.0}` → attempt 1 = 1 s, attempt 3 = 4 s; `{delay_ms: 50_000, backoff: 4.0}` attempt 3 = 60 s.
  - `retry_delay_respects_cancel`: `sleep_unless_cancelled(10 s)` with `cancel` set from another thread after 20 ms returns `false` in under 120 ms.
  - Existing cleanup tests (`cancel_stops_tests_but_cleans_up_created_data`, `abort_skips_cleanup_and_reports_residue`) stay green.
- [ ] **Step 2:** `cargo test --lib http_test_control` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib http_tests` → PASS.
- [ ] **Step 5:** Commit `feat(tests): configurable retry per step (count, delay, backoff, trigger)`.

### Task 7: Data sets (CSV/JSON loader)

**Files:**
- Create: `src/http_test_data.rs`
- Modify: `src/http_tests.rs` (`HttpTestSuite` new field after `quick`, `:336`; `suite_fingerprint` `:2882`)
- Modify: `src/lib.rs`

**Interfaces:**
- Produces:
  ```rust
  /// Data uji untuk iterasi: satu run suite per baris.
  #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct DataSet {
      /// File `.csv` atau `.json`; absolut, atau relatif terhadap `base_dir` (file suite portabel).
      #[serde(default, skip_serializing_if = "String::is_empty")]
      pub file: String,
      /// Baris inline, dipakai bila `file` kosong.
      #[serde(default, skip_serializing_if = "Vec::is_empty")]
      pub rows: Vec<std::collections::BTreeMap<String, String>>,
      /// Hentikan iterasi berikutnya setelah satu iterasi gagal.
      #[serde(default)]
      pub stop_on_failure: bool,
  }
  pub const MAX_DATA_ROWS: usize = 1000;
  pub const MAX_DATA_BYTES: u64 = 10 * 1024 * 1024;
  pub const RESERVED_COLUMNS: [&str; 2] = ["run_id", "iteration"];
  pub fn load_rows(set: &DataSet, base_dir: Option<&std::path::Path>) -> Result<Vec<BTreeMap<String, String>>, String>;
  pub fn parse_csv(text: &str) -> Result<Vec<BTreeMap<String, String>>, String>;
  pub fn parse_json(text: &str) -> Result<Vec<BTreeMap<String, String>>, String>;
  pub fn columns(rows: &[BTreeMap<String, String>]) -> Vec<String>;
  ```
  `HttpTestSuite::data: Option<DataSet>` (`skip_serializing_if = "Option::is_none"`).
- CSV: header row required; BOM stripped; headers trimmed; empty or duplicate header → error naming it; a row with a different field count → error `"line N has M fields, the header has K"`. JSON: array of objects; string values as-is, numbers/bools as their JSON text, `null` → `""`, arrays/objects → compact JSON text; anything else → `"the data file must be a JSON array of objects"`. Column names must match `^[A-Za-z_][A-Za-z0-9_.-]*$`. Over `MAX_DATA_ROWS` rows or `MAX_DATA_BYTES` → error. Relative `file` with `base_dir = None` → error `"use an absolute path for the data file"`. Extension decides the parser (`.csv`, `.json`), otherwise error.
- `suite_fingerprint`: if `suite.data.is_none()` keep the current tuple; otherwise hash `(&suite.steps, &suite.variables, &suite.data)`. (Wave 6B adds `contract` the same way.)

- [ ] **Step 1: Write failing tests** in `http_test_data.rs`:
  - `csv_and_json_edge_cases`: `"\u{feff}email,name\na@x.io,\"Doe, J\"\n"` → one row, `name == "Doe, J"`; `"a,b\n1\n"` → Err containing `"line 2"`; `"[1,2]"` → Err containing `"array of objects"`; `[{"n":1,"o":{"k":true},"z":null}]` → `n="1"`, `o="{\"k\":true}"`, `z=""`.
  - `rejects_bad_columns_and_limits`: header `"bad col"` → Err naming it; 1,001 rows → Err containing `"1000"`.
  - `relative_path_needs_base_dir`: `DataSet{file:"rows.csv"}` with `None` → Err; with a temp dir holding `rows.csv` → Ok.
  - `fingerprint_unchanged_without_data`: a suite's fingerprint equals `hex(sha256(json((steps, variables))))` computed in the test; adding `data` changes it.
- [ ] **Step 2:** `cargo test --lib http_test_data` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(tests): CSV and JSON data sets for suites`.

### Task 8: Iteration runner, results and reports

**Files:**
- Modify: `src/http_test_data.rs` (runner)
- Modify: `src/http_tests.rs` (`StepResult` `:1430`, `Residue` `:1579`, `RunScope` `:2231`, `run_with_session_as` `:2602-2607`)
- Modify: `src/http_test_report.rs` (`to_junit` `:1124`, step tables in `to_markdown` `:503` and `to_html` `:962`)

**Interfaces:**
- Consumes: `load_rows` (Task 7).
- New fields: `StepResult::iteration: Option<u32>` and `Residue::iteration: Option<u32>` (`skip_serializing_if = "Option::is_none"`); `RunScope::base_dir: Option<std::path::PathBuf>` (folder of a portable suite file; Wave 6B sets it, the GUI leaves `None`).
- Produces:
  ```rust
  /// Satu run suite per baris: variabel baris menimpa variabel awal, ditambah
  /// `{{iteration}}` (1-based). `run_id` sama untuk semua iterasi.
  pub fn run_iterations(
      suite: &HttpTestSuite, scope: &RunScope, vars: HashMap<String, String>,
      rows: &[BTreeMap<String, String>], io: &RunIo, cancel: &AtomicBool, abort: &AtomicBool,
      emit: &mut dyn FnMut(TestEvent),
  ) -> RunSummary;
  ```
  Each iteration is a full `run_suite_with` (Setup → Test → Cleanup), so cleanup is guaranteed per iteration exactly as today. Results and residue get `iteration = Some(k)`; results are concatenated in iteration order. Cancel or abort ends the loop after the current iteration's cleanup (abort: no cleanup, as today). `stop_on_failure` stops after the first iteration with a non-passed Test step. Iterations not started add no results; `RunSummary::cancelled` is set when rows remained.
- `run_with_session_as`: when `suite.data` is `Some`, call `load_rows(data, scope.base_dir.as_deref())`; an error returns `preflight_failed(suite, scope, format!("Cannot read the data set: {e}"))`; otherwise `run_iterations`. No suite data → `run_suite_with` as today.
- Row values are never copied into `StepResult`, `Residue` or `TestRun`; extracted values already go through `display_var_value`.
- Reports: JUnit testcase `name` gets the suffix `" [#k]"` when `iteration` is `Some(k)`; Markdown and HTML step tables add an `Iteration` column only when any result has one. `report::compute` needs no change (each iteration's steps count as tests).

- [ ] **Step 1: Write failing tests** in `http_test_data.rs` (fake `send` recording URLs; suite: Setup login, Test `POST {{base}}/users?email={{email}}` extracting `id`, Cleanup `DELETE {{base}}/users/{{id}}`):
  - `runs_once_per_row_with_row_vars_and_iteration`: rows `[{email:a@x},{email:b@x}]` → sent URLs contain `email=a@x` then `email=b@x`; 6 results; iterations `1,1,1,2,2,2`; both deletes sent.
  - `stop_on_failure_stops_later_iterations`: row 1 makes the POST answer 500, `stop_on_failure` → only iteration 1 results, `cancelled == true`.
  - `abort_in_second_iteration_stops_and_reports_its_residue`: abort set when iteration 2's POST finishes → iteration 1 cleanup ran, residue has one entry with `iteration == Some(2)`, no iteration 3.
  - `run_file_never_contains_data_values`: column `password=S3cret!` used in the body; `serde_json::to_string(&TestRun::from_summary(..))` does not contain `S3cret!`.
  - In `http_test_report` tests: `junit_names_carry_iteration` → `to_junit` output contains `"[#2]"`.
- [ ] **Step 2:** `cargo test --lib http_test_data http_test_report` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib http_tests http_test_cli` → PASS.
- [ ] **Step 5:** Commit `feat(tests): run a suite once per data row with guaranteed cleanup per iteration`.

### Task 9: Lint rules and AI hygiene for the new fields

**Files:**
- Modify: `src/http_tests.rs` (`lint` `:1138`, `step_kind_issues` `:1316`, `suite_outline` `:3417`, `parse_step` `:3548`)

**Interfaces:**
- `lint` additions (`LintIssue` texts in English):
  - Error: `skip_if` target that is not `var:…` / `step:<id>.outcome|status`, or names an unknown step id, or a step that runs later in execution order.
  - Error: a data column named `run_id` or `iteration`. Warning: a data column that shadows a suite variable.
  - Error: `retry` on a concurrent step. Info: `retry` on a DB step ("database steps poll with wait_until_ms instead").
  - Warning: `retry` on a mutating step whose `on` contains `Status5xx`, `Status429` or `AssertionFailed`: "retrying a write can create duplicate data".
  - Error: `MatchesSchema` assertion whose value is not valid JSON.
- `suite_outline`: appends `Data: <n> rows, columns: a, b, c` (never values; inline rows count, file sets say `from file`), and per step `skip if …` (the `describe()` text) and `retry ×N`.
- `parse_step` reads optional `skip_if` (`{target, op, value}`) and `retry` (`{attempts, delay_ms, backoff, on}`) from AI JSON; out-of-range numbers are clamped (attempts 1..=10, delay 0..=60,000, backoff 1.0..=4.0).

- [ ] **Step 1: Write failing tests** in `http_tests::tests`:
  - `lint_reports_bad_skip_if_and_reserved_columns`.
  - `lint_warns_on_retrying_writes`: POST with `on: [assertion_failed]` → one Warning containing `"duplicate"`; GET with the same policy → none.
  - `outline_lists_columns_not_values`: data rows `{password: "S3cret!", email: "a@x"}` → outline contains `"columns: email, password"` and not `"S3cret!"`.
  - `parses_skip_if_and_retry_from_ai`: `{"retry":{"attempts":50,"delay_ms":-5}}` → attempts 10, delay 0.
- [ ] **Step 2:** `cargo test --lib http_tests::tests::lint_ http_tests::tests::outline http_tests::tests::parses_skip` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(tests): lint and AI prompts understand data sets, skip_if and retry`.

### Task 10: UI and documentation

**Files:**
- Create: `src/window_egui/integration_test_extras.rs` (`mod` line in `src/window_egui/mod.rs`)
- Modify: `src/window_egui/integration_test_ui.rs` (right panel: call the new sections after `concurrency_section`, `:3554`; suite area: a "Data" entry in `more_menu` `:1802` opening the data window; step table: an `Iteration` column in `report_steps` `:4884` when present)
- Modify: `docs/HTTP_API_REPOSITORY.md` (new sections after "Concurrent steps", `:634`: "Data-driven runs", "Skipping a step", "Retrying a step", "JSONPath", "Schema assertions"), `docs/WHATS_NEW.md` (next version section), `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` (§3.6 item 1: `*Selesai (Wave 6A): …*`)

**Interfaces:**
- Produces:
  ```rust
  pub(crate) fn skip_retry_section(ui: &mut egui::Ui, suite_step_ids: &[String], step: &mut HttpTestStep) -> bool; // true = berubah
  pub(crate) fn data_set_window(ctx: &egui::Context, st: &mut IntegrationTestTabState) -> Option<DataAction>;
  pub(crate) enum DataAction { PickFile, ClearData, Preview }
  ```
- `skip_retry_section`: a collapsing header "Conditions and retry"; skip_if as target combo (`var:` text field, or a step from `suite_step_ids` + outcome/status) + op + value; retry as attempts (DragValue 0..=10, 0 = off), delay ms, backoff, and four checkboxes for `RetryOn`.
- `data_set_window`: shows file path or "N inline rows", columns and row count from the last preview; "Choose file…" (`rfd`, `#[cfg(not(target_os = "ios"))]`), "Remove data set", "Stop after a failed iteration" checkbox. The preview (`load_rows`) runs through `Tabular::spawn_then` and stores `(columns, rows)` counts in the tab state; it never shows values of columns that `http_tests::is_sensitive_var` flags (rendered as `«redacted»`), and shows at most the first 5 rows.
- No new menu entry: everything is inside the Integration Tests tab (Project > Integration Tests).
- Icons (all verified to exist in `egui_icons` 0.0.1): `ICON_TABLE_ROWS` for data, `ICON_REFRESH` for retry, `ICON_SKIP_NEXT` for skip.

- [ ] **Step 1:** Run `cargo test --test ui_english_strings --test ui_glyph_coverage --test ui_design_system --test no_block_on_in_ui` to record a baseline.
- [ ] **Step 2:** Implement the module and wire it in.
- [ ] **Step 3:** The four UI tests above → PASS (no new `block_on`, no emoji, English strings).
- [ ] **Step 4:** Visual check (temporary `examples/` binary + `ViewportCommand::Screenshot`, `HOME` and `TABULAR_DATA_DIR` pointing to a scratch dir): a step with skip/retry set, the data window with a CSV preview, a Results table with iterations. Delete the example.
- [ ] **Step 5:** Write the docs sections (field reference, target syntax, JSONPath grammar table, schema keywords list, limits), the What's New bullets and the roadmap note. Commit `feat(tests): UI and docs for data sets, conditions, retry, JSONPath and schema assertions`. Run the full gates and merge the branch to `main`.

## Left for later (not in this wave)

- JSONPath functions (`length()`, `match()`, `search()`): not needed for assertions today; add when asked.
- Parallel execution of several suites (gap table §2.5 last row): not in §3.6; a later CLI flag `--parallel N` on top of Wave 6B's portable runner.
- Swapping the in-house JSONPath and JSON Schema code for crates (`serde_json_path`, `jsonschema`) is an open decision; the APIs above are small enough to re-implement on a crate later.
