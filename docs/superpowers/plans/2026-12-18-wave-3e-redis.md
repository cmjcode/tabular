# Wave 3E: Redis Editing, Streams and Pub/Sub

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the Redis browser writable and fill in the missing views:
- edit values per type (string, hash, list, set, sorted set);
- set or remove a TTL, delete keys and rename keys;
- preview streams;
- monitor Pub/Sub channels;
- let the editor run any Redis command, including quoted arguments.

Every write passes `connection_safety::assess`.

**Architecture:** One headless module, `src/redis_ops.rs`, holds:
- a tokenizer;
- a typed edit model (`RedisEdit` → argv);
- result formatting from `redis::Value`;
- the stream and Pub/Sub helpers.

The editor executor (`execute_redis_query_job`, execute.rs:2350) today supports only GET, KEYS, SCAN, INFO and HGETALL. It will run any tokenized command. The browser (`src/redis_browser.rs`) gains edit actions that become `RedisEdit` values. These are classified through the rendered command text, so they hit the same Safety rules as typed commands. Pub/Sub runs in its own tab on a dedicated `redis::aio::PubSub` connection, owned by a background task with a stop handle.

**Tech Stack:** Rust 2024, `redis` 1.7.1 (`tokio-comp`, `connection-manager`; `Client::get_async_pubsub`), egui 0.36.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 2 ("Redis: edit nilai per tipe, TTL, hapus/rename key, pub/sub monitor, preview stream"). Gap §2.1 row 2 (`src/redis_browser.rs`, `src/driver_redis.rs:725`).

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings and docs are in English. Icons come from `ICON_*`. Spacing and colour come from `style::tokens` / `style::Tone`.
- Every write command, from the editor or the browser, passes `connection_safety::assess(&DatabaseType::Redis, text, mode)`. The text is the argv rendered by `redis_ops::render_command`, one line per command. `classify_redis_command` (classify.rs:488) already marks non-read commands as Write and FLUSH* as Admin.
- Deleting a key uses `style::confirm_dialog`. Rename uses `RENAMENX`, so it never overwrites an existing key; when the target exists the UI says so.
- No network call from render: every Redis call runs in a background job (`spawn_then`, or the existing `BackgroundTask` channel, enums.rs:148-157 and init.rs:1394/1487). No new `block_on`.
- Cluster: commands on a key go through the existing MOVED-retry helpers in `driver_redis.rs` (:43-:339 `retry_on_moved_*`), or a new generic one built on them.
- Pub/Sub never stores more than `PUBSUB_BUFFER = 2000` messages per tab (ring buffer). Each payload is truncated to 64 KiB for display.
- Every new feature gets a menu entry plus palette command (`app_menu.rs`).
- clippy `-D warnings`, rustfmt per file, `cargo test` green.

## Current state (verified on `wave-0`)

- **Editor executor:** execute.rs:2350-2662.
  - It runs the first line only and tokenizes with `split_whitespace` (:2396), so it has no quoting.
  - Supported commands are GET, KEYS (→ SCAN :2316), SCAN, INFO and HGETALL. Everything else gives "Unsupported Redis command" (:2657).
  - Timeouts are `REDIS_COMMAND_TIMEOUT` 10 s (:2290) and `REDIS_SCAN_TIMEOUT` 30 s (:2293).
  - The DB index comes from `pool::redis_manager_for_db` (pool.rs:950).
- **Browser:** `render_redis_browser(ui, &mut RedisBrowserState) -> Option<RedisBrowserAction>` (redis_browser.rs:148), actions at :8 (`Refresh`, `SelectKeyspace`, `SelectKey`, `SearchServer`).
  - State structs are `RedisBrowserKeyEntry` (structs.rs:402), `RedisBrowserPreview` (:410) and `RedisBrowserState` (:421), held on `QueryTab.redis_browser_state` (:2009).
  - Render happens at app_impl.rs:2805-2812, action handling at :2853-2937, and background results at :747-862.
- **Driver:**
  - `open_redis_manager` (driver_redis.rs:201) builds a `redis_client(host, port, username, password, db)`.
  - `create_redis_manager_for_target` (:225) resolves the SSH target via `pool::resolve_connection_target_async`.
  - `redis_browser_preview_async` (:404) and `redis_key_pretty_json_async` (:612) handle previews. Streams return "Stream preview is not implemented yet" (:678).
- **Safety:** the editor goes through `editor::execute_query_with_safety`. `REDIS_READ_COMMANDS` (classify.rs:384) includes XRANGE, XREVRANGE, XLEN and XINFO. SUBSCRIBE/PSUBSCRIBE/PUBLISH appear only in `query_diagnostics/redis.rs:93-95`.
- **Entry points:** opening a Redis connection opens the browser tab (sidebar_tree.rs:128-150). There is no menu entry.

## Review Focus

1. **A value containing spaces or quotes** (`SET greeting "hello world"`, `HSET h f 'it''s'`, `SET k "a\"b"`). The editor sends exactly those bytes, and the browser editor round-trips them. Test: `tokenize_handles_quotes_and_escapes` (Task 1), `render_command_round_trips_through_tokenize` (Task 1).
2. **Rename onto an existing key.** `RENAMENX` returns 0. The UI shows "Key <new> already exists; nothing was renamed", and the browser selection stays on the old key. Test: `rename_reports_existing_target` (Task 3).
3. **Read-only connection.** All browser edit controls are disabled, with the hover text "Read-only connection". If an action is triggered anyway (for example from the palette), `assess` blocks it before any network call. Test: `edit_is_blocked_on_read_only` (Task 3).
4. **Editing a big list or hash** (100 000 elements). The preview loads a page (`LRANGE 0 199`, `HSCAN … COUNT 200`) instead of `LRANGE 0 -1` / `HGETALL` (today :612). The UI never freezes, and edits target an index or field, never a re-write of the whole value. Test: `preview_pages_large_collections` (Task 4).
5. **Pub/Sub tab closed or connection lost.** The subscription task ends and the connection is dropped (no leak). A lost connection shows "Disconnected" with a Reconnect button instead of retrying silently forever. Test: `pubsub_task_stops_on_handle_drop` (Task 6).

---

### Task 1: Tokenizer, command rendering and value formatting

**Files:**
- Create: `src/redis_ops.rs` (`pub mod redis_ops;` in `src/lib.rs` next to `redis_browser` :143)
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  pub fn tokenize(line: &str) -> Result<Vec<String>, String>; // redis-cli rules: "…" with \n \t \" \\ \xHH escapes, '…' with '' only, bare words; unclosed quote → Err
  pub fn render_command(argv: &[String]) -> String;          // quotes an arg when it is empty or has whitespace/quotes/non-printable; inverse of tokenize
  pub fn value_to_table(value: &redis::Value) -> (Vec<String>, Vec<Vec<String>>);
  ```
- `value_to_table` shapes:
  - Nil → `["Value"]` with a NULL cell;
  - Int / Bulk / Simple / Okay → `["Value"]`, one row;
  - Array / Set → `["#", "Value"]`, one row per element;
  - Map → `["Field", "Value"]`;
  - nested values → relaxed JSON in one cell.

  Bulk bytes that are not UTF-8 are shown as `\xHH` escapes. NULL cells use `models::structs::NULL_CELL`.

- [ ] **Step 1: Write failing tests:**
  - `tokenize_handles_quotes_and_escapes`: `SET k "a b\"c"` → `["SET","k","a b\"c"]`; `'it''s'` → `it's`; `"\x41"` → `A`; an unclosed `"` → Err.
  - `render_command_round_trips_through_tokenize`: a property-style loop over a fixed list of tricky strings.
  - `value_to_table_shapes`: one case per variant.
  - `binary_bulk_is_escaped`.
- [ ] **Step 2:** `cargo test --lib redis_ops` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(redis): command tokenizer and value formatting`.

### Task 2: Editor runs any command

**Files:**
- Modify: `src/connection/execute.rs`
  - `execute_redis_query_job` (:2350):
    - keep the KEYS→SCAN special case (:2316) and the INFO table;
    - every other command runs as `redis::cmd(argv[0]).arg(&argv[1..]).query_async::<redis::Value>` with `REDIS_COMMAND_TIMEOUT`, and the result goes through `value_to_table`;
    - multi-line text runs each non-empty line in order (the classifier already works per line) and returns the last result, with `affected_rows = Some(lines)`.
  - Blocking commands (`SUBSCRIBE`, `PSUBSCRIBE`, `MONITOR`, `BLPOP` with timeout 0, `BRPOP 0`, `XREAD BLOCK 0`) are refused with "Use Redis > Pub/Sub Monitor for subscriptions" or "Blocking commands need a timeout".
- Modify: `src/query_diagnostics/redis.rs` (`check` :127: the unclosed-quote error from `tokenize` becomes a diagnostic with an `explain.rs` entry and a docs heading)
- Test: inline (pure dispatcher helper) plus a gated live test `TABULAR_TEST_REDIS_URL` in `src/connection/live_db_tests.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces: `fn refuse_blocking(argv: &[String]) -> Option<&'static str>` (pure, tested).

- [ ] **Step 1: Write failing tests:**
  - `refuse_blocking_commands`;
  - `diagnostic_for_unclosed_quote`;
  - live, gated: `redis_editor_runs_set_get_hset_with_quotes` (`SET "a b" "x y"` then `GET "a b"` → `x y`) and `redis_editor_runs_lines_in_order`.
- [ ] **Step 2:** `cargo test --lib execute::tests::redis query_diagnostics::redis` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Live: `TABULAR_TEST_REDIS_URL=redis://127.0.0.1:6379 cargo test --lib live_db_tests::redis` → PASS.
- [ ] **Step 5:** Commit `feat(redis): run any command from the editor`.

### Task 3: Typed edits with Safety check

**Files:**
- Modify: `src/redis_ops.rs` (edit model), `src/driver_redis.rs` (generic executor using the MOVED-retry pattern)
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub enum RedisEdit {
      SetString { key: String, value: String, keep_ttl: bool },          // SET key value [KEEPTTL]
      HashSet { key: String, field: String, value: String },             // HSET
      HashDelete { key: String, field: String },                         // HDEL
      ListSet { key: String, index: i64, value: String },                // LSET
      ListPush { key: String, value: String, left: bool },               // LPUSH / RPUSH
      ListRemove { key: String, value: String, count: i64 },             // LREM
      SetAdd { key: String, member: String },  SetRemove { key: String, member: String }, // SADD / SREM
      ZAdd { key: String, member: String, score: f64 },  ZRemove { key: String, member: String },
      StreamAdd { key: String, fields: Vec<(String, String)> },          // XADD key * f v …
      StreamDelete { key: String, id: String },                          // XDEL
      Expire { key: String, seconds: i64 },  Persist { key: String },
      Delete { key: String },                                            // UNLINK (non-blocking delete)
      Rename { key: String, new_key: String },                           // RENAMENX
  }
  impl RedisEdit { pub fn argv(&self) -> Vec<String>; pub fn key(&self) -> &str; pub fn is_destructive(&self) -> bool /* Delete, ListRemove count 0 */ }
  pub enum EditOutcome { Done, RenameTargetExists, KeyMissing }
  // driver_redis.rs
  pub(crate) async fn apply_redis_edit(connection: &ConnectionConfig, database_name: &str, edit: &RedisEdit, mode: SafetyMode, confirmed: bool) -> Result<EditOutcome, String>;
  ```
- `apply_redis_edit` steps:
  1. `assess(&Redis, &render_command(&edit.argv()), mode)`. Block → `Err(reason)` always. Confirm without `confirmed` → `Err("needs confirmation")`. The UI shows `confirm_dialog` and calls again with `confirmed = true`. This is the same contract as Wave 3A `apply_statements`.
  2. Run the command with MOVED handling.
  3. `RENAMENX` returning 0 → `RenameTargetExists`. `LSET` "no such key" → `KeyMissing`.

- [ ] **Step 1: Write failing tests:**
  - `argv_per_edit` (one per variant, with exact argv);
  - `edit_is_blocked_on_read_only`, which returns `Err` before any connection (use a `ConnectionConfig` pointing at `127.0.0.1:1` and assert that the error is the Safety reason, not a connect error);
  - gated live tests `rename_reports_existing_target` and `expire_then_persist`.
- [ ] **Step 2:** `cargo test --lib redis_ops driver_redis` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(redis): typed key edits through Safety mode`.

### Task 4: Paged previews (lists, hashes, sets, zsets, streams)

**Files:**
- Modify:
  - `src/driver_redis.rs`: `redis_key_pretty_json_async` (:612) stays for "Copy JSON" of small values. Add `redis_key_page_async`.
  - `src/models/structs.rs`: `RedisBrowserPreview` (:410) gains `pub page: Option<RedisValuePage>`.
- Test: inline (pure parsers of XRANGE/HSCAN replies) and gated live

**Interfaces:**
- Produces:
  ```rust
  pub const PREVIEW_PAGE: usize = 200;
  #[derive(Clone, Debug, Default)]
  pub struct RedisValuePage { pub columns: Vec<String>, pub rows: Vec<Vec<String>>, pub cursor: Option<String> /* next SCAN cursor or last stream id */, pub total: Option<u64> }
  pub(crate) async fn redis_key_page_async(connection: &ConnectionConfig, database_name: &str, key: &str, key_type: &str, cursor: Option<String>) -> Result<RedisValuePage, String>;
  ```
- Commands per type:
  - string: `GETRANGE 0 65535`, column `Value`;
  - list: `LRANGE start start+199` with columns `Index, Value`; the cursor is the next start;
  - hash: `HSCAN cursor COUNT 200` with columns `Field, Value`;
  - set: `SSCAN` with column `Member`;
  - zset: `ZRANGE start start+199 WITHSCORES` with columns `Member, Score`;
  - stream: `XRANGE <after> + COUNT 200`, where `<after>` is `-` the first time and `(<last id>` after that; columns `ID, Fields` (fields as compact JSON); `total` comes from `XLEN`, plus an `XINFO STREAM` summary in `RedisBrowserPreview.length_label`.
- Replaces the "Stream preview is not implemented yet" branch (:678).

- [ ] **Step 1: Write failing tests:**
  - `parse_xrange_reply`;
  - `parse_hscan_reply`;
  - gated live tests `preview_pages_large_collections` (an RPUSH of 1000 items → the first page has 200 rows with `cursor = Some("200")`) and `stream_preview_reads_entries`.
- [ ] **Step 2:** `cargo test --lib driver_redis` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(redis): paged previews including streams`.

### Task 5: Browser UI for editing

**Files:**
- Modify:
  - `src/redis_browser.rs`:
    - the preview pane renders `page` as an editable table: inline edit of value/score, add row, remove row;
    - a string editor (multi-line `TextEdit`, Save/Revert);
    - a TTL field (seconds, Apply, Persist);
    - toolbar buttons Rename… and Delete…;
    - "Load more" when `cursor.is_some()`.
  - `RedisBrowserAction` (:8) gains `Edit(RedisEdit)`, `LoadMore { key }`, `ConfirmEdit(RedisEdit)`.
  - `src/window_egui/app_impl.rs` (action handling :2853-2937):
    - `Edit` → `assess` with `t.connection_safety_mode(conn_id)`;
    - Confirm or destructive → `style::confirm_dialog`;
    - then `spawn_then(apply_redis_edit)`;
    - on `Done` → refresh the preview and the key row (TTL/size).
  - `src/models/structs.rs`: `RedisBrowserState` (:421) gains `pub read_only: bool` (from the Safety mode), `pub pending_confirm: Option<RedisEdit>`, `pub edit_buffer: Option<String>`.
- Test: inline pure helpers in redis_browser.rs

**Interfaces:**
- Consumes: Tasks 3-4.
- Produces: `pub fn edits_for_row_change(key_type: &str, key: &str, before: &[String], after: &[String]) -> Vec<RedisEdit>`. For example, a hash value change gives `[HashSet]`; a hash field rename gives `[HashSet(new), HashDelete(old)]`; a zset score change gives `[ZAdd]`.

- [ ] **Step 1: Write failing tests:** `hash_field_rename_is_set_then_delete`, `zset_score_change_is_zadd`, `list_value_change_is_lset_with_index`, and `read_only_state_disables_edit_actions` (rendering with `read_only = true` through `egui::Context::default()` + `run` yields no `Edit` action after a simulated click; follow the existing UI-test patterns in the repo; if click simulation is impractical, test the `can_edit(&state)` helper instead).
- [ ] **Step 2:** `cargo test --lib redis_browser` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --test ui_english_strings --test ui_glyph_coverage --test no_block_on_in_ui` → PASS.
- [ ] **Step 5:** Manual check against a local Redis:
  - Edit a hash field.
  - Rename a key onto an existing key → message.
  - Set the TTL to 60 → the key row shows the TTL.
  - Delete asks first.
  - On a Read-only connection, the controls are disabled.
- [ ] **Step 6:** Commit `feat(redis): edit values, TTL, rename and delete in the browser`.

### Task 6: Pub/Sub monitor tab

**Files:**
- Create: `src/redis_pubsub.rs` (headless task), `src/window_egui/redis_pubsub_ui.rs`
- Modify:
  - `src/driver_redis.rs`: `pub(crate) async fn open_redis_client(connection, database_name) -> Result<redis::Client, String>`, sharing the target resolution with `create_redis_manager_for_target` :225.
  - `src/models/structs.rs`: `QueryTab.redis_pubsub_state`.
  - `src/window_egui/app_impl.rs`: dispatch.
  - `app_menu.rs`: Database menu `Item("Redis Pub/Sub Monitor", "Redis: Pub/Sub Monitor", None)`. It opens on the selected Redis connection or shows the toast "Select a Redis connection first".
  - The browser toolbar gets a "Pub/Sub" button.
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  pub const PUBSUB_BUFFER: usize = 2000;
  pub struct PubSubMessage { pub at: chrono::DateTime<chrono::Local>, pub channel: String, pub pattern: Option<String>, pub payload: String /* ≤ 64 KiB, utf8-lossy */ }
  pub enum PubSubEvent { Message(PubSubMessage), Subscribed(Vec<String>), Disconnected(String) }
  pub struct PubSubHandle { pub events: std::sync::mpsc::Receiver<PubSubEvent>, commands: tokio::sync::mpsc::UnboundedSender<PubSubCommand>, abort: tokio::task::AbortHandle }
  pub enum PubSubCommand { Subscribe(Vec<String>), PSubscribe(Vec<String>), Unsubscribe(Vec<String>), PUnsubscribe(Vec<String>) }
  pub fn start(client: redis::Client, wake: impl Fn() + Send + 'static) -> PubSubHandle; // crate::runtime::spawn; aborts on Drop of PubSubHandle
  pub struct MessageRing { /* VecDeque, cap PUBSUB_BUFFER */ } impl MessageRing { pub fn push(&mut self, m: PubSubMessage); pub fn len(&self) -> usize; pub fn iter(&self) -> impl Iterator<Item=&PubSubMessage>; }
  ```
- UI:
  - a channel/pattern input with Subscribe;
  - chips for the active subscriptions (click to unsubscribe);
  - Pause (stops UI updates, keeps buffering) and Clear;
  - a filter box;
  - a message table (time, channel, payload preview; click for full payload in a JSON viewer when it parses);
  - Publish: channel + message → `PUBLISH` through `apply`-style `assess` (a Write) on the regular manager, not the subscriber connection.
- Wake: `ctx.request_repaint()` from the task through the `wake` closure.

- [ ] **Step 1: Write failing tests:**
  - `ring_drops_oldest_after_capacity`;
  - `payload_is_truncated_to_64k`;
  - `pubsub_task_stops_on_handle_drop`: start with a `redis::Client` to `127.0.0.1:1` (fails to connect), assert that `Disconnected` arrives, drop the handle, and check that the `AbortHandle` reports finished;
  - gated live `pubsub_receives_published_message`.
- [ ] **Step 2:** `cargo test --lib redis_pubsub` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `NEW_COMMANDS` contains `"Redis: Pub/Sub Monitor"`. `cargo test --lib app_menu` → PASS.
- [ ] **Step 5:** Commit `feat(redis): Pub/Sub monitor tab`.

### Task 7: Docs

**Files:**
- Modify: `docs/USER_GUIDE.md` (Redis section: editing, TTL, rename semantics, streams, Pub/Sub, editor quoting), `docs/WHATS_NEW.md`, `docs/QUERY_DIAGNOSTICS.md` (the new Redis diagnostic heading, if not already added in Task 2).

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs explain` → PASS.
- [ ] **Step 3:** Commit `docs(redis): editing, streams and Pub/Sub`.

---

## Self-review notes

- Spec coverage:
  - edit per type → Tasks 3 and 5;
  - TTL, delete and rename → Tasks 3 and 5;
  - pub/sub monitor → Task 6;
  - stream preview → Task 4.

  The editor's command coverage (Task 2) is the prerequisite that makes the browser's Safety classification and the editor agree.
- Out of scope: Redis Cluster topology view, `MONITOR`, Lua script editor, ACL management.
