# Wave 4i: Bitbucket Cloud in Merge Review

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Repositories on bitbucket.org get the same Merge Review as GitHub and GitLab:
- list pull requests;
- open one with its files and diff;
- comment (general and per line), approve or request changes, merge, decline;
- create a pull request and see build status.

**Architecture:**
- `Provider` gains `Bitbucket`. A new headless `src/git/review/bitbucket.rs` talks to the Bitbucket Cloud REST API 2.0 (`https://api.bitbucket.org/2.0`).
- Auth is an Atlassian API token: Basic auth with the account email and the token, or a Bearer token for a workspace/repository access token when no email is set.
- The PR diff comes as one unified diff. It is split per file with `patch::FilePatch::parse` (Wave 4a Task 2) into the existing `ChangedFile` list.
- Every `match provider` in `review/mod.rs` and the UI gains a Bitbucket arm. The compiler lists them.

**Tech Stack:** Rust 2024, `reqwest` 0.13 blocking via `review::http`, serde, OS keychain via `crate::secrets`.

**Spec:** `docs/superpowers/plans/2026-12-18-all-in-one-roadmap.md` §3.4 item 6 ("…; Bitbucket"). Depends on Wave 4h (types `NewRequest`, `LineAnchor`, `ReviewComment`, `CiStatus`, `MrExtras`, and the dispatch functions) and Wave 4a Task 2 (`FilePatch`).

## Global Constraints

- Work only in `/Users/jayuda/Documents/PROJECT/TABULAR/tabular-client/.worktrees/wave-0` (or this wave's worktree). Never `git stash`.
- Comments and doc comments in Bahasa Indonesia. UI strings and user docs in English. Icons: `egui_icons::icons::ICON_*` (no brand logos; use `ICON_SOURCE` for the provider icon, like the existing `provider_icon`, `git_review_view.rs:13`).
- Network calls only in jobs. The token lives in the keychain (`crate::secrets`, secret name `git.bitbucket_token`). The email is a personal setting in `GitSettings` (`src/git/repos.rs:102`, `#[serde(default)] pub bitbucket_email: String`). Neither goes to logs, errors, prompts or the AI. `ProviderAccess`'s `Debug` (`review/mod.rs:39-47`) redacts the new token.
- Destructive provider actions (merge, decline) keep the existing `MrConfirm` confirmations (`git_jobs.rs:91`). Decline maps to `MrConfirm::Close`.
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test` stay green.

## Review Focus

1. **Workspace and repository slugs with uppercase or special characters.** Repo keys are lowercased by `repos::repo_key`, but Bitbucket slugs are case-insensitive in URLs. Every path segment is encoded with `http::encode_segment` (`review/http.rs:74`). Test: `bitbucket_paths_are_encoded` (Task 2).
2. **Pagination.** Bitbucket returns `next` URLs. Follow them only when they stay on `api.bitbucket.org` (never send the token to another host), with at most 20 pages. Test: `next_link_must_stay_on_api_host` (Task 2).
3. **Inline comments on removed lines** use `inline.from` (old line), added lines use `inline.to`, and context lines use `to`. Test: `inline_body_from_to` (Task 3).
4. **Merge strategy names.** Tabular's `Rebase` maps to `fast_forward`. When the repo does not allow a strategy, Bitbucket answers 400 with a message, which must be shown as is (redacted), not as "HTTP 400". Test: `merge_body_strategies` (Task 3).
5. **A repo whose remote is bitbucket.org but with no token** shows the existing "token is not configured" text, now naming Bitbucket, with the Preferences button. Test: `token_missing_names_bitbucket` (Task 1).

---

### Task 1: Provider variant, access and remote detection

**Files:**
- Modify: `src/git/review/types.rs` (`Provider` :4-24: `Bitbucket`, label "Bitbucket", prefix "#"), `src/git/review/mod.rs` (`BITBUCKET_TOKEN_SECRET = "git.bitbucket_token"`; `ProviderAccess` :32 gains `bitbucket_token: Option<String>`, `bitbucket_email: String`; `load` :50 takes the email; `token` :59; `remote_from_key` :104 maps host `bitbucket.org`; `list_mine`, `list_repo`, `load_details`, `merge`, `close`, `comment`, `submit_verdict` and the 4h dispatchers get Bitbucket arms calling Task 2-3 functions), `src/window_egui/git_graph_jobs.rs` (`pull_request_url` :761: `https://bitbucket.org/{full}/pull-requests/new?source={branch}`), `src/window_egui/git_review_view.rs` (`provider_icon` :13), `src/window_egui/git_jobs.rs` (`provider_access` :581 passes the email), `src/git/review/local.rs` (provider slug :36-37 gains `"bitbucket"`; `head_refspec` :50-56 takes the source branch too and returns `+refs/heads/{source_branch}:{local}` for Bitbucket; update its callers and the test at :481-486)
- Test: `src/git/review/mod.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces:
  ```rust
  pub const BITBUCKET_TOKEN_SECRET: &str = "git.bitbucket_token";
  pub enum BitbucketAuth<'a> { Basic { email: &'a str, token: &'a str }, Bearer(&'a str) }
  impl ProviderAccess { pub fn bitbucket_auth(&self) -> Result<BitbucketAuth<'_>, GitError>; } // email empty → Bearer; token missing → TokenMissing("Bitbucket")
  ```
  `GitError::TokenMissing`'s message (`git/mod.rs:36`) already formats the provider name.
- [ ] **Step 1: Write failing tests:**
  - `remote_from_key_bitbucket` (`"bitbucket.org/team/app"` → Bitbucket, `full_name == "team/app"`);
  - `token_missing_names_bitbucket` (the error text contains "Bitbucket token is not configured");
  - `debug_redacts_bitbucket_token`;
  - `head_refspec_bitbucket` in `local.rs` (`head_refspec(Provider::Bitbucket, 7, "feat/x", "r") == "+refs/heads/feat/x:r"`).
- [ ] **Step 2:** `cargo test --lib git::review` → FAIL.
- [ ] **Step 3:** Implement. Arms for functions that Task 2-3 add can return `Err(GitError::Parse("Bitbucket support is being added".into()))` only within this commit; Task 3 replaces every one of them, so none ships.
- [ ] **Step 4:** → PASS, and `cargo check` is clean (all exhaustive matches updated).
- [ ] **Step 5:** Commit `feat(git-review): Bitbucket provider variant and access`.

### Task 2: Bitbucket reads

**Files:**
- Create: `src/git/review/bitbucket.rs` (`pub mod bitbucket;` in `review/mod.rs`)
- Test: same file (JSON fixtures)

**Interfaces:**
- Consumes: `review::http::{client, send_json, send_text, encode_segment}`, `patch::FilePatch` (Wave 4a).
- Produces:
  ```rust
  const API: &str = "https://api.bitbucket.org/2.0";
  pub fn repo_prs(auth: &BitbucketAuth, full_name: &str, include_closed: bool) -> Result<Vec<MergeRequest>, GitError>; // GET /repositories/{ws}/{slug}/pullrequests?state=OPEN[&state=MERGED&state=DECLINED]&pagelen=50
  pub fn my_prs(auth: &BitbucketAuth) -> Result<Vec<MergeRequest>, GitError>;                // GET /user → uuid; GET /pullrequests/{uuid}?state=OPEN (authored only; documented limit)
  pub fn pr_details(auth: &BitbucketAuth, mr: &MergeRequest) -> Result<MergeRequest, GitError>;
  pub fn pr_files(auth: &BitbucketAuth, mr: &MergeRequest) -> Result<Vec<ChangedFile>, GitError>; // GET …/diffstat (status, lines) + GET …/diff (text) → patch per file by path
  pub fn comments(auth: &BitbucketAuth, mr: &MergeRequest) -> Result<Vec<ReviewComment>, GitError>; // GET …/comments?pagelen=100; inline.from/to → old/new line; deleted skipped
  pub fn statuses(auth: &BitbucketAuth, full_name: &str, sha: &str) -> Result<CiStatus, GitError>; // GET /repositories/{ws}/{slug}/commit/{sha}/statuses
  pub fn default_branch(auth: &BitbucketAuth, full_name: &str) -> Result<String, GitError>; // GET /repositories/{ws}/{slug} .mainbranch.name
  pub(crate) fn safe_next(next: &str) -> Option<&str>; // Some only for https://api.bitbucket.org/
  ```
  - State mapping: OPEN → Open, MERGED → Merged, DECLINED / SUPERSEDED → Closed.
  - Build status state: SUCCESSFUL → Success, FAILED → Failure, INPROGRESS → Running, STOPPED → Cancelled.
  - `MergeRequest.number` = PR id, `head_sha` = `source.commit.hash`, `is_draft` = `draft`.
  - `gitlab_project_id` stays `None`.
- [ ] **Step 1: Write failing tests:**
  - `maps_pullrequest_page`;
  - `maps_diffstat_with_rename` (`status: "renamed"` with `old.path`);
  - `splits_diff_per_file`;
  - `maps_inline_comments`;
  - `maps_statuses`;
  - `bitbucket_paths_are_encoded` (a pure `fn repo_url(full: &str) -> String` encodes each segment);
  - `next_link_must_stay_on_api_host`.
- [ ] **Step 2:** `cargo test --lib git::review::bitbucket` → FAIL.
- [ ] **Step 3:** Implement. Auth: `Basic` → `req.basic_auth(email, Some(token))`, `Bearer` → `req.bearer_auth(token)`.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(git-review): Bitbucket pull requests, files, comments and statuses`.

### Task 3: Bitbucket writes and dispatch

**Files:**
- Modify: `src/git/review/bitbucket.rs`, `src/git/review/mod.rs` (replace the Task 1 arms)
- Test: `src/git/review/bitbucket.rs`

**Interfaces:**
- Produces:
  ```rust
  pub fn comment_body(text: &str, inline: Option<&LineAnchor>) -> serde_json::Value; // {"content":{"raw"}, "inline":{"path","from"?,"to"?}}
  pub fn post_comment(auth: &BitbucketAuth, mr: &MergeRequest, text: &str, inline: Option<&LineAnchor>) -> Result<(), GitError>;
  pub fn reply(auth: &BitbucketAuth, mr: &MergeRequest, parent_id: &str, text: &str) -> Result<(), GitError>; // {"content":{"raw"},"parent":{"id"}}
  pub fn approve(auth: &BitbucketAuth, mr: &MergeRequest) -> Result<(), GitError>;          // POST …/approve
  pub fn request_changes(auth: &BitbucketAuth, mr: &MergeRequest) -> Result<(), GitError>;  // POST …/request-changes
  pub fn merge_body(method: MergeMethod, message: &str) -> serde_json::Value;               // {"merge_strategy":"merge_commit"|"squash"|"fast_forward","message"?,"close_source_branch":false}
  pub fn merge(auth: &BitbucketAuth, mr: &MergeRequest, method: MergeMethod, message: &str) -> Result<(), GitError>;
  pub fn decline(auth: &BitbucketAuth, mr: &MergeRequest) -> Result<(), GitError>;         // POST …/decline
  pub fn create_body(n: &NewRequest) -> serde_json::Value; // {"title","description","source":{"branch":{"name"}},"destination":{"branch":{"name"}},"draft"}
  pub fn create_pr(auth: &BitbucketAuth, full_name: &str, n: &NewRequest) -> Result<MergeRequest, GitError>;
  ```
  - `submit_verdict` for Bitbucket: Approve → `approve` plus the comment when it is not empty. RequestChanges → `request_changes` plus the required comment.
  - HTTP 400 bodies: show `error.message` from the JSON when present (`http.rs` error mapping; add a Bitbucket-aware extractor).
- [ ] **Step 1: Write failing tests:** `inline_body_from_to` (Left → `from`, Right/context → `to`); `merge_body_strategies` (all three); `create_body_fields`; `error_message_extracted` (`{"type":"error","error":{"message":"Merge strategy not allowed"}}` → that text).
- [ ] **Step 2:** `cargo test --lib git::review::bitbucket` → FAIL.
- [ ] **Step 3:** Implement and finish the dispatch in `review/mod.rs`.
- [ ] **Step 4:** → PASS. `grep -n "being added" src/git/review` → no hits.
- [ ] **Step 5:** Commit `feat(git-review): Bitbucket comments, reviews, merge, decline and create`.

### Task 4: Preferences, labels and docs

**Files:**
- Modify: `src/window_egui/git_prefs.rs` (`render` :87: a "Bitbucket" block with "Email (Atlassian account)" and `token_row` (:23) for `BITBUCKET_TOKEN_SECRET`, plus help text), `src/window_egui/git_jobs.rs` (`GitUiState` :433 gains `pub bitbucket_token_draft: String`), `src/window_egui/git_review_view.rs` (button labels: Bitbucket "Close" reads "Decline"), `docs/GIT_CLIENT.md` (Merge Review step 1: the Bitbucket token; the "Assigned to me" limitation; Bitbucket Server not supported), `docs/WHATS_NEW.md`
- Test: `src/window_egui/git_review_view.rs` (`close_label_per_provider`: GitHub/GitLab "Close", Bitbucket "Decline")

**Interfaces:**
- Produces: `pub(crate) fn close_label(p: Provider) -> &'static str`.
- Help text: "Create an API token at id.atlassian.com with the scopes read:pullrequest:bitbucket, write:pullrequest:bitbucket and read:repository:bitbucket. Leave Email empty for a workspace or repository access token."
- [ ] **Step 1: Write failing test** `close_label_per_provider`.
- [ ] **Step 2:** `cargo test --lib window_egui::git_review_view` → FAIL.
- [ ] **Step 3:** Implement and write the docs.
- [ ] **Step 4:** → PASS. Manual check against a test Bitbucket repo: list, open, inline comment, approve, create. Full gate: clippy, fmt, `cargo test`.
- [ ] **Step 5:** Commit `feat(git): Bitbucket settings and docs`.

## Deferred

- **Bitbucket Server / Data Center** (a different REST API, `/rest/api/1.0`, self-hosted URL). Open decision: build it only if a user needs it.
- **"Assigned to me" across workspaces for reviewer requests.** Bitbucket Cloud has no cross-workspace reviewer search. The list shows PRs you authored, plus the repository lists show everything.
- **Pull requests from forks** in the local merge check and AI worktree. Bitbucket Cloud has no `refs/pull-requests/*` ref, so Task 1 fetches the source branch by name from `origin`. A fork's branch is not there, and the check says "Source branch not found in this clone".
