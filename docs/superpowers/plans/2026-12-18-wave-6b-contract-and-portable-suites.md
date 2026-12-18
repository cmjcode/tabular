# Wave 6B: Contract Tests Against OpenAPI and Portable Suites for CI

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:**
- Check every HTTP response of a suite run against an OpenAPI 3 / Swagger 2 document: the operation exists, the status is documented, and the JSON body matches the documented schema. Report which documented operations the suite exercised.
- Run a suite in CI from a file, without Tabular's data directory: `tabular test run --file suite.json --env-file .env`, and produce that file with `tabular test export`.

**Architecture:** A minimal headless OpenAPI loader `src/openapi_spec.rs` (operations, responses, schemas, local `$ref`) and a checker `src/http_test_contract.rs` that reuses Wave 6A's `json_schema_check`. The runner gains an optional contract in `RunIo`; contract results live in their own `StepResult::contract` list so a non-enforced contract only warns. The portable mode is a flag on `RunScope` that stops `run_with_session_as` from touching the data directory (collections, saved connections) and a new code path in `http_test_cli.rs` that never loads projects, never saves runs and never reads history.

**Dependency on Wave 2 item 2 (OpenAPI import):** not started (no plan file, no OpenAPI code in `src/`). This wave therefore builds the loader itself and keeps it importer-agnostic: Wave 2's importer must build on `openapi_spec::parse` instead of writing a second parser. Add this note to roadmap §3.2 item 2 in Task 7.

**Tech Stack:** Rust 2024, `serde_json`, `dotenvy` 0.15.7, `url` 2.5 (all in `Cargo.toml`), in-house YAML parser `repo_setup::yaml`. No new crate.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.6 items 2 ("Contract test: response dicek terhadap skema OpenAPI (butuh Gelombang 2 butir 2)") and 4 ("Suite portabel: `tabular test run --file suite.json --env-file .env` tanpa data dir aplikasi"); gap table §2.5 rows "Contract test" and "Suite portabel".

**Depends on:** Wave 6A merged (`json_schema_check`, `RunScope::base_dir`, `DataSet`, `load_rows`).

## Findings this plan is based on (read 2026-12-18)

- No OpenAPI/Swagger code anywhere in `src/` (only a word in `src/ai_tool_calling.rs`).
- No YAML crate in `Cargo.toml`. `src/repo_setup/yaml.rs` (604 lines) is a dependency-free subset parser: block maps/lists, quoted/plain scalars, flow `[a, b]`/`{k: v}`, block scalars, anchors/aliases/merge keys, first document only, depth limit 64, alias budget 100,000. `Yaml` has only `Null | Str | List | Map`: **scalars are untyped strings and quoting is not recorded**.
- `tabular test run` (`src/http_test_cli.rs:211-349`): `find_suite` (`:171`) reads `<data dir>/http_tests/`; `project::environment` (`src/project.rs:647`) reads projects and the keychain; `save_run` (`:287`), `load_runs` (`:291`) and `db_check` (`:352`, opens `connections.db`) all use the data dir.
- `run_with_session_as` (`src/http_tests.rs:2562`) calls `http_collection::load_workspaces()` when any step uses `InheritParent` (`:2572-2577`) and `SessionDbExecutor::open` when DB steps run (`:2579-2601`); both read the data dir.
- The data dir comes from a saved location file first, then `TABULAR_DATA_DIR`, then `~/.tabular` (`src/config.rs:1680-1695`); end-to-end tests therefore set both `HOME` and `TABULAR_DATA_DIR`.
- `run_step` (`http_tests.rs:1686`) consumes the response internally and has three callers: `exec_step` (`:2136`) and two tests (`:4219`, `:4951`).
- CLI dispatch: `src/agent/cli.rs:63` → `http_test_cli::run`. The binary is `tabular` (`Cargo.toml:2`).
- A local HTTP server test fixture exists in `src/http_send.rs` tests (`:600-640`).

## Global Constraints

- Branch `roadmap/wave-6b-contract-portable` from `main` (after 6A is merged), worktree `.worktrees/wave-0`. Commit per task; merge to `main` at the end. Never `git stash`.
- Comments in Bahasa Indonesia; CLI output, UI strings and user docs in English. Icons `ICON_*`; tokens from `style::tokens`.
- Headless modules (`openapi_spec`, `http_test_contract`, the portable runner) never import `window_egui`.
- The OpenAPI document is read off the UI thread (inside the run thread or a `spawn_then` job).
- Contract messages never contain response values (schema errors come from `json_schema_check`, which is value-free).
- Portable mode never reads or writes the data directory unless the user passes `--with-saved-connections`; this is verified end to end.
- An exported suite file never contains a literal secret: auth fields that are not `{{variables}}` become variables, sensitive suite variables are emptied.
- Gates per task: `cargo clippy --all-targets -- -D warnings`, `rustfmt --edition 2024 <changed files>`, the task's tests. Full gates at the end of the wave (both clippy feature sets, `cargo fmt --all --check`, `cargo test`).

## Review Focus

1. **Path templates vs. base paths**: `servers: [{url: "https://api.x.io/v1"}]`, path `/users/{id}`, request `https://staging.x.io/v1/users/42/` matches `GET /users/{id}` (base path stripped, trailing slash ignored, host ignored). A literal segment beats a template (`/users/me` over `/users/{id}`). Test: `matches_paths_with_base_and_literals` (Task 1).
2. **YAML scalars lose their quotes**: `minimum: 1` must become the number 1 and `nullable: true` the boolean, while `pattern: "^[0-9]+$"` stays a string. Test: `yaml_specs_get_typed_keywords` (Task 1).
3. **Non-JSON or empty responses**: a `204` with no body and no documented content passes; an HTML error page on a JSON operation fails with "response is not JSON", not a parser panic. Test: `checks_status_and_body_kinds` (Task 2).
4. **A portable run on a fresh CI machine** creates no `~/.tabular` and no `TABULAR_DATA_DIR` folder. Test: `portable_run_leaves_no_data_dir` (Task 6).
5. **Exporting a suite with a literal bearer token** writes `{{auth_token}}` and prints that the variable must be set; the token text is absent from the file. Test: `export_replaces_literal_secrets` (Task 5).

---

### Task 1: Minimal OpenAPI loader

**Files:**
- Create: `src/openapi_spec.rs`
- Modify: `src/lib.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum SpecDialect { Swagger2, OpenApi30, OpenApi31 }
  #[derive(Debug, Clone, PartialEq)]
  pub struct ResponseDoc {
      /// "200", "2XX" atau "default".
      pub status: String,
      /// (media type, schema). Kosong = tanpa body terdokumentasi.
      pub schemas: Vec<(String, serde_json::Value)>,
  }
  #[derive(Debug, Clone, PartialEq)]
  pub struct Operation {
      pub method: String,          // huruf besar
      pub path: String,            // template, mis. "/users/{id}"
      pub operation_id: Option<String>,
      pub responses: Vec<ResponseDoc>,
  }
  #[derive(Debug, Clone, PartialEq)]
  pub struct OpenApiSpec {
      pub dialect: SpecDialect,
      /// Prefix path dari `servers[].url` (OAS3) atau `basePath` (Swagger 2), tanpa "/" akhir.
      pub base_paths: Vec<String>,
      pub operations: Vec<Operation>,
      /// Dokumen utuh untuk resolve `$ref`.
      pub root: serde_json::Value,
  }
  pub const MAX_SPEC_BYTES: u64 = 20 * 1024 * 1024;
  pub fn parse(text: &str) -> Result<OpenApiSpec, String>;        // JSON bila diawali `{`, selain itu YAML
  pub fn load(path: &std::path::Path) -> Result<OpenApiSpec, String>;
  impl OpenApiSpec {
      /// Operasi untuk method + path URL (host diabaikan, base path dilepas).
      pub fn find_operation(&self, method: &str, url_path: &str) -> Option<&Operation>;
      pub fn dialect_for_schemas(&self) -> crate::json_schema_check::Dialect; // OpenApi30 untuk Swagger2/OAS 3.0, Draft2020 untuk 3.1
  }
  pub fn response_for(op: &Operation, status: u16) -> Option<&ResponseDoc>; // pasti > "4XX" > "default"
  ```
- Version detection: `swagger: "2.0"` → Swagger2; `openapi: 3.0.x` → OpenApi30; `3.1.x` → OpenApi31; otherwise `Err("not an OpenAPI 3 or Swagger 2 document")`.
- Responses: OAS3 `paths.<p>.<method>.responses.<code>.content.<media>.schema` (a response `$ref` to `#/components/responses/X` is resolved); Swagger2 `responses.<code>.schema` with media types from the operation's `produces`, else the root `produces`, else `application/json`. Path-level `parameters` and other keys are ignored. Methods: get, put, post, delete, options, head, patch, trace.
- Matching: strip any `base_paths` prefix (also try without stripping); compare segment by segment, `{x}` matches any non-empty segment, trailing slash ignored, query ignored; among matches prefer the most literal segments, then the declaration order.
- YAML → JSON conversion (`fn yaml_to_json(y: &Yaml, key: Option<&str>) -> Value`): values of numeric keywords (`minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `minLength`, `maxLength`, `minItems`, `maxItems`, `minProperties`, `maxProperties`, `multipleOf`) become numbers when they parse; values of boolean keywords (`nullable`, `uniqueItems`, `readOnly`, `writeOnly`, `deprecated`, `additionalProperties` when `true`/`false`, `exclusiveMinimum`/`exclusiveMaximum` when `true`/`false`) become booleans; items of `enum` and values of `const`/`default` become number/bool/null when the plain text is a JSON literal; every other scalar stays a string. Map keys that look like status codes stay strings. This is documented as a limitation: an `enum` of numeric-looking strings in YAML compares as numbers.

- [ ] **Step 1: Write failing tests** in the new file:
  - `parses_openapi3_json_operations_and_refs`: a small OAS 3.0 JSON with `servers`, `/users/{id}` GET (200 `application/json` schema `$ref: '#/components/schemas/User'`, `404` no content, `default`) and `/users` POST (`201`) → 2 operations; `response_for(get, 200)` has one schema; `response_for(get, 500)` is the `default` doc.
  - `parses_swagger2_with_base_path_and_produces`.
  - `matches_paths_with_base_and_literals`: as Review Focus 1; plus `GET /v2/users/42` (wrong base) matches only when the spec has no base path.
  - `yaml_specs_get_typed_keywords`: as Review Focus 2.
  - `rejects_other_documents`: `{"foo":1}` and a 21 MiB file → `Err`.
- [ ] **Step 2:** `cargo test --lib openapi_spec` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(api): minimal OpenAPI 3 / Swagger 2 loader with path matching`.

### Task 2: Contract checker

**Files:**
- Create: `src/http_test_contract.rs`
- Modify: `src/lib.rs`

**Interfaces:**
- Consumes: `openapi_spec::{OpenApiSpec, response_for}` (Task 1), `json_schema_check::{validate, summarize}` (Wave 6A).
- Produces:
  ```rust
  /// Kontrak suite: file OpenAPI (absolut, atau relatif terhadap file suite portabel).
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
  pub struct ContractRef {
      pub spec_path: String,
      /// `true` = pelanggaran membuat langkah gagal; `false` = hanya peringatan.
      #[serde(default = "yes")]
      pub enforce: bool,
  }
  /// Hasil per respons: target `contract:operation`, `contract:status`, `contract:body`.
  pub fn check_response(spec: &OpenApiSpec, method: &str, url: &str, resp: &HttpClientResponse) -> Vec<AssertResult>;
  #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub struct ContractCoverage {
      pub documented: usize,
      /// "GET /users/{id}" yang dipanggil minimal sekali.
      pub exercised: Vec<String>,
      /// Operasi terdokumentasi yang tidak pernah dipanggil.
      pub missing: Vec<String>,
      /// "POST /internal/reset" dipanggil tetapi tidak ada di spec.
      pub undocumented: Vec<String>,
  }
  pub fn coverage(spec: &OpenApiSpec, results: &[StepResult]) -> ContractCoverage;
  ```
- `check_response` rules, in order: transport error → no contract results; operation not found → one failed `contract:operation` (value `"METHOD /path"`, actual `"not in the contract"`), stop; status has no `ResponseDoc` → failed `contract:status` (actual `"HTTP 418 is not documented"`); doc without schemas → passed `contract:status` only; response content type (from headers, lowercase, parameters stripped) matched against the doc's media types (`application/json` also matches `*/*` and `application/*+json`); JSON media type → parse body; empty body → failed `contract:body` "empty body"; not JSON → failed "response is not JSON"; else `validate(schema, &body, &spec.root, spec.dialect_for_schemas())` → passed or failed with `summarize`. Non-JSON documented media types → status check only.
- `coverage` uses each result's method and its URL path (the redacted URL keeps the path).

- [ ] **Step 1: Write failing tests**:
  - `checks_status_and_body_kinds`: per Review Focus 3, plus a 200 whose body `{"id":"x"}` violates `id: integer` → failed `contract:body` whose actual contains `$.id` and not `"x"`.
  - `undocumented_operation_and_status`.
  - `coverage_lists_exercised_missing_undocumented`.
- [ ] **Step 2:** `cargo test --lib http_test_contract` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(tests): contract checks of responses against OpenAPI`.

### Task 3: Contract in the runner and reports

**Files:**
- Modify: `src/http_tests.rs` (`HttpTestSuite` new field `contract`; `StepResult` new fields; `StepResult::outcome` `:1515`; `RunIo` `:2102`; `run_step` `:1686`; `exec_step` `:2123`; `run_with_session_as` `:2562`; `suite_fingerprint` `:2882`)
- Modify: `src/http_test_report.rs` (`to_markdown`, `to_html`, `to_json`, `step_details_text` `:925`)

**Interfaces:**
- `HttpTestSuite::contract: Option<http_test_contract::ContractRef>` (`skip_serializing_if = "Option::is_none"`); `suite_fingerprint` adds `&suite.contract` to the hashed tuple only when it is `Some` (same pattern as 6A's `data`).
- `StepResult::contract: Vec<AssertResult>` (`skip_serializing_if = "Vec::is_empty"`) and `StepResult::contract_enforced: bool` (`#[serde(default)]`). `outcome()`: after assertions, `Failed` also when `contract_enforced && contract.iter().any(|a| !a.passed)`.
- `RunIo` gains `pub contract: Option<&'a OpenApiSpec>` and `pub contract_enforce: bool`; `RunIo::http` sets `None`/`false`.
- Refactor: `pub fn run_step_with(index, step, vars, send, on_response: &mut dyn FnMut(&HttpClientResponse, &mut StepResult)) -> StepResult`; `run_step` keeps its signature and passes a no-op. `exec_step` passes a closure that, when `io.contract` is `Some`, sets `result.contract = check_response(...)` (with the unredacted URL path) and `result.contract_enforced = io.contract_enforce`. Concurrent and load steps are not contract-checked (documented).
- `run_with_session_as`: when `suite.contract` is `Some`, resolve `spec_path` against `scope.base_dir` (absolute required when `None`), `openapi_spec::load`; failure → `preflight_failed(suite, scope, format!("Cannot read the OpenAPI contract {path}: {e}"))`.
- Reports: a "Contract" section (Markdown/HTML/JSON) with documented / exercised / missing / undocumented counts and lists (capped at 50 entries each), computed from a `ContractCoverage` that the caller passes in `ReportInput` as `contract: Option<&ContractCoverage>` (new field; `None` = no section). `step_details_text` lists failed contract results like assertions, prefixed `contract:`.

- [ ] **Step 1: Write failing tests** in `http_tests::tests`:
  - `enforced_contract_fails_the_step_warning_does_not`: fake send returns `{"id":"x"}`; with `contract_enforce = true` the step is Failed; with `false` it is Passed and `contract` holds one failed result.
  - `unreadable_contract_is_a_preflight_error`: `run_with_session_as` with `spec_path` pointing nowhere → `preflight_error` contains `"Cannot read the OpenAPI contract"`, nothing sent (use an unreachable URL so no network is needed).
  - In `http_test_report` tests: `markdown_has_contract_section_when_given`.
- [ ] **Step 2:** `cargo test --lib http_tests::tests::enforced_contract http_test_report` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib http_tests http_test_report http_test_cli` → PASS.
- [ ] **Step 5:** Commit `feat(tests): run suites against an OpenAPI contract and report coverage`.

### Task 4: Contract in the Integration Tests tab

**Files:**
- Modify: `src/window_egui/integration_test_extras.rs` (from 6A)
- Modify: `src/window_egui/integration_test_ui.rs` (`more_menu` `:1802`: "OpenAPI contract…"; Results view: contract coverage card next to the existing report summary `report_summary` `:4383`)
- Modify: `src/window_egui/integration_test_jobs.rs` (compute `ContractCoverage` in the run thread after `Finished`, store it on the job result)
- Modify: `src/window_egui/app_menu.rs` (palette command `"Tests: Set OpenAPI Contract"` with description "Check the responses of the active test suite against an OpenAPI document"; it opens the active suite's contract window)

**Interfaces:**
- `pub(crate) fn contract_window(ctx: &egui::Context, st: &mut IntegrationTestTabState) -> Option<ContractAction>` with `ContractAction::{PickFile, Remove, Validate}`. "Validate" loads the spec in a `spawn_then` job and shows "N operations (OpenAPI 3.0)" or the error.
- The coverage card shows the four counts and an expandable "Not exercised" list; undocumented calls are listed with `Tone::Warning`.
- Icon: `ICON_POLICY`.

- [ ] **Step 1:** Record `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui` baseline.
- [ ] **Step 2:** Implement the window, the card and the palette command.
- [ ] **Step 3:** UI tests → PASS.
- [ ] **Step 4:** Visual check (scratch `HOME`/`TABULAR_DATA_DIR`, temporary example, screenshot): contract window with a loaded spec; Results with coverage. Delete the example.
- [ ] **Step 5:** Commit `feat(tests): pick an OpenAPI contract for a suite and see its coverage`.

### Task 5: Portable suite file and `tabular test export`

**Files:**
- Create: `src/http_test_portable.rs`
- Modify: `src/http_test_cli.rs` (`USAGE` `:11`, `run` `:39`: `export` subcommand)
- Modify: `src/lib.rs`

**Interfaces:**
- Produces:
  ```rust
  pub const PORTABLE_FORMAT: &str = "tabular-suite/1";
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct ExportReport {
      /// Variabel yang harus diisi di `.env` CI, mis. "auth_token (step 'List orders')".
      pub required_vars: Vec<String>,
      pub copied_files: Vec<std::path::PathBuf>,
  }
  /// Salinan suite yang bisa dibawa ke CI.
  pub fn portable_copy(suite: &HttpTestSuite, workspaces: &[HttpWorkspace], data_rows: Option<Vec<BTreeMap<String, String>>>) -> (HttpTestSuite, Vec<String>);
  pub fn write_portable(suite: &HttpTestSuite, out: &std::path::Path) -> Result<(), String>; // JSON pretty + `"format": PORTABLE_FORMAT`
  pub fn load_suite_file(path: &std::path::Path) -> Result<HttpTestSuite, String>;            // terima file ekspor maupun file suite tersimpan
  ```
- `portable_copy`: applies `with_collection_auth` (so no `InheritParent` remains); clears `project_id`, `quick`, `validation`; inline data rows replace `data.file` (`load_rows` done by the caller); every auth field that holds text which is not exactly `{{name}}` (`SavedRequest::bearer_token`, `basic_pass`, `api_key_value`, and every secret field of `SavedRequest::auth: http_auth::HttpAuthExtra` such as Digest/OAuth/AWS secrets) becomes a variable: `auth_token`, `basic_password`, `api_key`, … (suffixed `_2`, `_3` when two steps differ); suite variables whose names `is_sensitive_var` flags get empty values. Upload paths (`body_file`, `form_files`) are kept as they are and listed as "file <path> (step '<name>')" so CI knows to provide them. Returns the list of variables and files to set up.
- `tabular test export <suite id|name> --out <file>`: loads the suite (data dir, like `run`), loads workspaces, loads data rows, writes the file; when `contract` is set it copies the spec next to the output and rewrites `spec_path` to the bare file name; prints the required variables. Reads the data dir; writes only `--out` and the copied spec.

- [ ] **Step 1: Write failing tests** in `http_test_portable.rs`:
  - `export_replaces_literal_secrets`: a step with `BearerToken` `"eyJ.literal"` and a suite variable `api_secret=xyz` → output JSON lacks both strings, contains `{{auth_token}}`, required vars list names `auth_token`.
  - `export_resolves_inherited_auth`: with `inherit_ws()` (fixture at `http_tests.rs:4083`) the exported step has `BearerToken` and `{{auth_token}}`.
  - `load_accepts_exported_and_stored_files`: roundtrip through `write_portable` / `load_suite_file`; a file with `"format": "tabular-suite/9"` → `Err` naming the version.
- [ ] **Step 2:** `cargo test --lib http_test_portable` → FAIL.
- [ ] **Step 3:** Implement module and subcommand.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): tabular test export writes a portable suite file without secrets`.

### Task 6: `tabular test run --file … --env-file …` without the data directory

**Files:**
- Modify: `src/http_tests.rs` (`RunScope`: `portable: bool`, `saved_connections: bool`; `run_with_session_as` `:2571-2601`)
- Modify: `src/http_test_cli.rs` (`RunOptions` `:130`, `parse_run` `:140`, new `run_portable`, `USAGE`)
- Create: `tests/portable_suite_cli.rs`

**Interfaces:**
- `RunScope::portable`: in `run_with_session_as`, a remaining `InheritParent` step → `preflight_failed` "Step '<name>' inherits auth from a collection; export the suite with `tabular test export` first"; DB steps without `saved_connections` → `preflight_failed` "Database steps need Tabular's saved connections; pass --with-saved-connections or remove them". No `load_workspaces` call in portable mode.
- New CLI options for `run`: `--file <path>` (instead of a suite id/name; mutually exclusive), `--env-file <path>` (repeatable, later wins; parsed with `dotenvy::from_path_iter`), `--var NAME=VALUE` (repeatable, wins over env files), `--with-saved-connections`. `--env`, `--allow-production`, `--no-db-check` are rejected with `--file` ("…has no project; …").
- `run_portable(opts)`: `load_suite_file` → `fill_test_credentials` → vars = env files + `--var` → `initial_vars_with` → scope `{portable: true, base_dir: Some(file's folder), ..}` → `preflight` → `run_with_session` → `TestRun::from_summary` (no `save_run`, history = empty slice) → reports (`--report`, `--junit`) → same summary/exit code as `run_suite` (factor the shared printing/exit part out of `run_suite` into `fn finish_run(suite, run, opts) -> Result<(), String>`).
- Values from `.env` are never printed (the run header prints only variable names count).

- [ ] **Step 1: Write failing tests**:
  - In `http_test_cli::tests`: `parses_portable_options` (`--file s.json --env-file a.env --env-file b.env --var x=1`) and `rejects_project_options_with_file`.
  - In `tests/portable_suite_cli.rs` → `portable_run_leaves_no_data_dir`: start a one-shot HTTP server on `127.0.0.1:0` answering `200 {"ok":true}` (copy the accept/respond loop from `src/http_send.rs:600-640`), write a suite file with one `GET {{base}}/up` step asserting `status equals 200` and a `.env` with `base=http://127.0.0.1:<port>` into a temp dir, then run `std::process::Command::new(env!("CARGO_BIN_EXE_tabular"))` with args `test run --file <suite> --env-file <env> --junit <tmp>/out.xml`, env `HOME=<tmp>/home` (created, empty) and `TABULAR_DATA_DIR=<tmp>/data` (not created). Assert exit status success, `out.xml` exists, `<tmp>/data` does not exist and `<tmp>/home` contains no `.tabular`.
- [ ] **Step 2:** `cargo test --lib http_test_cli` and `cargo test --test portable_suite_cli` → FAIL.
- [ ] **Step 3:** Implement. If the end-to-end test shows that process start-up itself creates the data dir (logging, config), make the `test` subcommand path skip that initialisation and note where in the commit message.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): run a suite file in CI with an env file and no Tabular data directory`.

### Task 7: Documentation

**Files:**
- Modify: `docs/HTTP_API_REPOSITORY.md` ("Command line and CI" `:587`: portable runs, export, GitHub Actions example; new "Contract tests" section), `docs/WHATS_NEW.md`, `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` (§3.6 items 2 and 4 marked done; §3.2 item 2 note: "importer builds on `src/openapi_spec.rs` (Wave 6B)")

- [ ] **Step 1:** Write the sections: contract fields and rules, YAML limitation, coverage; `tabular test export` and `run --file` options, a CI snippet:
  ```yaml
  - name: API tests
    run: tabular test run --file tests/api/orders.suite.json --env-file .env.ci --junit junit.xml
  ```
- [ ] **Step 2:** `cargo test --lib in_app_docs` (bundled guides still build) → PASS.
- [ ] **Step 3:** Run the full gates; merge the branch to `main`.
- [ ] **Step 4:** Commit `docs(tests): contract tests and portable suites`.

## Left for later

- Request validation (request bodies and parameters against the contract) and contract checks on concurrent/load steps.
- A real YAML parser (typed scalars): open decision, see the report.
- Production guard for portable runs: a portable file has no environment kind; the docs tell users to point it at non-Production servers.
