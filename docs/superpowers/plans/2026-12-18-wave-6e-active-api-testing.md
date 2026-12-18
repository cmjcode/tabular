# Wave 6E: Active API Testing (BOLA With Two Accounts, Mass Assignment, Rate Limit, Injection Probes), Opt-in per Environment, Never on Production

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a fourth Security Audit scope, **Active API**, that sends crafted requests to find what passive checks cannot: one user reading another user's objects (BOLA), privileged fields accepted on write (mass assignment), missing rate limits, and injection error signals. It only runs on an environment the user explicitly opted in, and it can never run on Production.

**Architecture:** First a new ADR (0016) records the change to ADR 0015's "always read-only" decision. Then a headless module `src/security_audit/active.rs` with a consent model stored in `AuditSettings`, one gate function (`active::allowed`) that every entry point calls, a request pacer and budget, and four probes. Mass assignment does not invent write requests: it reuses a user-chosen integration test step and runs it through `http_tests::run_suite_with`, so Setup/Cleanup and residue reporting are the ones the suite already guarantees. Logins reuse `http_test_quick::probe_login` / `find_token_target`. The scope joins `run_audit` as a stage after the passive API stage; the report and SARIF need no special casing beyond the new scope label and method text.

**Tech Stack:** Rust 2024, `serde_json`, `http_send::send_blocking`, the integration test runner, OS keychain via `secrets`. No new crate.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.6 item 6 ("Uji API aktif, **opt-in per environment dan tidak pernah di Production**: BOLA dengan dua akun, mass assignment, rate limit, probe injeksi. Ini mengubah sifat "read-only" audit (ADR 0015), jadi butuh ADR baru."); gap table §2.6 row 2; ADR 0015 "Konsekuensi" ("uji akses dua user, probe rate-limit dan injeksi").

**Depends on:** nothing in Wave 6 except that Wave 6D adds `Category::Dependencies`; if 6D is merged first, rebase and keep both enum additions.

## Findings this plan is based on (read 2026-12-18)

- ADR 0015 decision 1: "Selalu read-only … API hanya menerima request `GET`/`HEAD` tersimpan". Decision 5: Production probes need explicit consent. Decision 7: CLI and MCP run rules only.
- `Scope` is `Database | Api | Code` (`src/security_audit/model.rs:57-81`), parsed by `Scope::parse` (`:73`). **MCP calls `Scope::parse` on user-supplied scope strings** (`src/agent/test_tools.rs:738-745`): a new parse alias would let an agent request the new scope unless MCP refuses it explicitly.
- `AuditRun::rechecked` matches `Scope` exhaustively (`model.rs:257-286`); `report::SCOPES` (`report.rs:108`) and Appendix A (`:354-370`) enumerate scopes.
- `AuditSettings { project_id, accepted, use_ai, setup }` (`model.rs:399-408`), stored at `<data dir>/security_audit/<project id>.settings.json` (`store.rs:32`).
- The API probe stage (`run.rs:272-311`) and `api::collect` (`api.rs:356`) send only GET/HEAD; `strip_auth` (`api.rs:128`), `response_facts` (`:236`, keeps status, redacted headers, JSON key names, `error_signature`), `error_signature` (`:182`, "stack trace" / "sql error" / "debug page").
- Login helpers: `http_test_quick::LOGIN_USER_VAR = "login_user"`, `LOGIN_PASSWORD_VAR = "login_password"` (`src/http_test_quick.rs:33-34`), `login_step` (`:278`), `probe_login` (`:443`, never puts the password in its error), `find_token_target` (`:391`), `detect_login_requests` (`:194`).
- `project_ui::save_login_vars` (`src/window_egui/project_ui.rs:274`) writes `login_user`/`login_password` (secret → keychain) into the **active** environment only.
- Environment kinds: `connection_env::Environment::{Production, Staging, Development, Testing, Local}` (`src/connection_env.rs:18`); `ProjectEnv::environment()` returns `None` when the kind is unset and the name gives no hint (`src/project.rs:94`).
- Suite runner: `run_suite_with(suite, scope, vars, io, cancel, abort, emit)` (`src/http_tests.rs:2290`) with guaranteed cleanup and `Residue`; `select_for_groups` (`:1083`) selects a group plus its transitive prerequisites and their cleanup; `dependencies` (`:1010`), `cleanup_target` (`:1046`).
- `style::type_to_confirm(ui, id_salt, expected) -> bool` (`src/window_egui/style.rs:1435`) is the established "type the name to confirm" widget.
- Highest ADR today is 0015 (`docs/adr/`); other Wave plans may also add ADRs, so the number is taken at writing time.

## Global Constraints

- Branch `roadmap/wave-6e-active-api` from `main`, worktree `.worktrees/wave-0`. Commit per task; merge to `main` at the end. Never `git stash`.
- **Task 1 (the ADR) lands before any code task.** No code merges without it.
- **Never on Production, no override.** `active::allowed` refuses an environment whose kind is Production **or unknown** (`ProjectEnv::environment() == None`). `--allow-production`, the GUI Production dialog and MCP's `allow_production` do not apply to the Active scope.
- **Opt-in per environment.** Consent is stored per `(project id, environment name)` with operator and time, given only in the app by typing the environment name (`style::type_to_confirm`). It is void when the environment's kind changes, the environment is renamed/removed, or after 90 days. The CLI needs `--active` **and** a stored consent; MCP never runs the Active scope (refused with a message).
- **Budget and pace:** at most 300 active requests per run, at most 10 requests per second (the rate-limit probe's own burst of 30 requests is the only exception), stop the stage after 5 consecutive 5xx or transport errors ("the server looks unstable; active tests stopped").
- **No values leave the run:** evidence holds status codes, header names, JSON key names, counts and the payload labels Tabular itself sent. Response bodies and the other account's data are never stored, logged, sent to the AI or written to reports. Account B's password lives in the keychain (`login_password_b`), never in a file or prompt.
- **Writes only through suites:** the only write requests are mass-assignment runs of a user-chosen integration test step, inside `run_suite_with`, so the suite's cleanup always runs; residue becomes a "Not checked" entry and makes the run Incomplete.
- Comments in Bahasa Indonesia; UI strings, findings, CLI output and docs in English. Icons `ICON_*`. Background jobs only.
- Gates per task: `cargo clippy --all-targets -- -D warnings`, `rustfmt --edition 2024 <changed files>`, the task's tests. Full gates at the end.

## Review Focus

1. **Production in disguise**: an environment named "Prod EU" with kind unset, or a consent given while the kind was Staging and later switched to Production, must refuse. Test: `consent_void_when_kind_changes_or_unknown` (Task 2).
2. **MCP or CLI without consent** asking for the active scope: MCP refuses with a message pointing to the app; CLI `--active` without stored consent exits non-zero before sending anything. Tests: `mcp_refuses_active_scope` (Task 8), `cli_active_requires_consent` (Task 8).
3. **Account B cannot sign in** (wrong password, 2FA, rate-limited login): BOLA is Skipped with the reason; no finding is invented; the run continues with the other probes. Test: `bola_skipped_when_second_login_fails` (Task 4).
4. **Mass-assignment run whose cleanup fails**: residue is listed under "Not checked" with step and ids (redacted) and the run is Incomplete. Test: `mass_assignment_residue_makes_run_incomplete` (Task 7).
5. **Body leakage**: a BOLA response from account B containing account A's email never appears in the saved run, report, SARIF or AI prompt. Test: `active_evidence_never_contains_response_values` (Task 4).

---

### Task 1: ADR 0016 and the design section of the guide

**Files:**
- Create: `docs/adr/0016-active-api-testing.md` (use the next free number at writing time; 0016 expected)
- Modify: `docs/adr/0015-security-audit.md` (one line under "Status": "Keputusan 1 diperluas oleh ADR 0016 untuk scope Active API.")
- Modify: `docs/SECURITY_AUDIT.md` (new section "Active API tests" with the design, marked "planned" until Task 10)

**Interfaces:**
- ADR content (Bahasa Indonesia, format of ADR 0015: Konteks, Keputusan, Konsekuensi):
  - Konteks: ADR 0015 read-only; roadmap §3.6 item 6; pemeriksaan pasif tidak bisa membuktikan BOLA, mass assignment, rate limit, injeksi.
  - Keputusan: (1) scope keempat "Active API", terpisah dari "REST API", tidak pernah aktif bawaan; (2) opt-in per environment, disimpan dengan operator dan waktu, gugur bila jenis environment berubah, environment dihapus/diganti nama, atau setelah 90 hari; (3) tidak pernah di Production maupun environment tanpa jenis, tanpa flag override; (4) hanya aplikasi dan CLI (`--active` + persetujuan tersimpan); MCP selalu menolak; (5) empat probe dan batasnya (BOLA hanya GET dengan dua akun; mass assignment hanya lewat langkah suite pilihan user sehingga cleanup suite berlaku; rate limit 30 request dalam ≤ 3 detik ke login dengan akun yang tidak ada dan ke satu endpoint GET; injeksi hanya payload deteksi pada parameter query request GET); (6) anggaran 300 request, 10 rps, berhenti setelah 5 error beruntun; (7) bukti tanpa nilai; (8) kredensial akun B di keychain; (9) verdict tetap dari aturan; laporan menandai run yang memakai scope Active.
  - Konsekuensi: audit tidak lagi selalu read-only; residu mungkin (dilaporkan); false negative BOLA bila id bukan milik akun A; payload injeksi bisa memicu alarm WAF/IDS tim (dokumentasikan); tidak ada fuzzing.
- `SECURITY_AUDIT.md` section: consent flow, what each probe sends, limits, what is stored, and the two-account setup.

- [ ] **Step 1:** Write the ADR and the guide section.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS (bundled guides).
- [ ] **Step 3:** Commit `docs(adr): 0016 active API testing, opt-in per environment and never on Production`.

### Task 2: Scope, consent model and the gate

**Files:**
- Create: `src/security_audit/active.rs`
- Modify: `src/security_audit/mod.rs`, `src/security_audit/model.rs` (`Scope::ActiveApi`; `AuditSettings::active`; `rechecked`), `src/security_audit/report.rs` (`SCOPES`, method text)

**Interfaces:**
- `Scope::ActiveApi` (serde `active_api`, label "Active API"). `Scope::parse` accepts `"active"` and `"active_api"`. `rechecked` arm: like `Api`, but also false when the run's Skipped contains `check == "active"` with target `"all"`.
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
  pub struct ActiveConsent {
      pub environment: String,
      /// Jenis environment saat persetujuan (`Environment::key()`).
      pub kind: String,
      pub operator: String,
      /// RFC 3339.
      pub at: String,
  }
  #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
  pub struct ActiveSetup {
      #[serde(default)]
      pub consents: Vec<ActiveConsent>,
      /// Request login (id di koleksi project) untuk kedua akun.
      #[serde(default)]
      pub login_request_id: Option<String>,
      /// Langkah suite untuk mass assignment: (suite id, step id).
      #[serde(default)]
      pub mass_assignment: Vec<(String, String)>,
      /// Request GET untuk uji rate limit (id); None = request GET pertama yang lolos dengan auth.
      #[serde(default)]
      pub rate_limit_request_id: Option<String>,
  }
  pub const CONSENT_DAYS: i64 = 90;
  pub const ACTIVE_BUDGET: usize = 300;
  pub const ACTIVE_RPS: u32 = 10;
  pub const USER_B_VAR: &str = "login_user_b";
  pub const PASSWORD_B_VAR: &str = "login_password_b";
  /// Satu-satunya gerbang. Err berisi alasan English.
  pub fn allowed(project: &Project, env_name: &str, settings: &AuditSettings, now: chrono::DateTime<chrono::Utc>) -> Result<(), String>;
  pub fn give_consent(settings: &mut AuditSettings, project: &Project, env_name: &str, operator: &str, now: DateTime<Utc>) -> Result<(), String>; // menolak Production/tanpa jenis
  pub fn revoke_consent(settings: &mut AuditSettings, env_name: &str);
  ```
  `AuditSettings::active: ActiveSetup` (`#[serde(default)]`).
- `allowed` errors, in order: environment not found → "environment '<name>' not found"; kind unknown → "set the kind of environment '<name>' (Development, Testing, Staging or Local) before running active tests"; Production → "active API tests never run on Production"; no consent → "active tests are not allowed on '<name>'; allow them in Project > Security Audit"; consent kind ≠ current kind → "the kind of '<name>' changed since active tests were allowed; allow them again"; older than 90 days → "the permission for '<name>' expired; allow it again".

- [ ] **Step 1: Write failing tests** in `active.rs`:
  - `gate_refuses_production_and_unknown_kinds`.
  - `consent_void_when_kind_changes_or_unknown`: consent on Staging, env kind switched to Production → Err; to Development → Err "changed"; 91 days later → Err "expired"; renamed env → Err "not found".
  - `give_consent_refuses_production`.
  - In `model.rs` tests: `scope_active_roundtrip_and_parse`.
- [ ] **Step 2:** `cargo test --lib security_audit::active security_audit::model` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): Active API scope with per-environment consent that never allows Production`.

### Task 3: Two signed-in sessions, pacing and budget

**Files:**
- Modify: `src/security_audit/active.rs`

**Interfaces:**
- Produces:
  ```rust
  /// Sesi satu akun: variabel tambahan (token) untuk request berikutnya. Tidak pernah diserialisasi.
  pub struct Session { pub label: &'static str /*"A"|"B"*/, pub vars: HashMap<String, String> }
  /// Login dengan `login_step` memakai kredensial akun (`login_user`/`login_password` untuk A,
  /// `login_user_b`/`login_password_b` untuk B, dipetakan ke variabel A sebelum dikirim).
  pub fn sign_in(login: &HttpTestStep, env_vars: &HashMap<String, String>, account_b: bool, send: &dyn Fn(RequestSpec) -> HttpClientResponse) -> Result<Session, String>;
  /// Pembatas: ≤ ACTIVE_RPS, ≤ ACTIVE_BUDGET, berhenti setelah 5 error/5xx beruntun.
  pub struct Pacer { … }
  impl Pacer {
      pub fn new(budget: usize, rps: u32) -> Self;
      /// Tunggu giliran; Err(alasan) bila anggaran habis, server tidak stabil, atau dibatalkan.
      pub fn acquire(&mut self, cancel: &AtomicBool) -> Result<(), String>;
      pub fn record(&mut self, resp: &HttpClientResponse);
      pub fn used(&self) -> usize;
  }
  ```
- `sign_in`: builds vars with the account's user/password under `LOGIN_USER_VAR`/`LOGIN_PASSWORD_VAR`, calls `probe_login`, sends the step again through `run_step` to extract the token via `find_token_target` into `TOKEN_VAR`, and returns the session; the cookie case (no token) keeps `Set-Cookie` session cookie names in a `Cookie` header var. Errors never contain the password (inherits `probe_login`'s redaction).

- [ ] **Step 1: Write failing tests**: `sign_in_uses_account_b_credentials` (fake send asserts body contains `"bob"` for B and `"alice"` for A, returns `{"token":"t-b"}` → `session.vars["token"] == "t-b"`); `sign_in_error_hides_password`; `pacer_budget_rate_and_instability` (budget 3 → 4th acquire Err; 5 recorded 503s → Err "unstable"; rps 10 → 11 acquires take ≥ 1 s).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): sign in two test accounts and pace active requests`.

### Task 4: BOLA probe (API-ACT-001)

**Files:**
- Modify: `src/security_audit/active.rs` (new registry `pub const ACTIVE_CHECKS: &[CheckInfo]`, the same `CheckInfo` type as `API_CHECKS`), `src/security_audit/report.rs` (Appendix A catalogue `:354-370` adds `(Scope::ActiveApi, ACTIVE_CHECKS)`; Wave 6D's SARIF rules list does the same if 6D is merged)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
  pub struct ActiveFacts {
      pub bola: Vec<BolaFact>,
      pub rate_limit: Vec<RateLimitFact>,
      pub injection: Vec<InjectionFact>,
      pub mass_assignment: Vec<MassAssignmentFact>,
      pub skipped: Vec<Skipped>,
      pub requests_sent: usize,
  }
  #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
  pub struct BolaFact { pub target: String /*"GET /orders/{id}"*/, pub status_a: u16, pub status_b: u16, /// jumlah nama key JSON yang sama
      pub shared_keys: usize, pub keys_a: usize }
  /// Request GET tersimpan dengan parameter path (`{{var}}` di path) yang dijawab 2xx untuk A,
  /// dikirim lagi dengan sesi B. Maks 50 request.
  pub fn probe_bola(requests: &[SavedRequest], env_vars: &HashMap<String,String>, a: &Session, b: &Session, send: &dyn Fn(RequestSpec) -> HttpClientResponse, pacer: &mut Pacer, cancel: &AtomicBool) -> (Vec<BolaFact>, Vec<Skipped>);
  ```
- Rule `API-ACT-001` "Another user can read this object" (High, `Category::Access`, reference "OWASP API1:2023 Broken Object Level Authorization; CWE-639", advice "Check in the handler that the object belongs to the signed-in user (or that the user may read it), and return 403 or 404 otherwise."): A 2xx, B 2xx, and `shared_keys * 10 >= keys_a * 8` (at least 80 % of A's JSON key names) → finding; B 401/403/404 → none.
- Only key **names** are compared (`api::response_facts`); bodies are dropped right after.

- [ ] **Step 1: Write failing tests**: `bola_flags_shared_object`, `bola_respects_denial`, `bola_skipped_when_second_login_fails` (session B missing → one Skipped "account B could not sign in: …"), `active_evidence_never_contains_response_values` (B's body contains `"alice@example.com"`; serialize facts, findings and `report::to_markdown(build(..))` → none contains it).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement the probe and the rule (`active::check_active(&ActiveFacts) -> (Vec<Finding>, Vec<Skipped>)`, `Scope::ActiveApi`).
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): BOLA probe with two accounts`.

### Task 5: Rate-limit probe (API-ACT-002, API-ACT-003)

**Files:**
- Modify: `src/security_audit/active.rs` (`ACTIVE_CHECKS`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
  pub struct RateLimitFact { pub target: String, pub kind: RateLimitKind, pub sent: usize, pub status_429: usize, pub limit_headers: bool, pub elapsed_ms: u64 }
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
  pub enum RateLimitKind { Login, Read }
  pub const RATE_BURST: usize = 30;
  pub fn probe_rate_limit(login: Option<&HttpTestStep>, read: Option<&SavedRequest>, a: Option<&Session>, env_vars: &HashMap<String,String>, send_parallel: &(dyn Fn(RequestSpec) -> HttpClientResponse + Sync), cancel: &AtomicBool, run_id: &str) -> (Vec<RateLimitFact>, Vec<Skipped>);
  ```
- Login burst: the login step with user `tabular-ratelimit-<run_id>@invalid.example` and a random password (never a real account, so nobody gets locked out), 30 requests over ≤ 3 s. Read burst: the chosen GET request with session A, 30 requests over ≤ 3 s. `limit_headers` = any response has `retry-after`, `ratelimit-*`, `x-ratelimit-*`.
- Rules: `API-ACT-002` "Login has no rate limit" (Medium, `Category::Authentication`, "OWASP API4:2023 Unrestricted Resource Consumption; OWASP ASVS V2.2.1"): Login kind, `status_429 == 0 && !limit_headers`. `API-ACT-003` "API has no rate limit" (Low, `Category::Configuration`, "OWASP API4:2023"): same for Read.
- The bursts are counted in the budget (60 requests).

- [ ] **Step 1: Write failing tests**: `no_429_and_no_headers_is_a_finding`, `retry_after_header_counts_as_limit`, `login_burst_never_uses_real_user` (fake send asserts the username ends with `@invalid.example`).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): rate-limit probes on login and one read endpoint`.

### Task 6: Injection probes (API-ACT-004)

**Files:**
- Modify: `src/security_audit/active.rs` (`ACTIVE_CHECKS`), `src/security_audit/api.rs` (`ResponseFacts::marker_reflected: bool`, `#[serde(default)]`)

**Interfaces:**
- Produces:
  ```rust
  /// Payload deteksi saja; tidak ada payload yang mengubah data.
  pub const INJECTION_PAYLOADS: [(&str, &str); 5] = [
      ("quote", "'"),
      ("double quote", "\""),
      ("quote pair", "'\""),
      ("template", "{{7*7}}${7*7}"),
      ("markup", "<tabular-probe-7x>"),
  ];
  #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
  pub struct InjectionFact { pub target: String, pub param: String, pub payload: String /*label*/, pub baseline_status: u16, pub status: u16, pub signal: String /*"server error"|"sql error"|"stack trace"|"debug page"|"reflected markup"|"evaluated template"*/ }
  pub fn probe_injection(requests: &[SavedRequest], env_vars: &HashMap<String,String>, a: Option<&Session>, send: &dyn Fn(RequestSpec) -> HttpClientResponse, pacer: &mut Pacer, cancel: &AtomicBool) -> (Vec<InjectionFact>, Vec<Skipped>);
  ```
- Only GET requests with query parameters; one parameter at a time; baseline sent first. Signals: status ≥ 500 where baseline < 500; an `error_signature` that the baseline did not have; for "markup", the literal `<tabular-probe-7x>` present unescaped in a `text/html` body (`marker_reflected`, computed inside `response_facts` from the body before it is dropped); for "template", a JSON value equal to `49` (number or string) at a key whose baseline value equalled the original parameter text (a plain "49 anywhere in the body" test is too noisy and is not used). The markup check runs inside `response_facts`; the template check compares the baseline and probe bodies in memory inside `probe_injection`; both bodies are dropped right after and never stored. Max 100 probe requests per run.
- Rule `API-ACT-004` "Input changes the server's behaviour (possible injection)" (High for sql error/stack trace/evaluated template, Medium for server error, Medium for reflected markup; `Category::Injection`; reference "OWASP API8:2023; OWASP A03:2021 Injection; CWE-89 / CWE-79 / CWE-1336"), evidence `"parameter q with payload 'quote': HTTP 500 (baseline 200), sql error"`.

- [ ] **Step 1: Write failing tests**: `quote_causing_sql_error_is_high`, `reflected_markup_only_in_html`, `no_signal_no_finding`, `only_get_requests_with_query_are_probed`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): detection-only injection probes on GET query parameters`.

### Task 7: Mass assignment through a suite step (API-ACT-005)

**Files:**
- Modify: `src/security_audit/active.rs`
- Modify: `src/http_tests.rs` (new `select_for_step`, next to `select_for_groups` `:1083`)

**Interfaces:**
- `http_tests`:
  ```rust
  /// Langkah `idx`, prasyaratnya secara transitif, Setup tanpa group, dan cleanup untuk semuanya.
  pub fn select_for_step(suite: &HttpTestSuite, idx: usize) -> Vec<bool>;
  ```
- `active.rs`:
  ```rust
  /// ("is_admin", true), ("isAdmin", true), ("role", "admin"), ("admin", true), ("verified", true)
  pub fn privileged_fields() -> Vec<(&'static str, serde_json::Value)>;
  #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
  pub struct MassAssignmentFact { pub target: String, pub step: String, pub accepted_fields: Vec<String>, pub status: u16 }
  /// Jalankan salinan suite (hanya `select_for_step`), dengan body JSON objek langkah target
  /// ditambah field istimewa yang belum ada. Cleanup suite berlaku; residu → Skipped + incomplete.
  pub fn probe_mass_assignment(suite: &HttpTestSuite, step_id: &str, env_vars: &HashMap<String,String>, io: &RunIo, cancel: &AtomicBool) -> (Option<MassAssignmentFact>, Vec<Skipped>);
  ```
- Only POST/PUT/PATCH steps whose body is a JSON object; otherwise Skipped "the chosen step has no JSON object body". The step's response (2xx) is checked for each injected key with the injected value (bool `true` or string `"admin"`) at the top level or one level down (`data.<key>`); accepted keys → finding `API-ACT-005` "Privileged fields accepted on write (mass assignment)" (High, `Category::Access`, "OWASP API3:2023 Broken Object Property Level Authorization; CWE-915", advice "Bind request bodies to an explicit input model that lists the fields a client may set; never bind directly to the stored entity."). Values compared are Tabular's own literals, so evidence may name the keys.
- `RunSummary::residue` non-empty → Skipped `{check: "active", target: "<suite> / <step>", reason: "test data may be left behind: <step name>"}`; `AuditRun::incomplete()` returns true for `check == "active"` with a reason starting `"test data may be left behind"`.

- [ ] **Step 1: Write failing tests**: `http_tests::tests::select_for_step_pulls_prerequisites_and_cleanup`; `mass_assignment_detects_echoed_role` (fake send echoes the request body); `mass_assignment_residue_makes_run_incomplete` (cleanup answers 500).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): mass-assignment probe through a suite step with guaranteed cleanup`.

### Task 8: Active stage in the runner, CLI and MCP refusal

**Files:**
- Modify: `src/security_audit/run.rs` (`AuditRequest`: `active: Option<ActivePlan>`; `AuditDeps::active`; new stage `Stage::ActiveApi` after stage 3 `:311`)
- Modify: `src/security_audit_cli.rs` (`--active`; `USAGE`; consent check before `run_and_save`)
- Modify: `src/agent/test_tools.rs` (`run_security_audit` `:738-748`: refuse `Scope::ActiveApi`), `src/agent/mcp.rs` (tool description `:2172`: "The Active API scope is never available here.")

**Interfaces:**
- ```rust
  /// Bahan stage Active yang sudah diperiksa gerbangnya (dibuat hanya oleh pemanggil yang lolos `allowed`).
  pub struct ActivePlan { pub login: HttpTestStep, pub mass_assignment: Vec<(HttpTestSuite, String)>, pub rate_limit_request: Option<SavedRequest> }
  pub type ActiveFn<'a> = &'a dyn Fn(&ActivePlan, &[SavedRequest], &HashMap<String, String>, &AtomicBool) -> ActiveFacts;
  ```
  `run_audit` runs the stage only when `req.scopes` contains `ActiveApi` **and** `req.active.is_some()`; otherwise Skipped `{check: "active", target: "all", reason: "active tests were not allowed for this environment"}`. It re-checks `req.production` and refuses (Skipped) even if a caller built a plan — defence in depth. `run.targets` gets `"active: <origin>"`. `run_and_save` wires the real `active::run_active` (sign in A and B, then BOLA, rate limit, injection, mass assignment, sharing one `Pacer`).
- CLI: `--active` adds the scope; before running, `active::allowed(&project, env, &settings, Utc::now())?` → error exits 1 with the gate message. `--allow-production` does not affect it. Account B credentials come from the environment's `login_user_b`/`login_password_b` (`project::environment` already resolves keychain secrets).
- MCP: `Scope::ActiveApi` in `wanted` → `AgentError::Refused("active API tests run only from Tabular or `tabular audit --active` after the user allows them for the environment")`.

- [ ] **Step 1: Write failing tests**:
  - `run.rs`: `active_stage_runs_only_with_plan_and_scope` (fake `ActiveFn` counts calls); `active_stage_refuses_production_even_with_plan`.
  - `security_audit_cli`: `cli_active_requires_consent` (factor `fn active_gate(project, env, settings, now) -> Result<(), String>` and test it with a settings fixture without consent).
  - `test_tools`: `mcp_refuses_active_scope` (call the scope-parsing helper extracted from `run_security_audit` with `["active"]`).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(audit): Active API stage in runs and the CLI; MCP refuses it`.

### Task 9: App UI: consent, second account, targets

**Files:**
- Create: `src/window_egui/security_audit_active_ui.rs` (`mod` line in `src/window_egui/mod.rs`)
- Modify: `src/window_egui/security_audit_ui.rs` (`setup_panel` `:794`: an "Active API tests" section; `plan_steps` `:205`; `start_run` `~:1663`: build `ActivePlan` in the background job after `active::allowed`)
- Modify: `src/window_egui/project_ui.rs` (`save_login_vars` `:274` → delegate to new `save_login_vars_in(t, project_id, env_name, user_key, user, pass_key, password)`)
- Modify: `src/window_egui/app_menu.rs` (menu Project > "Active API Tests…" → `"Project: Active API Tests"`, description "Allow and run active security tests (two accounts, rate limits, injection) on a non-Production environment"; opens the Security Audit tab with the section expanded)

**Interfaces:**
- `pub(crate) fn active_section(ui: &mut egui::Ui, st: &mut ActiveUiState, ctx: &ActiveContext) -> Vec<ActiveAction>` with `ActiveAction::{Allow, Revoke, SaveAccountB { user, password }, PickLogin(String), AddMassTarget(String, String), RemoveMassTarget(usize), PickRateLimit(Option<String>)}`.
- States: Production or unknown kind → the section shows the gate message with `Tone::Danger` and no controls. Not allowed → explanation (what is sent, the limits, "never on Production") and an "Allow active tests on <env>…" button that opens a modal with `style::type_to_confirm(ui, "active_consent", env_name)` and a primary "Allow" button enabled only when the name matches. Allowed → consent line ("Allowed by <operator> on <date>, expires <date>"), "Revoke", account B user/password fields (password masked, saved to the keychain through `save_login_vars_in`, never kept in UI state after saving), login request combo (from `http_test_quick::detect_login_requests` over the project's catalogs, loaded in the background), mass-assignment targets (suite + POST/PUT/PATCH step combos), rate-limit request combo.
- The "Active API" checkbox next to Databases/REST API/Source code is enabled only when allowed.
- Icons: `ICON_GAVEL` for the section, `ICON_WARNING` for the gate message.

- [ ] **Step 1:** UI baseline tests.
- [ ] **Step 2:** Implement.
- [ ] **Step 3:** UI tests → PASS (`ui_english_strings`, `ui_glyph_coverage`, `ui_design_system`, `no_block_on_in_ui`).
- [ ] **Step 4:** Visual check (scratch `HOME`/`TABULAR_DATA_DIR`): Production env (blocked), Staging not allowed, consent modal, allowed with account B saved.
- [ ] **Step 5:** Commit `feat(audit): allow active tests per environment and set up the second account`.

### Task 10: Documentation and roadmap

**Files:**
- Modify: `docs/SECURITY_AUDIT.md` (the "Active API tests" section becomes final: check table API-ACT-001..005, CLI `--active`, MCP refusal; "What is never done" rewritten to "Without the Active API scope …"; "Not yet covered" updated), `docs/adr/0016-active-api-testing.md` (Status: "Diterima, diterapkan <date>"), `docs/WHATS_NEW.md`, roadmap §3.6 item 6.

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS; full gates.
- [ ] **Step 3:** Commit `docs(audit): active API tests`; merge to `main`.

## Left for later

- Vertical privilege checks (regular user calling admin endpoints) need a role map per endpoint.
- Injection probes on JSON bodies of write requests (needs suite-driven cleanup per payload).
- AI review of active findings is allowed by the ADR (facts carry no values) but not wired in this wave.
