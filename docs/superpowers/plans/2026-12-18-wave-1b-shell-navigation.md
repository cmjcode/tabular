# Wave 1B: Shell Navigation (Activity Bar, Status Bar, Notifications, Palette Coverage, Search Everywhere)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make every tool reachable in the same few ways. Each tool gets:
- a left activity bar;
- a status bar with connection context, running tasks and notification history;
- palette commands for daily Git, HTTP and test actions;
- one quick-open search that also finds repositories, test suites and comparisons.

**Architecture:** The UI pieces are added as small modules under `src/window_egui/`: `activity_bar.rs`, `status_bar.rs` and `notification_center.rs`. Each draws from existing state and acts only through the existing command keys (`editor::execute_command`), so the menu, the palette and the new buttons share one dispatch. Notification history lives inside `ToastManager`. New prefs follow the `auto_hide_menu_bar` template.

**Tech Stack:** Rust 2024, eframe/egui, `egui_icons`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.1 items 1 (activity bar), 4 (palette and keymap), 5 (Search Everywhere), 6 (status bar and notifications). Item 7 (split view) is moved to its own sub-plan. The editor keeps one shared buffer (`Tabular::editor`) for all tabs, so side-by-side tabs need an editor-per-pane refactor that does not belong in this plan.

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings are in English (`tests/ui_english_strings.rs`).
- Icons come from `egui_icons::icons::ICON_*`. No emoji. Nothing from `MISSING_GLYPHS` (`tests/ui_glyph_coverage.rs`).
- Every new user-facing action has a menu bar entry, and therefore a palette command. Both run through `editor::execute_command`.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all --check` are clean. Format with `rustfmt --edition 2024 <file>`.
- No network or DB call from a render path. Git, HTTP and test actions start their existing background jobs.
- A new pref is added in all 9 places of the `auto_hide_menu_bar` template: the `AppPreferences` field, `Default`, the `load` default, the parse arm, the save entries, `persist_prefs`, `set_initial_prefs`, the `init.rs` field init and the `Tabular` field.

## Review Focus

1. **Every menu command does what it says.** No menu or palette command may fall into the `"Table: "`/`"View: "` browse branch. Test: `every_view_menu_command_runs_instead_of_opening_a_table` (Task 1).
2. **Clicking the active activity-bar item hides the sidebar, and clicking it again shows it.** Clicking another item switches the panel and shows the sidebar. Test: `activity_click_toggles_and_switches` (Task 4).
3. **A Git palette command with no clear target repository** (zero repositories, or several with none chosen) shows one error toast. It never runs on an arbitrary repository. Test: `git_command_repo_needs_one_clear_target` (Task 5).
4. **Notifications from before the panel was opened** are all listed, newest first, capped at 200. Opening the panel clears the unread badge. Test: `history_keeps_newest_first_and_caps` (Task 2).
5. **The background task panel is reachable while the sidebar is hidden.** The status bar task count opens it. Test: `status_tasks_label_counts_running` (Task 3).

---

### Task 1: Menu "View:" commands reach their handlers

**Files:**
- Modify: `src/editor.rs` (`execute_command`, ~9334)
- Test: `src/editor.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces: `pub(crate) fn browse_target(key: &str) -> Option<&str>`. It returns the object name only for `"Table: x"`, and for `"View: x"` when `key` is not a command listed in `app_menu::MENUS`, `app_menu::PALETTE_COMMANDS` or the quick-open built-ins (`"View: Refresh"`). `execute_command` uses it instead of the prefix check.

- [ ] **Step 1: Write failing tests:**
  - `every_view_menu_command_runs_instead_of_opening_a_table`: for each `Entry::Item` in `app_menu::MENUS` whose key starts with `"View: "`, run `execute_command` on a fresh `Tabular::new()`. No tab may then have content starting with `"SELECT * FROM "`.
  - `browse_target_still_opens_real_views`: `browse_target("View: active_users") == Some("active_users")`, `browse_target("View: Toggle Sidebar") == None`, `browse_target("Table: orders") == Some("orders")`.
- [ ] **Step 2:** `cargo test --lib browse_target every_view_menu_command` → FAIL.
- [ ] **Step 3:** Implement `browse_target`. Expose `app_menu::command_keys() -> impl Iterator<Item = &'static str>`, which yields `MENUS` item keys followed by `PALETTE_COMMANDS` keys.
- [ ] **Step 4:** The tests → PASS.
- [ ] **Step 5:** Commit `fix(menu): run View menu commands instead of browsing a table named after them`.

### Task 2: Notification history in `ToastManager`

**Files:**
- Modify: `src/window_egui/notifications.rs`
- Create: `src/window_egui/notification_center.rs` (the popup renderer)

**Interfaces:**
- Produces:
  ```rust
  pub struct NotificationRecord { pub kind: ToastKind, pub message: String, pub at: std::time::SystemTime }
  impl ToastManager {
      pub fn history(&self) -> impl Iterator<Item = &NotificationRecord>; // newest first
      pub fn unread(&self) -> usize;
      pub fn mark_all_read(&mut self);
      pub fn clear_history(&mut self);
  }
  pub(crate) fn render_notification_center(t: &mut Tabular, ui: &mut egui::Ui); // list + "Clear" button
  ```
- `push` appends a record to the history even when the visible toast is de-duplicated. The history is a `VecDeque`, capped at `HISTORY_CAP = 200`.
- An identical message pushed again within 2s of the previous record is not appended twice, so polling loops cannot flood the history.
- Each row in the popup shows the kind icon (`ICON_ERROR`/`ICON_WARNING`/`ICON_INFO`/`ICON_CHECK_CIRCLE`, or whatever names `egui_icons` offers; check before use), the local time `HH:MM:SS` and the message as selectable text.

- [ ] **Step 1: Write failing tests:**
  - `history_keeps_newest_first_and_caps`: push 205 distinct messages. `history().count() == 200`, the first entry is the newest message, and `unread() == 200`. After `mark_all_read()`, `unread() == 0`.
  - `repeated_message_within_two_seconds_is_recorded_once`: push the same message 3 times → one history record.
- [ ] **Step 2:** `cargo test --lib notifications` → FAIL.
- [ ] **Step 3:** Implement both files. `history` and `unread` are not `cfg(test)`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(ui): keep a notification history`.

### Task 3: Status bar

**Files:**
- Create: `src/window_egui/status_bar.rs`
- Modify: `src/window_egui/app_impl.rs` (draw it as `egui::Panel::bottom("status_bar")` before the central panel; height 22), `src/window_egui/app_menu.rs` (View menu: `"View: Toggle Status Bar"`, `"View: Notifications"`, `"View: Background Tasks"`), `src/config.rs` + `mod.rs` + `init.rs` + `app_impl.rs` (pref `show_status_bar: bool`, default true)

**Interfaces:**
- Consumes: Task 2 `unread`, `mark_all_read` and `render_notification_center`; `background_dock::render_background_dock`.
- Produces:
  ```rust
  pub(crate) fn render_status_bar(t: &mut Tabular, ctx: &egui::Context);
  pub(crate) fn status_tasks_label(running: usize) -> Option<String>; // None for 0, "1 task running", "N tasks running"
  pub(crate) fn status_context_label(conn: Option<&str>, db: Option<&str>) -> String; // "No connection" | "conn" | "conn · db"
  ```
  New `Tabular` fields: `show_status_bar`, `show_notification_center`, `show_tasks_popup`.
- Layout, left to right:
  - The context label for the active tab, from `connection_id` and `database_name`, with names from `t.connections`.
  - The project name, when one is active.
  - On the right: the task label, which toggles `show_tasks_popup`. That popup is an `egui::Window` titled "Background Tasks" and hosts `render_background_dock`.
  - A bell button (`ICON_NOTIFICATIONS`, or the closest bell icon that exists), with the unread count when it is above 0. It toggles `show_notification_center`, an `egui::Window` titled "Notifications". Opening it calls `mark_all_read`.

- [ ] **Step 1: Write failing tests:**
  - `status_tasks_label_counts_running`: 0 → None; 1 → `"1 task running"`; 3 → `"3 tasks running"`.
  - `status_context_label_formats`: (None, None) → `"No connection"`; (Some("pg"), None) → `"pg"`; (Some("pg"), Some("shop")) → `"pg · shop"`.
- [ ] **Step 2:** `cargo test --lib status_bar` → FAIL.
- [ ] **Step 3:** Implement the module, the menu entries and their handlers in `app_menu::run_extra_command`, and the pref.
- [ ] **Step 4:** → PASS; `cargo test --test ui_english_strings --test ui_glyph_coverage` → PASS.
- [ ] **Step 5:** Commit `feat(ui): status bar with connection context, running tasks and notifications`.

### Task 4: Activity bar

**Files:**
- Create: `src/window_egui/activity_bar.rs`
- Modify: `src/window_egui/app_impl.rs` (`render_left_sidebar`: remove the 4-tab strip at ~1103-1153; draw the activity bar as `egui::Panel::left("activity_bar")`, exact width 44, before the sidebar, and draw it even when the sidebar is hidden), `src/config.rs` + `mod.rs` + `init.rs` + `app_impl.rs` (prefs `sidebar_menu: String` default `"Database"`, and `sidebar_visible: bool` default true)

**Interfaces:**
- Produces:
  ```rust
  pub(crate) enum ActivityItem { Panel(&'static str /* selected_menu value */), Command(&'static str /* execute_command key */) }
  pub(crate) const ACTIVITY_ITEMS: &[(ActivityItem, &'static str /* tooltip */)];
  pub(crate) fn activity_click(menu: &str, visible: bool, clicked: &str) -> (String, bool);
  pub(crate) fn render_activity_bar(t: &mut Tabular, ctx: &egui::Context);
  ```
- Items:
  - Panels: `"Database"` ("Databases", `ICON_STORAGE`), `"APIs"` ("APIs", `ICON_API`), `"Git"` ("Git", the git/branch icon), `"Collaborations"` ("Team", `ICON_GROUP`).
  - Separator.
  - Commands, using the existing keys: `"Project: Database Diagram"`, `"Project: Integration Tests"`, `"Project: Security Audit"`, `"Project: Data Health"`.
  - At the bottom: `"View: Notifications"` and the settings command key that `MENUS` already uses for Preferences.
  - Use icons that exist in `egui_icons`; check by grep before use.
- The active panel gets an accent bar on its left edge.
- The ◀/▶ sidebar toggle in the tab bar (`app_impl.rs:~1671`) is removed. The activity bar and `"View: Toggle Sidebar"` replace it.
- Changing `selected_menu` or `sidebar_visible` sets `prefs_dirty`.

- [ ] **Step 1: Write failing test:**
  - `activity_click_toggles_and_switches`:
    - `("Database", true, "Database")` → `("Database", false)`
    - `("Database", false, "Database")` → `("Database", true)`
    - `("Database", false, "Git")` → `("Git", true)`
    - `("Database", true, "Git")` → `("Git", true)`
- [ ] **Step 2:** `cargo test --lib activity_bar` → FAIL.
- [ ] **Step 3:** Implement, and wire the prefs.
- [ ] **Step 4:** → PASS; the UI guard tests → PASS; `cargo check` clean.
- [ ] **Step 5:** Commit `feat(ui): activity bar for tools; remember sidebar panel and visibility`.

### Task 5: Palette commands for Git, HTTP and tests

**Files:**
- Modify: `src/window_egui/app_menu.rs` (Tools menu items after a separator, `PALETTE_COMMANDS`, `run_extra_command` arms), `src/window_egui/git_jobs.rs`, `src/http_client.rs` (`trigger_send` → `pub(crate)`), `src/window_egui/integration_test_ui.rs`

**Interfaces:**
- Produces:
  - `pub(crate) fn command_repo_key(t: &Tabular) -> Result<String, String>` in `git_jobs.rs`. It returns, in order:
    1. the repo key of the active Git tab, if any;
    2. else the single repo of the active project;
    3. else the single repo with `RepoUi.expanded == true`;
    4. else `Err("Choose a repository in the Git sidebar first")`.
  - `pub(crate) fn run_active_suite(t: &mut Tabular) -> Result<(), String>` in `integration_test_ui.rs`. It runs `jobs::start_run(t, suite.clone(), RunScope::default())` for the active integration-test tab, or returns `Err("Open an integration test suite first")`.
- Commands (keys equal labels in the palette):
  - Git, on `command_repo_key`, with any `Err` shown as `toasts.error`: `"Git: Fetch"` → `fetch`, `"Git: Pull"` → `pull`, `"Git: Push"` → `push`, `"Git: Commit"` → `commit`, `"Git: Open Graph"` → `git_graph_jobs::open_graph`.
  - HTTP: `"HTTP: New Request"` → `editor::create_new_http_tab(t, "New Request", None)`. `"HTTP: Send Request"` → `trigger_send` on the active tab's `http_client_state` when `can_send`, else `toasts.error("Open an HTTP request tab first")`.
  - Tests: `"Tests: Run Suite"` → `run_active_suite`.
- Menu placement: Git and HTTP items go to the Tools menu; `"Tests: Run Suite"` goes to the Project menu.

- [ ] **Step 1: Write failing tests:**
  - `git_command_repo_needs_one_clear_target`: a `Tabular::new()` with no repos → `Err`. With two repos (set `t.git.repos` directly), neither expanded and no Git tab → `Err`. With one of them expanded → `Ok(key)`.
  - `new_palette_commands_are_handled`: for each new key, `run_extra_command(&mut Tabular::new(), key)` returns true.
- [ ] **Step 2:** `cargo test --lib -- command_repo_key new_palette_commands` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(palette): Git, HTTP and test-suite commands`.

### Task 6: Search Everywhere: repositories, test suites, comparisons

**Files:**
- Modify: `src/quick_open.rs`

**Interfaces:**
- Produces: `QuickOpenKind::{GitRepo, TestSuite, Comparison}` (each with a category label and icon in the existing kind tables), and the builders `fn git_repo_items(repos: &[RepoEntry]) -> Vec<QuickOpenItem>`, `fn suite_items(suites: &[HttpTestSuite]) -> Vec<QuickOpenItem>` and `fn comparison_items(saved: &[...saved compare type...]) -> Vec<QuickOpenItem>`.
- Ids are prefixed `git:<key>`, `suite:<id>` and `compare:<id>`.
- `load_all_quick_open_items` appends all three. It loads Git repos with `git_jobs::reload_repos` only when `t.git.repos_loaded` is false, and suites with `http_tests::load_suites()`.
- Execution:
  - `GitRepo` → `git_graph_jobs::open_graph`.
  - `TestSuite` → `integration_test_ui::open_suite`.
  - `Comparison` → `multi_compare_ui::open_saved`.
- Query prefixes: `git:`, `test:` and `cmp:` (added to `parse_query_prefix`).

- [ ] **Step 1: Write failing tests:**
  - `suite_items_are_searchable_by_name`: two suites → two items with kind `TestSuite`, ids `suite:<id>`, and `title_lower` containing the lowercased suite name.
  - `prefix_filters_new_kinds`: `parse_query_prefix("test: login")` yields the `TestSuite` filter and query `"login"`. Assert in whatever shape `parse_query_prefix` returns today.
- [ ] **Step 2:** `cargo test --lib quick_open` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Full gates: `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` and `cargo test` → all pass.
- [ ] **Step 5:** Commit `feat(search): find repositories, test suites and comparisons in quick open`, and mark items 1, 4, 5 and 6 of §3.1 in the roadmap as done in Wave 1B, with split view noted as moved to its own sub-plan.
