//! GitHub REST API v3 (port `githubService.ts`).

use std::collections::HashSet;

use serde::Deserialize;

use super::http::{client, send_json, send_text};
use super::types::{
    ChangedFile, CiCheck, CiState, CiStatus, DiffSide, FileStatus, LineAnchor, MergeMethod,
    MergeRequest, MrState, NewRequest, Provider, ReviewComment, Verdict,
};
use crate::git::GitError;

const BASE: &str = "https://api.github.com";
/// Batas halaman file per PR (100 file per halaman).
const MAX_FILE_PAGES: usize = 30;
/// Batas halaman komentar review (100 per halaman).
const MAX_COMMENT_PAGES: usize = 10;
/// Batas halaman check run (100 per halaman); monorepo bisa punya ratusan.
const MAX_CHECK_PAGES: usize = 3;

/// Pesan saat GitHub menolak komentar karena head PR sudah bergeser.
pub const STALE_HEAD: &str =
    "The pull request changed since it was loaded. It was reloaded; try the comment again.";

#[derive(Deserialize)]
struct GhUser {
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
struct GhLabel {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct GhRef {
    #[serde(rename = "ref", default)]
    name: String,
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Deserialize)]
struct GhPullRequest {
    id: u64,
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    user: Option<GhUser>,
    head: GhRef,
    base: GhRef,
    #[serde(default)]
    state: String,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    labels: Vec<GhLabel>,
    #[serde(default)]
    requested_reviewers: Vec<GhUser>,
    #[serde(default)]
    comments: Option<u64>,
    #[serde(default)]
    additions: Option<u64>,
    #[serde(default)]
    deletions: Option<u64>,
    #[serde(default)]
    changed_files: Option<u64>,
    #[serde(default)]
    draft: Option<bool>,
}

#[derive(Deserialize)]
struct GhIssue {
    id: u64,
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
    #[serde(default)]
    repository_url: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    labels: Vec<GhLabel>,
    #[serde(default)]
    user: Option<GhUser>,
    #[serde(default)]
    comments: Option<u64>,
}

#[derive(Deserialize)]
struct GhSearch {
    #[serde(default)]
    items: Vec<GhIssue>,
}

#[derive(Deserialize)]
struct GhFile {
    filename: String,
    #[serde(default)]
    previous_filename: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
    #[serde(default)]
    patch: Option<String>,
}

fn get(token: &str, url: &str) -> Result<reqwest::blocking::RequestBuilder, GitError> {
    Ok(with_headers(client()?.get(url), token))
}

fn with_headers(
    req: reqwest::blocking::RequestBuilder,
    token: &str,
) -> reqwest::blocking::RequestBuilder {
    req.bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
}

fn repo_path(full_name: &str) -> String {
    // `owner/name` → aman sebagai path; tiap segmen di-encode.
    full_name
        .split('/')
        .map(super::http::encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// PR terbuka yang relevan untuk user di semua repository: review diminta,
/// di-assign, atau dibuat sendiri. Detail branch diisi [`pr_details`].
pub fn assigned_prs(token: &str) -> Result<Vec<MergeRequest>, GitError> {
    const QUERIES: [&str; 3] = [
        "is:pr is:open review-requested:@me",
        "is:pr is:open assignee:@me",
        "is:pr is:open author:@me",
    ];
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut last_err = None;
    let mut any_ok = false;
    for q in QUERIES {
        let url = format!(
            "{BASE}/search/issues?q={}&per_page=100",
            super::http::encode_segment(q)
        );
        match get(token, &url).and_then(send_json::<GhSearch>) {
            Ok(res) => {
                any_ok = true;
                log::debug!(
                    "[GIT] GitHub search \"{q}\" returned {} item(s)",
                    res.items.len()
                );
                for issue in res.items {
                    if issue.pull_request.is_none() || !seen.insert(issue.id) {
                        continue;
                    }
                    out.push(map_issue(issue));
                }
            }
            Err(e) => {
                log::warn!("[GIT] GitHub search \"{q}\" failed: {e}");
                last_err = Some(e);
            }
        }
    }
    match (any_ok, last_err) {
        (false, Some(e)) => Err(e),
        _ => {
            out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            Ok(out)
        }
    }
}

/// PR milik satu repository.
pub fn repo_prs(
    token: &str,
    full_name: &str,
    include_closed: bool,
) -> Result<Vec<MergeRequest>, GitError> {
    let state = if include_closed { "all" } else { "open" };
    let url = format!(
        "{BASE}/repos/{}/pulls?state={state}&per_page=50&sort=updated&direction=desc",
        repo_path(full_name)
    );
    let raw: Vec<GhPullRequest> = send_json(get(token, &url)?)?;
    Ok(raw.into_iter().map(|pr| map_pr(pr, full_name)).collect())
}

/// Detail lengkap satu PR (branch, statistik, reviewer).
pub fn pr_details(token: &str, mr: &MergeRequest) -> Result<MergeRequest, GitError> {
    let url = format!(
        "{BASE}/repos/{}/pulls/{}",
        repo_path(&mr.repo_full_name),
        mr.number
    );
    let pr: GhPullRequest = send_json(get(token, &url)?)?;
    Ok(map_pr(pr, &mr.repo_full_name))
}

pub fn pr_files(token: &str, full_name: &str, number: u64) -> Result<Vec<ChangedFile>, GitError> {
    let mut out = Vec::new();
    for page in 1..=MAX_FILE_PAGES {
        let url = format!(
            "{BASE}/repos/{}/pulls/{number}/files?per_page=100&page={page}",
            repo_path(full_name)
        );
        let raw: Vec<GhFile> = send_json(get(token, &url)?)?;
        let n = raw.len();
        out.extend(raw.into_iter().map(|f| ChangedFile {
            filename: f.filename,
            old_filename: f.previous_filename,
            status: map_file_status(&f.status),
            additions: f.additions,
            deletions: f.deletions,
            patch: f.patch,
        }));
        if n < 100 {
            break;
        }
    }
    Ok(out)
}

pub fn merge_pr(
    token: &str,
    mr: &MergeRequest,
    method: MergeMethod,
    message: &str,
) -> Result<(), GitError> {
    let url = format!(
        "{BASE}/repos/{}/pulls/{}/merge",
        repo_path(&mr.repo_full_name),
        mr.number
    );
    let mut body = serde_json::json!({
        "merge_method": match method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        },
    });
    if !message.trim().is_empty() {
        body["commit_message"] = serde_json::Value::String(message.to_string());
    }
    if let Some(sha) = &mr.head_sha {
        // Tolak merge bila branch berubah sejak diff ditinjau.
        body["sha"] = serde_json::Value::String(sha.clone());
    }
    send_text(with_headers(client()?.put(url), token).json(&body)).map(|_| ())
}

pub fn close_pr(token: &str, mr: &MergeRequest) -> Result<(), GitError> {
    let url = format!(
        "{BASE}/repos/{}/pulls/{}",
        repo_path(&mr.repo_full_name),
        mr.number
    );
    let body = serde_json::json!({ "state": "closed" });
    send_text(with_headers(client()?.patch(url), token).json(&body)).map(|_| ())
}

pub fn post_comment(token: &str, mr: &MergeRequest, text: &str) -> Result<(), GitError> {
    let url = format!(
        "{BASE}/repos/{}/issues/{}/comments",
        repo_path(&mr.repo_full_name),
        mr.number
    );
    let body = serde_json::json!({ "body": text });
    send_text(with_headers(client()?.post(url), token).json(&body)).map(|_| ())
}

/// Body `POST /repos/{repo}/pulls/{n}/reviews`: `{"event": "APPROVE" |
/// "REQUEST_CHANGES", "body": body}`; `body` kosong dihilangkan.
pub fn review_body(verdict: Verdict, body: &str) -> serde_json::Value {
    let event = match verdict {
        Verdict::Approve => "APPROVE",
        Verdict::RequestChanges => "REQUEST_CHANGES",
    };
    let body = body.trim();
    if body.is_empty() {
        serde_json::json!({ "event": event })
    } else {
        serde_json::json!({ "event": event, "body": body })
    }
}

/// Kirim review PR (approve / request changes). GitHub menolak request
/// changes tanpa body dan review atas PR milik sendiri; pesannya diteruskan.
pub fn submit_review(
    token: &str,
    mr: &MergeRequest,
    verdict: Verdict,
    body: &str,
) -> Result<(), GitError> {
    let url = format!(
        "{BASE}/repos/{}/pulls/{}/reviews",
        repo_path(&mr.repo_full_name),
        mr.number
    );
    let payload = review_body(verdict, body);
    send_text(with_headers(client()?.post(url), token).json(&payload)).map(|_| ())
}

#[derive(Deserialize)]
struct GhRepo {
    #[serde(default)]
    default_branch: String,
}

#[derive(Deserialize)]
struct GhReviewComment {
    id: u64,
    #[serde(default)]
    path: String,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    original_line: Option<u32>,
    #[serde(default)]
    side: Option<String>,
    #[serde(default)]
    user: Option<GhUser>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
}

#[derive(Deserialize)]
struct GhCheckRuns {
    #[serde(default)]
    check_runs: Vec<GhCheckRun>,
}

#[derive(Deserialize)]
struct GhCheckRun {
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

#[derive(Deserialize)]
struct GhCombinedStatus {
    #[serde(default)]
    statuses: Vec<GhStatus>,
}

#[derive(Deserialize)]
struct GhStatus {
    #[serde(default)]
    context: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    target_url: Option<String>,
}

/// Body `POST /repos/{p}/pulls`.
pub fn create_body(n: &NewRequest) -> serde_json::Value {
    serde_json::json!({
        "title": n.title,
        "body": n.body,
        "head": n.source_branch,
        "base": n.target_branch,
        "draft": n.draft,
    })
}

/// Buat pull request baru; hasilnya dipetakan seperti [`pr_details`].
pub fn create_pr(token: &str, full_name: &str, n: &NewRequest) -> Result<MergeRequest, GitError> {
    let url = format!("{BASE}/repos/{}/pulls", repo_path(full_name));
    let pr: GhPullRequest =
        send_json(with_headers(client()?.post(url), token).json(&create_body(n)))?;
    Ok(map_pr(pr, full_name))
}

/// Branch default repository (target awal dialog Create Pull Request).
pub fn default_branch(token: &str, full_name: &str) -> Result<String, GitError> {
    let url = format!("{BASE}/repos/{}", repo_path(full_name));
    let repo: GhRepo = send_json(get(token, &url)?)?;
    Ok(repo.default_branch)
}

/// Komentar baris PR (review comments), paling banyak [`MAX_COMMENT_PAGES`] halaman.
pub fn review_comments(token: &str, mr: &MergeRequest) -> Result<Vec<ReviewComment>, GitError> {
    let mut out = Vec::new();
    for page in 1..=MAX_COMMENT_PAGES {
        let url = format!(
            "{BASE}/repos/{}/pulls/{}/comments?per_page=100&page={page}",
            repo_path(&mr.repo_full_name),
            mr.number
        );
        let raw: Vec<GhReviewComment> = send_json(get(token, &url)?)?;
        let n = raw.len();
        out.extend(raw.into_iter().map(map_review_comment));
        if n < 100 {
            break;
        }
    }
    Ok(out)
}

fn map_review_comment(c: GhReviewComment) -> ReviewComment {
    // `line` null = baris sudah tidak ada di head terbaru; posisi asli dari
    // `original_line`. Sisi LEFT berarti nomor baris lama.
    let line = c.line.or(c.original_line);
    let left = c.side.as_deref() == Some("LEFT");
    ReviewComment {
        id: c.id.to_string(),
        thread_id: None,
        path: c.path,
        old_line: if left { line } else { None },
        new_line: if left { None } else { line },
        author: c.user.map(|u| u.login).unwrap_or_default(),
        body: c.body,
        created_at: c.created_at,
        reply_to: c.in_reply_to_id.map(|id| id.to_string()),
        outdated: c.line.is_none(),
    }
}

/// Body `POST /repos/{p}/pulls/{n}/comments` untuk satu baris.
pub fn line_comment_body(a: &LineAnchor, commit_id: &str, body: &str) -> serde_json::Value {
    let (line, side) = match a.side {
        DiffSide::Left => (a.old_line, "LEFT"),
        DiffSide::Right => (a.new_line, "RIGHT"),
    };
    serde_json::json!({
        "body": body,
        "commit_id": commit_id,
        "path": a.path,
        "line": line,
        "side": side,
    })
}

/// 422 karena `commit_id` atau baris tidak cocok dengan head terbaru →
/// pesan [`STALE_HEAD`]; error lain diteruskan apa adanya.
pub fn map_comment_error(e: GitError) -> GitError {
    match e {
        GitError::Http { status: 422, body }
            if body.contains("commit_id") || body.contains("pull_request_review_thread.line") =>
        {
            GitError::Command {
                action: "comment".to_string(),
                detail: STALE_HEAD.to_string(),
            }
        }
        other => other,
    }
}

/// Apakah error ini berarti head PR bergeser (tab perlu memuat ulang detail).
pub fn is_stale_head(e: &GitError) -> bool {
    matches!(e, GitError::Command { detail, .. } if detail == STALE_HEAD)
}

pub fn post_line_comment(
    token: &str,
    mr: &MergeRequest,
    head_sha: &str,
    a: &LineAnchor,
    body: &str,
) -> Result<(), GitError> {
    let url = format!(
        "{BASE}/repos/{}/pulls/{}/comments",
        repo_path(&mr.repo_full_name),
        mr.number
    );
    let payload = line_comment_body(a, head_sha, body);
    send_text(with_headers(client()?.post(url), token).json(&payload))
        .map(|_| ())
        .map_err(map_comment_error)
}

/// Balas komentar review yang sudah ada.
pub fn reply(token: &str, mr: &MergeRequest, comment_id: &str, body: &str) -> Result<(), GitError> {
    let url = format!(
        "{BASE}/repos/{}/pulls/{}/comments/{}/replies",
        repo_path(&mr.repo_full_name),
        mr.number,
        super::http::encode_segment(comment_id)
    );
    let payload = serde_json::json!({ "body": body });
    send_text(with_headers(client()?.post(url), token).json(&payload)).map(|_| ())
}

/// Check run (≤ [`MAX_CHECK_PAGES`] halaman) + commit status lama, digabung.
pub fn ci_status(token: &str, full_name: &str, sha: &str) -> Result<CiStatus, GitError> {
    let repo = repo_path(full_name);
    let sha_seg = super::http::encode_segment(sha);
    let mut runs = Vec::new();
    for page in 1..=MAX_CHECK_PAGES {
        let url =
            format!("{BASE}/repos/{repo}/commits/{sha_seg}/check-runs?per_page=100&page={page}");
        let res: GhCheckRuns = send_json(get(token, &url)?)?;
        let n = res.check_runs.len();
        runs.extend(res.check_runs);
        if n < 100 {
            break;
        }
    }
    let url = format!("{BASE}/repos/{repo}/commits/{sha_seg}/status");
    let statuses: GhCombinedStatus = send_json(get(token, &url)?)?;
    Ok(merge_ci(
        runs,
        statuses,
        format!("https://github.com/{full_name}/commit/{sha}/checks"),
    ))
}

fn merge_ci(runs: Vec<GhCheckRun>, statuses: GhCombinedStatus, url: String) -> CiStatus {
    let mut checks: Vec<CiCheck> = runs
        .into_iter()
        .map(|r| CiCheck {
            state: check_run_state(&r.status, r.conclusion.as_deref()),
            name: r.name,
            url: r.html_url,
        })
        .collect();
    checks.extend(statuses.statuses.into_iter().map(|s| CiCheck {
        state: commit_status_state(&s.state),
        name: s.context,
        url: s.target_url,
    }));
    // Gagal lebih dulu, lalu nama.
    checks.sort_by(|a, b| a.state.cmp(&b.state).then_with(|| a.name.cmp(&b.name)));
    CiStatus {
        checks,
        url: Some(url),
    }
}

fn check_run_state(status: &str, conclusion: Option<&str>) -> CiState {
    match status {
        "queued" | "requested" | "waiting" | "pending" => return CiState::Pending,
        "in_progress" => return CiState::Running,
        _ => {}
    }
    match conclusion {
        Some("success") => CiState::Success,
        Some("failure" | "timed_out" | "action_required" | "startup_failure") => CiState::Failure,
        Some("cancelled") => CiState::Cancelled,
        Some("skipped" | "neutral" | "stale") => CiState::Skipped,
        _ => CiState::Unknown,
    }
}

fn commit_status_state(state: &str) -> CiState {
    match state {
        "success" => CiState::Success,
        "failure" | "error" => CiState::Failure,
        "pending" => CiState::Pending,
        _ => CiState::Unknown,
    }
}

fn map_issue(issue: GhIssue) -> MergeRequest {
    // repository_url: https://api.github.com/repos/owner/name
    let full = issue
        .repository_url
        .split_once("/repos/")
        .map(|(_, r)| r.to_string())
        .unwrap_or_default();
    MergeRequest {
        id: issue.id,
        number: issue.number,
        title: issue.title,
        description: issue.body.unwrap_or_default(),
        author: issue.user.map(|u| u.login).unwrap_or_default(),
        source_branch: String::new(),
        target_branch: String::new(),
        state: MrState::Open,
        url: issue.html_url,
        created_at: issue.created_at,
        updated_at: issue.updated_at,
        provider: Provider::GitHub,
        repo_full_name: full,
        labels: issue.labels.into_iter().map(|l| l.name).collect(),
        reviewers: Vec::new(),
        comment_count: issue.comments.unwrap_or(0),
        additions: 0,
        deletions: 0,
        changed_files_count: 0,
        is_draft: issue.draft.unwrap_or(false),
        gitlab_project_id: None,
        head_sha: None,
    }
}

fn map_pr(pr: GhPullRequest, full_name: &str) -> MergeRequest {
    let state = if pr.merged_at.is_some() {
        MrState::Merged
    } else if pr.state == "open" {
        MrState::Open
    } else {
        MrState::Closed
    };
    MergeRequest {
        id: pr.id,
        number: pr.number,
        title: pr.title,
        description: pr.body.unwrap_or_default(),
        author: pr.user.map(|u| u.login).unwrap_or_default(),
        source_branch: pr.head.name,
        target_branch: pr.base.name,
        state,
        url: pr.html_url,
        created_at: pr.created_at,
        updated_at: pr.updated_at,
        provider: Provider::GitHub,
        repo_full_name: full_name.to_string(),
        labels: pr.labels.into_iter().map(|l| l.name).collect(),
        reviewers: pr
            .requested_reviewers
            .into_iter()
            .map(|u| u.login)
            .collect(),
        comment_count: pr.comments.unwrap_or(0),
        additions: pr.additions.unwrap_or(0),
        deletions: pr.deletions.unwrap_or(0),
        changed_files_count: pr.changed_files.unwrap_or(0),
        is_draft: pr.draft.unwrap_or(false),
        gitlab_project_id: None,
        head_sha: pr.head.sha,
    }
}

fn map_file_status(s: &str) -> FileStatus {
    match s {
        "added" => FileStatus::Added,
        "removed" => FileStatus::Deleted,
        "renamed" => FileStatus::Renamed,
        "copied" => FileStatus::Copied,
        _ => FileStatus::Modified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_review_body_events() {
        use crate::git::review::types::Verdict;
        assert_eq!(
            review_body(Verdict::Approve, ""),
            serde_json::json!({ "event": "APPROVE" })
        );
        assert_eq!(
            review_body(Verdict::RequestChanges, "fix x"),
            serde_json::json!({ "event": "REQUEST_CHANGES", "body": "fix x" })
        );
    }

    #[test]
    fn maps_search_issue() {
        let json = r#"{"items":[
            {"id":1,"number":7,"title":"Fix","body":null,"draft":true,"pull_request":{"url":"x"},
             "repository_url":"https://api.github.com/repos/org/app","html_url":"https://github.com/org/app/pull/7",
             "created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-02T00:00:00Z",
             "labels":[{"name":"bug"}],"user":{"login":"ann"}},
            {"id":2,"number":8,"title":"Issue only","repository_url":"https://api.github.com/repos/org/app"}
        ]}"#;
        let res: GhSearch = serde_json::from_str(json).expect("parse");
        let prs: Vec<MergeRequest> = res
            .items
            .into_iter()
            .filter(|i| i.pull_request.is_some())
            .map(map_issue)
            .collect();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].repo_full_name, "org/app");
        assert!(prs[0].is_draft);
        assert_eq!(prs[0].description, "");
        assert_eq!(prs[0].display_number(), "#7");
    }

    #[test]
    fn create_body_fields() {
        let n = NewRequest {
            title: "Add x".into(),
            body: "- a".into(),
            source_branch: "feat".into(),
            target_branch: "main".into(),
            draft: true,
        };
        assert_eq!(
            create_body(&n),
            serde_json::json!({"title":"Add x","body":"- a","head":"feat","base":"main","draft":true})
        );
    }

    #[test]
    fn line_comment_body_left_and_right() {
        let left = LineAnchor {
            path: "a.rs".into(),
            old_path: None,
            old_line: Some(10),
            new_line: None,
            side: DiffSide::Left,
        };
        assert_eq!(
            line_comment_body(&left, "sha1", "why?"),
            serde_json::json!({"body":"why?","commit_id":"sha1","path":"a.rs","line":10,"side":"LEFT"})
        );
        let right = LineAnchor {
            old_line: Some(4),
            new_line: Some(5),
            side: DiffSide::Right,
            ..left
        };
        assert_eq!(line_comment_body(&right, "sha1", "ok")["line"], 5);
        assert_eq!(line_comment_body(&right, "sha1", "ok")["side"], "RIGHT");
    }

    #[test]
    fn maps_review_comments() {
        let json = r#"[
            {"id":11,"path":"a.rs","line":3,"original_line":3,"side":"RIGHT","user":{"login":"ann"},
             "body":"nit","created_at":"2026-01-01T00:00:00Z"},
            {"id":12,"path":"a.rs","line":null,"original_line":8,"side":"LEFT","user":{"login":"bob"},
             "body":"old","created_at":"2026-01-02T00:00:00Z","in_reply_to_id":11}
        ]"#;
        let raw: Vec<GhReviewComment> = serde_json::from_str(json).expect("parse");
        let c: Vec<ReviewComment> = raw.into_iter().map(map_review_comment).collect();
        assert_eq!(c[0].new_line, Some(3));
        assert!(!c[0].outdated);
        assert_eq!(c[1].old_line, Some(8));
        assert_eq!(c[1].new_line, None);
        assert!(c[1].outdated);
        assert_eq!(c[1].reply_to.as_deref(), Some("11"));
    }

    #[test]
    fn maps_check_runs_and_statuses() {
        let runs: GhCheckRuns = serde_json::from_str(
            r#"{"total_count":2,"check_runs":[
                {"name":"build","status":"completed","conclusion":"success","html_url":"u1"},
                {"name":"lint","status":"in_progress","conclusion":null}]}"#,
        )
        .expect("runs");
        let statuses: GhCombinedStatus = serde_json::from_str(
            r#"{"state":"failure","statuses":[{"context":"ci/legacy","state":"error","target_url":"u2"}]}"#,
        )
        .expect("statuses");
        let ci = merge_ci(runs.check_runs, statuses, "page".into());
        assert_eq!(ci.checks.len(), 3);
        assert_eq!(ci.checks[0].name, "ci/legacy");
        assert_eq!(ci.checks[0].state, CiState::Failure);
        assert_eq!(ci.summary(), CiState::Failure);
        assert_eq!(ci.label(), "1 failing, 1 running, 1 passed");
        assert_eq!(check_run_state("queued", None), CiState::Pending);
        assert_eq!(
            check_run_state("completed", Some("timed_out")),
            CiState::Failure
        );
        assert_eq!(ci.url.as_deref(), Some("page"));
    }

    #[test]
    fn stale_head_error_is_explained() {
        let e = map_comment_error(GitError::Http {
            status: 422,
            body: "Validation Failed (pull_request_review_thread.line: must be part of the diff)"
                .into(),
        });
        assert!(is_stale_head(&e));
        assert!(e.to_string().contains(STALE_HEAD));
        let e = map_comment_error(GitError::Http {
            status: 422,
            body: "Validation Failed (commit_id: invalid)".into(),
        });
        assert!(is_stale_head(&e));
        let other = map_comment_error(GitError::Http {
            status: 403,
            body: "Resource not accessible".into(),
        });
        assert!(matches!(other, GitError::Http { status: 403, .. }));
    }

    #[test]
    fn maps_pull_and_files() {
        let json = r#"{"id":3,"number":9,"title":"T","body":"b","user":{"login":"bob"},
            "head":{"ref":"feat","sha":"abc"},"base":{"ref":"main"},"state":"closed","merged_at":"2026-01-03T00:00:00Z",
            "html_url":"u","created_at":"c","updated_at":"u","labels":[],"requested_reviewers":[{"login":"cy"}],
            "additions":5,"deletions":2,"changed_files":1,"draft":false}"#;
        let pr: GhPullRequest = serde_json::from_str(json).expect("parse");
        let mr = map_pr(pr, "org/app");
        assert_eq!(mr.state, MrState::Merged);
        assert_eq!(mr.source_branch, "feat");
        assert_eq!(mr.head_sha.as_deref(), Some("abc"));
        assert_eq!(mr.reviewers, ["cy"]);
        assert_eq!(map_file_status("removed"), FileStatus::Deleted);
        assert_eq!(repo_path("org/my app"), "org/my%20app");
    }
}
