# Wave 1: Split View (Two Tabs Side by Side)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show two tabs side by side: the main pane keeps the active tab (SQL editor, table, anything), and a right pane shows one more tab (HTTP request, diagram, Git diff/graph/MR, comparison, test suite, security audit, or a non-table file). Clicking a pane focuses it. Tab commands (close, save, send, run suite) apply to the focused pane. The split survives a restart.

**Architecture:** The model adds one small field instead of rewriting the 421 uses of `active_tab_index` (55 files):
- `Tabular::split: Option<SplitView>`, with `SplitView { secondary_tab_id: usize, focus: SplitPane, ratio: f32 }` and `SplitPane { Primary, Secondary }`.
- The main pane is always `active_tab_index`, so every existing caller keeps working. The SQL editor buffer (`Tabular::editor`) and the global grid state (`current_table_*`, `all_table_data`, swapped by `editor::store_view_into_active_tab` / `load_tab_state_into_view`) stay bound to the active tab.
- The right pane holds a tab by **id**, never by index. It may only hold tabs that keep all their state inside `QueryTab` ("pane-capable" kinds). The renderers of those kinds get a `render_tab(t, ui, idx)` variant. `render_active_tab` stays as a thin wrapper.
- New code lives in `src/window_egui/split_view.rs`.

**Tech Stack:** Rust 2024, eframe/egui, `egui_icons`, serde (session file).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.1 item 7 ("Two tab groups side by side: API request beside a query, diff beside the editor. Detaching to a window comes later.") This item was moved out of `docs/superpowers/plans/2026-12-18-wave-1b-shell-navigation.md` because the editor keeps one shared buffer for all tabs. This plan avoids the editor-per-pane refactor: the SQL editor never leaves the main pane.

## Global Constraints

- Comments are in Bahasa Indonesia. UI strings are in English (`tests/ui_english_strings.rs`).
- Icons come from `egui_icons::icons::ICON_*`. No emoji. Nothing from `MISSING_GLYPHS` (`tests/ui_glyph_coverage.rs`). Candidates exist in `egui_icons` 0.0.1: `ICON_VERTICAL_SPLIT`, `ICON_SWAP_HORIZ`, `ICON_CLOSE`, `ICON_CLOSE_FULLSCREEN`. Run the glyph test after adding them.
- Every new user-facing action has a menu bar entry in `src/window_egui/app_menu.rs` (`MENUS`), and therefore a palette command. Both run through `editor::execute_command` → `app_menu::run_extra_command`.
- No network or DB call from a render path. The right pane calls the same renderers, which already poll their own background jobs.
- Results are applied by tab id, never by active index. The secondary tab is stored as `QueryTab::id`. Any state taken out of a tab during render is put back by id (`iter_mut().find(|q| q.id == tab_id)`), not by index.
- `cargo clippy --all-targets -- -D warnings` is clean, and so is `cargo fmt --all --check`. Format each touched file with `rustfmt --edition 2024 <file>`. `cargo test` passes.
- `tests/no_block_on_in_ui.rs` must stay green: no new `block_on`.

## Coupling inventory (verified by grep on `wave-0`)

`grep -rn active_tab_index src` → 421 hits in 55 files (top: `editor.rs` 145, `window_egui/app_impl.rs` 55, `window_egui/sidebar_tree.rs` 20, `session_restore.rs` 18). The design leaves almost all of them alone. The ones that matter:

| Group | Call sites | Handling |
|---|---|---|
| Global view swap (editor text, grid, pagination, connection) | `editor::switch_to_tab` (editor.rs:868), `store_view_into_active_tab` (:901), `load_tab_state_into_view` (:951) | Main pane only. Never called for the right pane. `switch_to_tab` gets a split hook (Task 2). |
| Renderers that start with `let idx = t.active_tab_index` | `git_view::render_active_git_tab` (git_view.rs:55-56), `multi_compare_ui::render_active_tab` (:902-903), `integration_test_ui::render_active_tab` (:489-490), `security_audit_ui::render_active_tab` (:583-586), `file_viewer_ui::render_active_tab` (:376-377) | Split into `render_*_tab(t, ui, idx)` plus a wrapper (Task 3). |
| Inline renderers in `render_central_panel` | DBA monitor (app_impl.rs:2646), User manager (:2681), HTTP (:2713-2803), Redis browser (:2805), Diagram (:2815-2850), dispatch of Git/Compare/Tests/Audit/File (:3344-3394), editor fallback `render_query_editor_with_split` (:3397) | HTTP and Diagram are extracted into index-taking functions (Task 3). DBA, User manager and Redis stay main-pane only. |
| Diagram actions and dialogs | `handle_diagram_action` (diagram.rs:235, uses active at :306 via `refresh_diagram_links`), `open_link_database_modal` (:1421/:1440), `open_linked_source_diagram` (:1462/:1465), `render_link_database_dialog` (:1568-1571), `render_diagram_merge_dialog` (diagram_merge_dialog.rs:18) | Pass `tab_idx`. The dialogs pick the visible tab whose flag is set (Task 3). |
| Tab-scoped commands | `"Query: Close Tab"` and `"Query: Save Tab"` (editor.rs:9376-9383), `Action::SaveTab` gated by `is_diagram_active` and `Action::CloseTab` (app_impl.rs:4624-4639), `"HTTP: Send Request"` (app_menu.rs:767-783), `"Tests: Run Suite"` → `run_active_suite` (integration_test_ui.rs:194-197), `git_jobs::command_repo_key` (git_jobs.rs:701-704), `editor::save_current_tab` File Viewer and HTTP branches (editor.rs:1012-1060), `file_viewer_ui::save_active` (:353) | Target `split_view::focused_tab_index(t)` (Task 5). |
| Visibility checks | `multi_compare_jobs.rs:311-321` (toast only when the result's tab is not visible), status bar context `status_bar.rs:38` | Use `is_tab_visible` and `focused_tab_index` (Task 5). |
| Global key consumers inside renderers | SQL run `keymap::consume(.., Action::RunQuery)` in the editor render (render_dialogs.rs:1433, no focus gate); HTTP Cmd+Enter `consume_key` (http_client.rs:165-170); diagram H/V/L/Esc/Cmd+S/Cmd+F/Cmd+± (diagram_view.rs:1277-1362) | Keyboard events are held back while the unfocused pane renders (Task 4). |
| Overlays anchored to the screen's right-bottom corner | `message_toast_overlay` (render_dialogs.rs:57-59), `lint_toast_overlay` (:273-275), `active_query_jobs_overlay` (:1636-1638) | Inset by the right pane's width (Task 4). |
| Safe as is | Openers that call `create_new_tab` then `get_mut(t.active_tab_index)` (multi_compare_ui.rs:242, integration_test_ui.rs:170 and :5796, security_audit_ui.rs:454, file_viewer_ui.rs:329, diagram.rs:758/:982, git_jobs.rs:1378). `create_new_tab` pushes and activates (editor.rs:71-73), so new tabs open in the main pane. `sync_job_tabs` (query_jobs.rs:872-885) attributes new SQL jobs to the active tab, which is right because only the main pane runs SQL. | No change. Task 4 Step 1 verifies that no right-pane renderer starts a `QueryJob`. |

**Pane-capable kinds** (`split_view::pane_capable(&QueryTab)`): `http_client_state`, `diagram_state`, `git_state`, `compare_state`, `integration_test_state`, `security_audit_state`, and `file_viewer_state` whose `kind != FileKind::Table`. `apply_table_to_grid` (file_viewer_ui.rs:547) writes the global grid, which is why table files are excluded.

**Never pane-capable:**
- plain SQL tabs (shared editor buffer);
- table/view/collection browse tabs (global grid, `is_table_tab` at app_impl.rs:2435);
- Redis browser, DBA monitor and User manager (inline render, and their actions are handled after render against the active tab).

## Review Focus

1. **The SQL editor buffer is never swapped into the right-pane tab.** After any sequence of split, switching to the secondary tab, swapping, closing and cycling, `editor.text` belongs to `query_tabs[active_tab_index]`. The secondary is never the active tab. Test: `switching_to_secondary_swaps_or_ends_split` (Task 2).
2. **Keys go to the focused pane only.** With focus in a right-pane HTTP tab, Cmd+Enter sends the request and does not run the SQL on the left. With focus on the left, it runs the SQL and does not send. Test: `held_events_are_only_keyboard_events` (Task 4), plus the manual check in Task 4 Step 5.
3. **Cmd+W and "Query: Close Tab" close the focused pane's tab.** Closing the right-pane tab ends the split and leaves the active tab unchanged. Test: `close_command_closes_focused_pane_tab` (Task 5).
4. **The session file stays version 2 and is backward compatible.** A v2 file without `split` restores as today. A file with `split` restores the split. A split pointing at a tab that could not be reopened is dropped silently. Tests: `version_2_session_without_split_parses`, `split_survives_snapshot_and_restore`, `split_to_skipped_tab_is_dropped` (Task 7).
5. **Diagram dialogs open on the diagram that asked for them.** A diagram in the right pane gets its Link Database / merge dialog, not the left one. Test: `link_modal_opens_on_given_tab` (Task 3).

---

### Task 1: Split model and pure helpers

**Files:**
- Create: `src/window_egui/split_view.rs` (register with `mod split_view;` in `src/window_egui/mod.rs`, next to `mod status_bar;` at :87)
- Modify: `src/window_egui/mod.rs` (field `pub split: Option<split_view::SplitView>` next to `previous_tab_id` at :332), `src/window_egui/init.rs` (`split: None` next to `active_tab_index: 0` at :339)
- Test: `src/window_egui/split_view.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub(crate) enum SplitPane { Primary, Secondary }
  #[derive(Clone, Debug, PartialEq)]
  pub(crate) struct SplitView { pub secondary_tab_id: usize, pub focus: SplitPane, pub ratio: f32 }
  pub(crate) const DEFAULT_RATIO: f32 = 0.5;
  pub(crate) fn clamp_ratio(r: f32) -> f32;                    // 0.25..=0.75; NaN/inf → 0.5
  pub(crate) fn pane_capable(tab: &QueryTab) -> bool;
  /// Index tab panel kanan, atau None bila id hilang, sama dengan tab aktif, atau bukan pane-capable.
  pub(crate) fn resolve_secondary(tabs: &[QueryTab], active: usize, split: &SplitView) -> Option<usize>;
  pub(crate) struct SplitPick { pub secondary_id: usize, pub switch_primary_to: Option<usize> }
  pub(crate) fn pick_split_target(tabs: &[QueryTab], active: usize, previous_tab_id: Option<usize>) -> Result<SplitPick, &'static str>;
  pub(crate) fn focused_tab_index(t: &Tabular) -> usize;      // secondary index when focus == Secondary and it resolves, else active_tab_index
  pub(crate) fn is_tab_visible(t: &Tabular, tab_id: usize) -> bool;
  pub(crate) fn prune(t: &mut Tabular);                        // split = None when resolve_secondary is None; ratio clamped
  ```
- `pick_split_target` order:
  1. The active tab is pane-capable and `previous_tab_id` names another existing tab → `secondary_id = active.id` and `switch_primary_to = Some(prev_idx)`. Example: you were in SQL, opened an HTTP tab and split, so HTTP moves right and SQL comes back on the left.
  2. Else, the previous tab is pane-capable → `secondary_id = prev.id`.
  3. Else, the first pane-capable tab that is not the active one.
  4. Else `Err("Open an HTTP request, diagram, Git, test, audit or file tab to show beside this one")`.

- [ ] **Step 1: Write failing tests.** Build fixtures with `Tabular::new()` plus `editor::create_new_tab`, then set the state fields directly, as `diagram.rs:2020-2033` does:
  - `pane_capable_kinds`: plain SQL false; HTTP, Diagram, Git, Compare, IT and Audit true; File Viewer `Code` true; File Viewer `Table` false; `is_table_browse_mode` SQL false; Redis false.
  - `resolve_secondary_rejects_missing_active_and_incapable`.
  - `pick_prefers_moving_active_capable_tab_right` (rule 1), `pick_falls_back_to_previous_then_first_capable` (rules 2 and 3), `pick_errors_without_capable_tab` (rule 4).
  - `clamp_ratio_bounds`: 0.1 → 0.25, 0.9 → 0.75, NaN → 0.5.
- [ ] **Step 2:** `cargo test --lib split_view` → FAIL.
- [ ] **Step 3:** Implement the module and the field.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(split): split view model and target selection`.

### Task 2: Tab lifecycle keeps the invariant

**Files:**
- Modify: `src/editor.rs` (`switch_to_tab` :868, `cycle_tab` :361), `src/window_egui/split_view.rs`
- Test: `src/editor.rs` (`#[cfg(test)]`, next to `close_tab_cancels_running_query_of_that_tab` at :11822)

**Interfaces:**
- Produces: `pub(crate) fn before_switch(t: &mut Tabular, target_idx: usize)`, called first in `switch_to_tab`.
  - When `target_idx` is the secondary: if the active tab is pane-capable, the panes swap (`secondary_tab_id = active.id`); otherwise `split = None`.
  - In both cases `focus = Primary`.
  - This keeps the contract "after `switch_to_tab(i)`, `active_tab_index == i`". Callers such as `integration_test_ui::open_quick_start` (:236-246) and `open_suite` (:177-183) depend on it.
- `cycle_tab` skips the secondary tab's index. With only two tabs and one of them secondary, it does nothing.
- `close_tab`, `close_other_tabs`, `close_tabs_to_the_right`, `move_tab` and the pin reorders (editor.rs:551/:622/:667) need no change: the secondary is an id, and `split_view::prune` runs at the start of `render_central_panel` and inside `focused_tab_index` callers.

- [ ] **Step 1: Write failing tests:**
  - `switching_to_secondary_swaps_or_ends_split`:
    - Tabs [SQL(content "select 1"), HTTP, Diagram]: active = Diagram, secondary = HTTP. `switch_to_tab(HTTP)` → active is HTTP, secondary is Diagram, and SQL content is still `"select 1"`.
    - Active = SQL, secondary = HTTP: `switch_to_tab(HTTP)` → `split == None` and `editor.text` is empty (HTTP tab content).
  - `cycle_skips_secondary_tab`.
  - `closing_secondary_tab_ends_split`: `close_tab(secondary_idx)` then `prune` → `split == None`, and `active_tab_index` points at the same tab id as before.
- [ ] **Step 2:** `cargo test --lib -- switching_to_secondary cycle_skips_secondary closing_secondary` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. The existing `editor` tab tests still pass.
- [ ] **Step 5:** Commit `feat(split): keep the active tab out of the side pane`.

### Task 3: Renderers take a tab index (no behaviour change)

**Files:**
- Modify:
  - `src/window_egui/git_view.rs` (:55), `multi_compare_ui.rs` (:902), `integration_test_ui.rs` (:489; put state back by tab id instead of `get_mut(idx)`), `security_audit_ui.rs` (:583), `file_viewer_ui.rs` (:376)
  - `src/window_egui/app_impl.rs`: move the HTTP block :2713-2803 into `fn render_http_tab(&mut self, ui: &mut egui::Ui, idx: usize)`, and the Diagram block :2815-2850 into `fn render_diagram_tab(&mut self, ui: &mut egui::Ui, idx: usize)`
  - `src/window_egui/diagram.rs` (`handle_diagram_action` gains `tab_idx: usize`; pass it to `refresh_diagram_links` at :306, `open_link_database_modal(tab_idx, ..)`, `open_linked_source_diagram(tab_idx, ..)`; `render_link_database_dialog` :1568 picks the tab through `split_view::dialog_tab(t, |st| st.show_link_modal)`)
  - `src/window_egui/diagram_merge_dialog.rs` (:18, same helper with `pending_merge.visible`)
- Test: `src/window_egui/diagram.rs` (`link_dialog_fetch_tests` module at :2020)

**Interfaces:**
- Produces:
  - `pub fn render_git_tab(t, ui, idx)`, `multi_compare_ui::render_tab(t, ui, idx)`, `integration_test_ui::render_tab(t, ui, idx)`, `security_audit_ui::render_tab(t, ui, idx)`, `file_viewer_ui::render_tab(t, ui, idx)`. Each `render_active_*` becomes `render_*_tab(t, ui, t.active_tab_index)`.
  - `pub(crate) fn dialog_tab(t: &Tabular, flag: impl Fn(&DiagramState) -> bool) -> Option<usize>`. It looks at the focused pane's tab first, then the other visible tab.
- Inside each new `render_*_tab` call tree, grep for `active_tab_index` and replace it with the passed `idx` or the captured `tab_id`. The known in-render hits are the ones listed in the inventory. `integration_test_ui::apply(t, &ctx, idx, ..)` already takes `idx`.

- [ ] **Step 1: Write failing test.** `link_modal_opens_on_given_tab`: two diagram tabs, active = first. `open_link_database_modal(1, None)` sets `show_link_modal` on tab 1 only, and `dialog_tab` returns `Some(1)` when tab 1 is the secondary.
- [ ] **Step 2:** `cargo test --lib link_modal_opens_on_given_tab` → FAIL.
- [ ] **Step 3:** Implement the refactor. The rendering result must be the same: only the main pane calls these functions so far.
- [ ] **Step 4:** → PASS. Run `cargo test --lib diagram integration_test multi_compare file_viewer git_` → PASS, then `cargo check`.
- [ ] **Step 5:** Commit `refactor(tabs): render HTTP, diagram, Git, compare, test, audit and file tabs by index`.

### Task 4: Layout, right pane, focus and keyboard isolation

**Files:**
- Modify:
  - `src/window_egui/app_impl.rs`: move the body block from :2434 (`let is_table_tab`) to :3402 (`render_bottom_right_dock`) into `fn render_tab_body(&mut self, ui: &mut egui::Ui)`, as a pure move committed on its own. In `render_central_panel`, compute `db_context_rect` (:2416-2421) from the main pane's rect instead of `ui.max_rect()`.
  - `src/window_egui/split_view.rs` (layout, divider, right pane, focus, key isolation)
  - `src/window_egui/render_dialogs.rs` (the three right-bottom overlays get `-t.split_inset` added to their x offset)
- Test: `src/window_egui/split_view.rs`

**Interfaces:**
- Produces:
  ```rust
  /// Dipanggil dari render_central_panel setelah tab bar; menggambar body utama dan (bila ada) panel kanan.
  pub(crate) fn render_body(t: &mut Tabular, ui: &mut egui::Ui);
  fn render_secondary_pane(t: &mut Tabular, ui: &mut egui::Ui, idx: usize);
  /// Pisahkan event keyboard (Key, Text, Copy, Cut, Paste) dari event lain.
  pub(crate) fn split_keyboard_events(events: Vec<egui::Event>) -> (Vec<egui::Event>, Vec<egui::Event>);
  ```
  New `Tabular` field: `split_inset: f32`, the width of the right pane this frame (0 when not split).
- `render_body` steps:
  1. Run `prune`. With no split, call `t.render_tab_body(ui)` as today.
  2. Otherwise, split the available rect at `ratio`, with a 6 px divider (`Sense::drag`, `CursorIcon::ResizeHorizontal`; double-click resets to `DEFAULT_RATIO`).
  3. Render the **focused pane first**.
  4. Before rendering the unfocused pane, take its keyboard events out of `ctx.input_mut(|i| i.events)` with `split_keyboard_events`, and put them back after it renders.
  5. A pointer press inside a pane's rect (`i.pointer.any_pressed()` + `interact_pos`) sets `focus` for the next frame.
  6. The focused pane gets a 2 px `theme_accent` line on its top edge.
- Right pane:
  - A 24 px header: the tab title, `ICON_SWAP_HORIZ` "Swap panes" (enabled only when the active tab is pane-capable), and `ICON_CLOSE` "Close split".
  - Then `ui.push_id(("split_secondary", tab_id), ..)` around the kind dispatch (`render_http_tab` / `render_diagram_tab` / `render_git_tab` / `multi_compare_ui::render_tab` / `integration_test_ui::render_tab` / `security_audit_ui::render_tab` / `file_viewer_ui::render_tab`). This keeps two HTTP or two diagram tabs from sharing widget ids.

- [ ] **Step 1: Verify the job attribution assumption.** Grep the call trees of the seven renderers for `jobs.active`, `start_query_job`, `run_query_with_callback` and `spawn_query` (whatever the repo uses to enqueue a `QueryJob`; check `query_jobs.rs`). If one is found, it must pass its own tab id. Otherwise `sync_job_tabs` (query_jobs.rs:877) would bind it to the left tab. Record the result in the commit message.
- [ ] **Step 2: Write failing tests:**
  - `held_events_are_only_keyboard_events`: input `[Key(Enter, cmd), PointerMoved, Text("a"), Copy, Paste("x"), Zoom(1.1)]` → held `[Key, Text, Copy, Paste]`, kept `[PointerMoved, Zoom]`, order preserved.
  - `split_inset_is_zero_without_split`.
- [ ] **Step 3:** `cargo test --lib split_view` → FAIL.
- [ ] **Step 4:** Do the pure move (`render_tab_body`), rustfmt it and commit it separately (`refactor(ui): move tab body rendering into its own method`). Then implement `render_body`.
- [ ] **Step 5:** → PASS. Then the manual check, using a temporary example + `ViewportCommand::Screenshot` with `HOME` and `TABULAR_DATA_DIR` pointed at a scratch dir:
  - SQL left + HTTP right: Cmd+Enter in the URL field sends only the request. Click the editor, and Cmd+Enter runs only the SQL.
  - The diagram on the right does not react to H/V/L while you type SQL.
  - The divider drags.
  - The toast overlays do not cover the right pane.
- [ ] **Step 6:** Commit `feat(split): show a second tab beside the active one`.

### Task 5: Tab commands apply to the focused pane

**Files:**
- Modify:
  - `src/editor.rs`: `"Query: Close Tab"` / `"Query: Save Tab"` (:9376-9383). Add `pub(crate) fn save_tab_at(t, idx) -> Result<(), String>` for the File Viewer and HTTP branches of `save_current_tab` (:1012-1060); `save_current_tab` calls it for those kinds.
  - `src/window_egui/app_impl.rs`: `is_diagram_active` (:4624) and `Action::CloseTab` (:4638) use `focused_tab_index`. The Cmd+S branch (:5041) calls `save_tab_at(focused)` when the focus is on the right pane.
  - `src/window_egui/file_viewer_ui.rs`: `save_active` → `save_at(t, idx)` plus a wrapper.
  - `src/window_egui/app_menu.rs`: `"HTTP: Send Request"` (:767).
  - `src/window_egui/integration_test_ui.rs`: `run_active_suite` (:194).
  - `src/window_egui/git_jobs.rs`: `command_repo_key` (:701) reads the focused tab's `git_state`.
  - `src/window_egui/status_bar.rs`: context label (:38).
  - `src/window_egui/multi_compare_jobs.rs`: `visible` (:311-321) uses `is_tab_visible`.
- Test: `src/editor.rs`, `src/window_egui/app_menu.rs`

- [ ] **Step 1: Write failing tests:**
  - `close_command_closes_focused_pane_tab`: SQL active + HTTP secondary with `focus = Secondary`. `execute_command("Query: Close Tab")` → the HTTP tab is gone, `split == None`, and the active tab is the same SQL tab.
  - `send_request_targets_focused_http_tab`: HTTP active + HTTP secondary (both have a URL), focus Secondary. `run_extra_command("HTTP: Send Request")` → only the secondary's state has `is_loading == true`.
  - `command_repo_key_uses_focused_git_tab`.
- [ ] **Step 2:** `cargo test --lib -- close_command_closes_focused send_request_targets_focused command_repo_key_uses_focused` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS, together with the existing `git_command_repo_needs_one_clear_target` and `new_palette_commands_are_handled`.
- [ ] **Step 5:** Commit `feat(split): tab commands act on the focused pane`.

### Task 6: Tab bar, menu, palette and keymap

**Files:**
- Modify:
  - `src/window_egui/app_impl.rs`: tab context menu (:1976-2020) and tab click (:2027-2036), plus the keymap block (:4630-4721).
  - `src/window_egui/app_menu.rs`: `MENUS` View section after `"Tabs: Switch to Last Used Tab"` (:78), `PALETTE_COMMANDS`, `run_extra_command`.
  - `src/keymap.rs`: `Action` enum (:12) and `ActionSpec` table (:58+).
  - `src/window_egui/split_view.rs`.
- Test: `src/window_egui/app_menu.rs`, `src/keymap.rs`

**Interfaces:**
- Commands (the palette key equals the label shown in the palette):
  - `"View: Split Right"` → `pick_split_target`. On `Ok`, set `split` (focus Secondary) and run `switch_to_tab` when `switch_primary_to` is set. When already split, replace the secondary. On `Err(msg)` → `toasts.error(msg)`.
  - `"View: Close Split"` → `split = None` (the tab stays open). Info toast `"There is no split view to close"` when not split.
  - `"View: Focus Other Pane"` → toggle `focus`. Error toast when not split.
  - `"View: Swap Panes"` → swap only when the active tab is pane-capable. Otherwise `toasts.error("The SQL editor can only be shown in the main pane")`.
  - Menu labels: "Split Right", "Close Split", "Focus Other Pane", "Swap Panes".
- Keymap: `Action::ToggleSplit` (`id: "toggle_split"`, "Split right / close split", category "View", default `"Cmd+Backslash"`) and `Action::FocusOtherPane` (`id: "focus_other_pane"`, default `"Cmd+Alt+Backslash"`). First check that `egui::Key::from_name("Backslash")` parses (keymap.rs:147). If it does not, ship both without defaults. Wire them in the keymap block next to `Action::NextTab` (:4686), gated by `!overlay_open`.
- Tab bar:
  - Clicking the secondary tab sets `focus = Secondary` and does not call `switch_to_tab`.
  - The secondary tab gets a muted `theme_accent` underline and the hover text "Shown in the right pane".
  - New context menu entries: `"{ICON_VERTICAL_SPLIT} Open to the Side"`, shown when the tab is pane-capable and not active. It sets `split = Some(SplitView { secondary_tab_id: tab.id, focus: Secondary, ratio: previous ratio or DEFAULT_RATIO })`. `"Close Split"` is shown when the tab is the secondary.

- [ ] **Step 1: Write failing tests:**
  - `split_commands_are_handled`: for each of the four keys, `run_extra_command(&mut Tabular::new(), key)` returns true.
  - `split_right_moves_capable_active_tab_right`: SQL then HTTP (active). `"View: Split Right"` → active is the SQL tab, and the secondary is the HTTP id.
  - The existing `default_bindings_have_no_conflicts` (keymap.rs:756) still passes, and so does `every_view_menu_command_runs_instead_of_opening_a_table` (Wave 1B Task 1).
- [ ] **Step 2:** `cargo test --lib -- split_commands_are_handled split_right_moves` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. `cargo test --test ui_english_strings --test ui_glyph_coverage` → PASS.
- [ ] **Step 5:** Commit `feat(split): menu, palette, shortcuts and tab actions for split view`.

### Task 7: Session restore of the split (format stays version 2)

**Files:**
- Modify: `src/session_restore.rs` (`SessionSnapshot` :104, `snapshot` :355, `live_fingerprint` :378, `restore_tabs` :561)
- Test: `src/session_restore.rs` (`#[cfg(test)]`, next to `version_1_session_still_restores_query_and_viewer_tabs` at :1162)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
  pub struct SessionSplit { pub secondary_index: usize, #[serde(default)] pub focus_secondary: bool, #[serde(default = "default_ratio")] pub ratio: f32 }
  // di SessionSnapshot:
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub split: Option<SessionSplit>,
  ```
- **`SESSION_VERSION` stays 2.** The field is additive and optional. `SessionSnapshot` has no `deny_unknown_fields`, so the current release ignores it. Bumping to 3 would make `parse_session` (:509, `1..=SESSION_VERSION`) in the current release throw the whole session away. Update the doc comment at :17-18 to say so.
- `snapshot` / `live_fingerprint`: map the secondary tab to its index among the *written* tabs. `session_tab` can skip tabs, which is why `active_index` is counted the same way at :362-364. Hash `(secondary_index, focus_secondary, (ratio * 100.0) as i32)`.
- `restore_tabs`: record `secondary_target = Some(query_tabs[active_tab_index].id)` when `i == split.secondary_index` and the tab opened, in the same place as `active_target` (:607-609). After the final `switch_to_tab` (:618-622), set `split` only when `resolve_secondary` accepts it. Otherwise drop it and log `log::debug!("[SESSION] split target not restored")`, with no toast.

- [ ] **Step 1: Write failing tests:**
  - `version_2_session_without_split_parses`: the current v2 JSON parses with `split == None`.
  - `split_survives_snapshot_and_restore`: SQL + HTTP draft secondary, focus Secondary, ratio 0.6 → `snapshot` → JSON → `parse_session` → `restore_tabs` → same layout. Use the existing restore test harness at :1402-1560.
  - `split_to_skipped_tab_is_dropped`: a secondary index pointing at a `SecurityAudit` tab whose project is missing → `split == None`, and the tabs restore.
- [ ] **Step 2:** `cargo test --lib session_restore` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Then the full gates: `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features collab -- -D warnings`, `cargo fmt --all --check`, `cargo test` → all pass. `perf_big_document` may fail under full-suite load; rerun it alone before calling it a regression.
- [ ] **Step 5:** Docs:
  - Add a row "Split view | `src/window_egui/split_view.rs` | …" to the `AGENTS.md` layout table, keeping it short: the main pane is `active_tab_index`; the right pane holds a pane-capable tab by id; keys go to the focused pane.
  - Mark roadmap §3.1 item 7 as done in Wave 1, noting that detaching to a window and SQL in the right pane are not part of it.
- [ ] **Step 6:** Commit `feat(session): restore split view`.

## Out of scope (and why)

- **SQL editor or table browse in the right pane.** These tabs share `Tabular::editor` and the global grid state (`current_table_*`, pagination, filters, `current_connection_id`). Showing two of them needs the editor-per-pane refactor that 1B ruled out. The user's case "query beside a request, diagram or diff" is covered with the SQL tab on the left.
- **Redis browser, DBA monitor and User manager in the right pane.** They render inline, and their actions (`redis_action`, `dba_action`, `user_mgr_action`) are handled after render against `active_tab_index`. They can follow the HTTP/diagram extraction pattern later.
- **CSV/XLSX file tabs in the right pane.** `apply_table_to_grid` writes the global grid.
- **Detaching a tab to its own window.** The roadmap defers it explicitly.
- **More than two panes, vertical (top/bottom) split, a separate tab bar per pane, dragging a tab into a pane.** Not needed for the stated use cases. One tab bar plus "Open to the Side" keeps the tab-bar code (app_impl.rs:1644-2320) almost unchanged.
