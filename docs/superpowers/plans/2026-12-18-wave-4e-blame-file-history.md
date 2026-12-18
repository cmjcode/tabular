# Wave 4e: Blame in the File Viewer and File History

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A source file opened in the File Viewer can show who last changed each line, and when and in which commit (Blame). Any tracked file can open its history across renames (`log --follow`), with the diff of each revision.

**Architecture:**
- Headless `src/git/blame.rs` parses `git blame --porcelain`.
- `src/git/log.rs` gains `file_history` (`--follow --name-status`) that returns the path the file had at each revision.
- The File Viewer tab state gets an optional `BlameState`, loaded through its existing `JobInbox` (`src/window_egui/file_viewer_jobs.rs:43`). When Blame is on, a read-only blame view with a gutter replaces the code view.
- File history is a new Git tab view, `GitView::FileHistory`, that reuses the existing patch job and diff view.

**Tech Stack:** Rust 2024, eframe/egui 0.36, `git` CLI.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 4 ("Blame di File Viewer dan riwayat satu file (`log --follow`)"). Gap: §2.3 row 4.

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English. Icons: `egui_icons::icons::ICON_*` (`ICON_HISTORY`, `ICON_PERSON` exist in egui_icons 0.0.1).
- Headless code in `src/git/`, and `src/file_viewer/` stays headless (no git UI there). Git calls run in jobs: the File Viewer uses its `JobInbox::spawn`, Git tabs use `GitUiState::spawn`.
- Blame must not block or slow typing: it is only offered when the text is not modified, and it switches off when the user edits.
- New commands: `MENUS` (`app_menu.rs:136-140` or the Wave 1 `Git` menu), `PALETTE_COMMANDS` (:177), `run_extra_command` (:788), `NEW_COMMANDS` (:930). Commands that use "the current file" target `split_view::focused_tab_index(t)`.
- Git tests use `crate::git::test_support` (Wave 4a Task 1).
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` stay green.

## Review Focus

1. **A file opened from outside any repository, or untracked, or in a repo with no commits.** The Blame button is disabled with the reason ("Not in a git repository", "File is not tracked yet"), and is never an error toast loop. Test: `blame_untracked_reports_not_tracked` (Task 1).
2. **Uncommitted lines** show "Not committed yet" (hash `0000000…`), not a fake author. Test: `blame_marks_uncommitted_lines` (Task 1).
3. **A renamed file's history** includes revisions from before the rename, and opening such a revision diffs the old path. Test: `history_follows_rename` (Task 2).
4. **The user edits the file while Blame is on.** Blame turns off (lines would no longer match), and the editor comes back with the cursor kept. Test: `blame_off_when_modified` (Task 3).
5. **A large file (20k lines)** renders blame with `show_rows`, painting only visible rows. Covered by construction in Task 3; manual check with a big file.

---

### Task 1: Blame (headless)

**Files:**
- Create: `src/git/blame.rs` (`pub mod blame;` in `src/git/mod.rs`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  pub const UNCOMMITTED: &str = "0000000000000000000000000000000000000000";
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct BlameCommit { pub hash: String, pub author: String, pub author_mail: String, pub author_time: i64, pub summary: String, pub previous: Option<(String, String)> /* (hash, path) */, pub filename: String }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct BlameLine { pub commit: usize /* index into Blame::commits */, pub orig_line: u32, pub final_line: u32 }
  #[derive(Debug, Clone, Default, PartialEq, Eq)]
  pub struct Blame { pub commits: Vec<BlameCommit>, pub lines: Vec<BlameLine> }
  impl BlameCommit { pub fn is_uncommitted(&self) -> bool; }
  pub fn parse_porcelain(raw: &str) -> Blame;
  /// rev None = working tree (uncommitted lines included).
  pub fn blame(repo: &Path, path: &str, rev: Option<&str>) -> Result<Blame, GitError>;
  pub const NOT_TRACKED: &str = "File is not tracked yet";
  ```
  - Arguments: `["blame", "--porcelain", "-w"]`, then `["--ignore-revs-file", ".git-blame-ignore-revs"]` only when that file exists at the repo root, then the `rev` if any, then `"--"` and `path`.
  - `no such path ... in HEAD` / `no such ref` → `GitError::Command { action: "blame", detail: NOT_TRACKED }`.
  - Porcelain prints the commit headers (author, author-mail, author-time, summary, previous, filename) only the first time a hash appears. The parser keeps a `HashMap<hash, index>`.
- [ ] **Step 1: Write failing tests:**
  - `parses_porcelain_fixture`: a two-commit fixture string where commit A covers lines 1-2 and commit B line 3 (A's header repeats only as `<hash> 2 2`) → `commits.len() == 2`, `lines[1].commit == lines[0].commit`, `commits[1].summary == "second"`.
  - `blame_real_repo`: commit `"a\nb\n"` as "first", append `c` as "second" → line 3 points at the "second" commit, lines 1-2 at "first".
  - `blame_marks_uncommitted_lines`: then append `d` without committing → `blame(r, "f.txt", None)` line 4 `is_uncommitted()`.
  - `blame_untracked_reports_not_tracked`: a new file → `Err` containing `NOT_TRACKED`.
- [ ] **Step 2:** `cargo test --lib git::blame` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): blame parser and runner`.

### Task 2: File history across renames (headless)

**Files:**
- Modify: `src/git/log.rs` (after `page_for_paths` :60-81)
- Test: `src/git/log.rs` (`#[cfg(test)]` :175+)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct FileRevision { pub commit: CommitInfo, pub path: String /* path at this revision */, pub orig_path: Option<String> /* set when this commit renamed it */, pub kind: ChangeKind }
  pub fn file_history(repo: &Path, path: &str, skip: usize, limit: usize) -> Result<Vec<FileRevision>, GitError>;
  pub fn parse_file_history(raw: &str) -> Vec<FileRevision>;
  ```
  - Format: `--format=%x1e%H%x1f%h%x1f%an%x1f%ae%x1f%at%x1f%P%x1f%D%x1f%s`, with `--follow --name-status -M -n<limit> --skip=<skip> -- <path>`.
  - Split on `\x1e`. In each chunk, line 1 is the fields and the following non-empty lines are `parse_name_status` lines (`log.rs:141`). The first entry gives `path`/`orig_path`/`kind`.
  - An empty repo → empty list (same error match as `page` :45-51).
- [ ] **Step 1: Write failing tests:**
  - `parse_history_fixture`: two records, the second with `R100\told.txt\tnew.txt` → `orig_path == Some("old.txt")`, `path == "new.txt"`.
  - `history_follows_rename`: commit `old.txt` ("one"), edit and commit ("two"), `git mv old.txt new.txt` and commit ("rename") → `file_history(r, "new.txt", 0, 50)` has 3 entries, newest first, and `entries[2].path == "old.txt"`.
  - `history_pages`: `skip 1, limit 1` returns only the middle commit.
- [ ] **Step 2:** `cargo test --lib git::log` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): file history with --follow and the path at each revision`.

### Task 3: Blame view in the File Viewer

**Files:**
- Create: `src/window_egui/blame_view.rs` (`mod blame_view;`)
- Modify:
  - `src/window_egui/git_jobs.rs`: new `open_commit_by_hash` next to `open_commit` :1467.
  - `src/window_egui/file_viewer_jobs.rs`: `JobOutput` :16 gains `Blame(Result<BlameLoad, String>)`.
  - `src/window_egui/file_viewer_ui.rs`:
    - `FileViewerTabState` :35 gains `pub blame: Option<BlameState>`;
    - `render_header` :600 gains the Blame icon button;
    - `render_body` :700 uses `blame_view::render` when `blame` is ready and the text is unmodified;
    - `poll` :419 handles `JobOutput::Blame`;
    - `render_text` :847: when `view.modified` becomes true, set `blame = None`.
- Test: `src/window_egui/file_viewer_ui.rs` and `blame_view.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: `blame::{blame, Blame}` (Task 1); `ops::discover_root` (`ops.rs:20`).
- Produces:
  ```rust
  pub struct BlameLoad { pub repo: PathBuf, pub rel: String, pub blame: Arc<Blame> }
  pub enum BlameState { Loading, Ready(BlameLoad), Failed(String) }
  pub fn toggle_blame(st: &mut FileViewerTabState); // Off→Loading (spawns: discover_root(parent), rel path with '/' separators, blame(.., None)); any→Off
  // blame_view.rs
  pub enum BlameAction { OpenCommit { repo: PathBuf, hash: String } }
  // git_jobs.rs (next to open_commit :1467)
  pub fn open_commit_by_hash(t: &mut Tabular, repo: PathBuf, hash: String); // job: log::page(repo, Some(hash), 0, 1) → open_commit with the matching repo key, or the Commit view keyed by path
  pub fn render(ui: &mut egui::Ui, text: &str, load: &BlameLoad, lang: CodeLang, salt: &str) -> Option<BlameAction>;
  /// Pure: label gutter per baris; None pada baris lanjutan dari commit yang sama.
  pub fn gutter_label(b: &Blame, line_idx: usize, now: i64) -> Option<String>; // "a1b2c3d  Budi  3d ago" or "Not committed yet"
  ```
  - The gutter is 260 px wide with a 2 px age stripe: newer is a stronger `style::theme_info`, the oldest is muted, linear over the file's min..max `author_time`.
  - The text is painted per visible row with `syntax_ts::highlight_line` (like Wave 4d; plain monospace when 4d has not landed).
  - Hover on the gutter shows the full summary, the author with email, the date (`git_view::format_unix`, `git_view.rs:33`) and the hash. A click returns `OpenCommit`; uncommitted rows do nothing.
  - The header button tooltip is "Blame". It is disabled while the text is modified ("Save first to see blame"), when the File Viewer body is not `Body::Code`/`Body::Markdown`, or after `Failed`, which shows the error as its tooltip.
- [ ] **Step 1: Write failing tests:**
  - `gutter_label_runs`: three lines from commits [A, A, B] → `Some`, `None`, `Some`. An uncommitted commit → `"Not committed yet"`.
  - `blame_off_when_modified`: a `FileViewerTabState` with `blame = Some(Ready(..))`; set the text view's `modified = true`, call the same reconcile helper used by `render_text` (`fn reconcile_blame(st: &mut FileViewerTabState)`) → `blame.is_none()`.
- [ ] **Step 2:** `cargo test --lib window_egui::blame_view window_egui::file_viewer_ui` → FAIL.
- [ ] **Step 3:** Implement. `OpenCommit` is handled in `file_viewer_ui::render_active_tab` (:376) with `git_jobs::open_commit_by_hash`. The header "History" button comes in Task 5.
- [ ] **Step 4:** → PASS. Manual check: open a tracked `.rs` file from Git > Files, toggle Blame, hover, and click a line to open its commit. Edit one character and Blame turns off.
- [ ] **Step 5:** Commit `feat(file-viewer): blame gutter for files in a git repository`.

### Task 4: File history tab

**Files:**
- Modify: `src/window_egui/git_jobs.rs` (`GitView` :61 gains `FileHistory { repo: PathBuf, path: String }`; `GitTabState` gains `pub revisions: Vec<FileRevision>`, `pub revisions_done: bool`, `pub selected_rev: Option<usize>`; `JobResult::FileHistory { tab_id, skip, res }`; new `open_file_history`, `load_file_revision` next to `open_commit` :1467; `command_repo_key` :700 maps `FileHistory { repo, .. }` like `Commit`), `src/window_egui/git_view.rs` (new `render_file_history`, dispatch in `render_active_git_tab` :78-86)
- Test: `src/window_egui/git_jobs.rs`

**Interfaces:**
- Consumes: `log::file_history`, `FileRevision` (Task 2); `history::range_file_patch` (`history.rs:307`) with `DiffRange::Commit { hash, parent }`; `JobResult::Patch` (:2478).
- Produces:
  ```rust
  pub fn open_file_history(t: &mut Tabular, repo: PathBuf, path: String);        // title "{ICON_HISTORY} {file} (History)"; reuses a FileHistory tab of the same path
  pub fn load_file_revision(t: &mut Tabular, tab_id: usize, index: usize);       // range_file_patch for that revision; uses FileChange { path, orig_path, kind }
  pub(crate) const HISTORY_PAGE: usize = 100;
  ```
- Layout: left list (280 px; subject, author, relative date, short hash; "Load more" while `!revisions_done`). Right side: the existing `diff_body` with the layout toggle, plus a header line "{short} {subject}" with an "Open commit" button.
- [ ] **Step 1: Write failing test** `file_history_tab_reused_per_path`: opening twice for the same path gives one tab, and a different path gives a second tab (use `open_tab`/`find_tab` like the existing tests; the job result is not awaited).
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-ui): file history tab with per-revision diffs`.

### Task 5: Entry points, commands, docs

**Files:**
- Modify: `src/window_egui/file_viewer_ui.rs` (`render_header` :600 gains a "History" icon button (`ICON_HISTORY`) next to Blame, enabled when the blame/discover job found a repo; it runs the same path as the command below), `src/window_egui/git_sidebar.rs` (`file_context_menu` :1691 gains "File History" and "Open with Blame"; `change_section` row menu :724-770 gains "File History" for tracked files), `src/window_egui/git_graph_view.rs` (commit file list double-click menu: "File History"), `src/window_egui/app_menu.rs` (MENUS, PALETTE_COMMANDS, `run_extra_command`, `NEW_COMMANDS`), `docs/GIT_CLIENT.md` (new "Blame and file history" section; remove "Blame" from "Not included yet"), `docs/FILE_VIEWER.md` (Blame button), `docs/WHATS_NEW.md`
- Test: `src/window_egui/app_menu.rs` (`NEW_COMMANDS`)

**Interfaces:**
- Consumes: `toggle_blame`, `open_file_history`.
- Produces:
  - `"Git: Toggle Blame"`: the focused tab must be a File Viewer code tab. Error: `"Open a source file in the File Viewer first"`.
  - `"Git: File History of Current File"`: a File Viewer tab → `discover_root` in a job, then `open_file_history`. A Git FileDiff tab → its repo and path.
  - "Open with Blame" opens the file (`file_viewer_ui::open_path`, :292) and sets a pending flag `FileViewerTabState::blame_on_load: bool`, which starts blame after the text loads.
- [ ] **Step 1:** Add both keys to `NEW_COMMANDS`. `cargo test --lib window_egui::app_menu` → FAIL.
- [ ] **Step 2:** Implement the menus, commands and docs.
- [ ] **Step 3:** → PASS. Full gate: clippy, fmt, `cargo test`, `ui_english_strings`, `ui_glyph_coverage`.
- [ ] **Step 4:** Commit `feat(git): blame and file history entry points and docs`.

## Deferred

- **Blame of an older revision ("blame before this commit" navigation).** `blame(.., Some(rev))` is ready for it. The UI comes later.
- **Line history (`git log -L`)**. Different output format and heavier on big files.
- **Blame inside the SQL editor tabs.** The editor buffer is shared across tabs (see the split view plan), so blame stays in the File Viewer.
