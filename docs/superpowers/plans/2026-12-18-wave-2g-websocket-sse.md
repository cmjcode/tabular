# Wave 2G: WebSocket and Server-Sent Events Requests

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A request can be of kind HTTP (today), WebSocket or Server-Sent Events.
- **WebSocket:** the tab connects with the request's headers, auth and cookies, sends text messages from a composer, and shows a live log of sent and received messages until the user disconnects.
- **SSE:** the tab opens the stream and shows each event (type, id, data) as it arrives, and can reconnect with `Last-Event-ID`.
- Both are saved in collections, synced, and restored with the session (without the live connection).

**Architecture:**
- `RequestKind { Http, WebSocket, Sse }` is stored on `HttpClientState` and `SavedRequest`.
- A new headless module tree `src/http_stream/` holds:
  - `sse.rs`: an incremental WHATWG event-stream parser;
  - `mod.rs`: `StreamHandle`, a background session on the shared tokio runtime with an event channel to the UI and a command channel from it. Its `Drop` aborts the task, so closing the tab closes the connection.
- SSE uses `reqwest` (feature `stream` is already on) through Wave 2A's `ClientSettings`, without the total timeout. WebSocket uses `tokio-tungstenite`, which is already in the tree for collab. It stops being optional.
- The UI is a message-log panel that replaces the response panel for these kinds: `src/window_egui/http_stream_ui.rs`.

**Tech Stack:** Rust 2024, `tokio` (shared runtime `crate::runtime`), `tokio-tungstenite` 0.30 (`native-tls`), `native-tls` 0.2 (direct, for TLS-skip), `reqwest` 0.13 `stream`, eframe/egui 0.36.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.2 item 7 ("WebSocket dan SSE sebagai jenis request; gRPC dengan reflection menyusul sebagai plan sendiri"). Gap row in §2.2: "WebSocket, SSE, gRPC, GraphQL introspeksi".

**Depends on:** Wave 2A Tasks 3-5 (`ClientSettings::builder_for`, `tls_choice`, `SendContext`, cookie jar).

## Decision: gRPC is a separate plan

gRPC needs HTTP/2. reqwest's `http2` feature is off (`Cargo.toml:129-136`), and gRPC would also need `tonic` plus `prost-reflect` for server reflection and dynamic messages: all new, heavy crates. It also needs a proto/reflection-driven message editor. The roadmap defers it explicitly. A future `wave-2h-grpc` plan should start from the `StreamHandle` event model defined here, which fits server-streaming calls too.

## Findings this plan is based on (verified 2026-12-18 on `wave-0` @ `7520c97`)

- **Dependencies.**
  - `tokio-tungstenite = { version = "0.30", features = ["native-tls"], optional = true }` (`Cargo.toml:162-164`) is enabled only by `collab = ["dep:yrs", "dep:tokio-tungstenite"]` (:341). It is used once, in `src/sync/crdt_editor.rs:135`.
  - `native-tls` 0.2.18 is in `Cargo.lock` (through sqlx / tokio-tungstenite).
  - Linux links OpenSSL statically through the `openssl` `vendored` trick (`Cargo.toml:344-352`), so making tokio-tungstenite non-optional adds no system dependency.
- **The request tab today.**
  - `render_http_client` (`src/http_client.rs:111-216`) polls one `response_receiver` per frame and calls `request_repaint_after(100 ms)` while loading (:140-154). Streams need the same polling with a long-lived receiver.
  - The URL bar: the method picker is at `render_url_bar` (:652, picker rect at about :694-700) and the Send button at :913.
  - `can_send` (:277) checks only `is_loading` and the URL.
  - Cmd+Enter is consumed at :165-171.
  - Production safety: `trigger_send` (:1497) asks for confirmation when a write method targets a Production environment (`http_env::is_write_method`, `http_env.rs:369`).
- **The shared runtime.** `crate::runtime::spawn(fut) -> bool` (`src/runtime.rs:71`) drops the `JoinHandle`. Sessions need `crate::runtime::shared()?.spawn(fut).abort_handle()` instead.
- **Static auth headers** come from `http_auth::static_headers(spec)` (`src/http_auth/mod.rs:223`): Bearer, JWT, Basic, API key header, internal token, OAuth2 with a token. A query API key is added by `RequestSpec::full_url` (`http_send.rs:226`). Digest, NTLM, AWS SigV4 and OAuth 1.0 need the final request or a handshake. They are not supported for WebSocket/SSE in this plan; see Review Focus 3.
- **Places that copy request fields by hand** must learn the kind:
  - `apply_saved_request` / `update_request_from_state` (`http_collection.rs:914`, :970);
  - sync `pack_request_details` (`sync/sync_http_requests.rs:415`) and the exhaustive literal in `unpack_remote_request_with` (:469-494);
  - session redaction `redact_http_state` (`session_restore.rs:186`), which must also drop live stream state;
  - the sidebar method badge (`sidebar_collection.rs:1262-1276`, `method_color_for` :1652).

## Global Constraints

- Branch `roadmap/wave-2g-websocket-sse` from `main` after 2A is merged; worktree `.worktrees/wave-0`. Merge into local `main` when done. Never `git stash`.
- Comments in Bahasa Indonesia; UI strings in English. Icons from `egui_icons::icons::ICON_*` (`ICON_ARROW_UPWARD`, `ICON_ARROW_DOWNWARD`, `ICON_LINK`, `ICON_CANCEL`, `ICON_STREAM`, `ICON_SEND`, `ICON_DELETE_SWEEP`, `ICON_SYNC` exist). Spacing and colours from `style::tokens` / `style::Tone`.
- New user-facing actions: a `MENUS` entry plus `PALETTE_COMMANDS` and `NEW_COMMANDS` (`app_menu.rs:936`); tab-scoped commands use `split_view::focused_tab_index(t)`.
- `src/http_stream/` is headless. Sessions run on the shared runtime; no `Runtime::new` (`clippy.toml`). The UI only polls channels (`try_recv`) in the render path.
- Message logs live in memory only:
  - at most 2,000 messages per tab, with the oldest dropped and the number dropped shown;
  - each message's text capped at 1 MB for display.

  Logs are never written to disk or sent to the AI.
- Closing the tab, switching the request kind, or loading another saved request into the tab must close the connection (handle `Drop`).
- Gates per task: both clippy runs (with and without `collab`, which matters here because the dependency changes), `rustfmt --edition 2024 <files>`, the task's `cargo test --lib <filter>`; full `cargo test` at the end. UI tasks: `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`.

## Review Focus

1. **Closing the tab closes the socket.** After the `StreamHandle` is dropped, the server sees the connection end within 2 s, and no task keeps running. Test: `dropping_handle_closes_connection` (Task 3 for SSE, Task 4 for WebSocket).
2. **An SSE stream is not cut by the 30 s request timeout** from Wave 2A. Only the connect timeout applies. The server still gets "Disconnected" when it closes. Test: `sse_is_not_cut_by_request_timeout` (Task 3).
3. **Auth types that cannot be expressed as static headers** (Digest, NTLM, AWS SigV4, OAuth 1.0, and OAuth 2.0 without a token) fail before connecting, with "<type> is not supported for WebSocket and SSE requests; use a token or header". They never connect without auth. Test: `unsupported_auth_fails_before_connect` (Task 3).
4. **Connecting to a Production environment asks first**, as sending a write request does. Messages sent after the user confirmed do not ask again. Test: `production_connect_needs_confirmation` (Task 5).
5. **A flood of messages does not freeze the UI.** The log keeps the newest 2,000, and the event channel is drained at most 500 per frame, then a repaint is requested. Test: `log_is_capped_and_counts_dropped` (Task 5).

---

### Task 1: Request kind in the model and URL bar

**Files:**
- Modify:
  - `src/models/structs.rs`: new `RequestKind`; `HttpClientState` :143 and `Default` :289;
  - `src/http_collection.rs`: `SavedRequest` :22-79, `apply_saved_request` :914, `update_request_from_state` :970;
  - `src/sync/sync_http_requests.rs`: :424-428, :469-494;
  - `src/http_client.rs`: `render_url_bar` :652 (kind picker), `can_send` :277;
  - `src/sidebar_collection.rs`: the badge at :1262-1276.
- Test: `src/http_collection.rs`, `src/http_client.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub enum RequestKind { #[default] Http, WebSocket, Sse }
  impl RequestKind {
      pub fn badge(self, method: &HttpMethod) -> &'static str;   // Http → method.label(); WebSocket → "WS"; Sse → "SSE"
      pub fn is_stream(self) -> bool;
  }
  // HttpClientState: #[serde(default)] pub kind: RequestKind
  // SavedRequest: #[serde(default, skip_serializing_if = "is_http")] pub kind: RequestKind
  pub(crate) fn normalize_ws_url(url: &str) -> String;   // http→ws, https→wss; ws/wss dibiarkan
  ```
- URL bar:
  - The method picker gains a separator and two entries, "WebSocket" and "Server-Sent Events". Choosing one sets `kind`. For SSE, the method is forced to GET.
  - For WebSocket, the method label shows "WS"; for SSE, "SSE".
  - The URL hint changes to "ws://localhost:8080/socket" or "https://api.example.com/events".
- Sync adds `"kind"` to `body_data`.
- Code export: for WebSocket it emits `websocat -H 'Name: value' 'wss://…'`, with a comment naming `websocat`. For SSE it emits `curl -N -H 'Accept: text/event-stream' …`. Other languages get a short comment that points to the cURL tab.

- [ ] **Step 1: Write failing tests:**
  - `old_request_json_is_http_kind`.
  - `kind_roundtrips_through_apply_update`.
  - `kind_survives_sync_pack_roundtrip` (add to the test module created by Wave 2B Task 2, or create it).
  - `normalize_ws_url_maps_schemes`.
  - `http_kind_is_not_serialized`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): WebSocket and SSE request kinds`.

### Task 2: SSE parser (headless)

**Files:**
- Create: `src/http_stream/mod.rs` (types only in this task), `src/http_stream/sse.rs` (register `pub mod http_stream;` in `src/lib.rs`)
- Test: `src/http_stream/sse.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default, PartialEq, Eq)]
  pub struct SseEvent { pub event: Option<String>, pub data: String, pub id: Option<String>, pub retry: Option<u64> }
  #[derive(Default)]
  pub struct SseParser { /* buffer baris, data, event, id terakhir, bom_checked */ }
  impl SseParser {
      pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent>;
      pub fn last_event_id(&self) -> Option<&str>;
  }
  ```
- Rules from the WHATWG HTML "event stream interpretation":
  - **Lines.** They end at CRLF, LF or CR. A CR at the end of a chunk followed by LF in the next chunk counts once. The BOM is stripped once at the start.
  - **Fields.**
    - A line starting with `:` is a comment.
    - `field:value` removes one leading space from the value; a line without `:` is a field with an empty value.
    - `data` appends `value + "\n"`; `event` sets the type; `id` sets the last id unless the value contains NUL.
    - `retry` is set only when the value is all digits.
    - Unknown fields are ignored.
  - **Dispatch.** A blank line dispatches. Empty data → no event (reset). Otherwise the trailing `\n` is removed, and `event` is `None` when the type is empty.
  - **Errors.** Invalid UTF-8 is decoded lossily.

- [ ] **Step 1: Write failing tests:**
  - `dispatches_on_blank_line`.
  - `multi_line_data_joined_with_newline`.
  - `comments_and_unknown_fields_ignored`.
  - `crlf_split_across_chunks`.
  - `event_type_and_id`.
  - `retry_only_digits`.
  - `empty_data_does_not_dispatch`.
  - `bom_is_stripped`.
  - `no_dispatch_without_trailing_blank_line`.
- [ ] **Step 2:** `cargo test --lib http_stream::sse` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-stream): Server-Sent Events parser`.

### Task 3: Stream session runtime and SSE sessions

**Files:**
- Modify: `src/http_stream/mod.rs`, `src/http_client_config.rs` (from 2A: `builder_for_stream`)
- Test: `src/http_stream/mod.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Direction { Sent, Received }
  #[derive(Clone, Debug, PartialEq)]
  pub enum StreamEvent {
      Opened { status: Option<u16>, headers: Vec<(String, String)> },
      Message { dir: Direction, text: String, binary_len: Option<usize>, event: Option<String>, id: Option<String>, at_ms: i64 },
      Closed { code: Option<u16>, reason: String },
      Error(String),
  }
  pub enum StreamCommand { SendText(String), Ping, Close }
  pub struct StreamHandle {
      pub events: std::sync::mpsc::Receiver<StreamEvent>,
      commands: tokio::sync::mpsc::UnboundedSender<StreamCommand>,
      abort: tokio::task::AbortHandle,
  }
  impl StreamHandle { pub fn send(&self, c: StreamCommand) -> Result<(), String>; }
  impl Drop for StreamHandle { fn drop(&mut self) { /* abort */ } }
  impl std::fmt::Debug for StreamHandle { /* "StreamHandle" */ }
  /// Header statis yang bisa dipakai stream; Err untuk auth yang butuh handshake.
  pub fn stream_headers(spec: &RequestSpec) -> Result<Vec<(String, String)>, String>;
  pub fn open_sse(ctx: &crate::http_send::SendContext, spec: RequestSpec, last_event_id: Option<String>) -> Result<StreamHandle, String>;
  // http_client_config.rs:
  pub fn builder_for_stream(&self, url: &str) -> Result<reqwest::ClientBuilder, String>;  // builder_for tanpa .timeout() total
  ```
- `stream_headers`:
  - It runs `static_headers` and adds the spec headers.
  - For Digest, NTLM, AWS SigV4, OAuth 1.0, and OAuth 2.0 with an empty access token, it returns `Err("<label> is not supported for WebSocket and SSE requests; use a token or header")`. The labels come from the existing auth labels.
- `open_sse`:
  1. Builds a GET to `spec.full_url()` with `stream_headers`, `Accept: text/event-stream` (unless set), `Cache-Control: no-cache`, and `Last-Event-ID` when given.
  2. Uses the 2A jar via `cookie_provider`.
  3. Spawns on `runtime::shared()` and keeps the `AbortHandle`.
  4. A non-2xx response → `Error("Server answered <status>: <first 2 KB of body>")`, then `Closed`. A missing `text/event-stream` content type → `Error` naming the content type.
  5. Otherwise `Opened`, then `Message { dir: Received, event, id, text: data }` per parsed event. The end of stream → `Closed { code: None, reason: "Server closed the stream" }`.
  6. `StreamCommand::Close` ends the task.
- If no runtime is available, the session returns `Err("Could not start the background runtime")`.

- [ ] **Step 1: Write failing tests**, with a std `TcpListener` server thread writing the raw HTTP response, as in `http_send.rs:598`:
  - `sse_session_delivers_events`: the server writes headers, then `event: a\ndata: 1\n\ndata: 2\n\n`, and closes → events `Opened`, `Message(a, "1")`, `Message(None, "2")`, `Closed`.
  - `sse_non_2xx_is_error`.
  - `sse_wrong_content_type_is_error`.
  - `sse_is_not_cut_by_request_timeout`: settings `timeout_secs = 1`; the server sends one event, sleeps 2 s, sends another → both arrive, with no error.
  - `last_event_id_header_is_sent`.
  - `unsupported_auth_fails_before_connect`: Digest → `open_sse` returns `Err`, and the server sees no connection.
  - `dropping_handle_closes_connection`: the server detects EOF on a read within 2 s of the drop.
- [ ] **Step 2:** `cargo test --lib http_stream` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http-stream): SSE sessions on the shared runtime`.

### Task 4: WebSocket sessions

**Files:**
- Modify: `Cargo.toml` (`tokio-tungstenite` without `optional = true`; `collab = ["dep:yrs"]`; `native-tls = "0.2"`), `src/http_stream/mod.rs`
- Test: `src/http_stream/mod.rs`

**Interfaces:**
- Produces: `pub fn open_websocket(ctx: &SendContext, spec: RequestSpec) -> Result<StreamHandle, String>`.
- Connection setup:
  - **Request.** `tokio_tungstenite::tungstenite::client::IntoClientRequest` on `normalize_ws_url(&spec.full_url())`. Add the `stream_headers`, plus a `Cookie` header from `ctx.jar` (`reqwest::cookie::CookieStore::cookies(&url)`) when present.
  - **TLS.** When `ctx.settings.tls_choice(host).verify == false`, use `Connector::NativeTls(native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).build()?)`; otherwise `None`.
  - **Proxy and client certificates** do not apply to WebSocket. The session ignores them; the UI shows a static note when a proxy is enabled (Task 5).
  - **Connect.** `connect_async_tls_with_config(request, None, false, connector)`, wrapped in `tokio::time::timeout(connect_timeout)`.
- Session loop: `tokio::select!` over the socket and the commands.
  - **Incoming frames.**
    - `Text` → `Message { dir: Received, text }`;
    - `Binary(b)` → `Message { text: hex preview of the first 64 bytes, binary_len: Some(len) }`;
    - `Ping`/`Pong` are not logged (tungstenite answers pings);
    - `Close(frame)` → `Closed { code, reason }`.
  - **Commands.**
    - `SendText(s)` → send, then log `Message { dir: Sent }`;
    - `Ping` → a ping frame;
    - `Close` → a close frame with code 1000, then wait at most 2 s for the close reply.
  - **Errors** → `Error(e)`, then `Closed`.
- A handshake rejection with an HTTP status gives `Error("Server rejected the WebSocket upgrade: <status>")`.

- [ ] **Step 1: Write failing tests.** The echo server runs on the shared runtime: a `tokio::net::TcpListener` plus `tokio_tungstenite::accept_async`, echoing text.
  - `websocket_echo_roundtrip`: open, `SendText("hi")` → `Message(Sent, "hi")` then `Message(Received, "hi")`.
  - `websocket_close_reports_code`: `Close` → `Closed { code: Some(1000) }`.
  - `websocket_headers_and_auth_are_sent`: the server uses `accept_hdr_async` and captures the `Authorization: Bearer T` and `X-A: 1` headers.
  - `websocket_upgrade_rejected_reports_status`: a plain HTTP server answering 401.
  - `dropping_handle_closes_connection` (WebSocket variant).
  - Build: `cargo clippy --all-targets -- -D warnings` (without `collab`) compiles the WebSocket code, and `cargo clippy --all-targets --features collab -- -D warnings` stays clean (`crdt_editor.rs` unchanged).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo tree -i tokio-tungstenite` shows one version.
- [ ] **Step 5:** Commit `feat(http-stream): WebSocket sessions`.

### Task 5: Stream panel UI, commands and docs

**Files:**
- Create: `src/window_egui/http_stream_ui.rs`
- Modify:
  - `src/models/structs.rs`: `HttpClientState` transient `stream: StreamUiState`, `#[serde(skip)]`;
  - `src/http_client.rs`: `render_http_client` :111-216 polls and routes stream kinds to the new panel; `render_request_panel` :1937 hides Body for WebSocket and SSE and adds a "Message" tab for WebSocket; `trigger_send` :1497; Cmd+Enter :165;
  - `src/session_restore.rs`: `redact_http_state` :186 resets `stream`;
  - `src/http_collection.rs`: `apply_saved_request` :914 drops the handle;
  - `src/window_egui/app_menu.rs`; `src/editor.rs`: `create_new_http_tab` :175 gets a kind parameter, or a sibling `create_new_stream_tab`;
  - `docs/HTTP_API_REPOSITORY.md` (section "WebSocket and Server-Sent Events"), `docs/WHATS_NEW.md`, roadmap §3.2 item 7 (mark done; gRPC deferred).
- Test: `src/window_egui/http_stream_ui.rs`, `src/http_client.rs`, `app_menu` tests

**Interfaces:**
- Produces:
  ```rust
  pub const MAX_LOG: usize = 2_000;
  pub const MAX_DRAIN_PER_FRAME: usize = 500;
  #[derive(Default)]
  pub(crate) struct StreamUiState {
      pub handle: Option<StreamHandle>, pub status: StreamStatus, pub log: std::collections::VecDeque<StreamEvent>,
      pub dropped: usize, pub filter: String, pub composer: String, pub autoscroll: bool,
      pub last_event_id: Option<String>, pub prod_confirmed: bool,
  }
  #[derive(Clone, Debug, Default, PartialEq)] pub(crate) enum StreamStatus { #[default] Idle, Connecting, Open, Closed(String), Failed(String) }
  pub(crate) fn drain(state: &mut StreamUiState) -> usize;                    // maks MAX_DRAIN_PER_FRAME, cap MAX_LOG
  pub(crate) fn connect(state: &mut HttpClientState, ctx: &SendContext);     // lewat konfirmasi Production
  pub(crate) fn render_stream_panel(ui: &mut egui::Ui, state: &mut HttpClientState, toasts: &mut ToastManager);
  ```
- **URL bar button.** For stream kinds, Send becomes "Connect" (`ICON_LINK`) while idle and "Disconnect" (`ICON_CANCEL`) while open. Cmd+Enter does this: in the composer with an open WebSocket it sends the message; otherwise it connects.
- **Production confirmation.** Connecting when `resolved_env.is_production()` sets `pending_prod_confirm`. This reuses `render_prod_confirm_dialog` (:1462), whose Confirm calls `connect`. Messages on an open connection never ask; `prod_confirmed` lasts for the connection.
- **Panel layout.**
  - Status pill: Connecting (Info), Open (Success), Closed (Muted), Failed (Danger).
  - Filter field, "Clear Log" (`ICON_DELETE_SWEEP`) and an "Auto-scroll" toggle.
  - The log is a virtualized list (`ScrollArea::show_rows`). Each row shows a direction icon (`ICON_ARROW_UPWARD` sent, `ICON_ARROW_DOWNWARD` received), a time `HH:MM:SS.mmm`, the event name or id for SSE, a one-line preview and a size. Clicking a row expands it in a code view (JSON pretty when it parses), with "Copy".
  - "N older messages dropped" when `dropped > 0`.
- **SSE.** After `Closed`, a "Reconnect" button (`ICON_SYNC`) passes `last_event_id`.
- **WebSocket "Message" tab.** A composer code view (Plain/JSON toggle) and a "Send" button (`ICON_SEND`, disabled unless Open).
- **Proxy note.** When `ctx.settings.proxy.enabled`, the request panel shows `Tone::Muted` "Proxy settings do not apply to WebSocket connections."
- **Lifecycle.** The handle drops when the tab closes (the state is dropped), when the kind changes, in `apply_saved_request`, and when the session snapshot is redacted.
- **Menus.** Tools → "New WebSocket Request" (`"HTTP: New WebSocket Request"`), "New Server-Sent Events Request" (`"HTTP: New SSE Request"`), and "Disconnect Stream" (`"HTTP: Disconnect Stream"`, which acts on the focused tab).

- [ ] **Step 1: Write failing tests:**
  - `log_is_capped_and_counts_dropped`: fill the channel with 2,600 events and run `drain` until empty → `log.len() == 2000`, `dropped == 600`. The first call drains at most 500.
  - `production_connect_needs_confirmation` (`http_client.rs`): the state resolves to a Production env; `trigger_send` on a WebSocket kind → `pending_prod_confirm` is set, and `stream.handle` is `None`.
  - `apply_saved_request_drops_stream`.
  - `new_stream_commands_open_tabs_with_kind`, with the three keys in `NEW_COMMANDS`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement and write the docs. State the limits:
  - no proxy or client certificate for WebSocket;
  - handshake auth types are unsupported;
  - logs are not saved;
  - gRPC comes in its own plan.
- [ ] **Step 4:** → PASS. Full gates: both clippy runs, `cargo fmt --all --check`, `cargo test`, and the UI tests.
- [ ] **Step 5:** Manual check:
  - WebSocket against `wss://echo.websocket.org` (or a local `websocat -s 8080`): connect, send, get the echo, disconnect, close the tab while connected.
  - SSE against a local `python3 -m http.server`-style script that streams events, or `https://sse.dev/test`.

  Take a screenshot with a temporary example and a scratch `HOME`/`TABULAR_DATA_DIR`, then delete the example.
- [ ] **Step 6:** Commit `feat(http): WebSocket and SSE panels`. Merge into local `main`.

## Out of scope (and why)

- **gRPC (with reflection).** See the decision above; it gets its own plan.
- **Binary WebSocket messages from the composer.** Receiving binary is shown. Sending binary needs a hex or file composer; add it when asked.
- **Socket.IO / STOMP / graphql-ws sub-protocols.** These are protocol layers over WebSocket. graphql-ws is the natural follow-up to Wave 2F.
- **Saving message logs to disk or the session.** They can hold tokens and personal data; they stay in memory.
