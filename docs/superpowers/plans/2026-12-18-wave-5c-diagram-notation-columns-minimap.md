# Wave 5C: Crow's-Foot Notation, Hidden Columns and Minimap

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Relations can show crow's-foot cardinality (one / zero-or-one / many) on the canvas and in SVG/PNG/PDF exports; each table can hide columns (one by one, or "keys only"); a minimap in the bottom-right corner shows the whole diagram and pans on click/drag.

**Architecture:**
- `src/diagram_notation.rs` (headless): cardinality derived from column metadata, and marker geometry (line segments + optional circle) as plain points. The egui canvas (`draw_fk_edges` `src/diagram_view.rs:5546`, `draw_virtual_relations` :5762) and the SVG writer (`render_bezier_curve` `src/diagram_svg.rs:474`) both draw from the same geometry, so exports match the screen.
- Column visibility lives on `DiagramNode` (persisted, synced, undoable through Wave 5A's `DiagramDoc` because it is part of `nodes`). One helper `DiagramNode::visible_columns()` replaces every place that walks `node.columns` for layout: node height (diagram_view.rs:2274), row loop (:2696), width (`node_content_width` :4877), relation anchor (`column_anchor_y` :4947), and the SVG twins (`get_node_dimensions` diagram_svg.rs:91, `calc_column_anchor_y` :397, table rows :594).
- `src/diagram_minimap.rs` (headless geometry: world ↔ minimap transform, click → pan) plus a small painter block in `render_diagram`.

**Tech Stack:** Rust 2024, eframe/egui, serde. Icons verified in egui_icons 0.0.1: `ICON_MAP`, `ICON_VISIBILITY`, `ICON_VISIBILITY_OFF`, `ICON_KEY`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.5 item 3 ("Crow's-foot dan kardinalitas; sembunyikan kolom per tabel; minimap"); gap §2.4 rows 3 and 6 (`src/diagram_view.rs:5546`).

**Depends on:** Wave 5A (commands, Diagram menu, undo); Wave 5B for "selected tables" (`selected_nodes`). If 5B is not merged yet, the column-view commands act on all tables. Renderer signatures may carry a tab index from the split-view refactor.

## Global Constraints

- Style helpers live in `crate::window_egui::style` (`tokens`, `Tone`, `tone_color`, `confirm_dialog` at style.rs:739/:765/:1411). Diagram view modules may import it, as `src/diagram_notes_view.rs:17` does; the headless modules named in this plan must not.
- Comments in Bahasa Indonesia; UI strings English; icons from `egui_icons::icons::ICON_*`; `cargo test --test ui_glyph_coverage` after adding icons.
- New UI code uses `style::tokens` and `style::Tone`.
- Every user-facing command gets a Diagram menu entry (and so a palette command).
- New persistent fields: `#[serde(default, skip_serializing_if = …)]`. View-only preferences (notation, minimap) are added to `LOCAL_ONLY_FIELDS` in `src/diagram_sync.rs:17` so they never cause merge conflicts; per-table column visibility is shared content and is added to the `nodes` compare list (`src/diagram_sync.rs:84`).
- Hidden columns are hidden in the view only: search (`search_columns`, diagram_view.rs:2503), relation suggestions, Mermaid/DBML export, DDL and the data dictionary still see every column.
- Clippy/fmt clean; no `block_on`.

## Review Focus

1. **A relation to a hidden column still has a sensible end.** The curve attaches to the middle of the header row of that table instead of a random row, on screen and in SVG. Test: `anchor_of_hidden_column_is_header_middle` (Task 4).
2. **Missing column metadata falls back to "many to exactly one".** Old diagram files and engines without `column_meta` (diagram files before `DiagramColumn`) draw the usual crow's foot, not "zero or one" everywhere. Test: `unknown_meta_is_many_to_one` (Task 1).
3. **Hidden columns survive a schema reload.** `merge_schema` (`src/diagram_schema.rs:285`) rewrites `columns`/`column_meta` (:520-524) but must keep `hidden_columns`/`keys_only`; a column that no longer exists is dropped from `hidden_columns`. Test: `schema_merge_keeps_column_visibility` (Task 4).
4. **Minimap clicks never leak into the canvas.** Clicking the minimap pans only; it does not deselect, start a marquee or drag a table under it. Test: `minimap_click_pans_without_deselecting` (Task 6).
5. **Exports match the screen.** SVG of a crow's-foot diagram contains the marker lines; SVG of a table with hidden columns has the smaller table height. Tests: `svg_draws_crows_foot_markers`, `svg_respects_hidden_columns` (Tasks 3 and 4).

---

### Task 1: Cardinality and marker geometry (headless)

**Files:**
- Create: `src/diagram_notation.rs` (`pub mod diagram_notation;` in `src/lib.rs`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum End { ExactlyOne, ZeroOrOne, OneOrMany, ZeroOrMany }
  #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(rename_all = "snake_case")]
  pub enum RelationNotation { #[default] Dots, CrowsFoot }
  /// (ujung child, ujung parent) relasi child.child_col -> parent.parent_col.
  pub fn cardinality(child: &DiagramNode, child_col: &str, parent: &DiagramNode, parent_col: &str) -> (End, End);
  pub struct Marker { pub lines: Vec<[egui::Pos2; 2]>, pub circle: Option<(egui::Pos2, f32)> }
  /// Simbol ujung di `at`; `outward` = arah keluar dari tabel (-1 kiri, +1 kanan), `size` = panjang simbol (piksel layar).
  pub fn marker(at: egui::Pos2, outward: f32, end: End, size: f32) -> Marker;
  /// Teks tooltip, mis. "many to one (optional)".
  pub fn describe(child_end: End, parent_end: End) -> String;
  ```
- Rules: child end = `ZeroOrOne` when `child_col` is the only PK column of the child (1:1 extension table), else `ZeroOrMany` (Tabular cannot know "at least one" without data). Parent end = `ZeroOrOne` when the child column is nullable, else `ExactlyOne`. Missing metadata → (`ZeroOrMany`, `ExactlyOne`).
- Geometry (size `s`, `o = outward`): bar = vertical segment at `at.x + o*0.6s`; crow = three segments from `(at.x + o*s, at.y)` to `at` offset `±0.5s` in y and to `at`; zero = circle radius `0.25s` centred at `at.x + o*1.3s`; ExactlyOne = two bars (at 0.6s and 0.9s).
- [ ] **Step 1: Write failing tests:** `fk_not_null_is_many_to_exactly_one`, `nullable_fk_is_many_to_zero_or_one`, `pk_fk_single_column_is_one_to_one`, `unknown_meta_is_many_to_one`, `crow_marker_has_three_prongs_and_points_outward`, `zero_or_one_marker_has_circle_and_bar`, `describe_reads_naturally`.
- [ ] **Step 2:** `cargo test --lib diagram_notation` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): relation cardinality and crow's-foot geometry`.

### Task 2: Crow's foot on the canvas

**Files:**
- Modify: `src/models/structs.rs` `DiagramState`: `#[serde(default, skip_serializing_if = "is_default")] pub relation_notation: crate::diagram_notation::RelationNotation` (`is_default` helper is already used at :1205)
- Modify: `src/diagram_sync.rs` `LOCAL_ONLY_FIELDS` (:17): add `"relation_notation"`
- Modify: `src/diagram_view.rs`:
  - `draw_fk_edges` (:5546): keep `column_curve`'s direction tuple (currently dropped with `_`, :5594/:5600); when `relation_notation == CrowsFoot`, replace the two end dots (:5694-5705) with `marker(points[0], start_dir, child_end, 9.0 * scale)` and `marker(points[3], end_dir, parent_end, 9.0 * scale)` in the end colours.
  - `draw_virtual_relations` (:5762): same, end dot at :5853.
  - hover label of FK and virtual relations: append `describe(..)`.
  - `draw_key_legend` (:1074): hint line becomes "crow's foot: many side" when the notation is on.
  - toggle: checkbox "Crow's foot notation" in the Relations toolbar menu (after `relations_btn` :3357) and in the background context menu (:1189-1194); both set `save_requested`.
- Modify: `src/diagram_commands.rs` (`DiagramCommand::ToggleCrowsFoot`), `src/window_egui/app_menu.rs` (Diagram menu "Crow's Foot Notation")
- Test: `src/diagram_view.rs` tests, `src/diagram_sync.rs` tests

- [ ] **Step 1: Write failing tests:** `notation_is_local_only` (diagram_sync: two states differing only in `relation_notation` → `same_content` true), `toggle_crows_foot_command_flips_and_saves`, `crows_foot_frame_renders` (ctx harness: one FK pair, notation on, run a frame; assert no panic and `RelStats.drawn > 0` via the existing `perf`/stats hook if exposed, else just the frame), new key in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib -- notation_is_local_only toggle_crows_foot crows_foot_frame app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(diagram): crow's-foot notation on the canvas`.

### Task 3: Crow's foot in SVG export

**Files:**
- Modify: `src/diagram_svg.rs`: `SvgOptions` (:27) gets `pub notation: RelationNotation`, filled in `from_state` (:57); `render_bezier_curve` (:474) gains the two `End`s and writes `<line>`/`<circle>` from `diagram_notation::marker` (size 9) instead of the two `<circle>` dots when `CrowsFoot`; callers in `render_relations` (:413) compute `cardinality`.
- Test: `src/diagram_svg.rs` tests (:760+, fixture `make_test_node` :764)

- [ ] **Step 1: Write failing tests:** `svg_draws_crows_foot_markers` (≥ 3 `<line` in the relation group when on), `svg_keeps_dots_by_default` (existing output unchanged: still two `<circle` per relation).
- [ ] **Step 2:** `cargo test --lib diagram_svg` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS (all existing SVG tests too).
- [ ] **Step 5:** Commit `feat(diagram): crow's-foot markers in SVG export`.

### Task 4: Column visibility model and layout

**Files:**
- Modify: `src/models/structs.rs` `DiagramNode` (:753): `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub hidden_columns: Vec<String>`, `#[serde(default, skip_serializing_if = "std::ops::Not::not")] pub keys_only: bool`; `Default` (:785); add to exhaustive `DiagramNode { .. }` literals (`cargo check` lists them; known: `src/diagram_mermaid.rs:805`, `src/diagram_svg.rs:769`, `src/diagram_notes.rs:642`, `src/diagram_view.rs:8341`, `src/diagram_sync.rs:553`, `src/diagram_storage.rs:655`, `src/repo_links.rs:392`, `src/diagram_relations.rs:1714`, `src/diagram_repo.rs:1439`, `src/agent/trail.rs:318`)
- Add `impl DiagramNode`:
  ```rust
  /// Kolom yang tampil, berurutan: (indeks asli, nama).
  pub fn visible_columns(&self) -> Vec<(usize, &str)>;
  pub fn hidden_count(&self) -> usize;
  ```
  Hidden when in `hidden_columns`, or `keys_only` and the column is neither PK (`column_info(..).is_pk`) nor FK (`is_fk_column`). A table whose every column is hidden shows none (header plus the footer row only).
- Modify: `src/diagram_view.rs` height (:2273-2275: rows = visible + 1 footer row "+{n} hidden columns" when `hidden_count() > 0`), row loop (:2696: iterate `visible_columns()`, keep `col_idx` = original index for `column_meta.get(col_idx)`), `node_content_width` (:4889), `column_anchor_y` (:4947: position among visible rows; hidden → `node.pos.y + node_header_height(node) / 2.0`)
- Modify: `src/diagram_svg.rs` `get_node_dimensions` (:91-102), `calc_column_anchor_y` (:397), table rows (:594) the same way, footer text "+{n} hidden columns".
- Modify: `src/diagram_schema.rs` `merge_schema` column refresh (:520-524): `node.hidden_columns.retain(|c| node.columns.contains(c))` after replacing columns.
- Modify: `src/diagram_sync.rs` nodes compare list (:84): add `"hidden_columns"`, `"keys_only"`.
- Test: `src/models/structs.rs` (or a `#[cfg(test)]` block in `src/diagram_view.rs` if structs.rs has none), `src/diagram_svg.rs`, `src/diagram_schema.rs`, `src/diagram_sync.rs`

- [ ] **Step 1: Write failing tests:** `visible_columns_respects_hidden_and_keys_only`, `anchor_of_hidden_column_is_header_middle`, `anchor_skips_hidden_rows` (third column's anchor moves up one row when the second is hidden), `svg_respects_hidden_columns`, `schema_merge_keeps_column_visibility` (and drops a vanished column), `column_visibility_change_is_a_node_change` (diagram_sync `classify` sees a local change), `old_file_without_fields_parses` (deserialize a node JSON without the fields).
- [ ] **Step 2:** `cargo test --lib -- visible_columns anchor_ svg_respects schema_merge_keeps column_visibility old_file_without` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo test --lib diagram` → PASS.
- [ ] **Step 5:** Commit `feat(diagram): hide columns per table`.

### Task 5: Column visibility UI

**Files:**
- Modify: `src/diagram_view.rs`: table context menu (:2322-2449, after "Show relations"): "Show All Columns", "Show Keys Only" (checked state), and when hidden columns exist "Hidden: {n}" submenu listing them with `ICON_VISIBILITY` to unhide one; column row response (row loop :2696) gets a context menu "Hide Column"; footer row click → show all. Each change sets `save_requested`.
- Modify: `src/diagram_commands.rs`: `DiagramCommand::ColumnView { keys_only: bool }` → applies to `selected_nodes` (5B) when non-empty, else every non-linked table; `keys_only == false` also clears `hidden_columns`.
- Modify: `src/window_egui/app_menu.rs`: Diagram menu "Show Keys Only", "Show All Columns".
- Test: `src/diagram_commands.rs`, `src/window_egui/app_menu.rs`

- [ ] **Step 1: Write failing tests:** `keys_only_command_applies_to_selection`, `keys_only_command_without_selection_applies_to_all_but_linked`, `show_all_clears_hidden_columns`, new keys in `NEW_COMMANDS`.
- [ ] **Step 2:** `cargo test --lib -- diagram_commands app_menu` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; glyph test PASS.
- [ ] **Step 5:** Commit `feat(diagram): hide and show columns from menus`.

### Task 6: Minimap

**Files:**
- Create: `src/diagram_minimap.rs` (headless geometry; `pub mod diagram_minimap;` in `src/lib.rs`)
- Modify: `src/models/structs.rs` `DiagramState`: `#[serde(default = "default_true")] pub show_minimap: bool` (+ `Default`); `src/diagram_sync.rs` `LOCAL_ONLY_FIELDS` add `"show_minimap"`
- Modify: `src/diagram_view.rs`: draw after the key legend (:4335-4338), bottom-right, 200×140 (`style::tokens` spacing for the inset), only when `show_minimap` and ≥ 2 tables. The background `response` is created first (:1152), so the minimap cannot simply sit on top of it: compute the minimap rect at the top of `render_diagram_frame`, and while the pointer is inside it skip background pan, marquee and deselect for that frame (same idea as `note_card_rects` :1272-1274). Click/drag inside → `state.pan = pan_for(...)`, `view_anim = None`. Key M toggles (in the `!typing` block :1279-1300). Layout menu checkbox "Show minimap".
- Modify: `src/diagram_commands.rs` (`ToggleMinimap`), `src/window_egui/app_menu.rs` (Diagram menu "Minimap")
- Test: `src/diagram_minimap.rs`, `src/diagram_view.rs`

**Interfaces:**
- Produces:
  ```rust
  pub struct MinimapGeom { /* content: Rect (world), area: Rect (screen), scale: f32 */ }
  impl MinimapGeom {
      /// None bila konten kosong. Konten = gabungan tabel + viewport, dengan rasio dijaga.
      pub fn new(content: egui::Rect, viewport_world: egui::Rect, area: egui::Rect) -> Option<Self>;
      pub fn to_minimap(&self, world: egui::Pos2) -> egui::Pos2;
      pub fn to_world(&self, mini: egui::Pos2) -> egui::Pos2;
  }
  /// Pan kanvas supaya titik dunia `world` ada di tengah viewport (pakai `diagram_view::pan_to_center` :423).
  pub fn pan_for(world: egui::Pos2, view_size: egui::Vec2, zoom: f32) -> egui::Vec2;
  ```
  Content bounds come from `crate::diagram_lod::content_bounds(&state.nodes)` (used at diagram_view.rs:521).
- [ ] **Step 1: Write failing tests:** `round_trip_world_minimap`, `aspect_ratio_is_kept`, `empty_content_is_none`, `pan_for_centres_point`, `minimap_click_pans_without_deselecting` (ctx harness: select a table, click inside the minimap → `pan` changed, `selected_nodes` unchanged, no node moved), `m_toggles_minimap`, `show_minimap_is_local_only`.
- [ ] **Step 2:** `cargo test --lib -- diagram_minimap minimap_click m_toggles show_minimap_is_local` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS; glyph test PASS.
- [ ] **Step 5:** Commit `feat(diagram): minimap`.

### Task 7: Docs

**Files:** `docs/USER_GUIDE.md` (notation, hiding columns, minimap, key M), `docs/WHATS_NEW.md`, roadmap §3.5 item 3 note.

- [ ] **Step 1:** Write.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(diagram): notation, hidden columns, minimap`.
