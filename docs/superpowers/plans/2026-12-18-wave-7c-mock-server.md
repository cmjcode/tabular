# Wave 7C: Mock Server from a Collection

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Serve an HTTP workspace (collection) as a local mock API, so a frontend can run before the backend exists: each saved request becomes a route, and its saved example responses are what the mock returns. Runs from a tab in the app and headless as `tabular mock` (for frontend CI).

**Architecture:**
- Saved examples are new data on `SavedRequest` (`examples: Vec<SavedExample>`), filled by a "Save as Example" button in the HTTP response panel. The same examples feed API docs (Wave 7D) and are what an OpenAPI importer (Wave 2 item 2) should fill.
- Headless `src/mock_server/`: `routes.rs` compiles a workspace into a route table (pure); `respond.rs` picks the response for a request (pure: method, path, query, headers → `MockResponse`); `server.rs` runs a `hyper` 1 HTTP/1.1 listener on the shared tokio runtime (`crate::runtime::spawn`) with a shutdown signal and a bounded hit log.
- UI `src/window_egui/mock_server_ui.rs`: a "Mock: <workspace>" special tab with port, Start/Stop, routes and the live request log. CLI `src/mock_server/cli.rs` for `tabular mock`.

**Tech Stack:** Rust 2024, egui 0.36, `hyper` 1 (`server`, `http1`), `hyper-util` 0.1 (`tokio`), `http-body-util` 0.1: all three are **already in `Cargo.lock`** (1.11.1, 0.1.21, 0.1.5, MIT) through `reqwest`; this plan only turns on server features and names them as direct dependencies. `tokio` gains the `net` feature explicitly (today it is unified on through other crates). No new crate enters the tree.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §4 row 2: "**Mock server** dari koleksi atau OpenAPI | Frontend bisa jalan sebelum backend jadi; melengkapi REST client | M". §2.2 lists "Mock server, monitor terjadwal | T | —" as a REST client gap.

## Decisions

- **D1 "From OpenAPI" goes through the collection.** There is no OpenAPI importer yet (`grep -ril openapi src` finds only `ai_tool_calling.rs`); Wave 2 item 2 adds one. This plan mocks a *workspace*; an imported OpenAPI spec becomes a workspace, and that importer should map OpenAPI `examples`/`example` per status code into `SavedExample`. Recorded as an interface requirement for Wave 2, not built here.
- **D2 Bind address:** `127.0.0.1` by default. "Allow other devices on the network" is an explicit checkbox that binds `0.0.0.0` and shows a `Tone::Warning` note "Anyone on your network can read these responses". Never remembered as on across restarts.
- **D3 Never auto-start:** a restored Mock tab opens stopped. Opening a listening port is always a user action.
- **D4 Example choice:** request header `X-Mock-Example: <name>` or query `__example=<name>` picks an example by name (case-insensitive); else `X-Mock-Status: <code>` picks the first example with that status; else the example marked default; else the first. A matched route without examples answers `501` with JSON `{"error":"No example saved for GET /users/{id}","hint":"Send the request in Tabular and use Save as Example"}`.
- **D5 CORS on by default** (the main user is a browser frontend): every response carries `Access-Control-Allow-Origin: <Origin or *>`, `Access-Control-Allow-Credentials: true` when an Origin is present, `Vary: Origin`; `OPTIONS` preflight for a known path returns `204` with `Access-Control-Allow-Methods` (the methods registered for that path) and `Access-Control-Allow-Headers` echoing `Access-Control-Request-Headers`. A checkbox turns CORS off.
- **D6 Secrets in examples:** "Save as Example" drops `Set-Cookie`, `Authorization`, `Proxy-Authorization`, `Cookie` and any header for which `repo_setup::env_files::is_secret_key(name)` is true. Bodies are saved as received (the user sees and can edit them before saving). Examples sync with the collection like the rest of `SavedRequest` (E2E-encrypted vault, `src/sync/sync_http_requests.rs:21` checksum includes them automatically).

## Global Constraints

- Branch `roadmap/wave-7c-mock-server` from `main`, worktree `.worktrees/wave-0`. Never `git stash`. Keep edits local to named lines.
- Comments in Bahasa Indonesia; UI strings in English; icons `egui_icons::icons::ICON_*` (`ICON_DNS`, `ICON_PLAY_ARROW`, `ICON_STOP`, `ICON_CONTENT_COPY`, `ICON_SAVE`, `ICON_API` exist); `style::tokens`, `style::Tone`, kit widgets.
- `src/mock_server/` is headless (no `egui`, no `window_egui`) and desktop-only (`#[cfg(not(any(target_os = "ios", target_os = "android")))]`): on mobile the menu handler shows the toast "The mock server is available in the desktop app".
- One tokio runtime: start the listener with `crate::runtime::spawn`; never build a runtime (`clippy.toml` forbids it outside CLI entry points and tests). The CLI may use `crate::runtime::block_on` from its entry point.
- No I/O in render paths: start/stop are messages to the server task; the log is read from an `Arc<Mutex<VecDeque<MockHit>>>` snapshot (cheap clone of at most `LOG_CAPACITY = 500` entries).
- Persisting a workspace after "Save as Example" uses `http_collection::save_workspaces`; a failure is a `toasts.error`, never a silent in-memory success.
- Gates per task: `cargo clippy --all-targets -- -D warnings`; `rustfmt --edition 2024 <files>`; `cargo test --lib mock_server::` + task tests; UI tasks also `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system --test no_block_on_in_ui`. Run `cargo deny check advisories bans sources` once in Task 5 (features change, not crates).
- Special-tab checklist as in Wave 7A Global Constraints (grep `project_home_state`, add `mock_server_state` at every site).

## Review Focus

1. **Port already in use** (another mock, a real backend on 3000): Start fails with "Port 3000 is in use. Pick another port." and the tab stays stopped; no panic, no half-started task. Test `bind_conflict_is_an_error` (Task 5).
2. **Literal path beats parameter path:** with `GET /users/me` and `GET /users/{id}` both saved, `/users/me` returns the `me` example and `/users/42` the `{id}` example, regardless of collection order. Test `literal_segments_win` (Task 3).
3. **Trailing slash, query string, percent-encoding and case:** `/users/42/`, `/users/42?x=1` and `/Users/42` all match `/users/{id}`; a `{{base_url}}` prefix and `http://localhost:8080` host in the saved URL are ignored. Test `path_normalization` (Task 3).
4. **Browser preflight** for `PUT /users/42` with custom headers gets 204 with the right allow lists, and the real request gets `Access-Control-Allow-Origin`. Test `cors_preflight_and_simple` (Task 4).
5. **Stopping the mock** (Stop button, closing the tab, quitting the app, Ctrl+C on the CLI) frees the port within a second so it can be restarted at once. Test `stop_frees_the_port` (Task 5).

---

### Task 1: `SavedExample` on `SavedRequest`

**Files:**
- Modify: `src/http_collection.rs:20-79` (struct `SavedRequest`) and add the new struct below it
- Test: inline tests module of `src/http_collection.rs` (after :2460)

**Interfaces:**
```rust
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct SavedExample {
    pub id: String,                       // unique_id("ex")
    pub name: String,                     // "200 OK", "404 not found", bebas diubah
    pub status: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_at: Option<String>,         // RFC 3339
}
// di SavedRequest:
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub examples: Vec<SavedExample>,
pub fn example_from_response(name: &str, status: u16, headers: &[(String, String)], body: &str) -> SavedExample; // menerapkan D6
pub fn default_example(req: &SavedRequest) -> Option<&SavedExample>; // is_default, else pertama
```

- [ ] **Step 1: Write failing tests:**
  - `old_collections_load_without_examples`: an existing fixture JSON (copy one `SavedRequest` JSON from the Postman import test at :2521) deserializes with `examples.is_empty()`, and serializing a request without examples emits no `"examples"` key (sync checksums of untouched requests stay identical).
  - `example_from_response_drops_secret_headers`: headers `Set-Cookie`, `Authorization`, `X-Api-Key`, `Content-Type` → only `Content-Type` remains; status and body are kept.
  - `default_example_prefers_flag`: two examples, the second `is_default` → returned; none flagged → first.
- [ ] **Step 2:** `cargo test --lib http_collection` → FAIL.
- [ ] **Step 3:** Implement. Update `snapshot_from_state` (:955) and `update_request_from_state` (:970) so they **keep** existing examples (the HTTP tab state has no examples field; updating a request must not wipe them).
- [ ] **Step 4:** → PASS. Add `update_request_keeps_examples` to the same step if not already covered.
- [ ] **Step 5:** Commit `feat(http): saved example responses on collection requests`.

### Task 2: "Save as Example" in the HTTP response panel

**Files:**
- Modify: `src/http_client.rs:3069-3109` (right-to-left action buttons in `render_response_panel`; add a `ICON_SAVE` button "Save response as example" shown only when `state.saved_request_id.is_some()`)
- Modify: `src/models/structs.rs:143` (`HttpClientState`: `#[serde(skip)] pub save_example_dialog: Option<String>` holding the draft name)
- Modify: `src/http_client.rs` (small dialog near the save-request dialog at :1551: name field prefilled `"{status} {status_text}"`, checkbox "Use as default", buttons "Save" / "Cancel"; on Save find the request with `http_collection::find_request` and push `example_from_response`, then `save_workspaces`)

**Interfaces:**
- Consumes: `http_collection::{example_from_response, find_request, save_workspaces}` (Task 1).
- Produces: `pub(crate) fn add_example(workspaces: &mut [HttpWorkspace], ws_id: &str, req_id: &str, ex: SavedExample, make_default: bool) -> Result<(), String>` in `http_collection.rs` (clears `is_default` on the others when `make_default`).

- [ ] **Step 1: Write failing test** `add_example_sets_single_default` (in `http_collection.rs` tests): two adds with `make_default = true` → exactly one default (the last); unknown request id → `Err("Request not found")`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement the helper and the button/dialog. A request opened from an integration-test step (`state.test_step.is_some()`) does not show the button.
- [ ] **Step 4:** → PASS; UI gates; visual check of the response toolbar and dialog.
- [ ] **Step 5:** Commit `feat(http): save a response as an example of the collection request`.

### Task 3: Route table

**Files:**
- Create: `src/mock_server/mod.rs`, `src/mock_server/routes.rs`
- Modify: `src/lib.rs` (`#[cfg(not(any(target_os = "ios", target_os = "android")))] pub mod mock_server;`)

**Interfaces:**
```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seg { Lit(String), Param(String) }        // Lit disimpan huruf kecil
#[derive(Clone, Debug)]
pub struct MockRoute { pub method: String, pub segs: Vec<Seg>, pub template: String, pub request_id: String, pub request_name: String, pub examples: Vec<SavedExample> }
#[derive(Clone, Debug, Default)]
pub struct MockRoutes { pub routes: Vec<MockRoute>, pub skipped: Vec<String> } // skipped: request tanpa path yang bisa dibaca
pub fn compile(ws: &HttpWorkspace) -> MockRoutes;
pub fn split_path(raw: &str) -> Vec<String>;      // percent-decode, buang query/fragment, buang segmen kosong
pub fn find<'a>(routes: &'a MockRoutes, method: &str, path: &str) -> Option<(&'a MockRoute, Vec<(String, String)>)>;
pub fn methods_for_path(routes: &MockRoutes, path: &str) -> Vec<String>;
```
- Path template per request: `req.route` if non-empty, else `http_collection::extract_endpoint_url(&req.url)` (:87, strips scheme, host and a leading `{{base_url}}`), then `repo_endpoints::normalize_route("", path)` (:313). A segment wrapped in braces (`{id}`, and `{{id}}`, which `convert_segment` leaves as `{{id}}`) is a `Param` named without braces.
- Ranking in `find`: among routes whose method equals (or is `ANY`) and whose segment count equals, pick the one with the most `Lit` segments, ties broken by the earliest literal position, then collection order. `HEAD` falls back to `GET`.
- Requests in nested folders are included (`HttpFolder::all_requests`, :217). Duplicate method+template: first wins, later ones go to `skipped` as `"GET /users/{id} (duplicate of <name>)"`.

- [ ] **Step 1: Write failing tests:** `literal_segments_win`, `path_normalization` (cases in Review Focus 3, plus `%7B` decoding), `nested_folders_and_duplicates`, `head_falls_back_to_get`.
- [ ] **Step 2:** `cargo test --lib mock_server::routes` → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(mock): compile a collection into a route table`.

### Task 4: Response selection and CORS

**Files:**
- Create: `src/mock_server/respond.rs`

**Interfaces:**
```rust
pub struct MockRequest<'a> { pub method: &'a str, pub path: &'a str, pub query: &'a str, pub headers: &'a [(String, String)] }
#[derive(Clone, Debug, PartialEq)]
pub struct MockResponse { pub status: u16, pub headers: Vec<(String, String)>, pub body: Vec<u8>, pub matched: Option<String> /* template */, pub example: Option<String> /* nama */ }
#[derive(Clone, Copy, Debug)]
pub struct MockOptions { pub cors: bool, pub delay_ms: u64 }
pub fn respond(routes: &MockRoutes, req: &MockRequest, opts: MockOptions) -> MockResponse;
```
- Unknown path → `404` JSON `{"error":"No mock for GET /x","routes":[up to 10 templates sharing the first segment]}`. Known path, wrong method → `405` with `Allow`. Body: example body bytes; `Content-Type` from the example's headers, else `application/json` when the body parses as JSON, else `text/plain; charset=utf-8`. Example selection per D4; CORS per D5. `{{param}}` placeholders in the body are **not** substituted (YAGNI; noted in Left for later).

- [ ] **Step 1: Write failing tests:** `selects_example_by_header_query_status_default`, `no_example_is_501_with_hint`, `unknown_is_404_wrong_method_is_405`, `cors_preflight_and_simple`, `content_type_inference`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(mock): example selection, CORS and error responses`.

### Task 5: Listener on the shared runtime

**Files:**
- Create: `src/mock_server/server.rs`
- Modify: `Cargo.toml` (`hyper = { version = "1", features = ["server", "http1"] }`, `hyper-util = { version = "0.1", features = ["tokio"] }`, `http-body-util = "0.1"` in the desktop target block; `tokio` features += `"net", "time", "sync"`; comment `# Mock server (Wave 7C): crate sudah ada di tree lewat reqwest; hanya fitur server yang baru.`)

**Interfaces:**
```rust
pub const LOG_CAPACITY: usize = 500;
#[derive(Clone, Debug)]
pub struct MockHit { pub at: String, pub method: String, pub path: String, pub status: u16, pub matched: Option<String>, pub example: Option<String>, pub millis: u64 }
#[derive(Debug, thiserror::Error)]
pub enum MockError { #[error("Port {0} is in use. Pick another port.")] PortInUse(u16), #[error("Could not start the mock server: {0}")] Bind(String), #[error("The app runtime is not available")] NoRuntime }
pub struct MockServerHandle { pub addr: std::net::SocketAddr, routes: Arc<RwLock<MockRoutes>>, log: Arc<Mutex<VecDeque<MockHit>>>, stop: Option<tokio::sync::oneshot::Sender<()>> }
impl MockServerHandle {
    pub fn update_routes(&self, routes: MockRoutes);
    pub fn log_snapshot(&self) -> Vec<MockHit>;
    pub fn stop(&mut self);              // idempoten
}
impl Drop for MockServerHandle { fn drop(&mut self) { self.stop() } }
pub fn start(bind: std::net::IpAddr, port: u16, routes: MockRoutes, opts: MockOptions) -> Result<MockServerHandle, MockError>;
```
- `start` binds synchronously with `std::net::TcpListener::bind` (so the error is immediate), sets non-blocking, converts with `tokio::net::TcpListener::from_std` **inside** the spawned task, and loops `select!` on accept vs the stop signal; each connection is served by `hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service_fn(...))` in its own spawned task. `AddrInUse` → `PortInUse(port)`. Port 0 means "any free port" (used by tests).
- Request bodies are read and discarded up to 10 MB (`http_body_util::Limited`); larger → 413.

- [ ] **Step 1: Write failing tests** (`#[test]` functions that use `crate::runtime::block_on` for the client side with `reqwest`):
  - `serves_example_over_http`: compile a workspace with `GET /users/{id}` + example `{"id":1}`, `start(127.0.0.1, 0, ..)`, `GET http://{addr}/users/7` → 200 and the body; `log_snapshot()` has one hit with `matched == Some("/users/{id}")`.
  - `bind_conflict_is_an_error`: start one server on port 0, start another on the same port → `Err(PortInUse(p))`.
  - `stop_frees_the_port`: start, `stop()`, then `std::net::TcpListener::bind(addr)` succeeds within 1 s (retry loop 20 × 50 ms).
  - `update_routes_applies_live`: after `update_routes` with a new example body, the next request returns it.
- [ ] **Step 2:** `cargo test --lib mock_server::server` → FAIL. **Step 3:** Implement. **Step 4:** → PASS; `cargo deny check advisories bans sources` clean; `cargo tree -d | grep -E "hyper|http-body"` shows no new duplicate versions.
- [ ] **Step 5:** Commit `feat(mock): hyper listener on the shared runtime with live route updates`.

### Task 6: Mock Server tab

**Files:**
- Create: `src/window_egui/mock_server_ui.rs` (desktop cfg)
- Modify: `src/window_egui/mod.rs`, the special-tab checklist sites (`mock_server_state: Option<MockServerTabState>`), render dispatch in `app_impl.rs:~3388`
- Modify: `src/window_egui/app_impl.rs` (`Tabular` field `pub mock_servers: HashMap<String, mock_server::server::MockServerHandle>` keyed by workspace id; exit hook at :5768 calls `self.mock_servers.clear()` so `Drop` stops them)

**Interfaces:**
```rust
pub struct MockServerTabState { pub workspace_id: String, pub port: u16 /* default 4010 */, pub lan: bool, pub cors: bool, pub delay_ms: u64, pub(crate) routes_hash: u64, pub(crate) last_check: Option<std::time::Instant> }
pub fn open_for_workspace(t: &mut Tabular, workspace_id: &str) -> bool;
pub fn open_for_active_project(t: &mut Tabular);         // workspace project aktif (Project::http_workspace_id); toast bila tidak ada
pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui);
```
- Layout: header (`style::section_header` with `ICON_DNS`, workspace name); controls row (port `DragValue` 1024-65535, "Allow other devices on the network" with the D2 warning, "CORS", "Delay (ms)", Start/Stop button with `ICON_PLAY_ARROW`/`ICON_STOP`); when running, base URL `http://127.0.0.1:{port}` with a copy button. Routes table: method pill, template, request name, example count, default example; skipped list under a collapsing header. Log table (newest first): time, method, path, status pill (`http_client_widgets::status_color`), matched route, example, ms. Empty states via `style::empty_state`.
- Live reload: at most once per second, hash the workspace (`serde_json::to_vec` of the in-memory `t.yaak_workspaces` entry, `DefaultHasher`) and on change call `handle.update_routes(routes::compile(ws))`. This is in-memory CPU work, no I/O.
- Closing the tab stops its server (remove from `t.mock_servers`). Session restore kind `MockServer { workspace_id }` reopens the tab **stopped** (D3).
- Context entry: the APIs sidebar workspace context menu (`src/sidebar_collection.rs:404-440`, next to "Convert to Project…") gets `format!("{} Mock Server", ICON_DNS.codepoint)` calling `open_for_workspace`.
- Closing: `editor::close_tab` (`src/editor.rs:436`) removes `t.mock_servers[workspace_id]` when the closed tab has `mock_server_state` (dropping the handle stops the listener).

- [ ] **Step 1: Write failing tests:** `opening_twice_reuses_the_tab`; `restored_tab_is_stopped` (round-trip `SessionTabKind::MockServer` through `every_special_tab_kind_roundtrips` and assert `t.mock_servers.is_empty()` after restore); `closing_the_tab_stops_the_server` (start on port 0 through the tab action, close the tab via `crate::editor::close_tab`, port bindable again).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS; UI gates; visual check with a running mock and a few hits from `curl`.
- [ ] **Step 5:** Commit `feat(ui): Mock Server tab with routes and live request log`.

### Task 7: Menu, palette and `tabular mock`

**Files:**
- Modify: `src/window_egui/app_menu.rs` (Tools menu after `"Send HTTP Request"`: `Item("Mock Server", "HTTP: Mock Server", None)`; `PALETTE_COMMANDS` `("HTTP: Mock Server", "Serve the project's API collection as a local mock using saved examples")`; handler → `mock_server_ui::open_for_active_project`)
- Create: `src/mock_server/cli.rs`
- Modify: `src/agent/cli.rs:57-95` (`Some("mock") => { init_headless_data_dir(); Some(crate::mock_server::cli::run(&args[1..])) }`, desktop cfg) and the `USAGE` text at :30-45 (`tabular mock <workspace|project> [--port 4010] [--host 127.0.0.1] [--no-cors]`)

**Interfaces:**
- `pub fn run(args: &[String]) -> Result<(), String>`: resolves the workspace by id or name (`http_collection::load_workspaces`), or by project (`project::find_project(&project::projects(), key)` → `http_workspace_id`); prints `Mock server for "<name>" on http://127.0.0.1:4010 (N routes, M without examples)` and one line per hit (`METHOD path → status (example)`) to stdout; stops on Ctrl+C (`tokio::signal::ctrl_c` inside `crate::runtime::block_on`). Unknown workspace → `Err("No workspace or project named '<x>'")`, exit code 1 via the existing CLI error path.
- `pub(crate) fn parse_args(args: &[String]) -> Result<MockCliArgs, String>` with `MockCliArgs { target: String, port: u16, host: IpAddr, cors: bool }`.

- [ ] **Step 1: Write failing tests:** `mock_command_is_handled` (menu + palette, app_menu tests), `parse_args_defaults_and_errors` (`["shop"]` → port 4010, host 127.0.0.1, cors true; `["shop", "--port", "x"]` → Err; `[]` → Err with usage).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS; manual: `cargo run -- mock <ws> --port 0` serves and Ctrl+C exits cleanly.
- [ ] **Step 5:** Commit `feat(mock): menu entry and tabular mock command`.

### Task 8: Docs

**Files:**
- Modify: `docs/HTTP_API_REPOSITORY.md` (section "Mock server": examples, route matching rules, example selection headers, CORS, LAN warning, CLI), `docs/USER_GUIDE.md` (short entry), `docs/WHATS_NEW.md`, `docs/PLATFORM_INTEGRATION.md` (`tabular mock` in the CLI list), `AGENTS.md` Layout row ("Mock server | `src/mock_server/` (headless: routes, respond, hyper server, CLI), `src/window_egui/mock_server_ui.rs` | Collection requests + `SavedRequest::examples` → local HTTP mock; 127.0.0.1 by default, never auto-started; `tabular mock`")

- [ ] **Step 1:** Write the docs; every header and query name in the docs matches the constants in `respond.rs` (`X-Mock-Example`, `X-Mock-Status`, `__example`).
- [ ] **Step 2:** Full gates: both clippy runs, `cargo fmt --all --check`, `cargo test`.
- [ ] **Step 3:** Commit `docs(mock): mock server guide`. Mark roadmap §4 row 2 `*Selesai (Wave 7C), OpenAPI lewat importer Gelombang 2.*`.

## Left for later

- Body templating (`{{params.id}}`, `{{query.page}}`, faker values) and stateful CRUD mocks.
- Proxy mode: forward unmatched routes to the real backend (shares the proxy work of Wave 7J traffic recording).
- HTTPS listener with a local certificate.
- Example editing UI beyond add/delete/rename/default (body editor reuses `CodeView`).
