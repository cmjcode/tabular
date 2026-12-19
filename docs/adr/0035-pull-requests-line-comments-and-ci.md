# ADR 0035: Create pull requests, line comments and CI status through the provider APIs

Status: accepted (Wave 4H)

## Context

Merge Review (ADR 0014) could list, read, merge, close and comment on GitHub pull
requests and GitLab merge requests, but creating one meant leaving Tabular for the
browser, comments could only go on the whole request, and CI results were invisible.

## Decision

- All calls stay in the headless provider modules `src/git/review/{github,gitlab}.rs`,
  dispatched by `review/mod.rs` (`create_request`, `default_branch`, `load_extras`,
  `add_line_comment`, `reply_comment`). They are blocking `reqwest` calls made from
  background jobs only; results are applied by tab id.
- Tokens come only from `ProviderAccess`, which reads the OS keychain through
  `crate::secrets`. They never enter logs, errors, prompts or the AI; `ProviderAccess`
  keeps its redacting `Debug`.
- Every request body (`create_body`, `line_comment_body`, `position_body`) and every
  response mapping is a pure function with unit tests on JSON fixtures; tests make no
  network calls. Guards that need no network (a GitLab comment without `diff_refs`, a
  GitHub comment without a head SHA) run before any request.
- Line anchors follow the providers' rules: GitHub `side: LEFT` + old line for removed
  lines, `RIGHT` + new line otherwise; GitLab `old_line`, `new_line`, or both for context
  lines, with the request's `diff_refs`.
- A GitHub comment must name the current head (`commit_id`). The tab uses the head from
  the latest load; a 422 about `commit_id` or the line reloads the request and asks the
  user to retry. To see which field failed, GitHub's `errors[]` details are kept in the
  error text.
- GitLab drafts use the `Draft: ` title prefix, not the newer `draft` field, so every
  supported GitLab version works.
- CI: GitHub check runs (up to 3 pages of 100) plus commit statuses; GitLab head pipeline
  plus its jobs. The summary is the worst state. Only the open Merge Review tab shows CI.
  While its checks are pending or running and the tab is visible, it refreshes every 30 s;
  this is the one automatic provider call and is listed under Preferences > Privacy
  "Always initiated by you".
- "Push and create" pushes through the existing network-operation path (askpass, progress,
  cancel) and creates the request in the same job.
- Token scopes do not grow: GitHub `repo` (classic) or fine-grained *Pull requests: read &
  write*, *Commit statuses: read*, *Checks: read*; GitLab `api`.

## Consequences

- Posting a comment or creating a request is not destructive and has no extra
  confirmation; a failed POST is always shown as an error.
- Not included: suggestion blocks and multi-line ranges, CI in branch and request lists
  (one API call per row), re-running jobs (needs `actions: write`), Bitbucket (Wave 4I).
