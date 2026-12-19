# Wave 4g: Partial Stash, Reflog Browser, Worktrees and Submodules

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In the Git sidebar, the user can:
- stash selected files or only the staged changes, and browse, apply, pop and drop stashes without opening Git Graph;
- browse the reflog and recover lost commits;
- list, add and remove worktrees;
- see submodules and update or sync them.

**Architecture:** Each topic gets a small headless module in `src/git/`: `stash.rs` (extended), `reflog.rs`, `worktree.rs` and `submodule.rs`. Each one has a parser tested on fixtures and a runner tested on a real temp repo. The UI places them in existing sidebar submenus instead of adding a sixth one:
- Stashes go at the bottom of **Changes**;
- Reflog is a toggle in **History**;
- Worktrees and Submodules are sections under **Branches**.

**Tech Stack:** Rust 2024, eframe/egui 0.36, `git` CLI (`stash push --staged` needs git ≥ 2.35).

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 7 ("Stash parsial, browser reflog, manajemen worktree, submodule"). Gap: §2.3 row 7 (`src/git/stash.rs` has whole-tree push only).

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash` in this repo: the feature is tested only on temp repos.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English. Icons: `egui_icons::icons::ICON_*` (`ICON_INVENTORY_2` for stashes, `ICON_HISTORY` for reflog, `ICON_FOLDER_COPY` for worktrees, `ICON_SOURCE` for submodules; all exist).
- `src/git/` stays headless. Lists load in `GitUiState::spawn` jobs. Changes run through `git_jobs::run_op` (`git_jobs.rs:1105`). Network work (submodule update) uses `run_net_op`/`NetCtx` from Wave 4c when it has landed, otherwise `run_op` with the `cancel` flag.
- User-supplied names and paths are rejected when they start with `-`, and paths go after `--` where git allows it.
- Destructive actions (stash drop, reset to a reflog entry with `--hard`, worktree remove with `--force`) are confirmed with `confirm_dialog_with` + `git_confirm_spec(.., danger = true)`.
- New commands: `MENUS`, `PALETTE_COMMANDS`, `run_extra_command`, `NEW_COMMANDS` (`app_menu.rs:136-140`, :177, :788, :930).
- Git tests use `crate::git::test_support` (Wave 4a Task 1).
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` stay green.

## Review Focus

1. **Old git without `stash push --staged`** (< 2.35). The action fails with "Stashing only staged changes needs git 2.35 or newer", not with git's raw usage text. Test: `staged_stash_error_is_mapped` (Task 1).
2. **A worktree folder that was deleted by hand** shows as "prunable" with a Prune action, and never breaks the list. Test: `prunable_worktree_parsed` (Task 4).
3. **Adding a worktree for a branch that is already checked out elsewhere** gives git's message ("already checked out at …") as a readable error, and leaves no half-created folder. Test: `add_worktree_for_checked_out_branch_fails` (Task 4).
4. **Submodules in the Changes list** (`git status` reports them as modified with `sub` flags) open a diff that is only "Subproject commit a → b". The Changes row shows a "submodule" badge, and clicking it shows the two commits, not an empty diff. Test: `status_marks_submodule_entries` (Task 5).
5. **Reflog reset `--hard`** loses uncommitted work. It is offered only through a destructive confirm that says so, and the default mode is mixed. Test: `reflog_reset_confirm_is_dangerous` (Task 3).

---

### Task 1: Partial stash (headless)

**Files:**
- Modify: `src/git/stash.rs` (after `push` :62-72)
- Test: `src/git/stash.rs` (`#[cfg(test)]` :108+; real repos via `test_support`)

**Interfaces:**
- Produces:
  ```rust
  pub fn push_paths(repo: &Path, message: &str, paths: &[String], include_untracked: bool) -> Result<(), GitError>; // stash push [-u] [-m msg] -- paths
  pub fn push_staged(repo: &Path, message: &str) -> Result<(), GitError>;  // stash push --staged [-m msg]
  pub const STAGED_NEEDS: &str = "Stashing only staged changes needs git 2.35 or newer";
  /// File berubah di stash (tracked saja).
  pub fn files(repo: &Path, s: &StashInfo) -> Result<Vec<crate::git::history::FileStat>, GitError>; // history::range_files(DiffRange::Commit { hash: s.hash, parent: Some(s.base) })
  ```
  - Empty `paths` → `GitError::Parse("Choose at least one file to stash")`.
  - stderr with `unknown option` + `staged` → `GitError::Command { action: "stash", detail: STAGED_NEEDS }`.
- [ ] **Step 1: Write failing tests:**
  - `stash_selected_file_only`: change `a.txt` and `b.txt`, `push_paths(["a.txt"])` → `a.txt` is clean, `b.txt` is still modified, `list().len() == 1`.
  - `stash_staged_only` (skip when `git --version` < 2.35): stage `a`, leave `b` unstaged → after `push_staged`, `b` is still modified and the stash contains `a`.
  - `staged_stash_error_is_mapped`: a pure `fn map_stash_error(e: GitError) -> GitError` maps a `Command` with `"error: unknown option `staged'"` to `STAGED_NEEDS`.
  - `stash_files_lists_tracked_changes`.
- [ ] **Step 2:** `cargo test --lib git::stash` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): stash selected files or only staged changes`.

### Task 2: Stashes in the Changes view

**Files:**
- Modify:
  - `src/window_egui/git_jobs.rs`:
    - `RepoUi` :270 gains `stashes: Vec<StashInfo>` and `stash_dialog: Option<StashDialog>`;
    - `JobResult::Stashes { key, res }`;
    - `refresh_all` :1009 loads stashes;
    - new `stash_push_dialog`, `open_stash`;
    - `SidebarConfirm` :220 gains `DropStash(String)`.
  - `src/window_egui/git_sidebar.rs`:
    - `render_changes` :810: a "Stashes" collapsible list under the four change sections;
    - `change_section` row menu :724 gains "Stash this file…";
    - section header menu :773 gains "Stash staged changes…" (Staged) and "Stash all changes…" (Changes);
    - `render_dialogs` :1435: the stash dialog plus the `DropStash` confirm.
- Test: `src/window_egui/git_jobs.rs`

**Interfaces:**
- Consumes: Task 1; `stash::{list, apply, pop, drop, branch}` (`stash.rs:22-105`).
- Produces:
  ```rust
  pub struct StashDialog { pub message: String, pub paths: Vec<(String, bool)> /* path, checked */, pub staged_only: bool, pub include_untracked: bool }
  pub fn stash_push_dialog(t: &mut Tabular, key: &str, preset: StashPreset);
  pub enum StashPreset { Files(Vec<String>), Staged, All }
  pub fn run_stash_dialog(t: &mut Tabular, key: &str, d: StashDialog); // All → stash::push; staged_only → push_staged; else push_paths(checked)
  pub fn open_stash(t: &mut Tabular, key: &str, s: &StashInfo);       // opens GitView::Commit with a CommitInfo built from StashInfo (hash, base as parent, message as subject)
  ```
- Stash rows show the `ICON_INVENTORY_2` icon, the message, and the relative time (`git_view::relative_time`, `git_view.rs:13`). A click calls `open_stash`. The context menu has "Apply", "Apply and restore index", "Pop", "Create branch…" (reuses `GraphDialog::StashBranch` validation through `ops::is_valid_branch_name`) and "Drop…".
- [ ] **Step 1: Write failing tests:** `stash_dialog_presets` (Files preset checks only those paths; Staged sets `staged_only`); `stashinfo_to_commitinfo` (pure `fn stash_commit(s: &StashInfo) -> CommitInfo` keeps the hash and `parents == [base]`).
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check: stash one file from its row, see the stash listed, open it, pop it.
- [ ] **Step 5:** Commit `feat(git-ui): partial stash and stash list in the Changes view`.

### Task 3: Reflog browser

**Files:**
- Create: `src/git/reflog.rs` (`pub mod reflog;`)
- Modify: `src/window_egui/git_jobs.rs` (`RepoUi` gains `history_mode: HistoryMode`, `reflog: Vec<ReflogEntry>`; `JobResult::Reflog { key, res }`), `src/window_egui/git_sidebar.rs` (`render_history` :1112: a "Commits | Reflog" selectable pair at the top; reflog rows plus a context menu)
- Test: `src/git/reflog.rs`, `src/window_egui/git_sidebar.rs` (pure)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct ReflogEntry { pub hash: String, pub selector: String /* HEAD@{3} */, pub action: String /* "checkout: moving from a to b" */, pub time: i64 }
  pub fn list(repo: &Path, refname: &str, limit: usize) -> Result<Vec<ReflogEntry>, GitError>; // reflog show --format=%H%x1f%gd%x1f%gs%x1f%ct%x1e -n<limit> <refname>; empty repo → []
  pub fn parse(raw: &str) -> Vec<ReflogEntry>;
  // UI
  #[derive(Clone, Copy, PartialEq, Eq, Default)] pub enum HistoryMode { #[default] Commits, Reflog }
  pub(crate) fn reflog_reset_spec(mode: ResetMode, branch: &str, short: &str) -> (String /* body */, bool /* danger */);
  ```
- Row context menu:
  - "Open commit" → `open_commit_by_hash` (Wave 4e) or `log::page(repo, Some(hash), 0, 1)` + `open_commit`;
  - "Create branch here…" → `history_ops::create_branch_at` (`history_ops.rs:243`);
  - "Checkout (detached)" → `history_ops::checkout_detached` (:226);
  - "Reset {branch} here…" → a dialog with a mode (Soft/Mixed/Hard, default Mixed) and the confirm from `reflog_reset_spec`, then `history_ops::reset` (:220).
- Hard reset body text: "Reset {branch} to {short}? Uncommitted changes will be lost." with danger. Other modes: "Reset {branch} to {short}? Commits after it stay in the reflog." neutral.
- [ ] **Step 1: Write failing tests:** `parse_reflog_fixture`; `reflog_real_repo` (commit, `checkout -b x`, commit, `reset --hard HEAD~1` → the first entry's action starts with `"reset: moving to"`); `reflog_reset_confirm_is_dangerous` (Hard → danger true, Mixed → false).
- [ ] **Step 2:** `cargo test --lib git::reflog window_egui::git_sidebar` → FAIL.
- [ ] **Step 3:** Implement. 200 entries, loaded when the Reflog mode opens, plus "Load more".
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): reflog browser with recover actions`.

### Task 4: Worktrees (headless)

**Files:**
- Create: `src/git/worktree.rs` (`pub mod worktree;`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct WorktreeInfo { pub path: PathBuf, pub head: Option<String>, pub branch: Option<String> /* without refs/heads/ */, pub detached: bool, pub bare: bool, pub locked: Option<String>, pub prunable: Option<String>, pub is_main: bool /* first entry */ }
  pub fn parse_porcelain(raw: &str) -> Vec<WorktreeInfo>; // "worktree <path>", "HEAD <oid>", "branch refs/heads/x", "detached", "bare", "locked [reason]", "prunable [reason]", blank line between entries
  pub fn list(repo: &Path) -> Result<Vec<WorktreeInfo>, GitError>; // worktree list --porcelain
  pub enum WorktreeTarget { NewBranch { name: String, start: String }, Existing { branch: String }, Detached { commit: String } }
  pub fn add(repo: &Path, path: &Path, target: &WorktreeTarget) -> Result<(), GitError>; // worktree add [-b name] <path> <start|branch> / --detach <path> <commit>
  pub fn remove(repo: &Path, path: &Path, force: bool) -> Result<(), GitError>;
  pub fn prune(repo: &Path) -> Result<(), GitError>;
  ```
  - `add` refuses a path that already exists and is not empty, before it calls git.
  - On a git error it removes the folder only if `add` created it.
- [ ] **Step 1: Write failing tests:**
  - `parse_main_and_linked`;
  - `prunable_worktree_parsed` (fixture with `prunable gitdir file points to non-existent location`);
  - `add_list_remove_roundtrip` (new branch worktree in a temp sibling folder → `list` has 2, `remove` → 1);
  - `add_worktree_for_checked_out_branch_fails` (`Existing { branch: main }` → `Err` containing "already", and no folder left).
- [ ] **Step 2:** `cargo test --lib git::worktree` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): list, add, remove and prune worktrees`.

### Task 5: Submodules (headless)

**Files:**
- Create: `src/git/submodule.rs` (`pub mod submodule;`)
- Modify: `src/git/status.rs` (`push_xy` :186 and the '1'/'2' branches :125-137: the `sub` field, `parts[2]`, starts with `S` → record the path in `RepoStatus::submodules: BTreeSet<String>`)
- Test: `src/git/submodule.rs`, `src/git/status.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum SubState { UpToDate, NotInitialized, Modified, Conflict }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct SubmoduleInfo { pub path: String, pub hash: String, pub state: SubState, pub describe: Option<String> }
  pub fn parse_status(raw: &str) -> Vec<SubmoduleInfo>; // prefix ' ' / '-' / '+' / 'U', then "<sha> <path> (<describe>)"
  pub fn list(repo: &Path) -> Result<Vec<SubmoduleInfo>, GitError>;          // submodule status --recursive
  pub fn update(repo: &Path, init: bool, cancel: &AtomicBool) -> Result<(), GitError>; // submodule update [--init] --recursive (NetCtx variant when 4c has landed)
  pub(crate) fn update_with_env(repo: &Path, init: bool, cancel: &AtomicBool, env: &[(&str, &str)]) -> Result<(), GitError>;
  pub fn sync(repo: &Path) -> Result<(), GitError>;                          // submodule sync --recursive
  // RepoStatus gains: pub submodules: BTreeSet<String>
  ```
  - Tests that clone over `file://` need `protocol.file.allow=always` (git ≥ 2.38.1 blocks it). Pass it as `GIT_CONFIG_COUNT=1`, `GIT_CONFIG_KEY_0=protocol.file.allow`, `GIT_CONFIG_VALUE_0=always` through `update_with_env` and the `submodule add` call in the test helper. Never set the process env: tests run in parallel.
- [ ] **Step 1: Write failing tests:**
  - `parse_status_states`;
  - `status_marks_submodule_entries` (porcelain v2 fixture line `1 .M SC.. 160000 160000 160000 a b lib` → `submodules` contains `lib`);
  - `add_then_update_roundtrip` (create `sub` repo, `-c protocol.file.allow=always submodule add <sub> lib`, commit, clone the superproject without `--recursive` → `list` shows `NotInitialized`; `update_with_env(init = true)` → `UpToDate`).
- [ ] **Step 2:** `cargo test --lib git::submodule git::status` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): submodule status, update and sync`.

### Task 6: Worktrees and Submodules in the Branches view

**Files:**
- Modify:
  - `src/window_egui/git_jobs.rs`: `RepoUi` gains `worktrees: Vec<WorktreeInfo>`, `submodules: Vec<SubmoduleInfo>`, `worktree_dialog: Option<WorktreeDialog>`; `JobResult::Worktrees`/`Submodules`; loads in `refresh_branches` :1053; `SidebarConfirm` gains `RemoveWorktree { path, force }`.
  - `src/window_egui/git_sidebar.rs`: `render_branches` :927 gets two collapsible sections after the branch list (shown only when non-empty, except that "Worktrees" always shows its "Add worktree…" button); `change_section` rows for paths in `status.submodules` get a small "submodule" badge; `render_dialogs`.
  - `src/window_egui/git_view.rs`: `render_file_diff` shows "Submodule {path}: {old} → {new}" from the patch's `Subproject commit` lines, with "Open as repository" when the folder exists.
- Test: `src/window_egui/git_jobs.rs`

**Interfaces:**
- Produces:
  ```rust
  pub struct WorktreeDialog { pub path: String, pub mode: WorktreeMode, pub branch: String, pub start: String }
  pub enum WorktreeMode { NewBranch, ExistingBranch, Detached }
  pub(crate) fn default_worktree_path(repo: &Path, branch: &str) -> PathBuf; // sibling folder "<repo name>-<branch with / → ->"
  pub(crate) fn submodule_change(patch: &str) -> Option<(String, String)>;   // ("-Subproject commit a", "+Subproject commit b") → (a, b)
  ```
- Worktree row:
  - shows the branch (or "detached @ short"), the path (truncated, with the full path on hover), and "main" / "locked" / "prunable" badges;
  - menu: "Reveal in file manager" (`url_opener::open_folder`), "Copy path", "Remove…" (confirm; when git refuses because of changes, offer "Force remove…" with danger), "Prune stale worktrees".
  - The main worktree has no Remove.
- Submodule row:
  - shows the state badge, path and short hash;
  - menu: "Initialize and update", "Update", "Sync URLs", "Open as repository" (`git_jobs::add_folder` :854 with the submodule's absolute path; a different remote URL gives a separate sidebar entry), "Reveal in file manager".
- [ ] **Step 1: Write failing tests:** `default_worktree_path_cases` (`feat/x` → `app-feat-x`); `submodule_change_parses`.
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check: add a worktree for a new branch, reveal it, remove it. In a repo with a submodule, "Initialize and update" fills the folder.
- [ ] **Step 5:** Commit `feat(git-ui): worktrees and submodules in the Branches view`.

### Task 7: Commands and docs

**Files:**
- Modify: `src/window_egui/app_menu.rs` (MENUS, PALETTE_COMMANDS, `run_extra_command`, `NEW_COMMANDS`), `docs/GIT_CLIENT.md` (Changes: stashes; History: reflog; Branches: worktrees and submodules), `docs/WHATS_NEW.md`
- Test: `src/window_egui/app_menu.rs` (`NEW_COMMANDS`)

**Interfaces:**
- Produces commands, all through `command_target`:
  - `"Git: Stash Changes…"`: opens the stash dialog with `All`;
  - `"Git: Stash Staged Changes…"`: `Staged`;
  - `"Git: Show Reflog"`: opens the Git sidebar on History in Reflog mode, the same way as "Git: Merge Requests Assigned to Me" (:881-889);
  - `"Git: Add Worktree…"`;
  - `"Git: Update Submodules"`: `update(init = true)`.
- [ ] **Step 1:** Add the five keys to `NEW_COMMANDS`. `cargo test --lib window_egui::app_menu` → FAIL.
- [ ] **Step 2:** Implement the commands and the docs (state the git 2.35 note and that worktrees of the same remote are not separate sidebar entries).
- [ ] **Step 3:** → PASS. Full gate: clippy, fmt, `cargo test`, UI string/glyph tests.
- [ ] **Step 4:** Commit `feat(git): stash, reflog, worktree and submodule commands; docs`.

## Deferred

- **Worktrees as separate sidebar repositories.** `repos::merge` (`src/git/repos.rs:407`) merges entries by normalized remote URL, so a worktree of the same remote collapses into the main entry. Showing it separately needs a key change (`url + path`) across the repo list. Open decision for the user; today it is reveal/copy path.
- **Git LFS** (listed in the §2.3 gap table, not in §3.4). It needs `git-lfs` installed and its own lock/track UI. Left for a later wave.
- **Stash of selected lines** (hunk-level stash). It combines Wave 4a selection with `stash push --patch`, which is interactive only. It would need a temp index. Not worth it yet.
- **Untracked files in stash previews** (`stash show --include-untracked`, git ≥ 2.32). The preview lists tracked files and says so.

## Rulings (lane agent, 2026-12-19)

The plan above is already concrete, so it is executed as written, with these rulings. Build and tests are deferred to the end of the roadmap (owner rule), so tasks are committed without `cargo check`/`cargo test`.

- R1 **Own module for the new UI.** The 4D/4E/4F lane edits `git_jobs.rs`, `git_sidebar.rs` and `git_view.rs` in parallel. The new state (stashes, stash dialog, reflog, worktrees, submodules, their dialogs and confirms) lives in `RepoExtras` in `GitUiState::extras` (keyed by repo key), and loads through one new `JobResult::Extras { key, update }`. Rendering, dialogs and jobs live in the new file `src/window_egui/git_extras_ui.rs`. The shared files only get call sites: `refresh_all` → `git_extras_ui::refresh`; one `apply` arm; the row and section menus in `change_section`; the end of `render_changes`; the start of `render_history`; the end of `render_branches`; `render_dialogs`; and a submodule banner in `render_file_diff`. `SidebarConfirm` is not extended. The extras confirm renders from `render_dialogs` through `git_extras_ui::render_dialogs`.
- R2 **Destructive confirms use `style::confirm_dialog`** (red button, "This cannot be undone."). This covers stash drop, stash clear ("Drop all stashes…", added on coordinator request), worktree remove and force remove, submodule deinit ("Deinitialize…", added on coordinator request) and reflog reset `--hard`. Mixed and soft reflog resets use the neutral `git_confirm_spec(.., false)`.
- R3 **Submodule update is a network operation:** `submodule::update(repo, init, &NetCtx)` through `run_net_op` (4C has landed). `update_with_env` is the test-only path that passes `protocol.file.allow` as `GIT_CONFIG_*`.
- R4 **`open_stash`** builds a `CommitInfo` (hash, base as the only parent, message as subject) and reuses `git_jobs::open_commit`, so the stash shows like a commit against its base. Untracked files in the stash are not listed (deferred, as in the plan).
- R5 **Reflog "Open commit"** builds a `CommitInfo` from the reflog entry (`log::page(repo, Some(hash), 0, 1)` in a job) and calls `open_commit`.
- R6 **Worktree folders:** `add` refuses an existing non-empty path and removes only a folder it created itself. The default path is the sibling `<repo>-<branch>`.
- R7 **Tests never touch this repository:** every git test uses `test_support::temp_repo`, and no test runs `git stash` outside a temp repo.

## Ledger
- Task 1: complete (commits d1f0ff74..d1f0ff74; build and tests deferred)
- Task 4: complete (commits 17cc9308..17cc9308; build and tests deferred)
- Task 5: complete (commits f89c2c6b..f89c2c6b; build and tests deferred)
- Task 2: complete (commits b33de59f..b33de59f; build and tests deferred; stash UI shares the R1 module commit with Tasks 3 and 6)
- Task 3: complete (commits 1a2e540a..b33de59f; build and tests deferred)
- Task 6: complete (commits b33de59f..b33de59f; build and tests deferred)
- Task 7: complete (commits c5ec1df4..c5ec1df4; build and tests deferred)
- Wave 4G: complete (commits ee2aa102..HEAD after rebase on main, rustfmt per file; build and tests deferred)
