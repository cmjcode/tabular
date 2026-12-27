//! GitLab REST API v4 (port `gitlabService.ts`), termasuk GitLab self-hosted.

use std::collections::HashSet;

use serde::Deserialize;

use super::http::{client, encode_segment, send_json, send_text};
use super::types::{
    ChangedFile, CiCheck, CiState, CiStatus, DiffRefs, FileStatus, LineAnchor, MergeMethod,
    MergeRequest, MrState, NewRequest, Provider, ReviewComment, Verdict,
};
use crate::git::GitError;

/// Batas halaman diff per MR (100 file per halaman).
const MAX_DIFF_PAGES: usize = 30;
/// Batas halaman diskusi MR (100 per halaman).
const MAX_DISCUSSION_PAGES: usize = 10;

#[derive(Deserialize)]
struct GlUser {
    #[serde(default)]
    username: String,
}

#[derive(Deserialize)]
struct GlMergeRequest {
    id: u64,
    iid: u64,
    project_id: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<GlUser>,
    #[serde(default)]
    source_branch: String,
    #[serde(default)]
    target_branch: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    web_url: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    reviewers: Vec<GlUser>,
    #[serde(default)]
    user_notes_count: u64,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    sha: Option<String>,
}

#[derive(Deserialize)]
struct GlDiff {
    #[serde(default)]
    old_path: String,
    #[serde(default)]
    new_path: String,
    #[serde(default)]
    new_file: bool,
    #[serde(default)]
    deleted_file: bool,
    #[serde(default)]
    renamed_file: bool,
    #[serde(default)]
    diff: String,
}

#[derive(Deserialize)]
struct GlChanges {
    #[serde(default)]
    changes: Vec<GlDiff>,
}

fn api(base: &str, path: &str) -> String {
    format!("{}/api/v4{path}", base.trim_end_matches('/'))
}

fn with_token(
    req: reqwest::blocking::RequestBuilder,
    token: &str,
) -> reqwest::blocking::RequestBuilder {
    req.header("PRIVATE-TOKEN", token)
}

fn get<T: serde::de::DeserializeOwned>(token: &str, url: &str) -> Result<T, GitError> {
    send_json(with_token(client()?.get(url), token))
}

fn project_ref(mr: &MergeRequest) -> String {
    mr.gitlab_project_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| encode_segment(&mr.repo_full_name))
}

/// MR terbuka yang di-assign ke user atau meminta review user.
pub fn assigned_mrs(token: &str, base: &str) -> Result<Vec<MergeRequest>, GitError> {
    let assigned: Vec<GlMergeRequest> = get(
        token,
        &api(
            base,
            "/merge_requests?scope=assigned_to_me&state=opened&per_page=100",
        ),
    )?;
    let mut all = assigned;
    match get::<GlUser>(token, &api(base, "/user")) {
        Ok(me) if !me.username.is_empty() => {
            let url = api(
                base,
                &format!(
                    "/merge_requests?scope=all&reviewer_username={}&state=opened&per_page=100",
                    encode_segment(&me.username)
                ),
            );
            match get::<Vec<GlMergeRequest>>(token, &url) {
                Ok(r) => all.extend(r),
                Err(e) => log::warn!("[GIT] GitLab reviewer query failed: {e}"),
            }
            let url = api(
                base,
                "/merge_requests?scope=created_by_me&state=opened&per_page=100",
            );
            match get::<Vec<GlMergeRequest>>(token, &url) {
                Ok(r) => all.extend(r),
                Err(e) => log::warn!("[GIT] GitLab created_by_me query failed: {e}"),
            }
        }
        Ok(_) => {}
        Err(e) => log::warn!("[GIT] GitLab /user failed: {e}"),
    }
    let mut seen = HashSet::new();
    let mut out: Vec<MergeRequest> = all
        .into_iter()
        .filter(|m| seen.insert(m.id))
        .map(map_mr)
        .collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(out)
}

/// MR milik satu project (`group/sub/name`).
pub fn project_mrs(
    token: &str,
    base: &str,
    full_name: &str,
    include_closed: bool,
) -> Result<Vec<MergeRequest>, GitError> {
    let state = if include_closed { "" } else { "&state=opened" };
    let url = api(
        base,
        &format!(
            "/projects/{}/merge_requests?per_page=50&order_by=updated_at{state}",
            encode_segment(full_name)
        ),
    );
    let raw: Vec<GlMergeRequest> = get(token, &url)?;
    Ok(raw.into_iter().map(map_mr).collect())
}

/// File berubah di MR. Memakai endpoint `/diffs` (GitLab 15.7+) dengan
/// cadangan `/changes` untuk server lama.
pub fn mr_changes(
    token: &str,
    base: &str,
    mr: &MergeRequest,
) -> Result<Vec<ChangedFile>, GitError> {
    let project = project_ref(mr);
    let mut diffs: Vec<GlDiff> = Vec::new();
    for page in 1..=MAX_DIFF_PAGES {
        let url = api(
            base,
            &format!(
                "/projects/{project}/merge_requests/{}/diffs?per_page=100&page={page}",
                mr.number
            ),
        );
        match get::<Vec<GlDiff>>(token, &url) {
            Ok(batch) => {
                let n = batch.len();
                diffs.extend(batch);
                if n < 100 {
                    break;
                }
            }
            Err(GitError::Http { status: 404, .. }) if page == 1 => {
                let url = api(
                    base,
                    &format!("/projects/{project}/merge_requests/{}/changes", mr.number),
                );
                diffs = get::<GlChanges>(token, &url)?.changes;
                break;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(diffs.into_iter().map(map_diff).collect())
}

pub fn merge_mr(
    token: &str,
    base: &str,
    mr: &MergeRequest,
    method: MergeMethod,
    message: &str,
) -> Result<(), GitError> {
    let url = api(
        base,
        &format!(
            "/projects/{}/merge_requests/{}/merge",
            project_ref(mr),
            mr.number
        ),
    );
    let mut body = serde_json::json!({
        "should_remove_source_branch": false,
        "squash": method == MergeMethod::Squash,
    });
    if !message.trim().is_empty() {
        let key = if method == MergeMethod::Squash {
            "squash_commit_message"
        } else {
            "merge_commit_message"
        };
        body[key] = serde_json::Value::String(message.to_string());
    }
    if let Some(sha) = &mr.head_sha {
        body["sha"] = serde_json::Value::String(sha.clone());
    }
    send_text(with_token(client()?.put(url), token).json(&body)).map(|_| ())
}

pub fn close_mr(token: &str, base: &str, mr: &MergeRequest) -> Result<(), GitError> {
    let url = api(
        base,
        &format!("/projects/{}/merge_requests/{}", project_ref(mr), mr.number),
    );
    let body = serde_json::json!({ "state_event": "close" });
    send_text(with_token(client()?.put(url), token).json(&body)).map(|_| ())
}

pub fn post_note(token: &str, base: &str, mr: &MergeRequest, text: &str) -> Result<(), GitError> {
    let url = api(
        base,
        &format!(
            "/projects/{}/merge_requests/{}/notes",
            project_ref(mr),
            mr.number
        ),
    );
    let body = serde_json::json!({ "body": text });
    send_text(with_token(client()?.post(url), token).json(&body)).map(|_| ())
}

/// Note untuk "request changes" (GitLab tidak punya status itu di API):
/// awalan tebal lalu alasan reviewer.
pub fn request_changes_note(body: &str) -> String {
    format!("**Changes requested**\n\n{}", body.trim())
}

/// Approve: `POST .../approve` lalu note bila `body` tidak kosong. Request
/// changes: `POST .../unapprove` (409/404 = belum pernah approve, diabaikan)
/// lalu note wajib dengan awalan "**Changes requested**".
pub fn submit_review(
    token: &str,
    base: &str,
    mr: &MergeRequest,
    verdict: Verdict,
    body: &str,
) -> Result<(), GitError> {
    let action = match verdict {
        Verdict::Approve => "approve",
        Verdict::RequestChanges => "unapprove",
    };
    let url = api(
        base,
        &format!(
            "/projects/{}/merge_requests/{}/{action}",
            project_ref(mr),
            mr.number
        ),
    );
    match send_text(with_token(client()?.post(url), token)) {
        Ok(_) => {}
        Err(GitError::Http {
            status: 404 | 409, ..
        }) if verdict == Verdict::RequestChanges => {}
        Err(e) => return Err(e),
    }
    match verdict {
        Verdict::Approve if body.trim().is_empty() => Ok(()),
        Verdict::Approve => post_note(token, base, mr, body.trim()),
        Verdict::RequestChanges => post_note(token, base, mr, &request_changes_note(body)),
    }
}

#[derive(Deserialize)]
struct GlProject {
    #[serde(default)]
    default_branch: Option<String>,
}

#[derive(Deserialize)]
struct GlDiffRefs {
    #[serde(default)]
    base_sha: Option<String>,
    #[serde(default)]
    start_sha: Option<String>,
    #[serde(default)]
    head_sha: Option<String>,
}

#[derive(Deserialize)]
struct GlPipeline {
    id: u64,
    #[serde(default)]
    status: String,
    #[serde(default)]
    web_url: Option<String>,
}

#[derive(Deserialize)]
struct GlMrMeta {
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    diff_refs: Option<GlDiffRefs>,
    #[serde(default)]
    head_pipeline: Option<GlPipeline>,
}

#[derive(Deserialize)]
struct GlPosition {
    #[serde(default)]
    old_path: Option<String>,
    #[serde(default)]
    new_path: Option<String>,
    #[serde(default)]
    old_line: Option<u32>,
    #[serde(default)]
    new_line: Option<u32>,
    #[serde(default)]
    head_sha: Option<String>,
}

#[derive(Deserialize)]
struct GlNote {
    id: u64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    author: Option<GlUser>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    system: bool,
    #[serde(default)]
    position: Option<GlPosition>,
}

#[derive(Deserialize)]
struct GlDiscussion {
    id: String,
    #[serde(default)]
    notes: Vec<GlNote>,
}

#[derive(Deserialize)]
struct GlJob {
    #[serde(default)]
    name: String,
    #[serde(default)]
    stage: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    web_url: Option<String>,
}

/// Metadata MR untuk komentar baris dan CI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MrMeta {
    pub diff_refs: Option<DiffRefs>,
    /// SHA head sumber terbaru.
    pub head_sha: Option<String>,
    /// Id head pipeline, untuk mengambil daftar job.
    pub pipeline_id: Option<u64>,
    /// Ringkasan dari head pipeline (satu check) sebelum job diambil.
    pub ci: Option<CiStatus>,
}

/// Body `POST /projects/:id/merge_requests`. Draft memakai awalan judul
/// `Draft: `, yang dikenali semua versi GitLab yang masih didukung.
pub fn create_body(n: &NewRequest) -> serde_json::Value {
    let title = if n.draft && !n.title.starts_with("Draft:") {
        format!("Draft: {}", n.title)
    } else {
        n.title.clone()
    };
    serde_json::json!({
        "source_branch": n.source_branch,
        "target_branch": n.target_branch,
        "title": title,
        "description": n.body,
        "remove_source_branch": false,
    })
}

pub fn create_mr(
    token: &str,
    base: &str,
    full_name: &str,
    n: &NewRequest,
) -> Result<MergeRequest, GitError> {
    let url = api(
        base,
        &format!("/projects/{}/merge_requests", encode_segment(full_name)),
    );
    let mr: GlMergeRequest =
        send_json(with_token(client()?.post(url), token).json(&create_body(n)))?;
    Ok(map_mr(mr))
}

pub fn default_branch(token: &str, base: &str, full_name: &str) -> Result<String, GitError> {
    let url = api(base, &format!("/projects/{}", encode_segment(full_name)));
    let p: GlProject = get(token, &url)?;
    Ok(p.default_branch.unwrap_or_default())
}

/// `diff_refs`, head SHA dan head pipeline dari `GET .../merge_requests/:iid`.
pub fn mr_meta(token: &str, base: &str, mr: &MergeRequest) -> Result<MrMeta, GitError> {
    let url = api(
        base,
        &format!("/projects/{}/merge_requests/{}", project_ref(mr), mr.number),
    );
    let raw: GlMrMeta = get(token, &url)?;
    Ok(map_meta(raw))
}

fn map_meta(raw: GlMrMeta) -> MrMeta {
    let diff_refs = raw.diff_refs.and_then(|r| {
        Some(DiffRefs {
            base_sha: r.base_sha?,
            start_sha: r.start_sha?,
            head_sha: r.head_sha?,
        })
    });
    let head_sha = diff_refs.as_ref().map(|r| r.head_sha.clone()).or(raw.sha);
    let pipeline_id = raw.head_pipeline.as_ref().map(|p| p.id);
    let ci = raw.head_pipeline.map(|p| CiStatus {
        checks: vec![CiCheck {
            name: format!("Pipeline #{}", p.id),
            state: pipeline_state(&p.status),
            url: p.web_url.clone(),
        }],
        url: p.web_url,
    });
    MrMeta {
        diff_refs,
        head_sha,
        pipeline_id,
        ci,
    }
}

/// Catatan berposisi (komentar baris) dari semua diskusi MR; catatan sistem
/// dan komentar umum tanpa posisi dilewati.
pub fn discussions(
    token: &str,
    base: &str,
    mr: &MergeRequest,
) -> Result<Vec<ReviewComment>, GitError> {
    let project = project_ref(mr);
    let mut raw: Vec<GlDiscussion> = Vec::new();
    for page in 1..=MAX_DISCUSSION_PAGES {
        let url = api(
            base,
            &format!(
                "/projects/{project}/merge_requests/{}/discussions?per_page=100&page={page}",
                mr.number
            ),
        );
        let batch: Vec<GlDiscussion> = get(token, &url)?;
        let n = batch.len();
        raw.extend(batch);
        if n < 100 {
            break;
        }
    }
    Ok(map_discussions(raw, mr.head_sha.as_deref()))
}

fn map_discussions(raw: Vec<GlDiscussion>, head: Option<&str>) -> Vec<ReviewComment> {
    let mut out = Vec::new();
    for d in raw {
        let mut first: Option<String> = None;
        // Posisi utas diambil dari catatan pertama yang berposisi.
        let mut thread_pos: Option<(String, Option<u32>, Option<u32>, bool)> = None;
        for n in d.notes {
            if n.system {
                continue;
            }
            if let Some(p) = &n.position {
                let path = p
                    .new_path
                    .clone()
                    .or_else(|| p.old_path.clone())
                    .unwrap_or_default();
                let outdated =
                    matches!((head, p.head_sha.as_deref()), (Some(h), Some(ph)) if h != ph);
                if thread_pos.is_none() {
                    thread_pos = Some((path, p.old_line, p.new_line, outdated));
                }
            }
            let Some((path, old_line, new_line, outdated)) = thread_pos.clone() else {
                continue;
            };
            let id = n.id.to_string();
            out.push(ReviewComment {
                id: id.clone(),
                thread_id: Some(d.id.clone()),
                path,
                old_line,
                new_line,
                author: n.author.map(|a| a.username).unwrap_or_default(),
                body: n.body,
                created_at: n.created_at,
                reply_to: first.clone(),
                outdated,
            });
            if first.is_none() {
                first = Some(id);
            }
        }
    }
    out
}

/// Body `POST .../discussions` untuk satu baris.
pub fn position_body(a: &LineAnchor, refs: &DiffRefs, body: &str) -> serde_json::Value {
    let mut position = serde_json::json!({
        "position_type": "text",
        "base_sha": refs.base_sha,
        "start_sha": refs.start_sha,
        "head_sha": refs.head_sha,
        "old_path": a.old_path.as_deref().unwrap_or(&a.path),
        "new_path": a.path,
    });
    if let Some(l) = a.old_line {
        position["old_line"] = l.into();
    }
    if let Some(l) = a.new_line {
        position["new_line"] = l.into();
    }
    serde_json::json!({ "body": body, "position": position })
}

pub fn post_line_comment(
    token: &str,
    base: &str,
    mr: &MergeRequest,
    refs: &DiffRefs,
    a: &LineAnchor,
    body: &str,
) -> Result<(), GitError> {
    let url = api(
        base,
        &format!(
            "/projects/{}/merge_requests/{}/discussions",
            project_ref(mr),
            mr.number
        ),
    );
    let payload = position_body(a, refs, body);
    send_text(with_token(client()?.post(url), token).json(&payload)).map(|_| ())
}

/// Balas diskusi yang sudah ada.
pub fn reply(
    token: &str,
    base: &str,
    mr: &MergeRequest,
    thread_id: &str,
    body: &str,
) -> Result<(), GitError> {
    let url = api(
        base,
        &format!(
            "/projects/{}/merge_requests/{}/discussions/{}/notes",
            project_ref(mr),
            mr.number,
            encode_segment(thread_id)
        ),
    );
    let payload = serde_json::json!({ "body": body });
    send_text(with_token(client()?.post(url), token).json(&payload)).map(|_| ())
}

/// Job head pipeline (satu halaman, 100 job).
pub fn pipeline_jobs(
    token: &str,
    base: &str,
    project: &str,
    pipeline_id: u64,
) -> Result<Vec<CiCheck>, GitError> {
    let url = api(
        base,
        &format!("/projects/{project}/pipelines/{pipeline_id}/jobs?per_page=100"),
    );
    let raw: Vec<GlJob> = get(token, &url)?;
    Ok(map_jobs(raw))
}

fn map_jobs(raw: Vec<GlJob>) -> Vec<CiCheck> {
    let mut checks: Vec<CiCheck> = raw
        .into_iter()
        .map(|j| CiCheck {
            name: if j.stage.is_empty() {
                j.name
            } else {
                format!("{} / {}", j.stage, j.name)
            },
            state: pipeline_state(&j.status),
            url: j.web_url,
        })
        .collect();
    checks.sort_by(|a, b| a.state.cmp(&b.state).then_with(|| a.name.cmp(&b.name)));
    checks
}

fn pipeline_state(status: &str) -> CiState {
    match status {
        "success" => CiState::Success,
        "failed" => CiState::Failure,
        "canceled" | "canceling" => CiState::Cancelled,
        "skipped" => CiState::Skipped,
        "running" => CiState::Running,
        "pending"
        | "created"
        | "waiting_for_resource"
        | "preparing"
        | "scheduled"
        | "manual"
        | "waiting_for_callback" => CiState::Pending,
        _ => CiState::Unknown,
    }
}

/// Ref project untuk URL API (id numerik bila ada).
pub fn project_ref_of(mr: &MergeRequest) -> String {
    project_ref(mr)
}

/// Path project dari `web_url` (`https://host/grp/sub/app/-/merge_requests/1`).
fn full_name_from_web_url(web_url: &str) -> String {
    let rest = web_url.split_once("://").map_or(web_url, |(_, r)| r);
    let path = rest.split_once('/').map_or("", |(_, p)| p);
    path.split("/-/")
        .next()
        .unwrap_or(path)
        .trim_matches('/')
        .to_string()
}

fn map_mr(mr: GlMergeRequest) -> MergeRequest {
    let state = match mr.state.as_str() {
        "opened" => MrState::Open,
        "merged" => MrState::Merged,
        _ => MrState::Closed,
    };
    MergeRequest {
        id: mr.id,
        number: mr.iid,
        title: mr.title,
        description: mr.description.unwrap_or_default(),
        author: mr.author.map(|a| a.username).unwrap_or_default(),
        source_branch: mr.source_branch,
        target_branch: mr.target_branch,
        state,
        repo_full_name: full_name_from_web_url(&mr.web_url),
        url: mr.web_url,
        created_at: mr.created_at,
        updated_at: mr.updated_at,
        provider: Provider::GitLab,
        labels: mr.labels,
        reviewers: mr.reviewers.into_iter().map(|r| r.username).collect(),
        comment_count: mr.user_notes_count,
        additions: 0,
        deletions: 0,
        changed_files_count: 0,
        is_draft: mr.draft,
        gitlab_project_id: Some(mr.project_id),
        head_sha: mr.sha,
    }
}

fn map_diff(d: GlDiff) -> ChangedFile {
    let (additions, deletions) = crate::git::diff::count_lines(&d.diff);
    let status = if d.new_file {
        FileStatus::Added
    } else if d.deleted_file {
        FileStatus::Deleted
    } else if d.renamed_file {
        FileStatus::Renamed
    } else {
        FileStatus::Modified
    };
    ChangedFile {
        old_filename: d.renamed_file.then(|| d.old_path.clone()),
        filename: d.new_path,
        status,
        additions: additions as u64,
        deletions: deletions as u64,
        patch: (!d.diff.is_empty()).then_some(d.diff),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitlab_request_changes_note_has_prefix() {
        let n = request_changes_note("fix x");
        assert!(n.starts_with("**Changes requested**\n\n"), "{n}");
        assert!(n.ends_with("fix x"), "{n}");
    }

    #[test]
    fn maps_mr_and_nested_path() {
        let json = r#"{"id":10,"iid":3,"project_id":42,"title":"T","description":null,
            "author":{"username":"ann"},"source_branch":"f","target_branch":"main","state":"opened",
            "web_url":"https://git.acme.io/grp/sub/app/-/merge_requests/3","created_at":"c","updated_at":"u",
            "labels":["x"],"reviewers":[{"username":"bob"}],"user_notes_count":2,"draft":true,"sha":"abc"}"#;
        let mr = map_mr(serde_json::from_str(json).expect("parse"));
        assert_eq!(mr.repo_full_name, "grp/sub/app");
        assert_eq!(mr.display_number(), "!3");
        assert_eq!(mr.gitlab_project_id, Some(42));
        assert_eq!(project_ref(&mr), "42");
        assert!(mr.is_draft);
        assert_eq!(
            api("https://git.acme.io/", "/user"),
            "https://git.acme.io/api/v4/user"
        );
    }

    fn anchor(old: Option<u32>, new: Option<u32>) -> LineAnchor {
        LineAnchor {
            path: "b.rs".into(),
            old_path: Some("a.rs".into()),
            old_line: old,
            new_line: new,
            side: if new.is_some() {
                crate::git::review::types::DiffSide::Right
            } else {
                crate::git::review::types::DiffSide::Left
            },
        }
    }

    #[test]
    fn gitlab_create_body_draft_prefix() {
        let mut n = NewRequest {
            title: "Add x".into(),
            body: "desc".into(),
            source_branch: "feat".into(),
            target_branch: "main".into(),
            draft: true,
        };
        let b = create_body(&n);
        assert_eq!(b["title"], "Draft: Add x");
        assert_eq!(b["description"], "desc");
        assert_eq!(b["remove_source_branch"], false);
        assert!(b.get("draft").is_none());
        n.draft = false;
        assert_eq!(create_body(&n)["title"], "Add x");
    }

    #[test]
    fn position_body_old_new_both() {
        let refs = DiffRefs {
            base_sha: "b".into(),
            start_sha: "s".into(),
            head_sha: "h".into(),
        };
        let old = position_body(&anchor(Some(4), None), &refs, "x");
        assert_eq!(old["position"]["old_line"], 4);
        assert!(old["position"].get("new_line").is_none());
        assert_eq!(old["position"]["old_path"], "a.rs");
        assert_eq!(old["position"]["new_path"], "b.rs");
        assert_eq!(old["position"]["head_sha"], "h");
        let new = position_body(&anchor(None, Some(7)), &refs, "x");
        assert_eq!(new["position"]["new_line"], 7);
        assert!(new["position"].get("old_line").is_none());
        let both = position_body(&anchor(Some(3), Some(5)), &refs, "x");
        assert_eq!(both["position"]["old_line"], 3);
        assert_eq!(both["position"]["new_line"], 5);
        assert_eq!(both["body"], "x");
    }

    #[test]
    fn maps_discussions_skips_system_notes() {
        let json = r#"[
            {"id":"d1","notes":[
                {"id":1,"body":"nit","author":{"username":"ann"},"created_at":"c1","system":false,
                 "position":{"old_path":"a.rs","new_path":"a.rs","old_line":null,"new_line":3,"head_sha":"h1"}},
                {"id":2,"body":"done","author":{"username":"bob"},"created_at":"c2","system":false}
            ]},
            {"id":"d2","notes":[{"id":3,"body":"added 1 commit","system":true}]},
            {"id":"d3","notes":[{"id":4,"body":"general","system":false}]},
            {"id":"d4","notes":[
                {"id":5,"body":"old","system":false,
                 "position":{"old_path":"b.rs","new_path":"b.rs","old_line":9,"new_line":null,"head_sha":"h0"}}
            ]}
        ]"#;
        let raw: Vec<GlDiscussion> = serde_json::from_str(json).expect("parse");
        let c = map_discussions(raw, Some("h1"));
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].thread_id.as_deref(), Some("d1"));
        assert_eq!(c[0].new_line, Some(3));
        assert!(!c[0].outdated);
        assert_eq!(c[1].reply_to.as_deref(), Some("1"));
        assert_eq!(c[1].path, "a.rs");
        assert_eq!(c[2].old_line, Some(9));
        assert!(c[2].outdated);
    }

    #[test]
    fn maps_mr_meta_diff_refs_and_pipeline() {
        let json = r#"{"sha":"h","diff_refs":{"base_sha":"b","start_sha":"s","head_sha":"h"},
            "head_pipeline":{"id":77,"status":"running","web_url":"https://git.acme.io/p/-/pipelines/77"}}"#;
        let meta = map_meta(serde_json::from_str(json).expect("parse"));
        assert_eq!(
            meta.diff_refs.as_ref().map(|r| r.start_sha.as_str()),
            Some("s")
        );
        assert_eq!(meta.head_sha.as_deref(), Some("h"));
        assert_eq!(meta.pipeline_id, Some(77));
        let ci = meta.ci.expect("ci");
        assert_eq!(ci.summary(), CiState::Running);
        let empty =
            map_meta(serde_json::from_str(r#"{"sha":"x","diff_refs":null}"#).expect("parse"));
        assert!(empty.diff_refs.is_none());
        assert_eq!(empty.head_sha.as_deref(), Some("x"));
        assert!(empty.ci.is_none());
        let jobs: Vec<GlJob> = serde_json::from_str(
            r#"[{"name":"unit","stage":"test","status":"failed"},{"name":"build","stage":"build","status":"manual"}]"#,
        )
        .expect("jobs");
        let checks = map_jobs(jobs);
        assert_eq!(checks[0].name, "test / unit");
        assert_eq!(checks[0].state, CiState::Failure);
        assert_eq!(checks[1].state, CiState::Pending);
    }

    #[test]
    fn maps_diff_entries() {
        let d = GlDiff {
            old_path: "a.rs".into(),
            new_path: "b.rs".into(),
            new_file: false,
            deleted_file: false,
            renamed_file: true,
            diff: "@@ -1 +1 @@\n-x\n+y\n".into(),
        };
        let f = map_diff(d);
        assert_eq!(f.status, FileStatus::Renamed);
        assert_eq!(f.old_filename.as_deref(), Some("a.rs"));
        assert_eq!((f.additions, f.deletions), (1, 1));
    }
}
