# Wave 5A: Diagram Undo/Redo and Diagram Commands

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every change to a database diagram (move, group, relation, note, import, layout) can be undone and redone with Cmd+Z / Cmd+Shift+Z, from the toolbar and from a new **Diagram** menu. The same command layer carries every later Wave 5 feature (5B to 5F).

**Architecture:**
- Snapshot history, not an operation log. `render_diagram` already sets `DiagramState::save_requested` after every change that must persist (≈60 sites in `src/diagram_view.rs`; the caller takes it at `src/window_egui/app_impl.rs:2827`). The history piggybacks on that contract: when a change is "settled" (no drag, no text field focused), it serializes the document part of the state and pushes the previous snapshot. No mutation site has to learn about undo.
- New headless module `src/diagram_history.rs`: `DiagramDoc` (the undoable fields), `DiagramHistory` (bounded undo/redo stacks of `Arc<[u8]>` JSON snapshots, cheap to clone because the caller clones the whole state on every save, app_impl.rs:2819/2836).
- New headless module `src/diagram_commands.rs`: `DiagramCommand` enum and a queue on `DiagramState` (`pending_commands`). Keyboard, toolbar and the menu bar all push commands; `render_diagram` drains the queue once per frame. Pure commands are applied in place; commands that need the app (files, connections) become `DiagramAction`s.
- The menu bar gets a top-level **Diagram** menu (`src/window_egui/app_menu.rs` `MENUS`), so every entry is also a palette command. `run_extra_command` routes `"Diagram: …"` keys to the focused diagram tab.

**Tech Stack:** Rust 2024, eframe/egui, serde/serde_json, `egui_icons` (`ICON_UNDO`, `ICON_REDO` verified present in egui_icons 0.0.1).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.5 item 1 ("Undo/redo kanvas (prasyarat fitur lain)"); gap table §2.4 row 1.

**Concurrent work:** the split-view plan (`2026-12-18-wave-1-split-view.md` Task 3) moves the diagram block of `render_central_panel` (app_impl.rs:2815-2850) into `fn render_diagram_tab(&mut self, ui, idx)` and adds `tab_idx: usize` to `handle_diagram_action` (window_egui/diagram.rs:235). Line numbers below are from `wave-0` before that refactor; if the signatures already carry a tab index, pass it through instead of `active_tab_index`.

## Global Constraints

- Style helpers live in `crate::window_egui::style` (`tokens`, `Tone`, `tone_color`, `confirm_dialog` at style.rs:739/:765/:1411). Diagram view modules may import it, as `src/diagram_notes_view.rs:17` does; the headless modules named in this plan must not.
- Comments and doc comments in Bahasa Indonesia; UI strings in English (`tests/ui_english_strings.rs`).
- Icons only from `egui_icons::icons::ICON_*`; run `cargo test --test ui_glyph_coverage` after adding any.
- New UI code takes spacing/text/radius from `style::tokens` and status colours from `style::Tone`.
- Every user-facing action has a menu bar entry (`MENUS` in `src/window_egui/app_menu.rs`) and so a palette command; menu labels unique per menu, dialogs end in "…" (test `every_menu_label_is_unique_within_its_menu_and_dialogs_use_ellipsis`).
- Headless modules (`diagram_history`, `diagram_commands`) never import `window_egui` and never take `&mut Tabular`.
- No network/DB call and no `block_on` in render paths (`tests/no_block_on_in_ui.rs`).
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all --check` clean; format touched files with `rustfmt --edition 2024 <file>`.
- New persistent fields use `#[serde(default)]` (+ `skip_serializing_if` when empty) so older diagram files and older clients that read synced diagrams keep working. Runtime-only fields use `#[serde(skip)]`.
- Do not `git stash` in this repo; commit per task.

## Review Focus

1. **Undo after a schema reload never resurrects dropped columns or tables.** Reloading the schema (`apply_diagram_schema`, window_egui/diagram.rs:1126) clears the history; Cmd+Z right after a reload does nothing. Test: `schema_apply_clears_history` (Task 2).
2. **Undo does not move the viewport or close panels.** Undo restores the document fields only; `pan`, `zoom`, open panels, running jobs and linked-database containers stay as they are. Test: `undo_keeps_view_and_runtime_fields` (Task 1).
3. **Typing in a note or group-name field is one undo step, not one per keystroke.** Changes are committed when no text field has focus. Test: `busy_frames_coalesce_into_one_step` (Task 1).
4. **A plain table drag (overlap prevention off) is saved and undoable.** Today the drag-stop branch only sets `save_requested` when `prevent_overlap` is on (diagram_view.rs:3144-3149 for tables, :2071-2076 for groups), so the move is neither autosaved nor undoable. Test: `drag_without_overlap_prevention_is_saved_and_undoable` (Task 2).
5. **Memory stays bounded on huge diagrams.** 100 steps and 64 MiB of snapshots at most; the oldest step is dropped first. Test: `history_drops_oldest_over_budget` (Task 1).

---

### Task 1: `diagram_history` core (headless)

**Files:**
- Create: `src/diagram_history.rs` (register `pub mod diagram_history;` in `src/lib.rs` after `pub mod diagram_flow_view;` at :50, alphabetical)
- Test: `src/diagram_history.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces:
  ```rust
  /// Bagian state yang bisa di-undo. Tampilan (pan/zoom/toggle tampil) dan
  /// field runtime sengaja tidak ikut.
  #[derive(Clone, Debug, Serialize, Deserialize)]
  pub struct DiagramDoc {
      pub nodes: Vec<DiagramNode>,              // tanpa node milik link (diagram_links::is_linked_id)
      pub groups: Vec<DiagramGroup>,            // tanpa group milik link
      pub deleted_group_ids: Vec<String>,
      pub virtual_relations: Vec<VirtualRelation>,
      pub notes: Vec<DiagramNote>,              // tanpa note ber-anchor link
      pub endpoint_links: Vec<EndpointLink>,
      pub flow_cards: Vec<FlowCard>,
      pub diagram_title: Option<String>,
  }
  impl DiagramDoc {
      pub fn capture(state: &DiagramState) -> Self;
      /// Tulis dokumen ke state. Node/group/note milik link yang ada di state dipertahankan.
      pub fn apply(self, state: &mut DiagramState);
  }
  pub const MAX_STEPS: usize = 100;
  pub const MAX_BYTES: usize = 64 * 1024 * 1024;
  #[derive(Clone, Debug, Default)]
  pub struct DiagramHistory { /* undo: VecDeque<Arc<[u8]>>, redo: Vec<Arc<[u8]>>, baseline: Option<Arc<[u8]>>, dirty: bool, bytes: usize */ }
  impl DiagramHistory {
      /// Dipanggil sekali per frame setelah render. `changed` = frame ini meminta simpan;
      /// `busy` = ada drag atau field teks fokus. Commit hanya saat dirty && !busy.
      pub fn observe(&mut self, state: &DiagramState, changed: bool, busy: bool);
      pub fn can_undo(&self) -> bool;
      pub fn can_redo(&self) -> bool;
      /// true bila state berubah. Menandai state.save_requested = true.
      pub fn undo(&mut self, state: &mut DiagramState) -> bool;
      pub fn redo(&mut self, state: &mut DiagramState) -> bool;
      /// Lupakan semua langkah; baseline diambil ulang di observe berikutnya.
      pub fn clear(&mut self);
  }
  ```
- `observe` rules: if `baseline` is `None`, capture it and return (no step). If `changed`, set `dirty = true`. If `dirty && !busy`: serialize `DiagramDoc::capture(state)` with `serde_json::to_vec`; if bytes differ from `baseline`, push `baseline` to `undo`, clear `redo`, set `baseline = new`; always reset `dirty`. Trim from the front while `undo.len() > MAX_STEPS || bytes > MAX_BYTES`.
- `undo`: pop `undo` → push current `baseline` to `redo` → deserialize popped bytes into `DiagramDoc` and `apply` → `baseline = popped` → `state.save_requested = true`. A deserialize error (should never happen) logs `log::warn!("[DIAGRAM] …")`, drops the step and returns false. `redo` mirrors it.
- `DiagramHistory` is not serialized; `Clone` clones `Arc`s only.

- [ ] **Step 1: Write failing tests** (fixture: `DiagramState::default()` with two `DiagramNode { id, pos, ..Default::default() }`):
  - `first_observe_only_sets_baseline`: `observe(&s, false, false)` → `!can_undo()`.
  - `change_then_undo_restores_position`: observe; move node "a" from (0,0) to (50,0); `observe(&s, true, false)`; `undo(&mut s)` → node "a" pos == (0,0), `s.save_requested`; `redo` → (50,0).
  - `no_op_change_adds_no_step`: `observe(&s, true, false)` without a real change → `!can_undo()`.
  - `busy_frames_coalesce_into_one_step`: three edits each followed by `observe(&s, true, true)`, then `observe(&s, false, false)` → exactly one undo step; after `undo` all three edits are gone.
  - `new_change_clears_redo`.
  - `undo_keeps_view_and_runtime_fields`: set `pan = (10,10)`, `zoom = 2.0`, `relations_panel = Some("a")` after the change; after `undo` they are unchanged.
  - `linked_nodes_survive_undo`: state contains a linked node whose id is `crate::diagram_links::namespaced(&link_id, "orders")` with a `link_id` that starts with the module's `LINK_PREFIX` (see `link_id_of`, diagram_links.rs:53); undo of an unrelated move keeps it.
  - `history_drops_oldest_over_budget`: 105 distinct moves → `undo` succeeds exactly 100 times.
- [ ] **Step 2:** `cargo test --lib diagram_history` → FAIL (module missing).
- [ ] **Step 3:** Implement `src/diagram_history.rs`.
- [ ] **Step 4:** `cargo test --lib diagram_history` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): snapshot undo/redo history`.

### Task 2: Wire history into the diagram state and lifecycle

**Files:**
- Modify: `src/models/structs.rs` (`DiagramState` :963-1231: add `#[serde(skip)] pub history: crate::diagram_history::DiagramHistory` after `flow_gen` :1230; `impl Default for DiagramState` :1705: `history: Default::default()`; exhaustive `DiagramState { .. }` literals in tests, e.g. `src/diagram_api_rail.rs:481`, `src/diagram_links.rs:488/508/570/603/711`, get the field or `..Default::default()`)
- Modify: `src/diagram_view.rs`:
  - rename the body of `render_diagram` (:1130) to `fn render_diagram_frame(ui, state) -> Option<DiagramAction>`; new `pub fn render_diagram` calls it, then `state.history.observe(state_ref, changed, busy)` where `changed = state.save_requested` and `busy = state.dragging_node.is_some() || ui.ctx().egui_wants_keyboard_input() || pointer is down on the canvas`. (Borrow: take the history out with `std::mem::take`, observe, put it back.)
  - table drag stop (:3144-3149): `state.save_requested = true` regardless of `prevent_overlap`; group drag stop (:2071-2076): same.
  - `import_json` (:203-222): keep the history across `*state = new_state` (`let history = std::mem::take(&mut state.history); … state.history = history;`) so an import is one undo step.
- Modify: `src/window_egui/diagram.rs` `apply_diagram_schema` (:1126): `state.history.clear()` right after `merge_schema(..)` (:1171).
- Test: `src/diagram_view.rs` tests module (:8087; reuse `canvas_origin` :9437 and the `ctx.run_ui` step pattern of `test_card_stays_on_click_and_can_be_dragged` :9649), `src/window_egui/diagram.rs` tests (:1987 module).

**Interfaces:**
- Consumes: `DiagramHistory::{observe, undo, clear}` (Task 1).
- Produces: `DiagramState::history` (runtime only). Contract for later tasks: **a mutation that should be undoable sets `save_requested = true`**, exactly as today.

- [ ] **Step 1: Write failing tests:**
  - `drag_without_overlap_prevention_is_saved_and_undoable` (diagram_view.rs): `prevent_overlap = false`, one node; drive pointer press on the node header, two moves of +40 px, release; assert `save_requested` was set on the release frame (capture before the next frame) and node moved; then `state.history.undo(&mut state)` → original pos.
  - `import_keeps_history` — call a new pure helper `fn replace_document(state: &mut DiagramState, new_state: DiagramState)` used by `import_json`; after it, `history.can_undo()` after one `observe(.., true, false)`.
  - `schema_apply_clears_history` (window_egui/diagram.rs): build a `Tabular::new()` with a diagram tab (pattern `tab_with_dialog` :2021), push one undo step, call `apply_diagram_schema` with a `SchemaSnapshot` containing the same table → `!can_undo()`.
- [ ] **Step 2:** `cargo test --lib -- drag_without_overlap import_keeps_history schema_apply_clears_history` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Same command → PASS; `cargo test --lib diagram` → PASS (existing diagram tests unchanged).
- [ ] **Step 5:** Commit `feat(diagram): record undo steps; drags are always saved`.

### Task 3: Command queue, shortcuts and toolbar buttons

**Files:**
- Create: `src/diagram_commands.rs` (register in `src/lib.rs` next to `diagram_api_rail_view`)
- Modify: `src/models/structs.rs` (`DiagramState`: `#[serde(skip)] pub pending_commands: Vec<crate::diagram_commands::DiagramCommand>`), `src/diagram_view.rs` (drain at the top of `render_diagram_frame`, after the rail block :1135-1145; key handling inside the `ui.input_mut` block :1277-1368; toolbar buttons before the Layout menu :3313)
- Test: `src/diagram_commands.rs`, `src/diagram_view.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, PartialEq)]
  pub enum DiagramCommand { Undo, Redo }   // 5B-5F add variants here
  pub enum Applied { Done, NotApplicable(&'static str), App(crate::diagram_view::DiagramAction) }
  /// Terapkan perintah murni ke state; perintah yang butuh app dikembalikan sebagai aksi.
  pub fn apply(state: &mut DiagramState, cmd: DiagramCommand, view_size: egui::Vec2) -> Applied;
  /// Kunci palette "Diagram: Undo" → Undo, dst.
  pub fn from_palette_key(key: &str) -> Option<DiagramCommand>;
  ```
- Shortcuts (only when `!typing`, same guard as :1279): Cmd+Z → Undo; Cmd+Shift+Z and Cmd+Y → Redo. Use `i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z)` before the plain Cmd+Z check (pattern `src/data_table/grid_ui.rs:560-564`).
- `NotApplicable(msg)` becomes `DiagramAction::Info(msg)` ("Nothing to undo", "Nothing to redo").
- Toolbar: two `toolbar_square_button` (:288) entries "Undo" / "Redo" with `ICON_UNDO` / `ICON_REDO`, disabled look when `!can_undo()` / `!can_redo()`, hover text "Undo (Cmd+Z)" / "Redo (Cmd+Shift+Z)".

- [ ] **Step 1: Write failing tests:**
  - `from_palette_key_maps_undo_redo` and `unknown_key_is_none`.
  - `apply_undo_without_history_is_not_applicable`.
  - `cmd_z_undoes_last_change` (diagram_view.rs, ctx harness): move a node via `state.nodes[0].pos`, set `save_requested`, run one empty frame (commit), send `egui::Event::Key { key: Z, modifiers: COMMAND, pressed: true, .. }` → position restored.
  - `cmd_z_is_ignored_while_typing`: open the search box (`show_search = true`, focus its text field by clicking it) → Cmd+Z leaves the node moved.
- [ ] **Step 2:** `cargo test --lib -- diagram_commands cmd_z_` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --test ui_glyph_coverage` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): undo/redo shortcuts and toolbar buttons`.

### Task 4: Diagram menu and palette routing

**Files:**
- Modify: `src/window_egui/app_menu.rs` (`MENUS` :26: new `("Diagram", &[ Item("Undo", "Diagram: Undo", None), Item("Redo", "Diagram: Redo", None) ])` between "Project" (:115) and "Tools" (:129); `PALETTE_COMMANDS` (:177) gets `("Diagram: Undo", "Undo the last diagram change")` and `("Diagram: Redo", "Redo the last undone diagram change")` — later waves add their keys to `MENUS`, `PALETTE_COMMANDS` and `diagram_commands::from_palette_key` together; `run_extra_command` (:661) new arm)
- Create: `src/window_egui/diagram_command_route.rs` (`mod diagram_command_route;` in `src/window_egui/mod.rs`)
- Test: `src/window_egui/app_menu.rs` tests (:935), `src/window_egui/diagram_command_route.rs`

**Interfaces:**
- Consumes: `diagram_commands::from_palette_key` (Task 3).
- Produces: `pub(crate) fn run(t: &mut Tabular, key: &str) -> bool` — finds the target tab (`split_view::focused_tab_index(t)` when `split_view` exists, else `t.active_tab_index`; if that tab has no `diagram_state`, the first visible diagram tab), pushes the command onto `pending_commands` and requests a repaint. Without any diagram tab: `t.toasts.info("Open a database diagram first (Project > Database Diagram)")`, return `true` (handled).
- `run_extra_command`: `k if k.starts_with("Diagram: ") => return diagram_command_route::run(t, k)` before the `_ => return false` fallthrough (:921).

- [ ] **Step 1: Write failing tests:**
  - Add `"Diagram: Undo"`, `"Diagram: Redo"` to `NEW_COMMANDS` (:929) so `new_palette_commands_are_handled` covers them.
  - `diagram_command_targets_diagram_tab`: `Tabular::new()`, create a diagram tab (`create_new_tab` + `diagram_state = Some(DiagramState::default())`), run `"Diagram: Redo"` → that tab's `pending_commands == [Redo]`.
  - `diagram_command_without_diagram_tab_is_handled`.
- [ ] **Step 2:** `cargo test --lib app_menu diagram_command` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS, including `every_menu_label_is_unique_within_its_menu_and_dialogs_use_ellipsis` and `new_palette_commands_are_handled_by_the_extra_executor`.
- [ ] **Step 5:** Commit `feat(diagram): Diagram menu with undo and redo`.

### Task 5: Docs

**Files:**
- Modify: `docs/DIAGRAM_STORAGE.md` (short "Undo and redo" section: what is undoable, what is not — viewport, linked containers, schema reload), `docs/USER_GUIDE.md` (diagram shortcuts), `docs/WHATS_NEW.md` (entry under the upcoming version heading), `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.5 item 1 (*Selesai (Wave 5A)* note)

- [ ] **Step 1:** Write the sections (English).
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS (bundled guides still load).
- [ ] **Step 3:** Commit `docs(diagram): undo and redo`.
