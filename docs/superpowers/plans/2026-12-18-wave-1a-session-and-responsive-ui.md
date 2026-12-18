# Wave 1A: Session Restore for Every Tab Kind and No Network Waits on the UI Thread

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Reopening Tabular brings back every tab that can be rebuilt. No remote database or network call runs on the UI thread. A test stops new `block_on` calls from creeping back in.

**Architecture:**
- **Session file.** `session.json` moves to version 2. Each tab gets a `kind` descriptor that is cheap to build from the tab. Both `snapshot` and `live_fingerprint` are derived from that one descriptor function, so they cannot drift apart.
- **Restore.** The restore step dispatches each kind to the existing opener. A tab whose target is gone is skipped and named in a toast.
- **Background work.** A small `ui_tasks` module on `Tabular` runs a future on the shared runtime and applies a `FnOnce(&mut Tabular, T)` on the UI thread the next frame. Every converted call site uses it. Each one applies its result by tab id and target, never by the active index.

**Tech Stack:** Rust 2024, eframe/egui, tokio (`crate::runtime`), serde_json.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.1 (Wave 1, items "session restore" and "no block_on on the UI thread"). The `block_on` inventory comes from the Wave 1A exploration and is summarised in Task 3-6.

## Global Constraints

- Code comments in Bahasa Indonesia; UI strings in English (`tests/ui_english_strings.rs`).
- Icons via `egui_icons::icons::ICON_*`, never emoji (`tests/ui_glyph_coverage.rs`).
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all --check` clean; format with `rustfmt --edition 2024 <file>`.
- One tokio runtime: `crate::runtime` / `Tabular::get_runtime()`; never `Runtime::new`.
- No network or DB call from a render path; results are applied on the UI thread from a channel.
- Never serialize `ConnectionConfig` into `session.json`. Never write HTTP credentials (bearer token, basic password, API key value, `HttpAuthExtra::secret_fields_mut`) into `session.json`.
- Never report a failed action as success; errors go to `toasts.error`.
- Old `session.json` files (version 1) must still restore.

## Review Focus

1. **A target vanishes between sessions.** A connection, saved compare, suite or project is deleted before restart. The tab is skipped and named in one toast, and no blank or broken tab is created. Test: `restore_skips_missing_targets_and_names_them` (Task 2).
2. **The user switches tabs while a background result is in flight.** A Redis preview, Mongo sample or drop result must land in the tab it was started for, or be dropped if that tab is closed. It must never land in whichever tab is now active. Tests: `redis_preview_lands_in_origin_tab_only` (Task 4) and `mongo_sample_ignored_when_tab_closed` (Task 5).
3. **The user double-clicks Drop Database.** A second drop for the same `(conn, db)` while one is running is ignored. Test: `second_drop_while_running_is_ignored` (Task 3).
4. **An ad-hoc HTTP draft contains a token.** The token never appears in `session.json`. If the draft came from a saved collection request, its credentials come back from the collection. Tests: `http_draft_never_writes_credentials` (Task 1) and `restored_draft_takes_credentials_from_its_saved_request` (Task 2).
5. **A version-1 session file from the previous release.** Query and File Viewer tabs restore exactly as before. Test: `version_1_session_still_restores_query_and_viewer_tabs` (Task 1).

---

### Task 1: Session model v2 with one tab descriptor

**Files:**
- Modify: `src/session_restore.rs`
- Modify: `src/models/enums.rs` (`DbaMonitorTab`: add `Serialize, Deserialize`)
- Modify: `src/user_manager.rs` (`UserManagerTab`: add `Serialize, Deserialize`)

**Interfaces:**
- Produces:
  ```rust
  const SESSION_VERSION: u32 = 2; // load() accepts 1 and 2
  #[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
  #[serde(tag = "type", rename_all = "snake_case")]
  pub enum SessionTabKind {
      HttpConnection { connection_id: i64 },
      HttpDraft { state: Box<HttpClientState>, had_secrets: bool },
      Redis { connection_id: i64 },
      Diagram { connection_id: i64, database: String, focus_table: Option<String> },
      DbaMonitor { connection_id: i64, tab: DbaMonitorTab },
      UserManager { connection_id: i64, tab: UserManagerTab },
      GitGraph { repo_key: String },
      Compare { saved_id: i64 },
      IntegrationTest { suite_id: String },
      SecurityAudit { project_id: String },
  }
  // SessionTab gains: #[serde(default, skip_serializing_if = "Option::is_none")] pub kind: Option<SessionTabKind>
  // kind None + viewer false = query tab; viewer true = file viewer (v1 layout kept).
  fn session_tab(tabular: &Tabular, index: usize) -> Option<SessionTab>; // the single descriptor
  pub(crate) fn redact_http_state(state: &HttpClientState) -> (HttpClientState, bool); // (copy without credentials and response, had_secrets)
  ```
- `snapshot()` = `session_tab` over every index. `live_fingerprint()` hashes `serde_json::to_string(&session_tab(..))` per tab, but the query `content` is hashed by reference so large drafts are never copied. The `#[cfg(test)] fingerprint` and the old manual mirror are deleted.
- Not restored: table-browse tabs, and Git FileDiff/Commit/MergeRequest tabs (they show remote, transient data).
- HTTP mapping: a tab with `connection_id` Some becomes `HttpConnection`, because its state is already saved by `save_http_state`. Any other HTTP tab becomes `HttpDraft`.
- `redact_http_state` empties `bearer_token`, `basic_pass`, `api_key_value` and every `auth.secret_fields_mut()` value, plus the `response_*` fields. It sets `is_loading = false`. `had_secrets` is true if any credential was non-empty.

- [ ] **Step 1: Write failing tests** (in the `#[cfg(test)]` module):
  - `version_1_session_still_restores_query_and_viewer_tabs`: parse a literal v1 JSON with one query tab and one `"viewer": true` tab through `parse_session(&str) -> Option<SessionSnapshot>` (the pure half of `load`). Assert `Some`, 2 tabs, and `kind == None` on both.
  - `http_draft_never_writes_credentials`: a state with `bearer_token="tok-123"`, `basic_pass="pw-9"`, `api_key_value="key-7"` and `response_body="secret-body"`. Run `redact_http_state`, then serialize a `SessionTab` with `kind: Some(HttpDraft{..})`. Assert the JSON contains none of `tok-123`, `pw-9`, `key-7`, `secret-body`, and that `had_secrets == true`.
  - `every_special_tab_kind_roundtrips`: a JSON roundtrip of one `SessionTab` per `SessionTabKind` variant comes back equal.
  - `snapshot_and_fingerprint_follow_the_same_tabs`: build a `Tabular::default()` and add a diagram tab (`diagram_state = Some(Default)`, connection 7, db "shop"). Assert `snapshot` contains a `Diagram { connection_id: 7, database: "shop", .. }`. Change the diagram tab's database name and assert `live_fingerprint` changes.
- [ ] **Step 2:** `cargo test --lib session_restore` → FAIL (types missing).
- [ ] **Step 3:** Implement as in Interfaces. `load()` calls `parse_session`, which accepts `version` 1 or 2.
- [ ] **Step 4:** `cargo test --lib session_restore` → PASS.
- [ ] **Step 5:** Commit `feat(session): describe every tab kind in session.json v2`.

### Task 2: Restore every kind through the existing openers

**Files:**
- Modify: `src/session_restore.rs` (`restore_on_startup(tabular, ctx)`; caller in `src/window_egui/app_impl.rs:5503` passes `ctx`)
- Modify: `src/window_egui/sidebar_tree.rs` (move the body of `for connection_id in connection_click_requests` into `pub(crate) fn open_connection_tab(&mut self, connection_id: i64)`; the loop calls it)
- Modify: `src/window_egui/security_audit_ui.rs` (`pub fn open_for_project(t: &mut Tabular, ctx: &egui::Context, project_id: &str) -> bool`; `open_for_active_project` delegates to it)

**Interfaces:**
- Consumes: `SessionTabKind`, `redact_http_state` (Task 1).
- Produces: `fn restore_tab(t: &mut Tabular, ctx: &egui::Context, saved: &SessionTab) -> bool` (false = skipped); `fn restore_saved_credentials(state: &mut HttpClientState, workspaces: &[HttpWorkspace])` (when `state.saved_request_id` names a request found by `http_collection::find_request`, copy its credential fields into empty credential fields of `state`).
- Openers per kind:
  - `HttpConnection` / `Redis` → `open_connection_tab`.
  - `HttpDraft` → `editor::create_new_http_tab(t, title, None)`, then set the state, then `restore_saved_credentials`.
  - `Diagram` → `open_database_diagram`, or `open_table_focus_diagram` when `focus_table` is Some.
  - `DbaMonitor` → `editor::open_dba_monitor_tab`.
  - `UserManager` → `editor::open_user_manager_tab`.
  - `GitGraph` → `git_graph_jobs::open_graph`.
  - `Compare` → `multi_compare_ui::open_saved`.
  - `IntegrationTest` → `integration_test_ui::open_suite`.
  - `SecurityAudit` → `open_for_project`.
- A kind is "missing" when:
  - its connection id is not in `t.connections`;
  - `open_saved`/`open_suite`/`open_for_project` did not add a tab (compare `query_tabs.len()` before and after);
  - or a Git Graph's repo key is not in the Git repo list.
- Skipped titles go into one toast: `"Could not reopen {n} tab(s) from your last session: {titles}"` (titles joined with ", ", at most 5, then "…"). `is_pinned` is reapplied to the tab each opener created.
- If any restored draft had `had_secrets` and its credentials were not recovered, show an info toast: `"Credentials in restored HTTP drafts were not saved; enter them again."`

- [ ] **Step 1: Write failing tests:**
  - `restore_skips_missing_targets_and_names_them`: point `config::override_data_dir` at a temp dir and write a v2 session with a `DbaMonitor{connection_id: 999}` tab titled "Monitor: gone" plus one query tab. Run `restore_tab` for each entry on `Tabular::default()`. Assert it returns false for the monitor tab, `query_tabs.len() == 1`, and the toast text contains "Monitor: gone".
  - `restored_draft_takes_credentials_from_its_saved_request`: `yaak_workspaces` holds a request with `bearer_token="tok-1"`. A redacted draft has that `saved_request_id`. After `restore_saved_credentials`, `bearer_token == "tok-1"`.
  - `http_draft_restores_url_and_body`: restore an `HttpDraft` with url `https://x.test/a` and body `{"a":1}`. Assert the new tab has an `http_client_state` with the same url and body.
- [ ] **Step 2:** `cargo test --lib session_restore` → FAIL.
- [ ] **Step 3:** Implement `restore_tab`, `restore_saved_credentials`, `open_connection_tab`, `open_for_project`. Then call `restore_tab` from the `restore_on_startup` loop in place of the current branch.
- [ ] **Step 4:** `cargo test --lib session_restore` → PASS; `cargo check` clean.
- [ ] **Step 5:** Commit `feat(session): reopen HTTP, Redis, diagram, monitor, git graph, compare, test and audit tabs`.

### Task 3: `ui_tasks` helper and Drop Database off the UI thread

**Files:**
- Create: `src/window_egui/ui_tasks.rs` (register in `src/window_egui/mod.rs`; field `pub(crate) ui_tasks: ui_tasks::UiTasks` on `Tabular`, initialised in `init.rs`/Default)
- Modify: `src/window_egui/app_impl.rs` (`process_background_results` calls `self.poll_ui_tasks()`)
- Modify: `src/window_egui/render_dialogs.rs` (`execute_drop_database`)
- Modify: `src/driver_mongodb.rs` (`pub async fn drop_database_with_client(client: mongodb::Client, database_name: &str) -> Result<(), String>`; the old `drop_database` is removed when it has no other caller)

**Interfaces:**
- Produces:
  ```rust
  type Apply = Box<dyn FnOnce(&mut Tabular) + Send>;
  #[derive(Default)] pub(crate) struct UiTasks { channel: Option<(mpsc::Sender<Apply>, mpsc::Receiver<Apply>)>, running: HashSet<String> }
  impl Tabular {
      /// Jalankan `fut` di runtime bersama; `then` dijalankan di thread UI pada frame berikutnya.
      pub(crate) fn spawn_then<T, F, C>(&mut self, fut: F, then: C)
      where T: Send + 'static, F: Future<Output = T> + Send + 'static, C: FnOnce(&mut Tabular, T) + Send + 'static;
      /// Seperti spawn_then, tetapi ditolak (false) bila `key` masih berjalan.
      pub(crate) fn spawn_then_once<T, F, C>(&mut self, key: String, fut: F, then: C) -> bool;
      pub(crate) fn ui_task_running(&self, key: &str) -> bool;
      pub(crate) fn poll_ui_tasks(&mut self);
      /// Pool yang sudah ada (direct atau shared), atau pool baru dari config di dalam task.
      pub(crate) fn pool_source(&self, connection_id: i64) -> Option<PoolSource>;
  }
  pub(crate) struct PoolSource { conn: ConnectionConfig, direct: Option<DatabasePool>, shared: Arc<Mutex<HashMap<i64, DatabasePool>>> }
  impl PoolSource { pub(crate) async fn pool(self) -> Result<DatabasePool, String>; } // direct → shared → create_connection_pool_for_config
  ```
  The task sends its `Apply` and calls `result_wake_hook()`. `spawn_then_once` removes `key` from `running` inside the applied closure.
- Drop Database:
  - PostgreSQL calls `driver_postgres::drop_database(&config, db)` inside the task. MongoDB uses `PoolSource::pool` and then `drop_database_with_client`. Both go through `spawn_then_once(format!("drop-db:{conn}:{db}"), ..)`.
  - The success and failure handling (tree removal, cache clear, toasts) moves into `then` unchanged.
  - On start, show an info toast `"Dropping database '{db}'…"`. If the drop is already running, show `"Database '{db}' is already being dropped."`.

- [ ] **Step 1: Write failing tests** in `ui_tasks.rs`:
  - `spawn_then_applies_result_on_poll`: `Tabular::default()` with the shared runtime. `spawn_then(async { 41 + 1 }, |t, v| t.query_message = v.to_string())`. Poll in a loop for up to 2s with 10ms sleeps. Assert `query_message == "42"`.
  - `second_drop_while_running_is_ignored`: `spawn_then_once("k", pending_until_notified, ..)` returns true. A second call with the same key returns false. After the first one completes and is polled, `ui_task_running("k") == false`.
- [ ] **Step 2:** `cargo test --lib window_egui::ui_tasks` → FAIL.
- [ ] **Step 3:** Implement `ui_tasks.rs`, the poll hook and `execute_drop_database`.
- [ ] **Step 4:** `cargo test --lib window_egui::ui_tasks` → PASS; `cargo check` clean.
- [ ] **Step 5:** Commit `feat(ui): run Drop Database in the background through ui_tasks`.

### Task 4: Redis key previews off the UI thread

**Files:**
- Modify: `src/driver_redis.rs`. Split into `pub(crate) async fn redis_key_pretty_json_async(connection: ConnectionConfig, database_name: String, key_name: String, key_type: String) -> Result<String, String>` and `pub(crate) async fn redis_browser_preview_async(connection: ConnectionConfig, database_name: String, key_name: String, key_type: String) -> Result<RedisBrowserPreview, String>`. The cache read stays on the UI thread before spawning. The cache write happens in `then`, through the existing cache function that `fetch_redis_browser_preview` uses. The two blocking functions are deleted.
- Modify: `src/window_egui/sidebar_tree.rs` (~1133: Redis key click)
- Modify: `src/window_egui/app_impl.rs` (~2967: `RedisBrowserAction::SelectKey`)

**Interfaces:**
- Consumes: `spawn_then` (Task 3).
- Sidebar click:
  - The tab is created at once with the content `"Loading key {key}…"`, and its `QueryTab::id` is captured.
  - `then` finds the tab by id. If the tab is gone, the result is dropped. Otherwise the result goes into `content`, or into `editor.text` when the tab is active. The error JSON shape is unchanged.
- Browser select:
  - `state.selected_key = Some(key)` and `state.preview_loading = true` (new `#[serde(skip)]` field on `RedisBrowserState`) are set at once.
  - `then` applies the result only if the tab with that id still has `selected_key == Some(key)`.
  - The renderer shows a spinner while `preview_loading` is true.

- [ ] **Step 1: Write failing test** `redis_preview_lands_in_origin_tab_only`. The pure function `apply_redis_preview(t: &mut Tabular, tab_id: usize, key: &str, result: Result<RedisBrowserPreview, String>)` writes into the tab with `tab_id` when that tab's `selected_key` matches. It does nothing to the active tab when the ids differ, or when `selected_key` has moved on to another key.
- [ ] **Step 2:** `cargo test --lib redis` → FAIL.
- [ ] **Step 3:** Implement the async functions, `apply_redis_preview`, and both call sites.
- [ ] **Step 4:** `cargo test --lib redis` → PASS.
- [ ] **Step 5:** Commit `fix(redis): load key previews in the background`.

### Task 5: MongoDB collection sample and diagram link dialog off the UI thread

**Files:**
- Modify: `src/driver_mongodb.rs` (`pub async fn sample_collection_documents_with_client(client: mongodb::Client, database_name: String, collection_name: String, limit: i64) -> Option<(Vec<String>, Vec<Vec<String>>)>`; the blocking `sample_collection_documents` is deleted)
- Modify: `src/window_egui/sidebar_tree.rs` (~1265)
- Modify: `src/window_egui/diagram.rs` (`databases_for_link_dialog` ~1492, caller ~1637)

**Interfaces:**
- Consumes: `spawn_then`, `spawn_then_once`, `PoolSource` (Task 3).
- Mongo:
  - The tab is created at once with `current_table_name = "Loading {collection}…"`, and its id is captured.
  - `then` → `apply_mongo_sample(t, tab_id, title, result)`.
  - If that tab is active, it fills `current_table_*` and the tab's `result_*` fields as the old code did. If the tab is in the background, only the tab's `result_*` fields are filled. If the tab is gone, nothing happens.
  - A `None` result gives `toasts.error("Could not load documents from '{collection}'")`.
- Diagram link dialog:
  - `databases_for_link_dialog` no longer fetches. With no cache, or when `force` is set, it starts `spawn_then_once(format!("link-dbs:{conn}"), timeout(10s, fetch))`. The future calls a headless fetch with the `PoolSource` pool: `connection::metadata::fetch_databases_with_pool(conn: &ConnectionConfig, pool: DatabasePool) -> Option<Vec<String>>`. Extract that from `fetch_databases_from_connection_async`, so the existing async function calls it.
  - `then` writes the list into `self.database_cache` and repaints.
  - While the fetch runs, the dialog shows `"Loading databases…"`.
  - The timeout keeps the warning toast `"Loading the database list timed out (10s)"`.

- [ ] **Step 1: Write failing tests:**
  - `mongo_sample_ignored_when_tab_closed`: call `apply_mongo_sample` with a tab id that does not exist. The active tab's `result_rows` and `current_table_data` stay unchanged.
  - `mongo_sample_fills_background_tab_without_touching_active_grid`: the target tab is not active. Its `result_rows` are filled and `current_table_data` stays unchanged.
- [ ] **Step 2:** `cargo test --lib mongo` → FAIL.
- [ ] **Step 3:** Implement both conversions.
- [ ] **Step 4:** `cargo test --lib mongo` → PASS; `cargo test --lib diagram` → PASS.
- [ ] **Step 5:** Commit `fix(mongo,diagram): load collection samples and link-dialog databases in the background`.

### Task 6: Tree loaders: plugin tables, partitions, and dead index-name code

**Files:**
- Modify: `src/window_egui/folder_fetch_jobs.rs`. Add `FolderFetchPlan::PluginTables`. `run_plan` runs the plugin `list_schemas`/`list_tables` from the direct/shared pool inside `tokio::task::spawn_blocking`, and returns names already qualified the way `plugin_tree.rs` qualifies them today.
- Modify: `src/window_egui/plugin_tree.rs` (`load_folder_content` cache miss → `self.folder_fetch(.., FolderFetchPlan::PluginTables, force)` + `folder_fetch_children`; both `block_on`s removed)
- Modify: `src/window_egui/schema_actions.rs`. `load_partitions_folder` reads `self.partition_results: HashMap<(i64, String, String), Result<Vec<catalog::Partition>, String>>` (new field). On a miss it starts `spawn_then_once(format!("partitions:{conn}:{db}:{table}"), ..)` with `run_in_database` and a 10s timeout, and shows the `Loading…` placeholder. `then` stores the result and marks matching Partitions folders `is_loaded = false` so the next frame rebuilds them. An error becomes a `"Failed to load partitions: {e}"` node. `run_schema_sql_blocking` is deleted if it has no other caller.
- Modify: `src/window_egui/tree_loader.rs` (delete `fetch_index_names_for_table` and `fetch_index_names_live`: no callers)

**Interfaces:**
- Consumes: `folder_fetch`, `folder_fetch_children` (existing), `spawn_then_once` (Task 3).
- Produces: `fn partition_children(conn_id: i64, database: Option<String>, result: &Result<Vec<catalog::Partition>, String>) -> Vec<TreeNode>` (pure; `"(not partitioned)"` for empty, a failure node for `Err`).

- [ ] **Step 1: Write failing tests:**
  - `partition_children_shows_failure_node`: `Err("boom")` → one node labelled `"Failed to load partitions: boom"`.
  - `partition_children_empty_is_not_partitioned`: `Ok(vec![])` → one node labelled `"(not partitioned)"`.
- [ ] **Step 2:** `cargo test --lib schema_actions` → FAIL.
- [ ] **Step 3:** Implement the three changes.
- [ ] **Step 4:** `cargo test --lib schema_actions` and `cargo test --lib tree_loader` → PASS; `cargo check` clean.
- [ ] **Step 5:** Commit `fix(tree): load plugin tables and partitions in the background; drop dead index fetch`.

### Task 7: `block_on` ratchet guard and docs

**Files:**
- Create: `tests/no_block_on_in_ui.rs`, `tests/block_on_baseline.txt`
- Modify: `AGENTS.md` (Conventions: one line about the guard), `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` (mark 1A done)

**Interfaces:**
- The test scans `src/` recursively, using the same shape as `tests/ui_english_strings.rs`: stop at `#[cfg(test)]` and skip comment lines. It counts lines that contain `block_on(` in each file.
- `block_on_baseline.txt` has one `path count` line per file, sorted, with `#` comments allowed. It is generated once after Task 6 from the scan itself.
- The test fails when:
  - a file's count is above its baseline: `"{path}: {n} block_on calls (baseline {b}). Run the work with spawn_then / a background job instead."`;
  - a file is missing from the baseline;
  - a file's count is below its baseline: `"{path}: baseline is {b} but only {n} remain; lower the baseline."`.
- The baseline file header comments name the accepted remaining classes:
  - local SQLite cache and config reads;
  - calls already on worker threads;
  - the grid-save primary-key lookup (8s timeout, memoised, explicit user action);
  - tree fallbacks used only when `folder_fetch` returns `Unavailable`;
  - the local SQLite file driver.

- [ ] **Step 1:** Write the test with an empty baseline → run `cargo test --test no_block_on_in_ui` → FAIL listing every file.
- [ ] **Step 2:** Fill `block_on_baseline.txt` from that output, with the header comments.
- [ ] **Step 3:** `cargo test --test no_block_on_in_ui` → PASS. Add `block_on(` to one scanned file temporarily → FAIL naming that file; revert.
- [ ] **Step 4:** Full gates: `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` → all pass.
- [ ] **Step 5:** Commit `test: ratchet block_on calls so UI-thread waits cannot grow`.
