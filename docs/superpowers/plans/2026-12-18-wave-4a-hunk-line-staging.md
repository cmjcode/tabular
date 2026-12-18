# Wave 4a: Stage, Unstage and Discard per Hunk and per Line

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In a Git file diff tab, the user can stage, unstage or discard one hunk, or a set of selected lines, instead of the whole file.

**Architecture:** A new headless patch model (`src/git/patch.rs`) parses one file's unified diff into hunks and lines and builds a partial patch from a selection, following git-gui's rules. `git apply --cached` (stage), `git apply --cached -R` (unstage) and `git apply -R` (discard) read that patch from stdin. Before applying, the job compares the diff it reads now with the diff the user saw, and refuses when the file changed. To make stdin possible, `cli` gains `run_opts` with stdin and extra env. Wave 4c and 4f reuse it. `DiffRow` keeps the hunk and line index of every row. `git_diff_view` gains an interactive variant that reports hunk-button clicks and line selection as events.

**Tech Stack:** Rust 2024, eframe/egui 0.36, `git` CLI (`git apply`).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 1 ("Stage/unstage/discard per hunk dan per baris (`git apply --cached` dengan patch yang dibangun dari hunk)"). Gap: §2.3 row 1 (`src/git/diff.rs`: hunks are only displayed).

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or the worktree created for this wave). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English (`tests/ui_english_strings.rs`).
- Icons only from `egui_icons::icons::ICON_*`, never emoji and nothing listed in `MISSING_GLYPHS` (`tests/ui_glyph_coverage.rs:12`). Run `cargo test --test ui_glyph_coverage` after adding UI text.
- `src/git/` stays headless: it takes `&Path` and plain data, never `window_egui`.
- No process or file I/O in a render path. Use `git_jobs::run_op` (`src/window_egui/git_jobs.rs:1105`) or `GitUiState::spawn` (:549). Apply results in `git_jobs::apply` (:2221) by repo key or tab id.
- Every git call goes through `crate::git::cli`. Paths go after `--`.
- Destructive actions are confirmed with `style::confirm_dialog_with` and `git_sidebar::git_confirm_spec(.., danger = true)` (`src/window_egui/git_sidebar.rs:1800`).
- Never report a failed write as success.
- New user-facing commands get a `MENUS` item (Tools > Git group, `src/window_egui/app_menu.rs:136-140`, or the `Git` menu if Wave 1 added one), a `PALETTE_COMMANDS` description (:177), a `run_extra_command` branch (pattern at :788) and an entry in the `NEW_COMMANDS` test (:930).
- Commands that act on "the current Git tab" use `split_view::focused_tab_index(t)` (`src/window_egui/split_view.rs:116`), not `active_tab_index`.
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` (use `rustfmt --edition 2024 <file>` per file) and `cargo test` stay green.
- Docs: `docs/GIT_CLIENT.md` "Changes" section, and a bullet in the top section of `docs/WHATS_NEW.md`.

## Review Focus

1. **CRLF files.** `str::lines()` strips `\r`, so a patch built from it no longer applies to a CRLF file. The model splits on `\n` only and keeps `\r` in the line text. Test: `crlf_file_stages_one_line` (Task 3).
2. **The file changed after the diff was shown** (an editor saved, or another hunk was staged in another tab). Line indices then point at different lines. The job refuses with "The file changed since the diff was shown. Reload and try again." and the tab reloads. Test: `stale_diff_is_refused` (Task 3).
3. **`\ No newline at end of file`.** Changing the last line of a file without a trailing newline must stage exactly that line. Test: `no_newline_at_eof_line_stages` (Task 2 and Task 3).
4. **Discarding selected lines removes only those lines from the working tree.** Unselected changes in the same hunk stay. Test: `discard_selected_line_keeps_the_rest` (Task 3).
5. **Non-UTF-8 files, renames in the staged view, untracked files and binary files** have no partial controls; whole-file stage/unstage still works. Test: `partial_unsupported_reasons` (Task 2).

---

### Task 1: Shared temp-repo fixture and `cli::run_opts` with stdin and env

**Files:**
- Create: `src/git/test_support.rs` (`#[cfg(test)] pub(crate) mod test_support;` in `src/git/mod.rs:8-21`)
- Modify: `src/git/cli.rs` (`run_with_codes` :43-148 becomes a thin wrapper)
- Test: `src/git/cli.rs` (`#[cfg(test)]`, next to `missing_repo_is_reported` :210)

**Interfaces:**
- Produces:
  ```rust
  // test_support.rs. Same behaviour as the private copies in ops.rs:200-221 and history_ops.rs:499-534.
  pub(crate) struct TempRepo(pub PathBuf);               // Drop removes the folder
  pub(crate) fn temp_repo(tag: &str) -> Option<TempRepo>; // None when git is missing; sets user.email/name, commit.gpgsign=false, tag.gpgsign=false, core.autocrlf=false
  pub(crate) fn git(r: &Path, args: &[&str]) -> String;   // panics on error (tests only)
  pub(crate) fn commit_file(r: &Path, name: &str, body: &str, msg: &str) -> String; // returns HEAD hash
  // cli.rs
  pub struct RunOpts<'a> { pub stdin: Option<&'a [u8]>, pub env: &'a [(&'a str, &'a str)], pub ok_codes: &'a [i32] }
  impl Default for RunOpts<'_> // stdin None, env [], ok_codes [0]
  pub fn run_opts(cwd: Option<&Path>, args: &[&str], cancel: &AtomicBool, timeout: Duration, opts: &RunOpts) -> Result<(Vec<u8>, i32), GitError>;
  ```
- Stdin is written from its own thread and closed afterwards, so a large patch cannot deadlock against a full stdout pipe. With `stdin: None`, it stays `Stdio::null()` as today. `env` is applied after the fixed `GIT_TERMINAL_PROMPT`/`GCM_INTERACTIVE`/`GIT_OPTIONAL_LOCKS` values, so a caller can override them (Wave 4c needs this).

- [ ] **Step 1: Write failing tests** in `cli.rs`:
  - `stdin_reaches_git`: `run_opts(None, &["hash-object", "--stdin"], .., RunOpts { stdin: Some(b"hello\n"), ..Default::default() })` → stdout trimmed `== "ce013625030ba8dba906f756967f9e9ca394464a"`.
  - `large_stdin_does_not_deadlock`: 4 MiB of `b"x\n"` through `hash-object --stdin`, finishing within the default timeout.
  - `env_overrides_are_applied`: `var GIT_AUTHOR_IDENT` with env `[("GIT_AUTHOR_NAME", "Zed Tester"), ("GIT_AUTHOR_EMAIL", "z@example.com")]` → output starts with `"Zed Tester <z@example.com>"`.
  - Each test returns early when `harness::resolve_binary("git")` is `None`.
- [ ] **Step 2:** `cargo test --lib git::cli` → the three new tests FAIL (no `run_opts`).
- [ ] **Step 3:** Implement `RunOpts`, `run_opts` and `test_support`. `run_with_codes` calls `run_opts` with `ok_codes`.
- [ ] **Step 4:** `cargo test --lib git::` → PASS (existing ops/history tests unchanged).
- [ ] **Step 5:** Commit `feat(git): run git with stdin and extra env; shared temp-repo test fixture`.

### Task 2: Patch model and partial patch builder

**Files:**
- Create: `src/git/patch.rs` (`pub mod patch;` in `src/git/mod.rs`)
- Test: `src/git/patch.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum LineKind { Context, Removed, Added }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct HunkLine { pub kind: LineKind, pub text: String /* without the prefix, keeps '\r' */, pub no_newline: bool }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct Hunk { pub old_start: u32, pub old_len: u32, pub new_start: u32, pub new_len: u32, pub section: String /* text after the second "@@" */, pub lines: Vec<HunkLine> }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct FilePatch { pub header: Vec<String> /* "diff --git", "index", "---", "+++", mode, rename lines */, pub hunks: Vec<Hunk>, pub binary: bool }
  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)] pub struct LineSel { pub hunk: usize, pub line: usize }
  #[derive(Debug, Clone, PartialEq, Eq)] pub enum Pick { Hunk(usize), Lines(std::collections::BTreeSet<LineSel>) }
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum Direction { Forward, Reverse }
  impl FilePatch {
      pub fn parse(raw: &str) -> Vec<FilePatch>;            // one entry per "diff --git"; text without a header (untracked synthetic patch) → one entry
      pub fn is_rename(&self) -> bool;                      // header has "rename from"/"copy from"
      pub fn build(&self, pick: &Pick, dir: Direction) -> Option<String>; // None when the pick selects no +/- line
  }
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum PartialBlock { Binary, Rename, Untracked, NotUtf8 }
  impl PartialBlock { pub fn reason(self) -> &'static str }
  ```
  `reason()` returns: Binary → `"Binary files can only be staged as a whole."`, Rename → `"Renamed files can only be unstaged as a whole."`, Untracked → `"Stage the new file first, then pick lines in Staged Changes."`, NotUtf8 → `"This file is not UTF-8 text; stage it as a whole."`.
- Rules for `build`. Line indexes are positions in `Hunk::lines`. `Pick::Hunk(h)` means every +/- line of hunk `h`.
  - Forward (stage: applied with `--cached` to the old side):
    - selected `-` stays `-`; unselected `-` becomes context;
    - selected `+` stays `+`; unselected `+` is dropped.
  - Reverse (unstage with `--cached -R`, discard with `-R`, applied to the new side):
    - selected `+` stays `+`; unselected `+` becomes context;
    - selected `-` stays `-`; unselected `-` is dropped.
  - `no_newline` follows its line: a dropped line drops its marker, and a line turned into context keeps it.
  - Hunks with no selected +/- line are left out. `old_len`/`new_len` are counted again from the result.
  - Forward: `new_start = old_start + running (new_len - old_len)` of the hunks emitted before it. Reverse: the mirror of that (`old_start` comes from `new_start`).
  - The output is the header lines, then the hunks, joined with `\n`, ending with `\n`.

- [ ] **Step 1: Write failing tests** (fixtures as string constants):
  - `parses_two_hunks_and_header`: the `PATCH` constant of `diff.rs:248` → 1 file, 2 hunks, header length 4, `hunks[1].old_start == 10`, `hunks[1].section == " fn z"`.
  - `forward_single_added_line`: hunk `" a\n-b\n+B\n+C\n d"`, pick `+C` only → body `" a\n b\n+C\n d"` with header `@@ -1,3 +1,4 @@`.
  - `reverse_single_removed_line`: same hunk, Reverse, pick `-b` only → `" a\n-b\n B\n C\n d"`; a `+` not in the pick becomes context, and the header recounts.
  - `second_hunk_start_shifts`: picking only hunk 1 of a two-hunk patch → its `new_start` equals its `old_start` (the first hunk was left out).
  - `empty_pick_is_none`.
  - `crlf_text_kept`: raw `"@@ -1 +1 @@\n-a\r\n+b\r\n"` → `lines[0].text == "a\r"`, and `build` writes `-a\r\n+b\r\n`.
  - `no_newline_at_eof_line_stages`: hunk ending in `"-x\n\\ No newline at end of file\n+y\n\\ No newline at end of file"` → each line has `no_newline == true`; a forward pick of both writes both markers.
  - `partial_unsupported_reasons`: the four `reason()` strings are not empty and are distinct.
- [ ] **Step 2:** `cargo test --lib git::patch` → FAIL.
- [ ] **Step 3:** Implement `src/git/patch.rs`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): unified patch model with partial patch builder`.

### Task 3: Apply partial patches safely

**Files:**
- Modify: `src/git/ops.rs` (new functions after `discard_untracked` :66)
- Test: `src/git/ops.rs` (`#[cfg(test)]`, using `test_support`)

**Interfaces:**
- Consumes: `cli::run_opts`, `RunOpts` (Task 1); `FilePatch`, `Pick`, `Direction` (Task 2).
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum PartialOp { Stage, Unstage, Discard }
  /// `shown` = the exact raw diff text the user saw. Reads the diff again
  /// (Stage/Discard: `diff::worktree`; Unstage: `diff::staged`), refuses when it differs,
  /// then builds and applies the patch.
  pub fn apply_partial(repo: &Path, path: &str, op: PartialOp, shown: &str, pick: &Pick) -> Result<(), GitError>;
  pub const STALE_DIFF: &str = "The file changed since the diff was shown. Reload and try again.";
  ```
  Arguments: Stage `["apply", "--cached", "--whitespace=nowarn", "-"]`, Unstage `["apply", "--cached", "-R", "--whitespace=nowarn", "-"]`, Discard `["apply", "-R", "--whitespace=nowarn", "-"]`. Stage uses `Direction::Forward`, the other two use `Reverse`. A stale diff returns `GitError::Command { action: "apply".into(), detail: STALE_DIFF.into() }`. An empty build returns `GitError::Parse("Nothing selected".into())`.
- `diff::worktree`/`diff::staged` (`diff.rs:145-167`) read the output through `run_text`, which is lossy UTF-8. Add `diff::worktree_bytes`/`staged_bytes`, which return `Vec<u8>`. `apply_partial` refuses invalid UTF-8 with `PartialBlock::NotUtf8.reason()`.

- [ ] **Step 1: Write failing tests**, all on a `temp_repo`:
  - `stage_one_of_two_hunks`: 20-line file. Change lines 2 and 18 and commit nothing. `apply_partial(Stage, Hunk(0))` → `diff --cached` contains the line-2 change only, and `diff` contains the line-18 change only.
  - `stage_single_line`: one hunk that adds `B` and `C` after `a`. Pick only the `C` line → staged has `+C` and not `+B`.
  - `unstage_hunk`: stage everything, then `apply_partial(Unstage, Hunk(0))` with the `diff::staged` text → that hunk is back in the worktree diff.
  - `discard_selected_line_keeps_the_rest`: remove line `b` and add line `B`. Discard only `+B` → the file has neither `b` nor `B` (`-b` is kept), and the worktree diff shows only `-b`.
  - `crlf_file_stages_one_line`: commit `"a\r\nb\r\n"`, write `"a\r\nB\r\nc\r\n"`, stage only `+c` → `git show :f.txt` is `"a\r\nb\r\nc\r\n"`.
  - `no_newline_at_eof_line_stages`: commit `"a\nb"`, write `"a\nc"`, stage the hunk → index content `"a\nc"`.
  - `stale_diff_is_refused`: take `shown`, then write the file again → `Err` whose text contains `STALE_DIFF`, and the index is unchanged.
  - `path_with_space`: file `"my file.txt"` stages one hunk.
- [ ] **Step 2:** `cargo test --lib git::ops` → FAIL.
- [ ] **Step 3:** Implement `apply_partial`, `PartialOp` and the `*_bytes` readers.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): stage, unstage and discard hunks and lines with git apply`.

### Task 4: Rows know their hunk and line

**Files:**
- Modify: `src/git/diff.rs` (`DiffRow` :21-30, `parse_patch` :65-142), `src/window_egui/git_jobs.rs` (`GitTabState` :101-132, `GitTabState::new` :135, `set_patch` :173-182)
- Test: `src/git/diff.rs` (existing tests :244-292 must still pass, plus a new one)

**Interfaces:**
- Consumes: `FilePatch::parse` (Task 2).
- Produces:
  - `DiffRow` gains `pub hunk: Option<usize>`, `pub left_line: Option<usize>`, `pub right_line: Option<usize>` (indexes into `Hunk::lines`; `None` on hunk header rows and on the side that has no text).
  - `pub fn rows_of(p: &FilePatch) -> Vec<DiffRow>`; `parse_patch(raw)` becomes `FilePatch::parse(raw).iter().flat_map(rows_of).collect()`. It renders the same rows as before.
  - `GitTabState` gains `pub raw_patch: String`, `pub file_patch: Option<Arc<FilePatch>>`, `pub selection: BTreeSet<LineSel>`, `pub sel_anchor: Option<LineSel>`, `pub partial_block: Option<PartialBlock>`.
  - `set_patch(&mut self, patch: &str)` fills them, clears `selection`, and sets `partial_block` from the view: Untracked → `Untracked`; Staged with `is_rename()` → `Rename`; binary → `Binary`.
- [ ] **Step 1: Write failing test** `rows_carry_hunk_and_line_indexes`: for `PATCH`, `rows[2]` (b/B) has `hunk == Some(0)`, `left_line == Some(1)`, `right_line == Some(3)`, and `rows[6]` (the second header) has `hunk == None`.
- [ ] **Step 2:** `cargo test --lib git::diff` → FAIL.
- [ ] **Step 3:** Implement. Keep the existing assertions of `pairs_removed_and_added` unchanged.
- [ ] **Step 4:** → PASS, together with `cargo check`. Other `DiffRow` consumers (`git_graph_jobs.rs:1277`, `git_jobs.rs:178`, `git_review_view`) only read it.
- [ ] **Step 5:** Commit `refactor(git): diff rows keep hunk and line indexes`.

### Task 5: Interactive diff view (hunk buttons and line selection)

**Files:**
- Modify: `src/window_egui/git_diff_view.rs` (`render_diff` :168-243, `paint_side_by_side` :256, `paint_unified` :306, `unified_lines` :124)
- Test: `src/window_egui/git_diff_view.rs` (`#[cfg(test)]`, pure helpers only)

**Interfaces:**
- Produces:
  ```rust
  pub struct DiffViewOpts<'a> {
      pub side_by_side: bool,
      pub limit: Option<usize>,
      /// Label tombol di header hunk; kosong = tanpa tombol.
      pub hunk_buttons: &'a [&'static str],
      /// None = baris tidak bisa dipilih.
      pub selection: Option<&'a BTreeSet<LineSel>>,
  }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum DiffViewEvent { ShowAll, HunkButton { hunk: usize, button: usize }, LineClick { sel: LineSel, shift: bool, toggle: bool } }
  pub fn render_diff_with(ui: &mut egui::Ui, id_salt: impl Hash + Debug, rows: &[DiffRow], opts: &DiffViewOpts, events: &mut Vec<DiffViewEvent>);
  /// Pure: apply a click to the selection. shift = range from the anchor in `order`; toggle (Cmd/Ctrl) = add/remove one; plain = select only this one.
  pub fn apply_click(sel: &mut BTreeSet<LineSel>, anchor: &mut Option<LineSel>, order: &[LineSel], click: LineSel, shift: bool, toggle: bool);
  /// Selectable lines (+/- only) in display order.
  pub fn selectable_order(rows: &[DiffRow], side_by_side: bool) -> Vec<LineSel>;
  ```
  `render_diff(ui, id, rows, side_by_side, limit) -> bool` stays as a wrapper with no buttons and no selection. It returns true on `ShowAll`. Callers in `git_view.rs:132` and `git_graph_view.rs:1242` do not change.
- Hunk header row: the buttons are right-aligned small buttons (`ui.put` inside the row rect). The row height stays the same.
- A changed line is clickable on its gutter and text: in side-by-side mode the left cell selects `left_line` and the right cell selects `right_line`. Selected lines get a 1 px `style::theme_info` stroke and a brighter background. Cursor: `CursorIcon::PointingHand`.
- In unified mode, `Line::Removed`/`Line::Added` carry `(row index, LineSel)`, so a click maps back.

- [ ] **Step 1: Write failing tests**:
  - `apply_click_plain_shift_toggle`: `order = [a, b, c, d]`. A plain click on `b` gives `{b}` with anchor `b`. Shift on `d` gives `{b, c, d}`. Toggle on `c` gives `{b, d}`.
  - `selectable_order_skips_context_and_headers`: for the `PATCH` rows, the unified order lists the removed lines of a block before its added lines.
- [ ] **Step 2:** `cargo test --lib window_egui::git_diff_view` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check: open a diff, click and shift-click lines. They highlight, and the existing callers look unchanged.
- [ ] **Step 5:** Commit `feat(git-ui): interactive diff view with hunk buttons and line selection`.

### Task 6: Wire hunk and line actions in the file diff tab

**Files:**
- Modify: `src/window_egui/git_view.rs` (`render_file_diff` :137-211, `diff_body` :102-135), `src/window_egui/git_jobs.rs` (new `partial` fn near `stage` :1143; `SidebarConfirm` :220 gains `DiscardLines`; `confirm_sidebar` :1260; `JobResult::Op` handling :2290-2308), `src/window_egui/git_sidebar.rs` (`render_dialogs` :1435, message for `DiscardLines`)
- Test: `src/window_egui/git_jobs.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: `ops::apply_partial`, `PartialOp`, `Pick` (Tasks 2-3); `render_diff_with`, `DiffViewEvent`, `apply_click` (Task 5).
- Produces:
  ```rust
  pub fn partial(t: &mut Tabular, key: &str, path: String, op: PartialOp, shown: String, pick: Pick); // run_op label: "Stage lines" | "Unstage lines" | "Discard lines"
  pub fn reload_file_diffs(t: &mut Tabular, key: &str); // re-spawns JobResult::Patch for every open GitView::FileDiff tab of `key`
  SidebarConfirm::DiscardLines { path: String, shown: String, pick: Pick, count: usize }
  pub(crate) fn hunk_buttons(source: DiffSource) -> &'static [&'static str]; // Worktree: ["Stage hunk", "Discard hunk"], Staged: ["Unstage hunk"], Untracked/Conflict: []
  ```
- Behaviour:
  - Hunk button "Stage hunk" calls `partial(.., Stage, .., Pick::Hunk(h))`. "Discard hunk" opens the `DiscardLines` confirm.
  - When the selection is not empty, a toolbar row above the diff shows "Stage selected lines (n)" or "Unstage selected lines (n)", plus "Discard selected lines (n)…" in the worktree view, and a "Clear selection" link. Esc clears the selection.
  - When `partial_block` is `Some`, the toolbar shows its `reason()` in muted text and passes `selection: None`.
  - `JobResult::Op` for the labels "Stage lines"/"Unstage lines"/"Discard lines" stays quiet on success, like "Stage" (:2297). On any finished Op it calls `reload_file_diffs(t, &key)` after `refresh_all` (:2307). An `Err` that contains `ops::STALE_DIFF` shows a warning toast instead of an error.
  - Confirm text: title "Discard selected lines", body `Discard {count} changed lines in "{path}" ({repo})? This cannot be undone.`, action "Discard", danger.

- [ ] **Step 1: Write failing tests**:
  - `hunk_buttons_per_source`: the table above.
  - `reload_file_diffs_targets_only_that_repo`: a `Tabular::new()` with two FileDiff tabs (keys `a`, `b`) built with `open_tab` → after `reload_file_diffs(t, "a")`, only tab `a` has `loading == true`.
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check on a scratch repo: stage one hunk, stage two lines, unstage one line in "Staged", discard one line after the confirm. The sidebar counts and the open diff refresh each time.
- [ ] **Step 5:** Commit `feat(git-ui): stage, unstage and discard hunks and selected lines from the diff tab`.

### Task 7: Commands, docs

**Files:**
- Modify: `src/window_egui/app_menu.rs` (MENUS :136-140, PALETTE_COMMANDS :177, `run_extra_command` :788, `NEW_COMMANDS` :930), `src/window_egui/git_jobs.rs` (helper below), `docs/GIT_CLIENT.md` ("Changes" section and "Not included yet"), `docs/WHATS_NEW.md`
- Test: `src/window_egui/app_menu.rs` (`new_palette_commands_are_handled` :960 via `NEW_COMMANDS`)

**Interfaces:**
- Produces: `pub(crate) fn run_partial_command(t: &mut Tabular, op: PartialOp) -> Result<(), String>`. It acts on the Git FileDiff tab at `split_view::focused_tab_index(t)` with its current selection. Errors: `"Open a file diff in the Git tab first"` and `"Select lines in the diff first"`.
- Commands (key = label): `"Git: Stage Selected Lines"`, `"Git: Unstage Selected Lines"`, `"Git: Discard Selected Lines"` (the last opens the confirm).
- Docs: the "Changes" section gets a paragraph on hunk buttons, click/shift-click/Cmd-click line selection, the toolbar buttons, and the unsupported cases (binary, renamed in Staged, untracked, non-UTF-8).

- [ ] **Step 1:** Add the three keys to `NEW_COMMANDS`. `cargo test --lib window_egui::app_menu` → FAIL.
- [ ] **Step 2:** Implement the commands and the docs.
- [ ] **Step 3:** `cargo test --lib window_egui::app_menu`, `cargo test --test ui_english_strings`, `cargo test --test ui_glyph_coverage` → PASS.
- [ ] **Step 4:** Full gate: `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test`.
- [ ] **Step 5:** Commit `feat(git): palette commands and docs for line staging`.

## Deferred

- **Line staging of untracked files** (needs `git add -N` intent-to-add first). The view says to stage the file first, then pick lines in Staged Changes.
- **Partial staging in the Merge Review diff** (MR files are remote; there is nothing to stage).
- **Editing a hunk by hand before staging** (git-gui "edit hunk"). Line selection covers the common need.
