# Wave 4b: Merge Conflict Editor

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** When a merge, rebase, cherry-pick, revert or pull stops on conflicts, the user resolves every conflicted file inside Tabular. Per conflict block they accept current, incoming, both, or an edited result, then save and mark the file resolved, then continue the operation.

**Architecture:**
- Headless `src/git/conflict.rs` parses conflict markers in the working file into common text and conflict blocks, including the `|||||||` base section of diff3/zdiff3. It renders a result from per-block choices and writes it back. It only writes when the file has not changed since it was loaded, then runs `git add`.
- Whole-file choices (`git checkout --ours/--theirs`) and modify/delete conflicts (`git add` / `git rm`) are separate functions.
- `status::parse` keeps the conflict kind (the porcelain v2 `u XY` code), which today is dropped (`status.rs:139-149`).
- The UI is a new Git tab view `GitView::Conflict` rendered by `src/window_egui/git_conflict_view.rs`.

**Tech Stack:** Rust 2024, eframe/egui 0.36, `git` CLI.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 2 ("Editor konflik 3-way dengan terima ours/theirs/both per blok"). Gap: §2.3 row 2 (`src/git/history_ops.rs:89-96` only offers continue/abort).

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English (`tests/ui_english_strings.rs`).
- Icons only from `egui_icons::icons::ICON_*`. Nothing from `MISSING_GLYPHS` (`tests/ui_glyph_coverage.rs:12`).
- `src/git/` stays headless. No file or process I/O in render paths: load and save run as jobs (`GitUiState::spawn`, `git_jobs.rs:549`). Results are applied by tab id in `git_jobs::apply` (:2221).
- Every git call goes through `crate::git::cli`. Paths go after `--`.
- Overwriting choices (accept all current/incoming, delete file, discard unsaved resolution) are confirmed with `style::confirm_dialog_with` + `git_sidebar::git_confirm_spec` (`git_sidebar.rs:1800`).
- Never report a failed save as success.
- Git tests use `crate::git::test_support` (Wave 4a Task 1). The fixture sets `merge.conflictStyle` explicitly when a test needs it.
- New commands: `MENUS` (`app_menu.rs:136-140` or the Wave 1 `Git` menu), `PALETTE_COMMANDS` (:177), `run_extra_command` (:788), `NEW_COMMANDS` test (:930).
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` (per-file `rustfmt --edition 2024`) and `cargo test` stay green.
- Depends on Wave 4a Task 1 (`test_support`). It does not depend on the rest of 4a.

## Review Focus

1. **The file changed on disk while the editor was open** (the user also edited it in another editor). Saving must not overwrite it silently. Save compares the content hash taken at load time and refuses with "The file changed on disk. Reload it before saving." Test: `save_refuses_changed_file` (Task 3).
2. **Rebase swaps ours and theirs.** During a rebase, "ours" is the branch being rebased onto, and "theirs" is the user's own commit. The buttons must say who is who. Test: `side_labels_follow_operation` (Task 3).
3. **CRLF and a missing final newline** survive a resolve round trip byte for byte outside the conflict blocks. Test: `render_keeps_crlf_and_eof` (Task 2).
4. **A conflicted file that is deleted on one side (DU/UD)** has no markers. It must show "Keep file" / "Delete file", not an empty editor. Test: `modify_delete_conflict_kind` (Task 1) and `keep_or_delete_resolves` (Task 3).
5. **Marker-looking lines that are not markers** (e.g. `=======` inside a Markdown table or RST heading outside any block) must not break parsing. Only `=======` inside an open block counts. Test: `separator_outside_block_is_text` (Task 2).

---

### Task 1: Keep the conflict kind in status

**Files:**
- Modify: `src/git/status.rs` (`RepoStatus` :57-69, `parse` 'u' branch :139-149)
- Test: `src/git/status.rs` (`#[cfg(test)]` :206+)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum ConflictKind { BothModified, BothAdded, DeletedByUs, DeletedByThem, AddedByUs, AddedByThem, BothDeleted }
  impl ConflictKind {
      pub fn from_xy(xy: &str) -> Option<Self>; // UU, AA, DU, UD, AU, UA, DD
      pub fn label(self) -> &'static str;       // "Both modified", "Both added", "Deleted by us", "Deleted by them", "Added by us", "Added by them", "Both deleted"
      pub fn has_markers(self) -> bool;         // BothModified | BothAdded
  }
  // RepoStatus gains:
  pub conflict_kinds: std::collections::BTreeMap<String, ConflictKind>, // path → kind
  ```
- [ ] **Step 1: Write failing tests:** `conflict_kind_from_xy` covers all seven codes plus `"MM"` → `None`. `modify_delete_conflict_kind` parses `"u UD N... 100644 100644 000000 100644 h1 h2 h3 gone.rs\0"` (build the 11 fields like the existing test at :229) → `conflict_kinds["gone.rs"] == DeletedByThem`.
- [ ] **Step 2:** `cargo test --lib git::status` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): keep the conflict kind of unmerged files`.

### Task 2: Marker parser and result renderer

**Files:**
- Create: `src/git/conflict.rs` (`pub mod conflict;` in `src/git/mod.rs`)
- Test: `src/git/conflict.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct ConflictBlock { pub ours: String, pub base: Option<String>, pub theirs: String, pub ours_label: String, pub theirs_label: String, pub start_line: usize /* 1-based line of "<<<<<<<" */ }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum Segment { Text(String), Conflict(ConflictBlock) }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct ConflictDoc { pub segments: Vec<Segment> }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum Resolution { Unresolved, Ours, Theirs, OursThenTheirs, TheirsThenOurs, Base, Custom(String) }
  #[derive(Debug, thiserror::Error, PartialEq, Eq)]
  pub enum ConflictParseError { #[error("Conflict at line {0} has no end marker")] Unterminated(usize), #[error("Unexpected conflict marker at line {0}")] Unexpected(usize) }
  impl ConflictDoc {
      pub fn parse(text: &str) -> Result<ConflictDoc, ConflictParseError>;
      pub fn block_count(&self) -> usize;
      /// None while any block is Unresolved. `choices.len()` must equal `block_count()`.
      pub fn render(&self, choices: &[Resolution]) -> Option<String>;
  }
  ```
- Rules:
  - Lines are split with `split_inclusive('\n')`, so each line keeps its `\r\n`/`\n` and the last line may have no ending.
  - Markers are a line starting with exactly 7 marker characters followed by a space, `\r`, `\n` or the end of text: `<<<<<<<`, `|||||||` (only inside a block, before `=======`), `=======` (only inside a block), `>>>>>>>`.
  - The label is the rest of the marker line, trimmed.
  - Block texts keep their line endings.
  - `Base` on a block without a base renders as an empty string.

- [ ] **Step 1: Write failing tests:**
  - `parses_merge_style_block`: `"a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> feat\nb\n"` → 3 segments, `ours == "x\n"`, `theirs == "y\n"`, `ours_label == "HEAD"`, `theirs_label == "feat"`, `start_line == 2`.
  - `parses_diff3_base`: with `"||||||| base\nw\n"` → `base == Some("w\n")`.
  - `render_choices`: `[Ours]` → `"a\nx\nb\n"`; `[OursThenTheirs]` → `"a\nx\ny\nb\n"`; `[TheirsThenOurs]` → `"a\ny\nx\nb\n"`; `[Custom("z\n")]` → `"a\nz\nb\n"`; `[Unresolved]` → `None`.
  - `render_keeps_crlf_and_eof`: `"a\r\n<<<<<<< HEAD\r\nx\r\n=======\r\ny\r\n>>>>>>> t\r\nb"` with `[Theirs]` → `"a\r\ny\r\nb"`.
  - `separator_outside_block_is_text`: `"| a |\n=======\n"` parses to one `Text` segment.
  - `unterminated_block_errors`: `"<<<<<<< HEAD\nx\n"` → `Err(Unterminated(1))`.
  - `two_blocks_counted`.
- [ ] **Step 2:** `cargo test --lib git::conflict` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): conflict marker parser and result renderer`.

### Task 3: Load, save and whole-file resolutions

**Files:**
- Modify: `src/git/conflict.rs`
- Test: `src/git/conflict.rs` (real repos via `test_support`)

**Interfaces:**
- Consumes: `ConflictDoc` (Task 2), `ConflictKind` (Task 1), `history_ops::RepoState` (`history_ops.rs:39`).
- Produces:
  ```rust
  #[derive(Debug, Clone)]
  pub enum ConflictContent { Text { doc: ConflictDoc, hash: u64 }, Binary { hash: u64 }, Missing }
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum Side { Ours, Theirs }
  pub const FILE_CHANGED: &str = "The file changed on disk. Reload it before saving.";
  pub fn load(repo: &Path, path: &str) -> Result<ConflictContent, GitError>;            // reads bytes; NUL or invalid UTF-8 → Binary; not found → Missing
  pub fn save_resolved(repo: &Path, path: &str, text: &str, loaded_hash: u64) -> Result<(), GitError>; // re-reads, compares hash, writes, `git add -- path`
  pub fn take_side(repo: &Path, path: &str, side: Side) -> Result<(), GitError>;       // checkout --ours|--theirs -- path, then add
  pub fn keep_file(repo: &Path, path: &str) -> Result<(), GitError>;                   // add -- path
  pub fn delete_file(repo: &Path, path: &str) -> Result<(), GitError>;                 // rm --quiet -- path
  pub fn side_labels(state: RepoState) -> (&'static str, &'static str);
  ```
  - `side_labels` values:
    - Merging → `("Current branch", "Incoming branch")`
    - Rebasing → `("Upstream (rebasing onto)", "Your commit")`
    - CherryPicking → `("Current branch", "Picked commit")`
    - Reverting → `("Current branch", "Reverted commit")`
    - Clean → `("Current", "Incoming")` (autostash conflicts after pull)
  - The hash is `std::hash::DefaultHasher` over the bytes; this is a change check, not security.
  - Writes go to a temp file in the same folder and then `rename`, so a crash never leaves half a file.
- [ ] **Step 1: Write failing tests**. Helper `make_conflict(r) -> String /* path */`: commit `f.txt = "a\nb\nc\n"`, branch `feat` sets `b → B1`, `main` sets `b → B2`, then `merge feat` fails.
  - `load_finds_one_block`: `Text` with `block_count() == 1`.
  - `save_resolves_and_stages`: render `[Theirs]`, `save_resolved` → `status::read(r).conflicted` is empty and `git show :f.txt == "a\nB1\nc\n"`.
  - `save_refuses_changed_file`: load, write the file again, `save_resolved` → `Err` containing `FILE_CHANGED`, and the file still has the second write.
  - `take_side_ours`: index content `"a\nB2\nc\n"`.
  - `keep_or_delete_resolves`: a modify/delete conflict (`feat` deletes `f.txt`, `main` modifies it). `delete_file` → no conflicts and the file is gone. A second repo with `keep_file` keeps it.
  - `side_labels_follow_operation`: the table above.
- [ ] **Step 2:** `cargo test --lib git::conflict` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): load and save conflict resolutions, whole-file and modify/delete choices`.

### Task 4: Conflict tab model and opening it

**Files:**
- Modify: `src/window_egui/git_jobs.rs` (`GitView` :61 gains `Conflict`, `GitTabState` :101, `JobResult` :363 gains `ConflictLoaded` and `ConflictSaved`, new `open_conflict` next to `open_file_diff` :1410, `apply` :2221, `command_repo_key` :700 maps `Conflict { key, .. }`), `src/window_egui/git_sidebar.rs` (`render_changes` action loop :911-918: `RowAction::Open(f, DiffSource::Conflict)` → `open_conflict`; the context menu of `change_section` :749-765 gains "Open in diff view" to keep the old diff)
- Test: `src/window_egui/git_jobs.rs`

**Interfaces:**
- Consumes: `conflict::{load, ConflictContent, Resolution}` (Tasks 2-3), `status.conflict_kinds` (Task 1).
- Produces:
  ```rust
  GitView::Conflict { key: String, repo: PathBuf, path: String }
  pub struct ConflictEditor {
      pub content: ConflictContent,
      pub kind: Option<ConflictKind>,
      pub choices: Vec<Resolution>,
      pub editing: Option<usize>,   // block in manual edit
      pub drafts: Vec<String>,      // text of Custom per block
      pub current: usize,           // block shown in focus
      pub saving: bool,
  }
  // GitTabState gains: pub conflict: Option<ConflictEditor>
  impl ConflictEditor {
      pub fn new(content: ConflictContent, kind: Option<ConflictKind>) -> Self;
      pub fn resolved_count(&self) -> usize;
      pub fn is_dirty(&self) -> bool; // any choice != Unresolved
  }
  pub fn open_conflict(t: &mut Tabular, key: &str, path: &str);   // reuses an open Conflict tab for the same path, else opens a new tab titled "{ICON_CALL_MERGE} {file} (Conflict)"
  pub fn save_conflict(t: &mut Tabular, tab_id: usize);           // spawns save_resolved / take_side / keep_file / delete_file per the editor state
  JobResult::ConflictLoaded { tab_id: usize, res: Result<ConflictContent, GitError> }
  JobResult::ConflictSaved { tab_id: usize, key: String, res: Result<(), GitError> }
  ```
  `ConflictSaved` Ok shows the toast `"{file} resolved"`, refreshes the repo with `refresh_all`, and closes the tab. If the refreshed status still has conflicts, it opens the next one (`next_conflict_path`).
- [ ] **Step 1: Write failing tests:** `conflict_editor_counts_and_dirty` (two blocks, one `Ours` → `resolved_count == 1`, dirty). `next_conflict_path_skips_current` is a pure `fn next_conflict_path(st: &RepoStatus, current: &str) -> Option<String>` in alphabetical order that wraps around.
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement. `git_view::render_active_git_tab` (`git_view.rs:55`, or `render_git_tab` after the split view) dispatches `GitView::Conflict` to `git_conflict_view::render` (Task 5; a stub is fine until then).
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-ui): open conflicted files in a conflict tab`.

### Task 5: Conflict editor UI

**Files:**
- Create: `src/window_egui/git_conflict_view.rs` (`mod git_conflict_view;` in `src/window_egui/mod.rs`)
- Modify: `src/window_egui/git_view.rs` (dispatch)
- Test: manual. Pure helper tests stay in Task 2/4.

**Interfaces:**
- Consumes: `ConflictEditor`, `save_conflict`, `side_labels`, `RepoUi::repo_state` (`git_jobs.rs:277`).
- Produces: `pub fn render(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState)`.
- Layout:
  - **Header:** `ICON_CALL_MERGE`, the path, the `ConflictKind::label` badge, "n of m resolved", Prev/Next conflict buttons (`ICON_ARROW_UPWARD`/`ICON_ARROW_DOWNWARD`), and a right-aligned primary button "Save and mark resolved", enabled when every block is resolved.
  - **Text conflicts:** a vertical scroll. `Segment::Text` shows as muted monospace, collapsed to its first and last 3 lines plus "… n unchanged lines". Each block is a card with two columns (label from `side_labels`, e.g. "Current branch (HEAD)"), a collapsible "Base" row when present, and buttons "Accept current", "Accept incoming", "Accept both", "Both, incoming first", "Edit". The result preview sits under the card. "Edit" turns it into a multiline monospace `TextEdit` with `drafts[i]` (prefilled from the current choice, or "current then incoming") and sets `Custom`.
  - **Toolbar overflow** "Accept all current…" / "Accept all incoming…": confirm (neutral tone), then `take_side`.
  - **`ConflictContent::Binary`:** a card "This file is binary." with "Use current" / "Use incoming".
  - **Kinds without markers:** a card that explains the kind with "Keep file" and "Delete file…". Delete confirms, danger.
  - **`ConflictContent::Missing`:** "The file no longer exists. Reload the repository."
  - **Parse errors** show the message and an "Open in diff view" button.
- Closing a dirty, unsaved conflict tab asks "Discard your conflict choices for {file}?" through `confirm_dialog_with`. Hook: `git_jobs::on_tab_closed` (:2093) returns whether to block. Follow how `editor::close_tab` asks for HTTP/SQL unsaved tabs, if that exists; otherwise add a `pending_close_conflict: Option<usize>` on `GitUiState` and render the dialog in `git_sidebar::render_dialogs` (:1435).

- [ ] **Step 1:** Implement the view.
- [ ] **Step 2:** `cargo check`, `cargo test --test ui_english_strings`, `cargo test --test ui_glyph_coverage`.
- [ ] **Step 3: Manual check** on a scratch repo with two conflicting branches and a diff3-style config: resolve one block current and one by editing, save, and see the sidebar move the file to Staged. A rebase conflict shows "Upstream (rebasing onto)" / "Your commit". Modify/delete shows Keep/Delete.
- [ ] **Step 4:** Commit `feat(git-ui): three-way conflict editor`.

### Task 6: Continue banner, commands and docs

**Files:**
- Modify: `src/window_egui/git_conflict_view.rs` (banner), `src/window_egui/app_menu.rs` (MENUS, PALETTE_COMMANDS, `run_extra_command`, `NEW_COMMANDS`), `docs/GIT_CLIENT.md` ("Branches and history" paragraph on conflicts and "Not included yet" :241), `docs/WHATS_NEW.md`
- Test: `src/window_egui/app_menu.rs` (`NEW_COMMANDS`)

**Interfaces:**
- Consumes: `git_jobs::continue_operation` (:1253), `open_conflict`, `next_conflict_path`.
- Produces: the command `"Git: Open Next Conflict"`. It uses `command_target`, then the first path in `status.conflicted`. Error: `"No conflicted files in this repository"`.
- Banner: when the repo's `repo_state != Clean` and its status has no conflicts, every open conflict tab of that repo, and the sidebar status lines (`render_status_lines` :637), show "All conflicts resolved." with a primary button "Continue {merge|rebase|cherry-pick|revert}". The button calls `continue_operation`.

- [ ] **Step 1:** Add `"Git: Open Next Conflict"` to `NEW_COMMANDS`. `cargo test --lib window_egui::app_menu` → FAIL.
- [ ] **Step 2:** Implement the command, the banner and the docs. Remove "a conflict editor" from "Not included yet".
- [ ] **Step 3:** → PASS. Full gate: clippy, fmt, `cargo test`.
- [ ] **Step 4:** Commit `feat(git): open next conflict command, continue banner, docs`.

## Deferred

- **Conflicts in the Merge Review tab** (remote MRs have no local working file; the Review card already lists conflicting files).
- **Custom `conflict-marker-size` from `.gitattributes`.** Only the default size 7 is parsed. Files with other sizes show the parse error and the old "Open in diff view".
- **Syntax highlighting inside blocks.** It comes with Wave 4d's highlighter when that lands. Until then the blocks use plain monospace.
