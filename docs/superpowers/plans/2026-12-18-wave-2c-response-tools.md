# Wave 2C: Response Tools (History, Diff, JSON Tree, Image and HTML Preview)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The response panel of the REST client gets:
- a history of the last 20 responses per saved request;
- a diff between any two of them, or between one of them and the current response;
- a foldable JSON tree;
- a preview for images, SVG and HTML.

**Architecture:**
- New headless module `src/http_history.rs`. It holds the redacted, capped entries stored at `<data dir>/http_history/<request id>.json`. It is written and read off the UI thread; drafts keep their history in memory only.
- New headless module `src/http_response_diff.rs`. It normalizes JSON (keys sorted recursively, pretty-printed) and reuses `ai_query_fix::line_diff`.
- The JSON tree widget is lifted out of the cell inspector into `src/data_table/json_tree.rs` and used by both.
- Preview reuses `file_viewer::decode` (`decode_image`, `parse_svg`/`rasterize_svg`) on a background thread. HTML opens in the system browser through `url_opener::open_url`, with a text-only view inside the app.

**Tech Stack:** Rust 2024, eframe/egui 0.36, `image` 0.25 and `resvg` (already deps), `serde_json`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.2 item 5 ("Response: riwayat per request, diff dua response, preview HTML dan gambar, folding JSON, rincian waktu (DNS, connect, TLS, TTFB)"). Gap row in §2.2: "Response: riwayat, diff, preview HTML/gambar, folding, rincian waktu, tab cookie" (`src/http_client.rs:2965`). **The timing breakdown and the Cookies tab are in Wave 2A** (`2026-12-18-wave-2a-http-send-core.md`, Tasks 6 and 8).

**Depends on:** Wave 2A Task 1 (`HttpClientResponse` derives `Default` and `Clone`; `HttpClientState.response_bytes`). Start this plan after 2A is merged.

## Findings this plan is based on (verified 2026-12-18 on `wave-0` @ `7520c97`)

- The response view keeps one response per tab:
  - `HttpClientState.response_*` fields (`src/models/structs.rs:191-199`);
  - `apply_response` (`src/http_client.rs:3608-3625`) overwrites them;
  - `execute_request` (:3585-3606) clears them before sending.
- Response tabs are Body / Headers / Raw / AI (`HttpResponseTab`, `structs.rs:79-86`; strip at `http_client.rs:3114-3160`; content at :3187-3230). The Body tab renders `http_client_widgets::render_code_view` (`src/http_client_widgets.rs:231`).
- The JSON tree exists only in the cell inspector:
  - `render_json_node(ui, path, key_name, value, depth, collapsed_paths, search_query, action_copy_text)` (`src/data_table/inspector.rs:818`, private);
  - `collect_all_expandable_paths` (:1061);
  - state fields `json_collapsed_paths`/`json_search_query` in `CellInspectorState` (:79-94).
- A line diff exists: `ai_query_fix::line_diff(old, new) -> Vec<DiffLine { kind: DiffKind::{Same, Removed, Added}, text }>` (`src/ai_query_fix.rs:131-145`). It is LCS-based, with a 4M-cell cap (:17) above which it degrades to "remove all + add all".
- `serde_json` is built with `preserve_order`: `Cargo.lock` shows `indexmap` as a serde_json dependency. Re-serializing a `Value` therefore keeps the server's key order, so the diff must sort keys itself.
- Redaction helpers:
  - `http_tests::redact_headers` (`http_tests.rs:835`);
  - `http_tests::redact_body` (:1634, JSON values of sensitive keys);
  - `http_ai::redact_url` (`http_ai.rs:90`).
- Decoders:
  - `file_viewer::decode::decode_image(bytes) -> Result<(RgbaImage, ImageInfo), _>` (`src/file_viewer/decode.rs:46`, with a pixel cap);
  - `parse_svg` (:122), `rasterize_svg` (:148), `fit_within` (:86).

  Texture upload follows `window_egui/file_viewer_ui.rs:588`.
- `url_opener::open_url(url) -> Result<(), String>` (`src/url_opener.rs:16`) is the one place that opens the browser.
- File ids for stored files: `http_tests::safe_file_id` (`http_tests.rs:543`, private), used for suites.

## Global Constraints

- Branch `roadmap/wave-2c-response-tools` from `main` after 2A is merged; worktree `.worktrees/wave-0`. Merge into local `main` when done. Never `git stash`.
- Comments in Bahasa Indonesia; UI strings in English. Icons from `egui_icons::icons::ICON_*`: `ICON_HISTORY`, `ICON_DIFFERENCE`, `ICON_ACCOUNT_TREE`, `ICON_UNFOLD_MORE`, `ICON_UNFOLD_LESS`, `ICON_IMAGE`, `ICON_OPEN_IN_NEW`, `ICON_DELETE_SWEEP` exist in 0.0.1. Spacing and colours from `style::tokens` / `style::Tone`. "Clear history" confirms through `style::confirm_dialog_with`.
- New user-facing actions: a `MENUS` entry plus `PALETTE_COMMANDS` and `NEW_COMMANDS` (`app_menu.rs:936`). Tab-scoped commands use `split_view::focused_tab_index(t)`.
- `http_history` and `http_response_diff` are headless.
- No file I/O for history on the UI thread: loads and appends run in `Tabular::spawn_then` (`window_egui/ui_tasks.rs:52`) with `tokio::task::spawn_blocking` inside, and results are applied by tab id. Image decoding runs off the UI thread.
- Persisted history never holds secrets in clear:
  - headers go through `redact_headers`;
  - the URL goes through `redact_url`;
  - the body goes through `redact_body` and is capped at 1 MB.

  The live response in the tab is not redacted.
- A failed history write is reported (`toasts.error` or `persist_notice::report`). The entry is not shown as saved.
- Gates per task: both clippy runs, `rustfmt --edition 2024 <files>`, the task's `cargo test --lib <filter>`; full `cargo test` at the end. UI tasks: `cargo test --test ui_glyph_coverage --test ui_english_strings --test ui_design_system`.

## Review Focus

1. **History of a saved request never stores a bearer token, cookie or password in clear.** A login response whose body holds `{"access_token": "..."}` is stored with the value redacted, and `Set-Cookie` is redacted. Test: `entry_is_redacted_and_capped` (Task 1).
2. **History is bounded.** The 21st send drops the oldest entry. A 5 MB body is stored as 1 MB with `body_truncated`. Test: `append_keeps_last_20` (Task 1).
3. **The diff ignores key order but not values.** `{"a":1,"b":2}` vs `{"b":2,"a":1}` → no changes. `{"a":1}` vs `{"a":2}` → one removed line and one added line. Test: `key_order_does_not_count_as_change` (Task 4).
4. **A huge or deeply nested JSON body does not freeze the UI.**
   - Bodies over 10 MB never offer the tree.
   - The tree renders only expanded nodes, and nesting over 64 levels shows "…" instead of recursing.

   Test: `tree_limits_depth` (Task 5).
5. **Opening HTML in the browser is explicit and labelled.** The button says it opens in the browser, and nothing opens on its own. A broken image body shows the decoder error, not a crash. Tests: `broken_image_reports_error` (Task 6) and the manual check in Task 6.

---

### Task 1: History store (headless)

**Files:**
- Create: `src/http_history.rs` (register in `src/lib.rs` next to `pub mod http_send;` :102)
- Modify: `src/http_tests.rs:543` (`safe_file_id` → `pub(crate)`)
- Test: `src/http_history.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
  pub struct HistoryEntry {
      pub at_ms: i64,
      pub method: String,
      pub url: String,                       // redact_url
      pub status: u16,
      pub error: Option<String>,
      pub time_ms: u128,
      pub size_bytes: usize,
      pub headers: Vec<(String, String)>,    // redact_headers
      pub body: String,                      // redact_body, maks MAX_BODY
      pub body_truncated: bool,
  }
  pub const MAX_ENTRIES: usize = 20;
  pub const MAX_BODY: usize = 1024 * 1024;
  pub fn entry_from(method: &str, url: &str, resp: &HttpClientResponse, at_ms: i64) -> HistoryEntry;
  pub fn history_dir() -> PathBuf;                                   // <data dir>/http_history
  pub fn load_from(dir: &Path, request_id: &str) -> Result<Vec<HistoryEntry>, String>;   // file tidak ada → Ok(vec![])
  pub fn append_to(dir: &Path, request_id: &str, e: HistoryEntry) -> Result<Vec<HistoryEntry>, String>; // terbaru di depan
  pub fn clear_in(dir: &Path, request_id: &str) -> Result<(), String>;
  pub fn push_capped(list: &mut Vec<HistoryEntry>, e: HistoryEntry);  // juga dipakai draft di memori
  ```
- The file is a JSON array written with `directory::write_file_atomically`. A corrupt file gives `Err` naming the path; the caller shows it and does not overwrite the file.
- The body cap cuts on a char boundary.

- [ ] **Step 1: Write failing tests**, using a temp dir as in `http_send.rs` `temp_file`:
  - `entry_is_redacted_and_capped`:
    - body `{"access_token":"abc","n":1}` → the stored body has no `abc`;
    - the header `Set-Cookie: sid=1` is redacted;
    - the URL `https://u:p@h/x?token=t` drops the password and the token;
    - a 2 MB body → 1 MB and `body_truncated`.
  - `append_keeps_last_20`: 21 appends → 20 entries, and the newest is first.
  - `corrupt_file_is_an_error_not_reset`.
  - `clear_removes_file`.
- [ ] **Step 2:** `cargo test --lib http_history` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): redacted response history store`.

### Task 2: Record and load history in the client

**Files:**
- Modify:
  - `src/models/structs.rs`: `HttpClientState` transient fields `history: Option<Vec<HistoryEntry>>`, `history_pending: Option<HistoryEntry>`, `history_loading: bool`, `viewing_history: Option<usize>`, all `#[serde(skip)]`;
  - `src/http_client.rs`: `apply_response` :3608 builds `history_pending`;
  - `src/window_egui/app_impl.rs`: `render_http_tab` :1562-1650, which drains `history_pending` and starts the load;
  - `src/http_collection.rs`: `apply_saved_request` :914 resets `history = None` so it reloads.
- Test: `src/http_client.rs`, `src/window_egui/app_impl.rs`, or a new `src/window_egui/http_history_jobs.rs` for the job helpers (preferred, to keep `app_impl.rs` edits small)

**Interfaces:**
- Produces, in `src/window_egui/http_history_jobs.rs`:
  ```rust
  pub(crate) fn tick(t: &mut Tabular, idx: usize);   // dipanggil di akhir render_http_tab
  ```
- `tick` behaviour:
  - If the tab has `saved_request_id`, `history.is_none()` and it is not `history_loading`, it starts `spawn_then_once(format!("http_history_load:{tab_id}"), ..)`. The result is applied by tab id: `Ok` sets `history`; `Err` shows a toast and sets an empty list.
  - It takes `history_pending`. For a saved request, it runs `spawn_then` → `append_to`; `Ok(list)` sets `history`, and `Err` shows `toasts.error("Could not save response history: …")`. For a draft, it calls `push_capped` in memory.
  - Test-step tabs never record history.

- [ ] **Step 1: Write failing tests:**
  - `apply_response_queues_history_entry` (`http_client.rs`).
  - `draft_history_stays_in_memory` (`http_history_jobs.rs`, with `Tabular::new()`): a draft HTTP tab with a pending entry → after `tick`, `history.len() == 1`, and `route_pending(None) == HistoryRoute::Memory`.
  - `saved_request_routes_to_disk`: `route_pending(Some("r1")) == HistoryRoute::Disk("r1")`. The data dir is cached process-wide (`config.rs:1687`), so the tests never set `TABULAR_DATA_DIR`. The disk path is covered by Task 1's `*_in(dir, ..)` tests.
- Add the pure helper `pub(crate) fn route_pending(saved_request_id: Option<&str>) -> HistoryRoute` with `enum HistoryRoute { Memory, Disk(String) }`, and use it inside `tick`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `tests/no_block_on_in_ui.rs` passes.
- [ ] **Step 5:** Commit `feat(http): record response history per saved request`.

### Task 3: History tab

**Files:**
- Modify: `src/models/structs.rs:79-86` (`HttpResponseTab::History`), `src/http_client.rs` (response tabs :3114-3230; a banner when `viewing_history` is set)
- Test: `src/http_client.rs`

**Interfaces:**
- Produces: `fn history_rows(entries: &[HistoryEntry], now_ms: i64) -> Vec<HistoryRow { when: String, status: String, tone: Tone, time: String, size: String }>`. `when` is relative ("just now", "5 min ago", "yesterday 14:03"). The tone is Success for 2xx, Warning for 3xx/4xx, and Danger for 5xx or an error.
- The tab is badged with the count and shows a list.
  - Clicking a row sets `viewing_history = Some(i)`. The Body/Headers/Raw tabs then show that entry, and the banner reads "Showing a response from <when>" with a "Back to Latest" button.
  - Each row has a check box. With two rows checked, "Compare" opens the diff window (Task 4); with one, "Compare with Latest".
  - "Clear History" (`ICON_DELETE_SWEEP`) asks through `confirm_dialog_with` ("Clear response history for this request?"), then runs `clear_in` in `spawn_then`.
- The empty state differs by tab: for a draft, "Responses of unsaved requests are kept until the tab closes."; for a saved request, "No responses yet."

- [ ] **Step 1: Write failing tests:** `history_rows_tone_and_labels`.
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. UI gates are green.
- [ ] **Step 5:** Commit `feat(http): response history tab`.

### Task 4: Response diff

**Files:**
- Create: `src/http_response_diff.rs` (headless), `src/window_egui/http_diff_ui.rs` (window)
- Modify: `src/window_egui/mod.rs` (field `http_diff: Option<http_diff_ui::DiffWindow>`), `src/window_egui/app_menu.rs`
- Test: `src/http_response_diff.rs`

**Interfaces:**
- Consumes: `ai_query_fix::{line_diff, DiffLine, DiffKind}`.
- Produces:
  ```rust
  pub fn normalize_body(body: &str) -> String;     // JSON: kunci diurutkan rekursif + pretty; selain itu apa adanya
  pub struct ResponseDiff { pub status: Option<(u16, u16)>, pub headers: Vec<DiffLine>, pub body: Vec<DiffLine>, pub identical: bool }
  pub fn diff(a: &HistoryEntry, b: &HistoryEntry) -> ResponseDiff;
  ```
  - Headers are compared as sorted `name: value` lines, with names lowercased.
  - `status` is `Some` only when the two statuses differ.
- The window shows a title with both times, a status line, and a "Headers" and a "Body" section. Each is a monospace list with `Tone::Danger` for `-` lines and `Tone::Success` for `+` lines, and unchanged runs of more than 6 lines are folded into "… N unchanged lines". A toggle reads "Show only changes".
- Menu: Tools → "Compare Last Two Responses" with key `"HTTP: Compare Last Two Responses"`. It opens the diff of the two newest history entries of the focused HTTP tab; with fewer than two, it shows the toast "Send this request twice to compare responses".

- [ ] **Step 1: Write failing tests:**
  - `key_order_does_not_count_as_change`.
  - `value_change_is_one_removed_one_added`.
  - `non_json_falls_back_to_text`.
  - `status_difference_is_reported`.
  - `header_case_is_ignored`.
- [ ] **Step 2:** `cargo test --lib http_response_diff` → FAIL.
- [ ] **Step 3:** Implement. Add the command test, with the key in `NEW_COMMANDS`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(http): compare two responses`.

### Task 5: JSON tree with folding

**Files:**
- Create: `src/data_table/json_tree.rs` (register in `src/data_table/mod.rs`)
- Modify: `src/data_table/inspector.rs` (`render_tab_json` :638 calls the shared widget; delete `render_json_node` :818 and `collect_all_expandable_paths` :1061 after moving them), `src/models/structs.rs` (`HttpClientState` transient `response_view: ResponseView`, `json_tree: JsonTreeState`, `response_json: Option<Arc<serde_json::Value>>`), `src/http_client.rs` (Body tab :3188-3212; parse in the send thread)
- Test: `src/data_table/json_tree.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default)]
  pub struct JsonTreeState { pub collapsed: HashSet<String>, pub search: String }
  pub const MAX_TREE_DEPTH: usize = 64;
  pub const MAX_TREE_BYTES: usize = 10 * 1024 * 1024;
  /// Mengembalikan teks yang diminta untuk di-copy (nilai atau path).
  pub fn render_json_tree(ui: &mut egui::Ui, id_salt: &str, value: &serde_json::Value, st: &mut JsonTreeState) -> Option<String>;
  pub fn expandable_paths(value: &serde_json::Value) -> HashSet<String>;   // untuk "Collapse all"
  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub enum ResponseView { #[default] Text, Tree, Preview }
  ```
- Parsing happens in the send thread, after `send_blocking` returns and before `tx.send`, when the body is ≤ `MAX_TREE_BYTES` and looks like JSON. The value travels in a new `HttpClientResponse.json: Option<Arc<Value>>`, which 2A's `Default` derive makes free.
- Body tab toolbar: a segmented control "Text | Tree", plus "Preview" when Task 6 applies. In Tree view it adds "Expand All" (`ICON_UNFOLD_MORE`), "Collapse All" (`ICON_UNFOLD_LESS`) and a search field. "Copy path" and "Copy value" come from the row context menu.

- [ ] **Step 1: Write failing tests:**
  - `expandable_paths_lists_objects_and_arrays`.
  - `tree_limits_depth`: a 100-level nested array → `render_json_tree` in a `egui::Context::run` harness, as in `http_client_widgets` tests, does not panic. The pure helper `visible_depth(value) <= MAX_TREE_DEPTH` holds.
  - The inspector's existing JSON tests still pass (e.g. `test_inspector_open_json_auto_detection`, `inspector.rs:1600`).
- [ ] **Step 2:** → FAIL.
- [ ] **Step 3:** Implement the move first with no behaviour change in the inspector, then the HTTP Body view.
- [ ] **Step 4:** → PASS. UI gates are green.
- [ ] **Step 5:** Commit `feat(http): foldable JSON tree for responses`.

### Task 6: Image, SVG and HTML preview; docs

**Files:**
- Create: `src/http_preview.rs` (headless: kind detection, `html_to_text`), `src/window_egui/http_preview_ui.rs`
- Modify: `src/models/structs.rs` (`HttpClientState` transient `preview: PreviewState`), `src/http_client.rs` (Body tab), `docs/HTTP_API_REPOSITORY.md` (section "Response history, diff and preview"), `docs/WHATS_NEW.md`, roadmap §3.2 item 5 (mark done; timing and cookies came from 2A)
- Test: `src/http_preview.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum PreviewKind { Image, Svg, Html, None }
  pub fn preview_kind(headers: &[(String, String)], bytes: Option<&[u8]>, body: &str) -> PreviewKind;
  /// Teks yang terbaca dari HTML: tag dibuang, script/style dibuang, entitas dasar diurai, spasi dirapikan.
  pub fn html_to_text(html: &str) -> String;
  pub fn preview_file_path(tab_id: usize) -> PathBuf;   // <temp>/tabular-http-preview/<tab id>.html
  ```
  - `preview_kind` checks the content type first (`image/svg+xml` → Svg, `image/*` → Image, `text/html` → Html), then magic bytes via `data_table::inspector::detect_image_format_magic` (`inspector.rs:420`).
- UI behaviour:
  - Image/Svg: the first time Preview opens, a background job decodes `response_bytes` with `decode_image`, or `parse_svg` + `rasterize_svg`, then applies `fit_within(img, 4096)`. The job returns a `ColorImage` applied by tab id. Decode errors show `empty_state(ICON_IMAGE, "Cannot show this image", <error>)`. The view shows the dimensions and has Fit / 100% buttons.
  - Html: shows `html_to_text` in a read-only code view, plus a button "Open in Browser" (`ICON_OPEN_IN_NEW`) with the hover text "Opens the response in your default browser; scripts in the page will run there." On click, it writes the file in `spawn_then` and calls `open_url(&format!("file://{}", path))`. Errors go to a toast.
- The texture is dropped when a new response arrives.

- [ ] **Step 1: Write failing tests:**
  - `preview_kind_from_content_type_and_magic`.
  - `html_to_text_strips_scripts_and_decodes_entities`: `<p>a &amp; b</p><script>x()</script>` → `"a & b"`.
  - `broken_image_reports_error`: PNG magic followed by garbage → `decode_image` returns `Err`; the job helper maps it to a message, not a panic.
- [ ] **Step 2:** `cargo test --lib http_preview` → FAIL.
- [ ] **Step 3:** Implement and write the docs.
- [ ] **Step 4:** → PASS. Full gates: both clippy runs, `cargo fmt --all --check`, `cargo test`.
- [ ] **Step 5:** Manual check: GET `https://httpbin.org/image/png` and `https://httpbin.org/html` (or a local server with the same bodies). The image renders, and the HTML text view and the browser button work. Take a screenshot with a temporary example and a scratch `HOME`/`TABULAR_DATA_DIR`, then delete the example.
- [ ] **Step 6:** Commit `feat(http): image, SVG and HTML response preview`. Merge into local `main`.

## Out of scope (and why)

- **Rendering HTML inside the app.** egui has no HTML engine. The text view plus the system browser covers inspection without adding a web view dependency.
- **PDF preview.** File Viewer already renders PDF (`pdf` feature). A "Save response" followed by opening the file covers it. Revisit if users ask.
- **History for suite runs.** Suites have their own run reports (`http_test_report.rs`).
