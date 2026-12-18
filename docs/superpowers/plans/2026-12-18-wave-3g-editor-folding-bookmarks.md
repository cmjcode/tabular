# Wave 3G: Code Folding and Bookmarks in the SQL Editor

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The SQL editor can fold multi-line statements, `BEGIN … END` / `CASE … END` blocks, multi-line parenthesised groups and block comments. It can also toggle line bookmarks and jump between them. Both are shown in the gutter, can be clicked, have keyboard shortcuts and palette commands, and survive a restart per tab.

**Architecture:** The editor is a plain `egui::TextEdit::multiline(&mut tabular.editor.text)` with a custom highlighting layouter (editor.rs:3686, :3739-3746) inside `render_advanced_editor` (editor.rs:1537). Folding does **not** change the buffer. The layouter gives the lines inside a folded region a collapsed row: a `TextFormat` with `line_height: Some(0.0)`, a tiny font size and a transparent colour. egui then lays them out with zero height, and the painter draws a `ICON_MORE_HORIZ` badge at the end of the fold's first line.

When the cursor moves into a folded region, the region opens. Fold regions come from a pure function over the text (`src/editor_folding.rs`), and bookmarks are line numbers that are shifted by edits (`src/editor_bookmarks.rs`). Gutter markers sit in a new slot to the right of the diagnostics marker (`diagnostics_ui::paint`, diagnostics_ui.rs:86, markers at `gutter.left() + 7.0`, :161-209).

**Tech Stack:** Rust 2024, egui/epaint 0.36 (`TextFormat::line_height: Option<f32>`, verified in epaint `text_layout_types.rs:493`), `egui_icons` 0.0.1 (`ICON_CHEVRON_RIGHT`, `ICON_EXPAND_MORE`, `ICON_BOOKMARK`, `ICON_MORE_HORIZ`, `ICON_UNFOLD_LESS`, `ICON_UNFOLD_MORE`, all verified present).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.3 item 7 ("Editor: code folding, bookmark"), gap §2.1 row "Editor: code folding, bookmark, split pane" (checklist D5, E3; split pane was done in Wave 1).

## Global Constraints

- Comments are in Bahasa Indonesia; UI strings and docs are in English (`tests/ui_english_strings.rs`). Icons are `ICON_*` only; no `▸`, `▾`, `…` or `★` glyphs (`tests/ui_glyph_coverage.rs`). Spacing comes from `style::tokens`.
- Folding never changes `editor.text`. Copy, save, run, format, diagnostics and autocomplete all work on the full text. "Run statement at cursor" inside a folded statement runs the whole statement.
- The fold and bookmark state belongs to the tab (`QueryTab`) and is swapped with the tab in `editor::store_view_into_active_tab` / `load_tab_state_into_view` (editor.rs:901/:951).
- Keymap: new actions go into `keymap::ACTIONS` (keymap.rs:57) with defaults that pass `default_bindings_have_no_conflicts` (:756). They must not collide with `FIXED_EDITOR_SHORTCUTS` (Cmd+H, Cmd+D, Cmd+G, Cmd+B).
- Session file: `session.json` stays at version 2. New fields are `#[serde(default)]`, and older files still parse.
- Performance: fold regions are recomputed only when the text hash changes, never every frame. A 10 000-line script must keep a frame under the current budget (`perf_big_document` test; note that it is load-sensitive, see memory "Tes perf sensitif beban").
- Menu entries plus palette commands for every action (`app_menu.rs` Editor menu next to "Toggle Line Numbers" :56-57).
- clippy `-D warnings`, rustfmt per file, `cargo test` green.

## Review Focus

1. **Typing inside a folded region.** This can happen through find-and-replace or a multi-cursor edit that lands there. The region unfolds first, and the edit is never applied to invisible text without the user seeing it. Test: `cursor_in_folded_region_unfolds` (Task 3).
2. **Bookmarks after edits above them.** Inserting 3 lines above bookmark line 10 moves it to 13. Deleting the bookmarked line removes the bookmark. Undo restores the text but not removed bookmarks (accepted). Test: `bookmarks_shift_with_edits` (Task 4).
3. **Strings and comments containing `BEGIN`, `END`, `(` or `)`.** These must not create or break fold regions. Test: `fold_regions_ignore_strings_and_comments` (Task 1).
4. **Fold state after the text is replaced outside the editor** (a formatter run, "Open file", an AI rewrite). Fold starts that no longer match a region are dropped, and nothing stays collapsed at a wrong place. Test: `fold_state_prunes_on_text_change` (Task 2).
5. **Line wrap on.** Wrapped rows of a folded line collapse together, and the gutter's line-number painting (editor.rs:4163-4209, `row.ends_with_newline`) skips the collapsed rows without numbering drift. Test: the manual check in Task 3 Step 5, plus `visible_line_numbers_skip_folded` (Task 3).

---

### Task 1: Fold region detection (pure)

**Files:**
- Create: `src/editor_folding.rs` (`pub mod editor_folding;` in `src/lib.rs` next to `editor_buffer`)
- Test: inline

**Interfaces:**
- Consumes: `connection::sql::split_sql_spans(sql, hash_is_comment) -> Vec<SqlSpan>` (sql.rs:985).
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum FoldKind { Statement, Block, Parens, Comment }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct FoldRegion { pub start_line: usize, pub end_line: usize, pub kind: FoldKind } // 0-based, end inclusive, end > start
  pub fn fold_regions(text: &str, hash_is_comment: bool) -> Vec<FoldRegion>; // sorted by start_line, then by larger span first
  ```
- Detection rules:
  - **Statement:** a span from `split_sql_spans` covering ≥ 2 lines.
  - **Block:** a `BEGIN` matched with `END`, and a `CASE` matched with `END`. Tokens are whole words, outside strings and comments, with a nesting stack. `END IF`, `END LOOP` and `END WHILE` close the matching `IF`/`LOOP`/`WHILE` openers (PL/pgSQL, T-SQL, MySQL routines).
  - **Parens:** `(` … `)` spanning ≥ 3 lines.
  - **Comment:** `/* … */` spanning ≥ 2 lines, or ≥ 3 consecutive `--` lines.

  A region that starts and ends on the same line as its parent is dropped, as are exact duplicates.

- [ ] **Step 1: Write failing tests:**
  - `statement_regions_cover_multiline_statements`;
  - `begin_end_and_case_nest`;
  - `fold_regions_ignore_strings_and_comments` (`select 'BEGIN' , '(' ` across lines, and `-- END` in a comment);
  - `paren_region_needs_three_lines`;
  - `line_comment_run_is_one_region`;
  - `plpgsql_end_if_closes_if`.
- [ ] **Step 2:** `cargo test --lib editor_folding` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(editor): fold region detection`.

### Task 2: Fold state on the tab

**Files:**
- Modify:
  - `src/editor_folding.rs`;
  - `src/models/structs.rs` (`QueryTab.folds: editor_folding::FoldState`, default);
  - `src/editor.rs` (`store_view_into_active_tab` :901 and `load_tab_state_into_view` :951 swap it; `Tabular.editor_folds` holds the active tab's copy, or keep it on the tab and borrow by index; choose whichever matches how `editor.text` is swapped);
  - `src/session_restore.rs` (`SessionTab` :26 gains `#[serde(default)] folded_lines: Vec<usize>`).
- Test: inline (editor_folding.rs and session_restore.rs)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone, Debug, Default)]
  pub struct FoldState { pub folded: BTreeSet<usize> /* start lines */, regions: Vec<FoldRegion>, text_hash: u64 }
  impl FoldState {
      pub fn refresh(&mut self, text: &str, hash_is_comment: bool); // recompute regions only when hash changes; drop folded starts that are no longer a region start
      pub fn regions(&self) -> &[FoldRegion];
      pub fn toggle(&mut self, line: usize) -> bool;  // line = region start; false if none
      pub fn fold_all(&mut self); pub fn unfold_all(&mut self);
      pub fn hidden_lines(&self) -> Vec<std::ops::RangeInclusive<usize>>; // merged ranges of collapsed lines (start+1..=end of folded, outermost wins)
      pub fn unfold_containing(&mut self, line: usize) -> bool;
  }
  ```

- [ ] **Step 1: Write failing tests:**
  - `toggle_and_hidden_lines`;
  - `nested_fold_hides_outermost`;
  - `fold_state_prunes_on_text_change`;
  - `unfold_containing_opens_all_ancestors`;
  - in session_restore: `version_2_session_without_folds_parses` and `folds_survive_snapshot_and_restore`.
- [ ] **Step 2:** `cargo test --lib editor_folding session_restore` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(editor): per-tab fold state`.

### Task 3: Collapse rendering, gutter chevrons, auto-unfold

**Files:**
- Modify:
  - `src/editor.rs`:
    - the layouter closure (:3686/:3739-3746) applies the collapsed `TextFormat` to the byte ranges of `hidden_lines()`;
    - gutter painting (:4163-4209) skips rows whose line is hidden and draws a chevron per region start (`ICON_CHEVRON_RIGHT` folded, `ICON_EXPAND_MORE` open, visible on gutter hover or when folded) with `Sense::click()` (`Id::new(("fold_gutter", line))`);
    - draw the `ICON_MORE_HORIZ` badge after a folded first line; clicking it unfolds;
    - each frame, after the `TextEdit` response, if the cursor's line is hidden → `unfold_containing` + `ctx.request_repaint()`.
  - `src/window_egui/diagnostics_ui.rs` (`paint` :86 skips diagnostics on hidden lines, and moves a squiggle on a hidden line to the fold badge as a small dot in the diagnostic tone).
- Test: inline helpers in editor_folding.rs (pure byte-range mapping)

**Interfaces:**
- Consumes: Task 2 `FoldState`.
- Produces:
  - `pub fn hidden_byte_ranges(text: &str, hidden: &[RangeInclusive<usize>]) -> Vec<Range<usize>>` (the newline before a hidden line belongs to the hidden range, so the collapsed row has no height);
  - `pub fn visible_line_numbers(line_count: usize, hidden: &[RangeInclusive<usize>]) -> Vec<usize>`.

- [ ] **Step 1: Spike (time-boxed, 1 h).** In a temporary example (memory "Cek visual egui via screenshot": a scratch `HOME` and `TABULAR_DATA_DIR`, `ViewportCommand::Screenshot`), lay out a 5-line text with lines 2-3 given `TextFormat { line_height: Some(0.0), font_id: FontId::monospace(0.1), color: Color32::TRANSPARENT, .. }`. Confirm that the galley rows for those lines have ~0 height and that cursor navigation over them works. **If it does not collapse**, stop and record the result for the coordinator; the fallback decision is in the report.
- [ ] **Step 2: Write failing tests:** `hidden_byte_ranges_include_preceding_newline`, `visible_line_numbers_skip_folded`, and `cursor_in_folded_region_unfolds` (on `FoldState` with a cursor line inside a hidden range).
- [ ] **Step 3:** `cargo test --lib editor_folding` → FAIL.
- [ ] **Step 4:** Implement the rendering.
- [ ] **Step 5:** → PASS. Then the manual check:
  1. Fold a 40-line `CREATE FUNCTION … BEGIN … END`; the gutter numbers jump from the start to after the end.
  2. Arrow down into it → it opens.
  3. Turn wrap on and repeat.
  4. Cmd+Enter on the folded statement runs the whole statement.
  5. `cargo test --test ui_glyph_coverage` → PASS.
- [ ] **Step 6:** Commit `feat(editor): fold and unfold regions from the gutter`.

### Task 4: Bookmarks

**Files:**
- Create: `src/editor_bookmarks.rs`
- Modify: `src/models/structs.rs` (`QueryTab.bookmarks: BTreeSet<usize>`), `src/editor.rs` (swap with tab; apply `shift_for_edit` where the editor already computes edit deltas — find the `TextEdit` change handling after the response and the `EditorBuffer` (`src/editor_buffer.rs`) line-starts update; gutter marker `ICON_BOOKMARK` in the new right-hand slot), `src/session_restore.rs` (`#[serde(default)] bookmarks: Vec<usize>`)
- Test: inline

**Interfaces:**
- Produces:
  ```rust
  /// Geser bookmark menurut satu edit teks: byte range lama yang diganti dan teks penggantinya.
  pub fn shift_for_edit(bookmarks: &mut BTreeSet<usize>, old_text: &str, replaced: std::ops::Range<usize>, inserted: &str);
  pub fn next_after(bookmarks: &BTreeSet<usize>, line: usize) -> Option<usize>; // wraps around
  pub fn prev_before(bookmarks: &BTreeSet<usize>, line: usize) -> Option<usize>;
  pub fn edit_between(old: &str, new: &str) -> (std::ops::Range<usize>, std::ops::Range<usize>); // common prefix/suffix diff, used when only before/after text is known
  ```
- Rules: a bookmark on a line entirely inside `replaced` (not its first line) is removed. Lines after the edit shift by `inserted_lines - removed_lines`.

- [ ] **Step 1: Write failing tests:** `bookmarks_shift_with_edits`, `bookmark_on_deleted_line_is_removed`, `next_and_prev_wrap`, and `edit_between_finds_minimal_change`.
- [ ] **Step 2:** `cargo test --lib editor_bookmarks` → FAIL.
- [ ] **Step 3:** Implement and hook it into the editor. Before/after text plus `edit_between` is acceptable when the exact edit is not available.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(editor): line bookmarks`.

### Task 5: Commands, shortcuts and menu

**Files:**
- Modify:
  - `src/keymap.rs`: `Action::{ToggleFold, FoldAll, UnfoldAll, ToggleBookmark, NextBookmark, PrevBookmark}` with these specs:
    - `"toggle_fold"` "Fold / unfold at cursor", `Cmd+Alt+OpenBracket`;
    - `"fold_all"` "Fold all", `Cmd+Alt+Shift+OpenBracket` (the keymap has single chords only, so there is no `Cmd+K Cmd+0`);
    - `"unfold_all"` "Unfold all", `Cmd+Alt+Shift+CloseBracket`;
    - `"toggle_bookmark"` "Toggle bookmark", `F3`;
    - `"next_bookmark"` "Next bookmark", `Cmd+F3`;
    - `"prev_bookmark"` "Previous bookmark", `Cmd+Shift+F3`.

    Verify that `egui::Key::from_name` accepts `OpenBracket` and `CloseBracket`; otherwise use the names it does accept.
  - `src/window_egui/app_impl.rs`: `consume` handlers (~4668-4765).
  - `src/window_egui/app_menu.rs`: Editor menu items for the six actions, plus `"Editor: Go to Bookmark…"`, a palette command that lists the bookmarks as `line N: <trimmed text>` in the quick-open list.
  - `src/editor.rs` `execute_command`.
- Test: `keymap` `default_bindings_have_no_conflicts`, `app_menu` `NEW_COMMANDS`

- [ ] **Step 1:** Add the command keys to `NEW_COMMANDS`, then `cargo test --lib app_menu keymap` → FAIL.
- [ ] **Step 2:** Implement.
- [ ] **Step 3:** → PASS.
- [ ] **Step 4:** Commit `feat(editor): fold and bookmark commands`.

### Task 6: Docs

**Files:**
- Modify: `docs/USER_GUIDE.md` (editor section: folding rules, bookmarks, shortcuts), `docs/WHATS_NEW.md`, `docs/TABLEPRO_GAP_CHECKLIST.md` (mark D5/E3 done).

- [ ] **Step 1:** Write the docs.
- [ ] **Step 2:** `cargo test --lib in_app_docs` → PASS.
- [ ] **Step 3:** Commit `docs(editor): folding and bookmarks`.

---

## Self-review notes

- Spec coverage: folding → Tasks 1-3 and 5; bookmarks → Tasks 4-5.
- Risk: Task 3 depends on egui collapsing zero-height rows. The spike in Step 1 decides this before any rendering code is written. The fallback (listed as an open decision in the coordinator report) is a read-only "folded view" overlay that renders a collapsed copy and switches to the real editor on click. That is more code and has worse cursor behaviour.
