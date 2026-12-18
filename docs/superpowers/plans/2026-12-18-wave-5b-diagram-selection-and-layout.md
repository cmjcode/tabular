# Wave 5B: Multi-Select, Align, Distribute and Hierarchical Layout

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Select several tables (Cmd+click, Shift+drag marquee, Cmd+A), move them together, align them (left, centre, right, top, middle, bottom), distribute them evenly, and arrange the diagram (or the selection) in layers that follow foreign-key direction: referenced tables above the tables that point at them.

**Architecture:**
- Pure geometry in two new headless modules: `src/diagram_selection.rs` (selection set helpers, marquee hit test, align, distribute) and `src/diagram_layout.rs` (layered "Sugiyama-lite" layout). Both take `&mut [DiagramNode]` plus plain data and are unit-tested without egui `Ui`.
- `DiagramState` gets runtime-only `selected_nodes: BTreeSet<String>` and `marquee: Option<(Pos2, Pos2)>` (diagram coordinates). Persisted layout changes go through `save_requested`, so each align/distribute/arrange is one undo step (Wave 5A contract).
- New `DiagramCommand` variants (5A `src/diagram_commands.rs`) drive keyboard, the floating selection bar, the Layout toolbar menu and the **Diagram** menu.

**Tech Stack:** Rust 2024, eframe/egui. Icons verified in egui_icons 0.0.1: `ICON_ALIGN_HORIZONTAL_LEFT`, `ICON_ALIGN_HORIZONTAL_CENTER`, `ICON_ALIGN_HORIZONTAL_RIGHT`, `ICON_ALIGN_VERTICAL_TOP`, `ICON_ALIGN_VERTICAL_CENTER`, `ICON_ALIGN_VERTICAL_BOTTOM`, `ICON_HORIZONTAL_DISTRIBUTE`, `ICON_VERTICAL_DISTRIBUTE`, `ICON_ACCOUNT_TREE`, `ICON_SELECT_ALL`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.5 item 2 ("Multi-select, align, distribute; layout hierarkis mengikuti arah FK"); gap §2.4 row 4 (`src/diagram_view.rs:7589` is the current force-directed `auto_arrange`).

**Depends on:** Wave 5A (`DiagramCommand`, `pending_commands`, Diagram menu, undo contract). Signatures in `src/diagram_view.rs` / `src/window_egui/diagram.rs` may have gained a tab index from the split-view refactor; pass it through.

## Global Constraints

- Style helpers live in `crate::window_egui::style` (`tokens`, `Tone`, `tone_color`, `confirm_dialog` at style.rs:739/:765/:1411). Diagram view modules may import it, as `src/diagram_notes_view.rs:17` does; the headless modules named in this plan must not.
- Comments in Bahasa Indonesia; UI strings English; icons from `egui_icons::icons::ICON_*` only; run `cargo test --test ui_glyph_coverage` after adding icons.
- New UI uses `style::tokens` (`SPACE_*`, `TEXT_*`, `RADIUS_*`) and `style::Tone`, not literals.
- Each user-facing command has a Diagram menu entry (`MENUS`, `src/window_egui/app_menu.rs`) and so a palette command.
- `diagram_selection` and `diagram_layout` are headless: no `egui::Ui`, no `window_egui` import (geometry types `egui::Pos2/Rect/Vec2` are fine, as in `src/diagram_lod.rs`).
- Tables from linked databases (`crate::diagram_links::is_linked_id`) never move: they are skipped by every move, align, distribute and layout.
- A layout change sets `state.save_requested = true` once per command (one undo step).
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` clean; no `block_on`.

## Review Focus

1. **Shift is already taken on tables.** Shift+drag of a *table* drops it into a group (`diagram_view.rs:2471-2487`) and Shift/Ctrl+click on a *column* links columns (:2793-2830). The marquee starts only from Shift+drag on the empty background; table and column behaviour stays as is. Test: `shift_drag_on_table_still_drops_into_group` (Task 2).
2. **Dragging one selected table moves the whole selection, but linked tables stay.** Test: `drag_moves_selection_except_linked` (Task 2).
3. **Foreign-key cycles and self references do not hang or panic the layout.** `a → b → a` and `a → a` produce a finite layered layout. Test: `cycle_and_self_reference_terminate` (Task 4).
4. **Align never stacks tables on top of each other.** Align-left of two tables that overlap vertically pushes the lower one down (keeping order). Test: `align_left_separates_overlaps` (Task 3).
5. **Large diagrams stay responsive.** Hierarchical layout of 2,000 tables / 3,000 relations finishes in under 1 s in a debug test build. Test: `layout_2000_tables_is_fast` (Task 4, `#[ignore]` manual benchmark like `bench_large_diagram` at `diagram_view.rs:9249`; timing tests are load sensitive, so CI does not run it).

---

### Task 1: Selection model (headless)

**Files:**
- Create: `src/diagram_selection.rs` (`pub mod diagram_selection;` in `src/lib.rs`, alphabetical after `diagram_search` :61)
- Modify: `src/models/structs.rs` `DiagramState` (:963): `#[serde(skip)] pub selected_nodes: std::collections::BTreeSet<String>`, `#[serde(skip)] pub marquee: Option<(eframe::egui::Pos2, eframe::egui::Pos2)>`; `Default` (:1705)
- Test: `src/diagram_selection.rs`

**Interfaces:**
- Produces:
  ```rust
  /// Tabel (bukan link) yang kotaknya beririsan dengan persegi marquee (koordinat diagram).
  pub fn nodes_in_rect(nodes: &[DiagramNode], rect: egui::Rect) -> BTreeSet<String>;
  pub fn toggle(sel: &mut BTreeSet<String>, id: &str);
  /// Id terpilih yang masih ada dan bukan link (buang id basi setelah schema sync/undo).
  pub fn prune(sel: &mut BTreeSet<String>, nodes: &[DiagramNode]);
  pub fn bounds(nodes: &[DiagramNode], sel: &BTreeSet<String>) -> Option<egui::Rect>;
  /// Geser semua node terpilih (kecuali link) sejauh `delta`.
  pub fn move_selected(nodes: &mut [DiagramNode], sel: &BTreeSet<String>, delta: egui::Vec2);
  ```
- [ ] **Step 1: Write failing tests:** `nodes_in_rect_uses_intersection_and_skips_linked`, `toggle_adds_then_removes`, `prune_drops_missing_and_linked`, `bounds_of_empty_selection_is_none`, `move_selected_skips_linked`.
- [ ] **Step 2:** `cargo test --lib diagram_selection` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): selection model`.

### Task 2: Selection on the canvas (click, Cmd+click, marquee, group move)

**Files:**
- Modify: `src/diagram_view.rs`:
  - background drag (:1159-1162): when `shift` is held at drag start and not hand mode, update `state.marquee` instead of panning; on drag stop set `selected_nodes = nodes_in_rect(..)` (Shift adds to the existing selection) and clear `marquee`; draw the marquee rect (fill `ui.visuals().selection.bg_fill` at low alpha, stroke `ui.visuals().selection.stroke`).
  - node click (:2306-2308): plain click on a table → `selected_nodes = {id}`; Cmd+click (`i.modifiers.command`) → `toggle`. Linked tables can be selected (for align as anchor) but never move.
  - node drag (:2465-2470 and apply block :3138-3142): if the dragged id is in `selected_nodes`, call `move_selected(&mut state.nodes, &sel, drag_delta / scale)`; otherwise behave as today and set `selected_nodes = {id}`.
  - drag stop (:3144): with `prevent_overlap`, resolve overlaps once with the dragged id as mover (existing call).
  - selection outline: after the node border, a 2 px `ui.visuals().selection.stroke.color` rect at `node_rect.expand(3.0 * scale)` for selected ids.
  - background click that clears selection (:3077-3093): also `selected_nodes.clear()`; Esc (:1283-1295) clears it too.
  - `prune(&mut state.selected_nodes, &state.nodes)` at frame start.
- Modify: `src/diagram_commands.rs`: `DiagramCommand::SelectAll` (all non-linked tables), `ClearSelection`; Cmd+A in the key block (only when `!typing`).
- Test: `src/diagram_view.rs` tests (harness `canvas_origin` :9437, step closure as in :9649-9690)

- [ ] **Step 1: Write failing tests:** `click_selects_one_table`, `cmd_click_toggles_selection`, `shift_drag_on_background_selects_tables_in_rect` (assert `pan` unchanged), `plain_drag_on_background_still_pans`, `drag_moves_selection_except_linked`, `shift_drag_on_table_still_drops_into_group`, `cmd_a_selects_all_and_esc_clears`.
- [ ] **Step 2:** `cargo test --lib diagram_view -- click_selects cmd_click shift_drag plain_drag drag_moves cmd_a` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib diagram` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): select several tables and move them together`.

### Task 3: Align and distribute

**Files:**
- Modify: `src/diagram_selection.rs`, `src/diagram_commands.rs`, `src/diagram_view.rs` (floating selection bar), `src/window_egui/app_menu.rs` (Diagram menu)
- Test: `src/diagram_selection.rs`, `src/window_egui/app_menu.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum Align { Left, CenterH, Right, Top, Middle, Bottom }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum Axis { Horizontal, Vertical }
  /// Sejajarkan ke tepi/pusat kotak pembatas seleksi; lalu pisahkan yang bertumpuk
  /// di sumbu lain dengan jarak `gap`, urutan dipertahankan. Butuh >= 2 tabel bergerak.
  pub fn align(nodes: &mut [DiagramNode], sel: &BTreeSet<String>, how: Align, gap: f32) -> bool;
  /// Jarak antar-tepi sama; tabel pertama dan terakhir (urut posisi) tetap. Butuh >= 3.
  pub fn distribute(nodes: &mut [DiagramNode], sel: &BTreeSet<String>, axis: Axis) -> bool;
  ```
  `gap = 20.0` (same padding as `resolve_all_overlaps(.., 20.0, ..)`).
- Commands: `DiagramCommand::Align(Align)`, `DiagramCommand::Distribute(Axis)`; `NotApplicable("Select at least two tables")` / `("Select at least three tables")`; success sets `save_requested`.
- Floating selection bar: shown at the top centre of the canvas while `selected_nodes.len() >= 2` (same placement idea as `render_focus_chip` :4419): label "{n} tables", six align buttons, two distribute buttons, each with hover text ("Align left", "Align centres", "Align right", "Align top", "Align middles", "Align bottom", "Distribute horizontally", "Distribute vertically").
- Diagram menu items: "Select All Tables", "Align Left", "Align Center", "Align Right", "Align Top", "Align Middle", "Align Bottom", "Distribute Horizontally", "Distribute Vertically" (keys `"Diagram: …"`, mapped in `diagram_commands::from_palette_key`).

- [ ] **Step 1: Write failing tests:**
  - `align_left_sets_same_x`: three tables at x 10/50/90, non-overlapping in y → all x == 10.
  - `align_left_separates_overlaps`: two tables at (10,0) and (90,30), both 100 tall → after align, second.y >= first.y + first.size.y + 20.
  - `align_center_uses_bounds_centre`, `align_bottom_matches_bottom_edges`.
  - `distribute_horizontal_equal_gaps`: four tables with widths 100/50/80/100 → equal gaps between consecutive edges (±0.5), first and last unchanged.
  - `align_with_one_table_is_noop` (returns false), `distribute_needs_three`.
  - `align_skips_linked_tables`.
  - Add the new keys to `NEW_COMMANDS` in `app_menu.rs` tests (:929).
- [ ] **Step 2:** `cargo test --lib -- diagram_selection app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; glyph test PASS.
- [ ] **Step 5:** Commit `feat(diagram): align and distribute selected tables`.

### Task 4: Hierarchical layout (headless)

**Files:**
- Create: `src/diagram_layout.rs` (`pub mod diagram_layout;` in `src/lib.rs`)
- Test: `src/diagram_layout.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
  pub enum LayoutDirection { #[default] TopDown, LeftRight }
  /// Pasangan (child, parent) dari FK node (`DiagramNode::foreign_keys`) dan
  /// `virtual_relations`; tanpa duplikat, tanpa self-reference.
  pub fn relation_pairs(state: &DiagramState) -> Vec<(String, String)>;
  /// Susun `ids` (None = semua tabel non-link) berlapis: parent di lapis atas.
  /// Posisi tabel lain tidak berubah; hasil dimulai di pojok kiri-atas kotak
  /// pembatas tabel yang ditata (supaya tidak "melompat").
  pub fn hierarchical_layout(
      nodes: &mut [DiagramNode],
      pairs: &[(String, String)],
      ids: Option<&BTreeSet<String>>,
      dir: LayoutDirection,
  );
  ```
- Algorithm (the part signatures don't fix):
  1. Graph on the chosen ids, edges parent → child. Break cycles with an iterative DFS in id order: back edges are reversed (no recursion; 2,000-node chains must not overflow the stack).
  2. Layer = longest path from a root (parents first), computed by Kahn topological order.
  3. Order inside layers: initial order by id; then 4 sweeps alternating down/up, each placing a node at the mean index (barycenter) of its neighbours in the previous layer; ties keep the previous order (stable sort) so the result is deterministic.
  4. Coordinates (TopDown): layer gap 80, node gap 40; each layer is centred on the widest layer; layer height = tallest node in it. LeftRight swaps axes.
  5. Connected components are laid out separately and placed side by side (gap 120) in order of size (largest first); tables without any relation go into a grid below everything (`ceil(sqrt(n))` columns, gap 40).
- [ ] **Step 1: Write failing tests:** `parent_is_above_child` (orders → users: users.y + users.size.y < orders.y), `chain_has_one_node_per_layer`, `cycle_and_self_reference_terminate`, `isolated_tables_go_below`, `result_has_no_overlaps` (use `crate::diagram_view::check_nodes_overlap(&nodes, 0.0) == false`), `layout_is_deterministic` (two runs → same positions), `only_selected_ids_move`, `linked_tables_never_move`, `left_right_puts_parent_left`, `layout_2000_tables_is_fast` (`#[ignore]`).
- [ ] **Step 2:** `cargo test --lib diagram_layout` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --release --lib layout_2000_tables_is_fast -- --ignored --nocapture` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): layered layout that follows foreign keys`.

### Task 5: Hierarchical layout in the UI

**Files:**
- Modify: `src/diagram_commands.rs` (`DiagramCommand::ArrangeByRelations(LayoutDirection)`: selection with ≥ 2 tables → only those; else the whole diagram via `auto_layout_host`-style handling of linked containers (`diagram_view.rs:7606-7622`: lay out host tables, then `crate::diagram_links::restack_links(state)`); then `fit_diagram` (:520) when the whole diagram was arranged; `save_requested = true`)
- Modify: `src/diagram_view.rs` Layout menu (:3313-3353): items "Arrange by Relations (Top to Bottom)" and "Arrange by Relations (Left to Right)" with `ICON_ACCOUNT_TREE`, next to the existing "Auto Arrange"; background context menu (:1245) same two items; replace the `⚡` glyph in both "Auto Arrange" labels with `egui_icons::icons::ICON_AUTO_AWESOME.codepoint` (present in egui_icons 0.0.1)
- Modify: `src/window_egui/app_menu.rs`: Diagram menu items "Arrange by Relations (Top to Bottom)", "Arrange by Relations (Left to Right)", "Auto Arrange" (existing force layout, `DiagramCommand::AutoArrange` → `auto_arrange` :7589)
- Test: `src/diagram_commands.rs`, `src/window_egui/app_menu.rs`

- [ ] **Step 1: Write failing tests:** `arrange_command_lays_out_selection_only`, `arrange_command_without_selection_lays_out_all_and_requests_save`, `arrange_keeps_linked_container_to_the_right` (fixture like `diagram_links.rs` `host_with_link` :507), `auto_arrange_command_requests_save`; new keys in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib -- diagram_commands app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --test ui_glyph_coverage` → PASS; `cargo test --test ui_glyph_coverage` also checks the emoji ratchet `tests/emoji_icon_baseline.txt`; lower the `src/diagram_view.rs` count there when the `⚡` removal reduced it.
- [ ] **Step 5:** Commit `feat(diagram): arrange tables by relations`.

### Task 6: Docs

**Files:** `docs/USER_GUIDE.md` (diagram: selecting, aligning, arranging), `docs/WHATS_NEW.md`, roadmap §3.5 item 2 note.

- [ ] **Step 1:** Write the sections.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(diagram): selection, align and layered layout`.
