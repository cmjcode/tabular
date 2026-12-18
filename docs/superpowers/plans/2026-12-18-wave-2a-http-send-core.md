# Wave 2A: HTTP Send Core (Client Settings, Cookie Jar, Timing Breakdown)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every HTTP request Tabular sends goes through one configurable client. It has a timeout (default 30 s), a proxy, a redirect policy, per-host TLS verification and client certificates, and a cookie jar per collection with a Cookies tab. The response records its size cap and a timing breakdown (DNS, connect + TLS, waiting, download).

**Architecture:**
- A new headless module `src/http_client_config.rs` holds `ClientSettings`, stored in `<data dir>/http_client.json`. The proxy password goes to the secret store.
- A new headless module `src/http_cookies.rs` wraps `cookie_store::CookieStore` as a `reqwest::cookie::CookieStore`, with one jar per collection.
- A new headless module `src/http_timing.rs` measures DNS through a `reqwest::dns::Resolve` wrapper and connect + TLS through a `tower` connector layer.
- `http_send` gains `SendContext { settings, jar }` and `send_with`. `send_blocking` keeps its signature and builds the context from disk, so the suite runner and the other callers pick up the settings with no change.
- UI: a Preferences page "HTTP Client", a "Cookies" response tab and a "Manage Cookies" window.

**Tech Stack:** Rust 2024, `reqwest` 0.13.5 (feature `cookies` added), `cookie_store` 0.22, `tower-layer`/`tower-service` 0.3, `tokio` (`net`), eframe/egui 0.36, `egui_icons`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.2 item 1 ("Pengaturan klien: timeout (bawaan 30 dtk), proxy, redirect, verifikasi TLS per host, sertifikat klien; cookie jar per workspace dengan tab Cookies") and the "rincian waktu (DNS, connect, TLS, TTFB)" part of item 5. Gap rows in §2.2: "Klien tanpa timeout, proxy, kebijakan redirect, sertifikat klien, TLS-skip" (`src/http_send.rs:233`, now :372) and "Cookie jar" (`Cargo.toml:129`).

## Findings this plan is based on (verified 2026-12-18 on `wave-0` @ `7520c97`)

- `http_send::default_client()` (`src/http_send.rs:372-377`) builds a bare client: no timeout, no proxy setting, reqwest's default redirect policy (follow up to 10), and certificates always verified.
- The UI builds a new client for every send. `http_client::execute_request` (`src/http_client.rs:3585-3606`) spawns a thread that calls `send_blocking` (`http_send.rs:380`), and that calls `default_client()`. Other callers of `send_blocking`:
  - `http_tests.rs:2578` (suite runner);
  - `window_egui/integration_test_jobs.rs:720`;
  - `http_test_repo_plan.rs:827`;
  - the `http_auth` tests.

  `security_audit/api.rs:465` passes its own client to `http_send::send`. It keeps it: the audit has its own read-only rules.
- NTLM ignores any client: `http_auth/ntlm.rs:309-316` builds its own `reqwest::Client` (`http1_only`, `pool_max_idle_per_host(1)`).
- The reqwest features at `Cargo.toml:129-136` are `json, multipart, form, rustls, stream, blocking`, with `default-features = false`. So there is no `cookies`, `socks`, `system-proxy`, `gzip` or `http2`.
  - An explicit `reqwest::Proxy` works without `system-proxy`. SOCKS needs the `socks` feature (new crate `tokio-socks`) and is out of scope.
  - reqwest 0.13.5 `ClientBuilder` offers:
    - `timeout` (`async_impl/client.rs:1450`), `connect_timeout` (:1475), `redirect` (:1392), `proxy` (:1423);
    - `identity` (:1966): with rustls this takes PEM with an unencrypted key; there is no PKCS#12;
    - `tls_danger_accept_invalid_certs` (:2031);
    - `dns_resolver` (:2327), `connector_layer` (:2475, takes a `tower` `Layer`);
    - `cookie_provider` (:1219, needs `cookies`).
- `HttpClientResponse` (`src/models/structs.rs:131-140`) derives nothing. It is built as a struct literal in 20 places outside `http_send.rs`:
  - `http_test_quick.rs` 3, `http_test_repo_plan.rs` 2, `http_tests.rs` 3, `models/structs.rs` 1;
  - `security_audit/ai.rs` 1, `security_audit/api.rs` 5, `security_audit/report.rs` 1, `security_audit/run.rs` 4.

  A new field breaks every one of them unless the struct derives `Default`.
- The body is read with `response.text()` (`http_send.rs:356`). The read has no size limit, and non-UTF-8 bytes are replaced, so image bytes are lost.
- Cookies today: suites read a `cookie:<name>` target from `Set-Cookie` (`http_tests::cookie_value`, `http_tests.rs:822`). Nothing is stored between requests.
- The HTTP tab is rendered by `Tabular::render_http_tab(ui, idx)` (`src/window_egui/app_impl.rs:1562-1650`, extracted by the split-view work). It overwrites `state.env_vars` every frame (:1613) and calls `http_client::render_http_client` (`http_client.rs:111`).
- Preferences: `PrefTab` (`src/window_egui/mod.rs:1213`), tab list/labels/icons at `preferences.rs:24-75`, page dispatch at `preferences.rs:790`. The search index is `settings_index.rs`; its coverage test (~:800) `include_str!`s every page file.

## New dependencies

| Crate | Why | In `Cargo.lock` today |
|---|---|---|
| reqwest feature `cookies` | `ClientBuilder::cookie_provider` and the `reqwest::cookie::CookieStore` trait | no; pulls `cookie` 0.18, `cookie_store` 0.22, `publicsuffix` |
| `cookie_store = "0.22"` (direct, default features) | Typed jar with RFC 6265 matching, `iter_any`, `remove`, `clear`, JSON save/load. Same version reqwest 0.13.5 uses | via the feature above |
| `tower-layer = "0.3"`, `tower-service = "0.3"` | Implement the connector timing layer | yes (0.3.3, through reqwest) |
| `tokio` feature `net` | `tokio::net::lookup_host` in the timing resolver | already compiled through feature unification; declare it explicitly |

## Global Constraints

- Branch `roadmap/wave-2a-send-core` from `main` in worktree `.worktrees/wave-0`. Merge into local `main` when the plan is done. Never `git stash`; other sessions edit this worktree.
- Comments and doc comments are in Bahasa Indonesia. UI strings are in English (`tests/ui_english_strings.rs`).
- Icons come from `egui_icons::icons::ICON_*` (`.codepoint`), never emoji. Names used here exist in `egui_icons` 0.0.1: `ICON_COOKIE`, `ICON_TUNE`, `ICON_TIMER`, `ICON_DELETE_SWEEP`, `ICON_LOCK`, `ICON_WARNING`. Run `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system` after UI tasks.
- New UI code takes spacing, text size and radius from `style::tokens`, and status colours from `style::Tone` / `style::tone_color`. Confirmations go through `style::confirm_dialog_with` (`style.rs:1360`).
- Every new user-facing action gets a `MENUS` entry in `src/window_egui/app_menu.rs` and a `PALETTE_COMMANDS` description. The handler goes in `run_extra_command`, and the key goes in the `NEW_COMMANDS` test list (`app_menu.rs:936`). Tab-scoped commands target `split_view::focused_tab_index(t)`, not `active_tab_index`.
- Headless modules (`http_client_config`, `http_cookies`, `http_timing`, `http_send`) never import `window_egui` and never take `&mut Tabular`.
- No network call, keychain call or settings-file write on the UI thread. Sends already run on a background thread. Settings load/save and jar persistence go through `Tabular::spawn_then` (`window_egui/ui_tasks.rs:52`) or the send thread.
- Secrets never land in plaintext JSON. The proxy password and persisted cookie jars go through `crate::secrets` (`set_secret`/`get_secret`/`store_or_keep`). Cookie values are never logged and never sent to the AI.
- A save that failed is never reported as saved (toast `toasts.error`, or `persist_notice::report` from background code).
- Gates per task: `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features collab -- -D warnings`, `rustfmt --edition 2024 <changed files>` (never `cargo fmt -- <file>`), the task's `cargo test --lib <filter>`. Run the full `cargo test` at the end. `perf_big_document` is load-sensitive; rerun it alone before calling it a regression. `tests/no_block_on_in_ui.rs` must stay green.
- Disk is nearly full. If `target/debug/incremental` is over ~10 GB and no cargo process runs, delete it before building.

## Review Focus

1. **A server that never answers.** The request ends with "Request timed out after 30 s" (or the configured value), and the tab leaves the loading state. Test: `timeout_reports_after_configured_seconds` (Task 3).
2. **The TLS-skip host pattern `*.dev.local`** matches `api.dev.local`. It does not match `dev.local`, `evil-dev.local` or `dev.local.evil.com`. Matching ignores case and port. Test: `host_pattern_matches_only_subdomains` (Task 2).
3. **Cookies do not leak.** A cookie set by collection A or by host `a.test` is never sent for collection B or for host `b.test`. A `Secure` cookie is never sent over `http://`. Test: `jar_isolated_per_collection_and_host` (Task 4).
4. **A 200 MB response** is truncated at 50 MB. The response says so, and memory does not grow with the body. Test: `body_over_cap_is_truncated` (Task 1).
5. **A corrupt or unreadable `http_client.json`** falls back to defaults with a visible notice, never silently. A failed save shows an error and the page does not claim it saved. Tests: `corrupt_settings_fall_back_with_warning` (Task 2) and the save-failure check in Task 7.

---

### Task 1: Response carries a size cap, raw bytes and `Default`

**Files:**
- Modify: `src/models/structs.rs:131-140` (`HttpClientResponse`); `src/http_send.rs` (`failed` :248, `send` :341-369); the 20 literal sites listed in Findings (add `..Default::default()` only where the compiler asks); `src/http_client.rs` (`apply_response` :3608, response meta row in `render_response_panel` :3040-3112)
- Test: `src/http_send.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Default)]
  pub struct HttpClientResponse {
      /* field lama tetap */
      /// Byte mentah body bila bukan teks (gambar, PDF, octet-stream, UTF-8 rusak).
      pub body_bytes: Option<std::sync::Arc<[u8]>>,
      /// Body dipotong di `http_send::MAX_BODY_BYTES`.
      pub truncated: bool,
  }
  pub const MAX_BODY_BYTES: usize = 50 * 1024 * 1024;              // http_send.rs
  pub(crate) async fn read_body(resp: reqwest::Response, cap: usize) -> Result<(Vec<u8>, bool), String>;
  pub(crate) fn keep_raw_bytes(content_type: &str, bytes: &[u8]) -> bool;
  ```
  - `read_body` reads with `Response::chunk()` until `cap` and returns `truncated = true` when more data remains.
  - `keep_raw_bytes` returns true for `image/*`, `application/pdf`, `application/octet-stream`, or bytes that are not valid UTF-8.
  - `body` stays `String::from_utf8_lossy`, and `size_bytes` is the number of bytes read.
  - `HttpClientState` gets `#[serde(skip)] pub response_bytes: Option<Arc<[u8]>>` and `#[serde(skip)] pub response_truncated: bool`, both set in `apply_response`.

- [ ] **Step 1: Write failing tests** in `http_send.rs`, using a local server built like `capture_one` (:598):
  - `body_over_cap_is_truncated`: the server sends 100 bytes; `read_body(resp, 10)` returns 10 bytes and `true`.
  - `binary_body_keeps_raw_bytes`: the server sends PNG magic `89 50 4E 47 0D 0A 1A 0A` with `Content-Type: image/png`. `send_blocking` gives `body_bytes == Some(..)` of length 8 and `truncated == false`.
  - `text_body_has_no_raw_copy`: a JSON body gives `body_bytes == None`.
- [ ] **Step 2:** `cargo test --lib http_send` → FAIL (no `read_body`, no field).
- [ ] **Step 3: Implement.** Add the derive and the fields, fix the literal sites, then implement `read_body` and `keep_raw_bytes` and use them in `send`. In the response meta row, when `response_truncated` is set, show `style::pill` with `ICON_WARNING` and the text "Truncated at 50 MB", coloured `Tone::Warning`.
- [ ] **Step 4:** `cargo test --lib http_send` and `cargo test --lib http_tests` → PASS. Clippy is clean.
- [ ] **Step 5:** Commit `feat(http): cap response bodies and keep raw bytes for binary responses`.

### Task 2: Client settings model and store (headless)

**Files:**
- Create: `src/http_client_config.rs` (register in `src/lib.rs` next to `pub mod http_send;`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
  #[serde(default)]
  pub struct ClientSettings {
      pub timeout_secs: u32,          // 30; 0 = tanpa batas
      pub connect_timeout_secs: u32,  // 10
      pub follow_redirects: bool,     // true
      pub max_redirects: u8,          // 10
      pub proxy: ProxySettings,
      pub hosts: Vec<HostRule>,
      pub keep_cookies: bool,         // false: jar hanya selama sesi
  }
  #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
  #[serde(default)]
  pub struct ProxySettings { pub enabled: bool, pub url: String, pub username: String, pub password: String, pub no_proxy: String }
  #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
  #[serde(default)]
  pub struct HostRule { pub pattern: String, pub verify_tls: bool /* true */, pub client_cert: Option<PathBuf>, pub client_key: Option<PathBuf> }
  pub const PROXY_SECRET: &str = "http_client:proxy_password";
  pub fn settings_path() -> PathBuf;                       // <data dir>/http_client.json
  pub fn host_matches(pattern: &str, host: &str) -> bool;
  impl ClientSettings {
      pub fn rule_for(&self, host: &str) -> Option<&HostRule>;   // aturan pertama yang cocok
      /// (settings, peringatan) — file rusak → default + Some(pesan).
      pub fn load_from(path: &Path, resolve_secret: impl Fn(&str, &str) -> String) -> (Self, Option<String>);
      pub fn save_to(&self, path: &Path, store_secret: impl Fn(&str, &str) -> String) -> Result<(), String>;
      pub fn load() -> Self;                                   // load_from + secrets::resolve_readonly; peringatan → persist_notice::report
      pub fn save(&self) -> Result<(), String>;                // save_to + secrets::store_or_keep
  }
  ```
- Rules:
  - `host_matches`: comparison ignores case, and a port in `host` is ignored.
  - `*.x.y` matches any host that ends in `.x.y` and has at least one more label. It does not match `x.y` itself.
  - A pattern without `*` must match exactly.
  - An empty pattern never matches.
- The file is written with `directory::write_file_atomically`. The password in JSON is the sentinel returned by `store_secret`, the same pattern as `save_http_state` (`http_client.rs:16-35`).

- [ ] **Step 1: Write failing tests:**
  - `defaults_match_spec`: 30, 10, true, 10, `keep_cookies == false`, proxy disabled.
  - `host_pattern_matches_only_subdomains`:
    - `*.dev.local` matches `api.dev.local`, `API.Dev.Local:8443` and `a.b.dev.local`;
    - it does not match `dev.local`, `evil-dev.local`, `dev.local.evil.com` or `""`;
    - `localhost` matches `localhost:3000`.
  - `corrupt_settings_fall_back_with_warning`: the file contains `{not json` → defaults and `Some(msg)`, where `msg` names the path.
  - `password_never_written_in_plaintext`: `save_to` with a fake `store_secret` that returns `"@secret"`. The file text does not contain the password, and `load_from` with a fake resolver gives the password back.
  - `missing_file_is_defaults_without_warning`.
- [ ] **Step 2:** `cargo test --lib http_client_config` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): client settings model with per-host TLS rules`.

### Task 3: Build the reqwest client from settings

**Files:**
- Modify: `src/http_client_config.rs`, `src/http_auth/mod.rs` (`execute` :269 error mapping; pass the builder to NTLM), `src/http_auth/ntlm.rs:309-316`
- Test: `src/http_client_config.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq)]
  pub struct TlsChoice { pub verify: bool, pub identity: Option<(PathBuf, PathBuf)> }
  impl ClientSettings {
      pub fn tls_choice(&self, host: &str) -> TlsChoice;
      /// Builder dengan timeout, redirect, proxy, TLS per host untuk URL ini.
      pub fn builder_for(&self, url: &str) -> Result<reqwest::ClientBuilder, String>;
  }
  pub fn describe_send_error(e: &reqwest::Error, settings: &ClientSettings) -> String;
  ```
- `builder_for` sets:
  - `timeout` only when `timeout_secs > 0`, and `connect_timeout`;
  - `redirect(Policy::limited(max_redirects))` or `Policy::none()`;
  - `Proxy::all(url)` with `basic_auth` when a username is set, and `NoProxy::from_string(no_proxy)`;
  - `tls_danger_accept_invalid_certs(!verify)`;
  - `identity(Identity::from_pem(cert bytes + key bytes))`.

  A missing or unreadable cert or key file returns `Err("Cannot read client certificate <path>: <io error>")`. A proxy URL that does not parse returns `Err("Invalid proxy URL: …")`.
- `describe_send_error`:
  - `is_timeout()` → `"Request timed out after {timeout_secs} s (Preferences > HTTP Client)"`;
  - `is_redirect()` → `"Too many redirects (limit {max_redirects})"`;
  - anything else → `e.to_string()`.
- `ntlm::execute(spec)` becomes `ntlm::execute(builder: reqwest::ClientBuilder, spec)`. It adds `.http1_only().pool_max_idle_per_host(1)` to the given builder.

- [ ] **Step 1: Write failing tests**, with local `std::net::TcpListener` servers as in `http_send.rs:598`. The tests call `crate::runtime::block_on`.
  - `timeout_reports_after_configured_seconds`: the server accepts and sleeps 3 s; `timeout_secs = 1` → an error containing "timed out after 1 s", reached in under 2.5 s.
  - `redirects_not_followed_when_disabled`: the server answers `302 Location: /next` → status 302.
  - `redirect_limit_is_enforced`: the server always redirects; `max_redirects = 2` → the error contains "Too many redirects".
  - `proxy_receives_absolute_form_request`: the capture server acts as the proxy. GET `http://example.invalid/x` → its request line is `GET http://example.invalid/x HTTP/1.1`.
  - `no_proxy_host_bypasses_proxy`: `no_proxy = "127.0.0.1"` → the target server gets the request directly.
  - `tls_choice_follows_first_matching_rule`: rules for `*.a.test` (no verify) and `x.a.test` (verify) → `x.a.test` is not verified because the first rule wins. Document in the UI that order matters.
  - `missing_client_cert_names_path`.
- [ ] **Step 2:** `cargo test --lib http_client_config` → FAIL.
- [ ] **Step 3:** Implement. Map the `reqwest::Error` closures in `http_auth::execute` (the `map_err` at :274 and the branches) through a `&ClientSettings` passed in. Its signature becomes `execute(client, spec, settings)`, and every call site (`http_send::send`, the tests) passes one. Update the call at :325 to `ntlm::execute(settings.builder_for(&spec.full_url())?, spec)`.
- [ ] **Step 4:** → PASS. `cargo test --lib http_auth` passes.
- [ ] **Step 5:** Commit `feat(http): timeout, proxy, redirect policy, per-host TLS and client certificates`.

### Task 4: Cookie jar per collection (headless)

**Files:**
- Modify: `Cargo.toml` (reqwest feature `cookies`; `cookie_store = "0.22"`)
- Create: `src/http_cookies.rs` (register in `src/lib.rs`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  pub struct CollectionJar(std::sync::Mutex<cookie_store::CookieStore>);
  impl reqwest::cookie::CookieStore for CollectionJar { /* set_cookies, cookies */ }
  #[derive(Clone, Debug, PartialEq)]
  pub struct CookieRow { pub domain: String, pub path: String, pub name: String, pub value: String,
                         pub expires: Option<String>, pub secure: bool, pub http_only: bool, pub session: bool }
  impl CollectionJar {
      pub fn new() -> Self;
      pub fn rows(&self) -> Vec<CookieRow>;                 // urut domain, path, nama
      pub fn remove(&self, domain: &str, path: &str, name: &str) -> bool;
      pub fn clear(&self);
      pub fn persistent_json(&self) -> Result<String, String>;   // tanpa cookie sesi
      pub fn from_json(json: &str) -> Result<Self, String>;
  }
  #[derive(Default)]
  pub struct CookieJars { jars: std::sync::Mutex<HashMap<String, Arc<CollectionJar>>> }
  impl CookieJars {
      pub fn jar(&self, key: &str) -> Arc<CollectionJar>;   // buat bila belum ada
      pub fn insert(&self, key: &str, jar: CollectionJar);
      pub fn keys(&self) -> Vec<String>;
  }
  pub const SCRATCH_JAR: &str = "scratch";
  pub fn jar_key(workspace_id: Option<&str>) -> String;     // None/"" → SCRATCH_JAR
  pub fn secret_name(key: &str) -> String;                  // "http_cookies:<key>"
  ```
- A mutex poisoned by a panic in another thread is recovered with `into_inner`, never `unwrap`.

- [ ] **Step 1: Write failing tests.** Drive `set_cookies`/`cookies` directly with `HeaderValue`s and `url::Url`s; no server is needed.
  - `jar_isolated_per_collection_and_host`: jar A gets `sid=1` from `http://a.test/` → `cookies(http://a.test/x)` contains `sid=1`, and `cookies(http://b.test/)` is `None`. `CookieJars::jar("B")` is empty.
  - `secure_cookie_not_sent_over_http`.
  - `expired_cookie_not_sent`: `Max-Age=0`.
  - `json_roundtrip_drops_session_cookies`: a session cookie plus a cookie with `Max-Age=3600` → `from_json(persistent_json())` keeps only the second.
  - `remove_and_clear`.
- [ ] **Step 2:** `cargo test --lib http_cookies` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo tree -i cookie_store` shows one version.
- [ ] **Step 5:** Commit `feat(http): cookie jar per collection`.

### Task 5: One send path with settings and jar

**Files:**
- Modify: `src/http_send.rs` (`send` :341, `default_client` :372, `send_blocking` :380), `src/http_client.rs` (`execute_request` :3585, `render_http_client` signature :111), `src/window_egui/mod.rs` (field next to `yaak_workspaces` :1176), `src/window_egui/init.rs` (:878), `src/window_egui/app_impl.rs` (`render_http_tab` :1562-1650)
- Test: `src/http_send.rs`

**Interfaces:**
- Consumes: `ClientSettings::builder_for` (Task 3), `CookieJars`/`CollectionJar` (Task 4).
- Produces:
  ```rust
  #[derive(Clone, Default)]
  pub struct SendContext { pub settings: Arc<ClientSettings>, pub jar: Option<Arc<CollectionJar>> }
  impl SendContext { pub fn from_disk() -> Self; }       // ClientSettings::load(), tanpa jar
  pub async fn send_with(ctx: &SendContext, spec: RequestSpec) -> HttpClientResponse;
  pub fn send_blocking_with(ctx: &SendContext, spec: RequestSpec) -> HttpClientResponse;
  // send_blocking(spec) = send_blocking_with(&SendContext::from_disk(), spec) — penanda tangan lama tetap
  // window_egui: pub http_net: crate::http_send::HttpNet
  #[derive(Clone, Default)]
  pub struct HttpNet { pub settings: Arc<ClientSettings>, pub jars: Arc<CookieJars> }
  ```
- `send_with` builds the client per send: `ctx.settings.builder_for(&spec.full_url())`, plus `cookie_provider(jar)` when there is a jar. It passes `&ctx.settings` to `http_auth::execute`. A builder error becomes `failed(msg, 0)`. `default_client()` stays only for callers outside this plan (`security_audit`).
- Suites keep their behaviour: `send_blocking` has no jar. Suites pass cookies with `cookie:` extracts as today. A jar would add a second Cookie header to steps that set it by hand.
- UI wiring:
  - `render_http_client` gains `net: &HttpNet`.
  - `execute_request(state, ctx)` takes `SendContext { settings: net.settings.clone(), jar: Some(net.jars.jar(&jar_key(state.saved_workspace_id.as_deref()))) }`.
  - At startup `http_net.settings` loads in `spawn_then` (`ClientSettings::load` on a blocking task). Until it arrives, defaults apply.
  - When `settings.keep_cookies` is on, every `secrets::get_secret(secret_name(key))` for a known collection id loads in the same job (`CookieJars::insert`).
  - After each UI send, the send thread saves the jar with `secrets::set_secret(secret_name(key), persistent_json)` when `keep_cookies` is on. A failure goes to `persist_notice::report("http_cookies", Level::Warning, ..)`.

- [ ] **Step 1: Write failing tests:**
  - `send_with_jar_replays_cookie`: the server answers the first connection with `Set-Cookie: sid=abc` and records the `Cookie` header of the second → `sid=abc`.
  - `send_without_jar_sends_no_cookie`.
  - `builder_error_fails_before_sending`: an invalid proxy URL → `error` contains "Invalid proxy URL", and the target server sees no connection.
- [ ] **Step 2:** `cargo test --lib http_send` → FAIL.
- [ ] **Step 3:** Implement and wire the UI.
- [ ] **Step 4:** `cargo test --lib http_` → PASS. No new `block_on` in `window_egui/`.
- [ ] **Step 5:** Commit `feat(http): send through configured client and collection cookie jar`.

### Task 6: Timing breakdown

**Files:**
- Modify: `Cargo.toml` (`tower-layer`, `tower-service`, tokio `net`), `src/models/structs.rs` (`HttpClientResponse.timing`, `HttpClientState.response_timing` `#[serde(skip)]`), `src/http_send.rs` (`send_with`), `src/http_client.rs` (time pill in `render_response_panel` :3051-3059)
- Create: `src/http_timing.rs` (register in `src/lib.rs`)
- Test: `src/http_timing.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default, PartialEq)]
  pub struct RequestTiming {
      pub dns: Option<Duration>,          // None = tidak ada lookup (IP literal / proxy)
      pub connect_tls: Option<Duration>,  // TCP + TLS digabung; reqwest tidak memisahkannya
      pub wait: Duration,                 // koneksi siap → header pertama (TTFB)
      pub download: Duration,             // header → body selesai
      pub total: Duration,
  }
  #[derive(Clone, Default)]
  pub(crate) struct TimingProbe(/* Arc<Mutex<marks>> */);
  impl TimingProbe { pub(crate) fn resolver(&self) -> impl reqwest::dns::Resolve + 'static;
                     pub(crate) fn layer(&self) -> ConnectTimingLayer; }
  #[derive(Clone)] pub(crate) struct ConnectTimingLayer { /* probe */ }
  impl<S: Clone> tower_layer::Layer<S> for ConnectTimingLayer { type Service = ConnectTiming<S>; /* .. */ }
  pub(crate) fn finish(probe: &TimingProbe, started: Instant, headers_at: Instant, done_at: Instant) -> RequestTiming;
  ```
- The resolver wraps `tokio::net::lookup_host((host, 0))` and records its duration. The layer records the start and end of the connector future. reqwest runs DNS inside the connector, so `connect_tls = connector time - dns`.
- For multi-round auth (Digest, NTLM, OAuth token fetch), the probe keeps the last connection.
- Each send builds its own client, so the breakdown is always complete. Pooling is out of scope.

- [ ] **Step 1: Write failing tests:**
  - `finish_parts_sum_to_total`: with fixed instants, `dns + connect_tls + wait + download <= total`, and `wait` is measured from the end of the connector.
  - `localhost_request_has_breakdown`: a send to `http://localhost:<port>` → `dns.is_some()`, `connect_tls.is_some()`, `total >= wait`.
  - `ip_literal_has_no_dns`: `http://127.0.0.1:<port>` → `dns == None`.
- [ ] **Step 2:** `cargo test --lib http_timing` → FAIL.
- [ ] **Step 3: Implement**, wired in `send_with` through `dns_resolver(probe.resolver())` and `connector_layer(probe.layer())`. UI: hovering the time pill shows four rows, "DNS lookup", "Connect + TLS", "Waiting (TTFB)" and "Download". Each row has a proportional bar painted with `tone_color(Tone::Info)` and the duration from `http_client_widgets::format_duration`. Missing parts show "–". The note "Connect and TLS handshake are measured together" sits under the rows in `Tone::Muted`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): DNS, connect, waiting and download timing per request`.

### Task 7: Preferences page "HTTP Client"

**Files:**
- Create: `src/window_egui/http_client_prefs.rs` (register in `window_egui/mod.rs`)
- Modify: `src/window_egui/mod.rs:1213` (`PrefTab::HttpClient`), `src/window_egui/preferences.rs` (tab list :24-40, label :47-58 → "HTTP Client", icon :60-75 → `ICON_HTTP`, dispatch :790), `src/window_egui/settings_index.rs` (entries, plus `include_str!("http_client_prefs.rs")` in the coverage test), `src/window_egui/app_menu.rs`
- Test: `src/window_egui/http_client_prefs.rs`, `settings_index` coverage test, `app_menu` tests

**Interfaces:**
- Consumes: `ClientSettings` (Task 2), `HttpNet` (Task 5).
- Sections, exact titles for the index:
  - "Requests": "Timeout (seconds)", "Connect timeout (seconds)", "Follow redirects", "Maximum redirects".
  - "Proxy": "Use a proxy", "Proxy URL", "Username", "Password", "Bypass proxy for".
  - "Hosts": a table with columns "Host pattern", "Verify TLS certificate", "Client certificate (PEM)", "Client key (PEM)", plus add/remove rows and the hint "The first matching row wins. Use *.example.com for subdomains."
  - "Cookies": "Keep cookies after restart" and a button "Manage Cookies…".
- Editing works on a draft copy. "Save" runs `ClientSettings::save` inside `spawn_then`. On `Ok`, it replaces `t.http_net.settings` and shows "HTTP client settings saved". On `Err(e)`, it shows `toasts.error(e)` and keeps the draft.
- Turning "Verify TLS certificate" off shows a `Tone::Warning` line: "Requests to this host accept any certificate."
- Menu: Tools → "HTTP Client Settings…" with key `"HTTP: Client Settings"`, which opens Preferences on `PrefTab::HttpClient`.

- [ ] **Step 1: Write failing tests:**
  - `http_client_settings_command_opens_page`: `run_extra_command(t, "HTTP: Client Settings")` → `t.show_settings_window` and the page is `PrefTab::HttpClient`. Add the key to `NEW_COMMANDS`.
  - `settings_index_covers_every_pref_label` fails until the new labels are indexed.
  - `save_failure_keeps_draft_and_does_not_apply`: test the pure helper `apply_save_result(t, Err(..))`. `http_net.settings` is unchanged and a toast of kind error is queued.
- [ ] **Step 2:** `cargo test --lib -- http_client_prefs settings_index app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. The glyph, English-strings and design-system tests pass.
- [ ] **Step 5:** Commit `feat(http): HTTP Client preferences page`.

### Task 8: Cookies response tab and Manage Cookies window

**Files:**
- Modify: `src/models/structs.rs:79-86` (`HttpResponseTab::Cookies`), `src/http_client.rs` (tab items :3114-3136, active index :3137, tab body match :3187), `src/window_egui/app_menu.rs`
- Create: `src/window_egui/http_cookies_ui.rs`
- Test: `src/http_cookies.rs` (parsing helper), `app_menu` tests

**Interfaces:**
- Produces:
  - `pub fn response_cookies(headers: &[(String, String)]) -> Vec<CookieRow>` in `http_cookies.rs`. It parses every `Set-Cookie` with `cookie::Cookie::parse`, and an unparsable header is skipped.
  - `Tabular::cookies_window: Option<CookiesWindow { selected_jar: String, filter: String }>`.
- Response tab "Cookies":
  - The badge shows `response_cookies(..).len()`.
  - A table has columns Name / Value / Domain / Path / Expires / Secure / HttpOnly. Values are masked unless revealed, like `w::render_kv_table`'s `mask_sensitive`.
  - The footer button "Open Cookie Jar" (`ICON_COOKIE`) opens the window on this tab's jar.
- Window "Cookie Jar":
  - a combo over `CookieJars::keys()`, shown with the collection name ("Requests outside a collection" for `SCRATCH_JAR`);
  - a filter field, a table of `rows()`, and a delete icon per row;
  - "Clear All Cookies" asks through `confirm_dialog_with` ("Clear all cookies of <collection>?").
  - Deleting persists through the same background save as Task 5.
- Menu: Tools → "Manage Cookies…" with key `"HTTP: Manage Cookies"`.

- [ ] **Step 1: Write failing tests:**
  - `response_cookies_parses_attributes`: `Set-Cookie: sid=1; Path=/; Secure; HttpOnly` plus one garbage header → one row with the flags set.
  - `manage_cookies_command_opens_window`, with the key added to `NEW_COMMANDS`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. UI gates are green. Visual check: take one screenshot with a temporary example, with `HOME` and `TABULAR_DATA_DIR` set to a scratch dir. The cookie icon renders, not a box.
- [ ] **Step 5:** Commit `feat(http): Cookies tab and cookie jar manager`.

### Task 9: Docs and roadmap

**Files:**
- Modify: `docs/HTTP_API_REPOSITORY.md` (new section "Client settings, cookies and timing"), `docs/WHATS_NEW.md` (unreleased section), `AGENTS.md` (one layout row: "HTTP send core | `src/http_send.rs`, `http_client_config.rs`, `http_cookies.rs`, `http_timing.rs` | one client per send from `ClientSettings`; jar per collection; suites have no jar"), roadmap §3.2 item 1 (mark done)
- [ ] **Step 1:** Write the docs. State the limits:
  - SOCKS proxies are not supported;
  - client certificates must be PEM with an unencrypted key (no PKCS#12);
  - connect and TLS times are measured together;
  - suites do not use the cookie jar.
- [ ] **Step 2:** Run the full gates: both clippy runs, `cargo fmt --all --check` and `cargo test`.
- [ ] **Step 3:** Commit `docs(http): client settings, cookie jar and timing`. Merge the branch into local `main`.

## Out of scope (and why)

- **SOCKS proxies and system proxy detection.** These need reqwest features `socks`/`system-proxy`, which add new crates. Explicit HTTP(S) proxies cover the common corporate case.
- **PKCS#12 / encrypted client keys.** reqwest with rustls accepts only PEM `Identity`. Converting is one `openssl` command, which the docs give.
- **Connection pooling across sends.** Building a client per send keeps timing honest and settings simple. Revisit only if latency matters.
- **The cookie jar in integration-test suites.** Suites stay deterministic and keep using `cookie:` extracts. A per-run jar can come with Wave 6.
