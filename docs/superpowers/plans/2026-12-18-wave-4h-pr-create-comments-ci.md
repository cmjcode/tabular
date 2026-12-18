# Wave 4h: Create Pull Requests, Line Comments and CI Status (GitHub, GitLab)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The user can:
- create a GitHub pull request or GitLab merge request from a branch inside Tabular (title, description, target, draft);
- read and write comments on specific diff lines in a Merge Review tab;
- see the CI checks / pipeline status of the request.

**Architecture:**
- The headless provider modules `src/git/review/{github,gitlab}.rs` gain blocking REST functions. `review/mod.rs` dispatches them by provider, the same way it already does for `merge`/`close`/`comment` (`review/mod.rs:177-215`).
- Request bodies are built by pure functions so they can be unit tested without the network.
- Extra MR data (comments, CI, GitLab `diff_refs`) lives in a new `MrExtras`, stored on the tab state. `MergeRequest` (9 struct literals) does not change.
- The diff view from Wave 4a gets comment markers and a gutter "add comment" event.

**Tech Stack:** Rust 2024, `reqwest` 0.13 blocking via `review::http::{client, send_json, send_text}` (`src/git/review/http.rs`), serde, eframe/egui 0.36.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 6 ("PR/MR: buat lewat API, komentar per baris, status CI/pipeline; Bitbucket"). Bitbucket is in `2026-12-18-wave-4i-bitbucket.md`. Gap: §2.3 row 6 (`src/git/review/`; `git_graph_jobs.rs:761` only builds a browser URL).

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English. Icons: `ICON_CHECK_CIRCLE`, `ICON_CANCEL`, `ICON_PENDING`, `ICON_SCHEDULE`, `ICON_ADD_COMMENT`, `ICON_COMMENT` (all in egui_icons 0.0.1).
- Network calls only in jobs (`GitUiState::spawn`, `git_jobs.rs:549`). Results are applied by tab id. Tokens come from `ProviderAccess` (`review/mod.rs:32`) and never enter logs, errors, prompts or the AI. `ProviderAccess`'s `Debug` redaction stays.
- No new token scopes beyond the documented ones: GitHub `repo` (classic) or fine-grained *Pull requests: read & write* + *Commit statuses: read* + *Checks: read*; GitLab `api`. Document the added fine-grained permissions.
- Git and provider APIs are contacted only for actions the user starts, or for the open MR tab while it is visible. CI auto-refresh runs every 30 s while the status is pending and the tab is open; it is listed in Preferences > Privacy "Always initiated by you" (update that list).
- Posting a comment, creating a PR, and "Push and create" confirm nothing extra (they are not destructive), but never report a failed POST as success.
- New commands: `MENUS`, `PALETTE_COMMANDS`, `run_extra_command`, `NEW_COMMANDS` (`app_menu.rs:136-140`, :177, :788, :930).
- Builds on Wave 4a Task 5 (`DiffViewOpts`, `DiffViewEvent`). The push step uses Wave 4c `run_net_op` when it has landed.
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` stay green.

## Review Focus

1. **Commenting on a removed line vs an added line vs a context line.** GitHub wants `side: LEFT` + old line for removed lines and `RIGHT` + new line otherwise. GitLab wants `old_line` only, `new_line` only, or both for context. A wrong anchor makes the API answer 422. Test: `comment_anchor_per_row_kind` (Task 1).
2. **The PR head moved after the tab loaded** (someone pushed). A GitHub line comment needs `commit_id` = the current head. The tab uses the head SHA from the latest details load, and on 422 it reloads the details and tells the user to retry. Test: `stale_head_error_is_explained` (Task 2).
3. **Creating a PR for a branch that is not pushed, or pushed but behind.** The dialog offers "Push and create" when there is no upstream, and warns when the branch is ahead of its upstream ("2 local commits are not pushed"). Test: `create_dialog_push_state` (Task 5).
4. **Many check runs (monorepos have 100+).** The CI badge sums them (failed first). The list is paged (`per_page=100`, max 3 pages) and scrollable. Test: `ci_summary_prefers_failure` (Task 1).
5. **GitLab draft creation across versions.** Prefix the title with `Draft: ` (works on every GitLab version still supported) rather than the newer `draft` field. Test: `gitlab_create_body_draft_prefix` (Task 3).

---

### Task 1: Types and pure helpers

**Files:**
- Modify: `src/git/review/types.rs` (append)
- Test: `src/git/review/types.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct NewRequest { pub title: String, pub body: String, pub source_branch: String, pub target_branch: String, pub draft: bool }
  #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum DiffSide { Left, Right }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct LineAnchor { pub path: String, pub old_path: Option<String>, pub old_line: Option<u32>, pub new_line: Option<u32>, pub side: DiffSide }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct ReviewComment { pub id: String, pub thread_id: Option<String> /* GitLab discussion id */, pub path: String, pub old_line: Option<u32>, pub new_line: Option<u32>, pub author: String, pub body: String, pub created_at: String, pub reply_to: Option<String>, pub outdated: bool }
  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)] pub enum CiState { Failure, Cancelled, Running, Pending, Success, Skipped, Unknown }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct CiCheck { pub name: String, pub state: CiState, pub url: Option<String> }
  #[derive(Debug, Clone, PartialEq, Eq, Default)] pub struct CiStatus { pub checks: Vec<CiCheck>, pub url: Option<String> }
  #[derive(Debug, Clone, PartialEq, Eq)] pub struct DiffRefs { pub base_sha: String, pub start_sha: String, pub head_sha: String }
  #[derive(Debug, Clone, Default)] pub struct MrExtras { pub comments: Vec<ReviewComment>, pub ci: Option<CiStatus>, pub diff_refs: Option<DiffRefs>, pub head_sha: Option<String> }
  impl CiStatus { pub fn summary(&self) -> CiState; /* min by Ord over checks, Unknown when empty */ pub fn label(&self) -> String; /* "3 failing, 12 passed" */ }
  /// Anchor untuk baris diff; None untuk header hunk.
  pub fn comment_anchor(row: &crate::git::diff::DiffRow, side: DiffSide, path: &str, old_path: Option<&str>) -> Option<LineAnchor>;
  ```
  `comment_anchor` rules:
  - a `Change` row on the Left with left text → `old_line = left_num`, `side = Left`, `new_line = None`;
  - a `Change` row on the Right with right text → `new_line = right_num`, `side = Right`;
  - a `Context` row → both numbers, `side = Right`;
  - a `Hunk` row → `None`.
- [ ] **Step 1: Write failing tests:** `comment_anchor_per_row_kind` (three rows from `diff::parse_patch` of the `diff.rs:248` fixture); `ci_summary_prefers_failure` (`[Success, Failure, Running]` → `Failure`; empty → `Unknown`; label `"1 failing, 1 running, 1 passed"`).
- [ ] **Step 2:** `cargo test --lib git::review::types` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-review): types for new requests, line comments and CI`.

### Task 2: GitHub endpoints

**Files:**
- Modify: `src/git/review/github.rs` (after `submit_review` :307)
- Test: `src/git/review/github.rs` (`#[cfg(test)]` :400+; JSON fixtures like `maps_pull_and_files` :444)

**Interfaces:**
- Consumes: Task 1; `get`, `with_headers`, `repo_path` (github.rs:121-146).
- Produces:
  ```rust
  pub fn create_body(n: &NewRequest) -> serde_json::Value;           // {"title","body","head","base","draft"}
  pub fn create_pr(token: &str, full_name: &str, n: &NewRequest) -> Result<MergeRequest, GitError>; // POST /repos/{p}/pulls → map like pr_details
  pub fn default_branch(token: &str, full_name: &str) -> Result<String, GitError>; // GET /repos/{p} .default_branch
  pub fn review_comments(token: &str, mr: &MergeRequest) -> Result<Vec<ReviewComment>, GitError>; // GET /repos/{p}/pulls/{n}/comments?per_page=100&page=k, ≤ 10 pages; outdated = line == null
  pub fn line_comment_body(a: &LineAnchor, commit_id: &str, body: &str) -> serde_json::Value; // {"body","commit_id","path","line","side":"LEFT"|"RIGHT"}
  pub fn post_line_comment(token: &str, mr: &MergeRequest, head_sha: &str, a: &LineAnchor, body: &str) -> Result<(), GitError>;
  pub fn reply(token: &str, mr: &MergeRequest, comment_id: &str, body: &str) -> Result<(), GitError>; // POST /repos/{p}/pulls/{n}/comments/{id}/replies
  pub fn ci_status(token: &str, full_name: &str, sha: &str) -> Result<CiStatus, GitError>; // GET /commits/{sha}/check-runs (≤ 3 pages) + GET /commits/{sha}/status; merged
  pub const STALE_HEAD: &str = "The pull request changed since it was loaded. It was reloaded; try the comment again.";
  ```
  - Check-run `conclusion` mapping:
    - success → Success; failure / timed_out / action_required → Failure; cancelled → Cancelled; skipped / neutral → Skipped;
    - when `status` is queued → Pending, in_progress → Running.
  - Commit status `state` mapping: success → Success, failure / error → Failure, pending → Pending.
- [ ] **Step 1: Write failing tests:**
  - `create_body_fields`;
  - `line_comment_body_left_and_right`;
  - `maps_review_comments` (fixture with `"line": null` → `outdated`);
  - `maps_check_runs_and_statuses` (one of each, merged);
  - `stale_head_error_is_explained`: a pure `fn map_comment_error(e: GitError) -> GitError` maps `Http { status: 422, body }` with `"commit_id"` or `"pull_request_review_thread.line"` to `Command { detail: STALE_HEAD }`.
- [ ] **Step 2:** `cargo test --lib git::review::github` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-review): GitHub create PR, line comments and checks`.

### Task 3: GitLab endpoints

**Files:**
- Modify: `src/git/review/gitlab.rs` (after `submit_review` :267)
- Test: `src/git/review/gitlab.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: Task 1; `get`, `api`, `project_ref`, `with_token` (gitlab.rs:90-100 and neighbours).
- Produces:
  ```rust
  pub fn create_body(n: &NewRequest) -> serde_json::Value; // {"source_branch","target_branch","title": (draft ? "Draft: " : "") + title,"description","remove_source_branch": false}
  pub fn create_mr(token: &str, base: &str, full_name: &str, n: &NewRequest) -> Result<MergeRequest, GitError>; // POST /projects/{enc}/merge_requests
  pub fn default_branch(token: &str, base: &str, full_name: &str) -> Result<String, GitError>;
  pub fn mr_meta(token: &str, base: &str, mr: &MergeRequest) -> Result<(Option<DiffRefs>, Option<String> /* sha */, Option<CiStatus> /* from head_pipeline */), GitError>; // GET /projects/:id/merge_requests/:iid
  pub fn discussions(token: &str, base: &str, mr: &MergeRequest) -> Result<Vec<ReviewComment>, GitError>; // GET …/discussions?per_page=100, ≤ 10 pages; notes with position → comment, thread_id = discussion id; system notes skipped
  pub fn position_body(a: &LineAnchor, refs: &DiffRefs, body: &str) -> serde_json::Value; // {"body", "position": {"position_type":"text","base_sha","start_sha","head_sha","old_path","new_path","old_line"?,"new_line"?}}
  pub fn post_line_comment(token: &str, base: &str, mr: &MergeRequest, refs: &DiffRefs, a: &LineAnchor, body: &str) -> Result<(), GitError>; // POST …/discussions
  pub fn reply(token: &str, base: &str, mr: &MergeRequest, thread_id: &str, body: &str) -> Result<(), GitError>; // POST …/discussions/{id}/notes
  pub fn pipeline_jobs(token: &str, base: &str, project: &str, pipeline_id: u64) -> Result<Vec<CiCheck>, GitError>; // GET /projects/:id/pipelines/:pid/jobs?per_page=100
  ```
  Pipeline/job `status` mapping:
  - success → Success; failed → Failure; canceled → Cancelled; skipped → Skipped;
  - running → Running; pending / created / waiting_for_resource / preparing / scheduled / manual → Pending.
- [ ] **Step 1: Write failing tests:**
  - `gitlab_create_body_draft_prefix` (`draft: true` → title starts with `"Draft: "`);
  - `position_body_old_new_both` (three anchors);
  - `maps_discussions_skips_system_notes`;
  - `maps_mr_meta_diff_refs_and_pipeline`.
- [ ] **Step 2:** `cargo test --lib git::review::gitlab` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-review): GitLab create MR, discussions and pipelines`.

### Task 4: Provider dispatch

**Files:**
- Modify: `src/git/review/mod.rs` (after `submit_verdict` :207)
- Test: `src/git/review/mod.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: Tasks 2-3; `RemoteRepo`, `remote_from_key` (:96-123).
- Produces:
  ```rust
  pub fn create_request(access: &ProviderAccess, repo: &RemoteRepo, n: &NewRequest) -> Result<MergeRequest, GitError>;
  pub fn default_branch(access: &ProviderAccess, repo: &RemoteRepo) -> Result<String, GitError>;
  /// Komentar + CI + diff_refs/head. Error CI tidak menggagalkan komentar (CI jadi None dan dicatat).
  pub fn load_extras(access: &ProviderAccess, mr: &MergeRequest) -> Result<MrExtras, GitError>;
  pub fn add_line_comment(access: &ProviderAccess, mr: &MergeRequest, extras: &MrExtras, a: &LineAnchor, body: &str) -> Result<(), GitError>; // GitLab without diff_refs → GitError::Parse("This merge request has no diff references yet; reload it")
  pub fn reply_comment(access: &ProviderAccess, mr: &MergeRequest, c: &ReviewComment, body: &str) -> Result<(), GitError>;
  ```
- [ ] **Step 1: Write failing test** `gitlab_line_comment_needs_refs`: `add_line_comment` with GitLab and empty extras → `Err(Parse(..))`, with no network call (the guard runs first; give a dummy token through `ProviderAccess { gitlab_token: Some("x".into()), .. }`).
- [ ] **Step 2:** `cargo test --lib git::review` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-review): dispatch create, comments and CI per provider`.

### Task 5: Create pull request dialog

**Files:**
- Create: `src/window_egui/git_review_create.rs` (`mod git_review_create;`)
- Modify: `src/window_egui/git_graph_view.rs` (`Act::CreatePr` :1718 opens the dialog; the browser link stays as "Open in browser instead"), `src/window_egui/git_jobs.rs` (`GitUiState` :433 gains `pub create_pr: Option<CreatePrDialog>`; `JobResult::PrDefaults { key, res }`, `JobResult::PrCreated { key, res }`), `src/window_egui/git_sidebar.rs` (`render_dialogs` :1435 calls `git_review_create::render`; the repo header menu `repo_context_menu` :462 gains "Create Pull Request…")
- Test: `src/window_egui/git_review_create.rs`

**Interfaces:**
- Consumes: `review::{create_request, default_branch}`, `log::page` (`log.rs:29`), `status.upstream/ahead` (`status.rs:62-64`), `git_jobs::push` / `ops::push` (`ops.rs:144`), `git_graph_jobs::pull_request_url` (:761), `git_jobs::open_merge_request` (:1539).
- Produces:
  ```rust
  pub struct CreatePrDialog { pub key: String, pub branch: String, pub title: String, pub body: String, pub target: String, pub targets: Vec<String>, pub draft: bool, pub needs_push: bool, pub ahead: u32, pub busy: bool, pub error: Option<String>, pub preview: bool }
  pub fn open_create_pr(t: &mut Tabular, key: &str, branch: &str); // job fills title (last commit subject), body (commit list "- subject" when >1 commit ahead of target), targets (remote branches of origin), target (provider default branch)
  pub(crate) fn push_state(upstream: Option<&str>, ahead: u32) -> (bool /* needs_push */, Option<String> /* warning */);
  ```
- `push_state` values:
  - no upstream → `(true, None)`;
  - `ahead > 0` → `(false, Some("{ahead} local commits are not pushed"))`;
  - otherwise → `(false, None)`.
- Dialog:
  - title field, Markdown body with Write/Preview (like the MR comment box, `git_review_view.rs:463-488`), target ComboBox, "Create as draft";
  - buttons: "Cancel", "Open in browser instead", and the primary "Create" or "Push and create";
  - "Push and create" pushes in the same job first (`ops::push` with `has_upstream = false`), then creates.
  - On success: toast "Created {display_number}", open the MR tab, refresh the repo's MR list (`load_mrs`, :1670).
  - On a missing token: the error text from `GitError::TokenMissing` with a "Open Preferences" button.
- [ ] **Step 1: Write failing test** `create_dialog_push_state` (three cases).
- [ ] **Step 2:** `cargo test --lib window_egui::git_review_create` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check against a test GitHub repo: create a draft PR from a pushed branch, and "Push and create" from a new branch.
- [ ] **Step 5:** Commit `feat(git-ui): create pull and merge requests in Tabular`.

### Task 6: CI status in the MR tab

**Files:**
- Modify: `src/window_egui/git_jobs.rs` (`GitTabState` gains `pub extras: Option<MrExtras>`, `pub extras_loading: bool`, `pub ci_checked_at: Option<Instant>`; `JobResult::MrExtras { tab_id, res }`; `apply` arm `MrDetails` (:2221 onward) starts `load_extras`; `poll` :2161 refreshes CI every 30 s for visible MR tabs (`split_view::is_tab_visible`) whose summary is Pending/Running), `src/window_egui/git_review_view.rs` (`render_header` :183: CI badge plus a popover list)
- Test: `src/window_egui/git_jobs.rs`

**Interfaces:**
- Consumes: `review::load_extras` (Task 4), `CiStatus::{summary, label}` (Task 1).
- Produces:
  - `pub(crate) fn ci_due(st: &GitTabState, now: Instant) -> bool` (pure: pending/running and ≥ 30 s since `ci_checked_at`, and not loading);
  - `fn ci_icon(state: CiState) -> (&'static str, egui::Color32)`:
    - Success → `ICON_CHECK_CIRCLE`, success colour;
    - Failure/Cancelled → `ICON_CANCEL`, danger colour;
    - Running/Pending → `ICON_PENDING`/`ICON_SCHEDULE`, warning colour;
    - Skipped/Unknown → muted.
- Badge: icon plus `label()`. Click opens a popup with each check (icon, name, a "Details" link via `url_opener::open_url`) and a "Refresh" button.
- [ ] **Step 1: Write failing test** `ci_due_rules` (success → false; pending at 10 s → false; pending at 31 s → true; loading → false).
- [ ] **Step 2:** `cargo test --lib window_egui::git_jobs` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-ui): CI checks and pipeline status on merge requests`.

### Task 7: Line comments in the MR diff

**Files:**
- Modify: `src/window_egui/git_diff_view.rs` (`DiffViewOpts` gains `marks: &'a [RowMark]` and `commentable: bool`; `DiffViewEvent::Gutter { row: usize, side: DiffSide }`; on hover over a commentable row, paint a small `ICON_ADD_COMMENT` in the gutter; marked rows paint `ICON_COMMENT` + count), `src/window_egui/git_review_view.rs` (the MR file diff uses `render_diff_with`; a comment panel below the diff for the active anchor; the thread list per file; an "Outdated comments" collapsible), `src/window_egui/git_jobs.rs` (`GitTabState` gains `pub comment_anchor: Option<LineAnchor>`, `pub line_comment: String`; `JobResult::LineComment { tab_id, res }` → reload extras)
- Test: `src/window_egui/git_review_view.rs` (pure)

**Interfaces:**
- Consumes: `comment_anchor` (Task 1), `review::{add_line_comment, reply_comment}` (Task 4).
- Produces:
  ```rust
  pub struct RowMark { pub row: usize, pub side: DiffSide, pub count: usize }
  /// Kelompokkan komentar file ke baris tampilan (side-by-side row index).
  pub(crate) fn marks_for(rows: &[DiffRow], comments: &[ReviewComment], path: &str) -> Vec<RowMark>;
  ```
- The panel shows:
  - the anchored line (`path:line`), the existing thread (author, relative date, Markdown body via `CommonMarkViewer` and `t.git.md_cache`);
  - a reply box when a thread exists, otherwise a new-comment box;
  - "Cancel" and a primary "Comment" button.
  - Empty bodies are disabled. A 422 shows `STALE_HEAD` and triggers a details reload.
- [ ] **Step 1: Write failing test** `marks_for_maps_new_and_old_lines` (one comment on new line 3 → a mark on the row whose `right_num == 3`, Right; one on old line 10 → Left).
- [ ] **Step 2:** `cargo test --lib window_egui::git_review_view` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** → PASS. Manual check on a test PR and MR: comment on an added, a removed and a context line, then reply to a thread.
- [ ] **Step 5:** Commit `feat(git-ui): read and write line comments in Merge Review`.

### Task 8: Commands, privacy list, docs

**Files:**
- Modify: `src/window_egui/app_menu.rs` (MENUS, PALETTE_COMMANDS, `run_extra_command`, `NEW_COMMANDS`), the Preferences > Privacy "Always initiated by you" list (find it with `grep -rn "Always initiated by you" src`; add "CI status refresh of the open merge request"), `docs/GIT_CLIENT.md` (Merge Review: steps for create, line comments, CI; token permissions), `docs/WHATS_NEW.md`
- Test: `src/window_egui/app_menu.rs` (`NEW_COMMANDS`)

**Interfaces:**
- Produces: `"Git: Create Pull Request…"`. It uses `command_target(t, true)` and the current branch from status. Errors: `"Check out a branch first"` (detached), and `"This repository is not on GitHub or GitLab"` (no `remote_from_key`).
- [ ] **Step 1:** Add the key to `NEW_COMMANDS`. `cargo test --lib window_egui::app_menu` → FAIL.
- [ ] **Step 2:** Implement and write the docs.
- [ ] **Step 3:** → PASS. Full gate: clippy, fmt, `cargo test`, UI string/glyph tests.
- [ ] **Step 4:** Commit `feat(git): create pull request command; docs for comments and CI`.

## Deferred

- **Suggested changes (GitHub ```suggestion``` blocks) and multi-line comment ranges** (`start_line`). Single-line comments first.
- **CI status in the sidebar branch list and the MR list rows.** It would cost one API call per row on every list refresh. Only the open MR tab shows it.
- **Re-running failed jobs.** It is a write action with extra token scopes (`actions: write`); "Details" opens the provider page instead.
