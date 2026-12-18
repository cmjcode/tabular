# Wave 4f: Visual Interactive Rebase

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** From Git Graph (or the sidebar history), the user picks a base commit and gets a list of the commits after it on the current branch. They reorder the commits by dragging, choose pick / reword / squash / fixup / drop per commit, edit messages, and start the rebase. Conflicts go to the conflict editor (Wave 4b) and the existing Continue/Abort.

**Architecture:**
- Headless `src/git/rebase_todo.rs`:
  - loads the commit range (oldest first) and refuses ranges with merge commits;
  - validates the plan and renders a git todo file;
  - runs `git rebase -i --autostash <base>` with `GIT_SEQUENCE_EDITOR` set to a shell `cp` of the prepared todo, and with `core.editor=true`, so git never opens an editor.
- Reword and custom squash messages are applied with `exec git commit --amend --allow-empty -F '<file>'` lines. The message files are written under `git rev-parse --git-path tabular-rebase`.
- UI: a new Git tab view `GitView::Rebase`.

**Tech Stack:** Rust 2024, eframe/egui 0.36 (`dnd_drag_source`/`dnd_drop_zone`), `git` CLI.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 3 ("Interactive rebase visual (reorder, squash, fixup, reword, drop)"). Gap: §2.3 row 3 (`docs/GIT_CLIENT.md` "Not included yet").

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English. Icons: `ICON_DRAG_INDICATOR`, `ICON_ARROW_UPWARD`, `ICON_ARROW_DOWNWARD` (all exist in egui_icons 0.0.1).
- `src/git/` stays headless. The rebase runs as a `git_jobs::run_op` job (`git_jobs.rs:1105`). Commit loading runs in a `GitUiState::spawn` job.
- Starting the rebase is confirmed with `style::confirm_dialog_with` + `git_sidebar::git_confirm_spec`. The tone is destructive when commits are dropped or already pushed.
- Uses `cli::run_opts` with `env` (Wave 4a Task 1). Conflict handling uses Wave 4b when it has landed; otherwise the existing "Merge Conflicts" list plus Continue/Abort.
- Windows: Git for Windows runs `GIT_SEQUENCE_EDITOR` through its bundled `sh`, so `cp` and single-quote quoting work. Windows CI failures do not block yet (`AGENTS.md`), but run the tests there once.
- New commands: `MENUS`, `PALETTE_COMMANDS`, `run_extra_command`, `NEW_COMMANDS` (`app_menu.rs:136-140`, :177, :788, :930).
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` stay green.

## Review Focus

1. **Messages with quotes, `$`, backticks, newlines and non-ASCII** must arrive as typed. They never pass through the shell: only the file path is quoted. Test: `reword_message_with_shell_characters` (Task 3).
2. **A repo path with spaces or a `'`** in the sequence-editor command and the `exec` lines. Test: `rebase_in_path_with_quote_and_space` (Task 3).
3. **Commits that are already on the upstream.** Rewriting them needs a force push. The confirm says so and turns destructive. Test: `pushed_commit_detection` (Task 4).
4. **The working tree has local changes.** `--autostash` keeps them, and a conflict on re-apply is reported like pull's autostash note (`ops::autostash_note`, `ops.rs:131`). Test: `dirty_tree_is_autostashed` (Task 3).
5. **The plan starts with squash/fixup, or every commit is dropped.** The first is refused before git runs. The second is allowed only after a destructive confirm ("All n commits will be removed from {branch}"). Test: `validate_rules` (Task 1).

---

### Task 1: Plan model and validation

**Files:**
- Create: `src/git/rebase_todo.rs` (`pub mod rebase_todo;` in `src/git/mod.rs`)
- Test: same file

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum TodoAction { Pick, Reword, Squash, Fixup, Drop }
  impl TodoAction { pub const ALL: [TodoAction; 5]; pub fn label(self) -> &'static str; pub fn keyword(self) -> &'static str; }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct TodoItem { pub hash: String, pub short: String, pub subject: String, pub message: String /* full original message */, pub action: TodoAction, pub new_message: Option<String> }
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct RebasePlan { pub base: String, pub items: Vec<TodoItem> /* oldest first */, pub squash_messages: std::collections::BTreeMap<usize, String> /* index of the last item of a squash group → combined message */ }
  #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
  pub enum PlanError {
      #[error("The first commit cannot be squashed or fixed up; there is nothing before it to join.")] LeadingSquash,
      #[error("Reworded commit {0} needs a message.")] EmptyMessage(String),
      #[error("The range contains merge commits; interactive rebase of merges is not supported.")] HasMerges,
      #[error("There are no commits after the selected base.")] Empty,
  }
  impl RebasePlan {
      pub fn validate(&self) -> Result<(), PlanError>;
      pub fn all_dropped(&self) -> bool;
      pub fn is_unchanged(&self, original: &[String] /* hashes */) -> bool; // same order, all Pick, no messages
  }
  ```
  - Labels: "Pick", "Reword", "Squash", "Fixup", "Drop".
  - Keywords: `pick`, `pick` (reword is done by `exec`), `squash`, `fixup`, `drop`.
  - A squash group is a run of Squash/Fixup items plus the non-drop item before it.
- [ ] **Step 1: Write failing test** `validate_rules`:
  - leading Squash → `LeadingSquash` (and a leading Drop followed by Squash also → `LeadingSquash`);
  - Reword with `new_message = Some("  ")` → `EmptyMessage`;
  - all Drop → `Ok`, with `all_dropped()` true;
  - `is_unchanged` true for the original order.
- [ ] **Step 2:** `cargo test --lib git::rebase_todo` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): interactive rebase plan model`.

### Task 2: Load the range and render the todo

**Files:**
- Modify: `src/git/rebase_todo.rs`
- Test: same file (fixture strings plus `test_support` repos)

**Interfaces:**
- Consumes: `log::parse` (`log.rs:83`), `cli`.
- Produces:
  ```rust
  /// Commit setelah `base` sampai HEAD, tertua dulu. HasMerges bila ada merge.
  pub fn load_plan(repo: &Path, base: &str) -> Result<RebasePlan, GitError>;   // PlanError mapped into GitError::Parse(e.to_string())
  pub fn is_ancestor_of_head(repo: &Path, base: &str) -> Result<bool, GitError>; // merge-base --is-ancestor base HEAD (exit 0/1 via run_with_codes)
  /// Kembalikan isi todo dan file pesan yang harus ditulis (path relatif terhadap `msg_dir`).
  pub fn render_todo(plan: &RebasePlan, msg_dir: &Path) -> (String, Vec<(PathBuf, String)>);
  pub fn sh_quote(s: &str) -> String; // '…' with ' → '\''
  ```
  - `load_plan` runs `log --reverse --format=<log FORMAT> base..HEAD` and `rev-list --merges --count base..HEAD`. A count > 0 → `HasMerges`. Each item's full message comes from `log::message` (`log.rs:109`).
  - `render_todo`:
    - each non-drop item → `"{keyword} {hash} {subject}"`;
    - Drop → `"drop {hash} {subject}"`;
    - after a Reword item → `exec git commit --amend --allow-empty --no-verify -F {sh_quote(msg_dir/msg-<i>.txt)}`;
    - after the last item of a squash group that has `squash_messages[i]` → the same `exec` with `msg-sq-<i>.txt`.
    - `--no-verify` keeps hooks from running twice on an amend of a commit that already passed them; record this choice in the docs.
- [ ] **Step 1: Write failing tests:**
  - `sh_quote_cases`: `a b` → `'a b'`, `it's` → `'it'\''s'`.
  - `todo_for_reword_and_squash`: items [Pick A, Reword B("New B"), Pick C, Squash D] with `squash_messages{3: "C+D"}` → lines `pick A a`, `pick B b`, `exec … msg-1.txt'`, `pick C c`, `squash D d`, `exec … msg-sq-3.txt'`; files `[(msg-1.txt, "New B"), (msg-sq-3.txt, "C+D")]`.
  - `load_plan_refuses_merges`: a repo with a merge commit after the base → `Err` whose text matches `PlanError::HasMerges`.
  - `load_plan_oldest_first`: 3 commits after the base → subjects in commit order.
- [ ] **Step 2:** `cargo test --lib git::rebase_todo` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): load rebase range and render the todo file`.

### Task 3: Run the rebase

**Files:**
- Modify: `src/git/rebase_todo.rs`
- Test: same file (real repos)

**Interfaces:**
- Consumes: `cli::run_opts`, `RunOpts` (Wave 4a); `history_ops::state` (`history_ops.rs:70`); `ops::autostash_note` (`ops.rs:131`).
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum RebaseOutcome { Done { note: String }, Stopped { reason: String } /* conflicts or a failed exec; repo is in RepoState::Rebasing */ }
  pub fn run(repo: &Path, plan: &RebasePlan) -> Result<RebaseOutcome, GitError>;
  ```
  Steps inside `run`:
  1. `plan.validate()`.
  2. `msg_dir = rev-parse --git-path tabular-rebase` (absolute via `repo.join` when relative). Recreate it and write the message files plus `todo`.
  3. Run `["-c", "core.editor=true", "rebase", "-i", "--autostash", base]` with env:
     - `GIT_SEQUENCE_EDITOR = "cp " + sh_quote(todo)`;
     - `GIT_EDITOR = "true"`.
  4. Exit 0 → `Done { note: autostash_note(repo) }`. Non-zero while `state == Rebasing` → `Stopped { reason: clean_stderr }`. Otherwise → `Err`.
  5. Remove `msg_dir` on `Done`. Keep it on `Stopped`: `exec` lines may still need the files after Continue. It is removed by the next `run`, and by Continue/Abort when the state returns to Clean (`git_jobs::continue_operation` :1253 calls `rebase_todo::cleanup(repo)`).
  - Also `pub fn cleanup(repo: &Path)`.
- [ ] **Step 1: Write failing tests** (5 commits `c1..c5` after a base, one file each):
  - `reorder_and_drop`: order [c2, c1, c3] with c4 and c5 dropped → `log` subjects newest first are `c3, c1, c2`.
  - `squash_and_fixup`: [c1, Squash c2, Fixup c3] with `squash_messages{1: "one+two"}` → one commit with message `"one+two"`, and the tree has all 3 files.
  - `reword_message_with_shell_characters`: `"Fix $HOME `id` \"q\" it's\nbody ünïcode"` → `log::message` equals it (trim the end).
  - `rebase_in_path_with_quote_and_space`: a `temp_repo` created under a folder named `"it's a dir"` → the reword works.
  - `conflict_stops`: c2 and c4 change the same line and the order [c1, c4, c2] → `Stopped`, `state == Rebasing`; `history_ops::abort_op` restores the old HEAD.
  - `dirty_tree_is_autostashed`: an uncommitted change in an unrelated file survives the rebase.
- [ ] **Step 2:** `cargo test --lib git::rebase_todo` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git): run interactive rebase without an editor`.

### Task 4: Rebase tab UI

**Files:**
- Create: `src/window_egui/git_rebase_view.rs` (`mod git_rebase_view;`)
- Modify: `src/window_egui/git_jobs.rs` (`GitView` :61 gains `Rebase { key: String, repo: PathBuf, base: String }`; `GitTabState` gains `pub rebase: Option<RebaseEditor>`; `JobResult::RebasePlan { tab_id, res }`; new `open_rebase`, `start_rebase`; the `Op` arm :2290 handles the label "Interactive rebase"), `src/window_egui/git_view.rs` (dispatch)
- Test: `src/window_egui/git_rebase_view.rs` (pure helpers)

**Interfaces:**
- Consumes: Tasks 1-3.
- Produces:
  ```rust
  pub struct RebaseEditor { pub plan: RebasePlan, pub original: Vec<String>, pub pushed: Vec<bool> /* per item, true when reachable from @{upstream} */, pub branch: String, pub confirm: bool }
  pub fn open_rebase(t: &mut Tabular, key: &str, base: String); // job: is_ancestor_of_head, load_plan, pushed flags → JobResult::RebasePlan
  pub fn start_rebase(t: &mut Tabular, key: &str, plan: RebasePlan); // run_op label "Interactive rebase"
  // git_rebase_view.rs
  pub fn render(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState);
  pub fn move_item(items: &mut Vec<TodoItem>, from: usize, to: usize);
  pub fn confirm_text(ed: &RebaseEditor) -> (String, bool /* danger */);
  ```
  - Pushed flags come from `rev-list @{upstream}` intersected with the plan's hashes, computed in the `open_rebase` job. No upstream → all false.
- Layout:
  - Header: "Rebase {branch} onto {short base}" and a note "Oldest commit at the top. Drag to reorder."
  - Rows: drag handle (`ICON_DRAG_INDICATOR`, `dnd_drag_source` with the payload = index; each row is a `dnd_drop_zone`) plus up/down icon buttons, an action ComboBox, short hash, subject, and a "pushed" badge.
  - Reword expands a multiline message editor, prefilled with the full message.
  - The last row of a squash group shows "Combined message" (optional; empty → git's default combination).
  - Drop rows are struck through and muted.
- Footer:
  - "Start rebase": disabled when `validate()` fails (the error shows inline) or `is_unchanged`.
  - "Reset": restores the original.
  - "Cancel": closes the tab.
- `confirm_text`:
  - base text: "Rewrite {n} commits on {branch}?";
  - plus " {d} commits will be dropped." when any are dropped;
  - plus " {p} of them are already pushed; you will need to force push." when any are pushed;
  - all dropped → "All {n} commits will be removed from {branch}.";
  - `danger = dropped > 0 || pushed > 0`.
- `Op` result:
  - `Done` → a success toast plus the note warning when it is not empty, then the tab closes.
  - `Stopped` → warning toast "Rebase stopped: {reason}. Resolve the conflicts, then Continue." Open the next conflict (Wave 4b `open_conflict`) when one exists.
- [ ] **Step 1: Write failing tests:** `move_item_cases` (0→2, 2→0, same index), `pushed_commit_detection` (`confirm_text` with one pushed item → danger and the text contains "force push"), `all_dropped_text`.
- [ ] **Step 2:** `cargo test --lib window_egui::git_rebase_view` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check on a scratch repo: reorder by dragging, squash two commits with a combined message, reword one, start. History shows the result, and a conflicting reorder stops with Continue/Abort shown.
- [ ] **Step 5:** Commit `feat(git-ui): visual interactive rebase tab`.

### Task 5: Entry points, commands, docs

**Files:**
- Modify: `src/window_egui/git_graph_menus.rs` (`commit_menu` :47: "Interactive Rebase from Here…" after "Rebase current branch on this Commit…" :124; enabled only when `on_branch` and the commit is not HEAD), `src/window_egui/git_graph_view.rs` (handle the new `Act::InteractiveRebase(hash)` next to `Act::CreatePr` :1718), `src/window_egui/git_sidebar.rs` (History row context menu in `render_history` :1112: same item), `src/window_egui/app_menu.rs` (MENUS, PALETTE_COMMANDS, `run_extra_command`, `NEW_COMMANDS`), `docs/GIT_CLIENT.md` (new "Interactive rebase" section; remove it from "Not included yet"; the Git Graph table gains the commit action), `docs/WHATS_NEW.md`
- Test: `src/window_egui/app_menu.rs` (`NEW_COMMANDS`)

**Interfaces:**
- Produces: `"Git: Interactive Rebase…"`. It uses `command_target`. When the branch has an upstream, it opens with `base = "@{upstream}"` resolved to a hash in the job (`rev-parse @{upstream}`). Without one it shows the error toast `"Right-click a commit in Git Graph and choose Interactive Rebase from Here"`.
- [ ] **Step 1:** Add the key to `NEW_COMMANDS`. `cargo test --lib window_egui::app_menu` → FAIL.
- [ ] **Step 2:** Implement the menus and the docs (state the `--no-verify` amend choice and the merge-commit limitation).
- [ ] **Step 3:** → PASS. Full gate: clippy, fmt, `cargo test`, UI string/glyph tests.
- [ ] **Step 4:** Commit `feat(git): interactive rebase entry points and docs`.

## Deferred

- **`edit` (stop at a commit to amend it) and `break`.** They need a "paused rebase" UI beyond Continue/Abort.
- **Rebasing merges (`--rebase-merges`).** Rare in daily work and hard to show as a flat list. Refused with a clear message.
- **`--autosquash` from `fixup!` subjects.** Easy to add later as a "Apply fixup! commits" button that presets actions.
