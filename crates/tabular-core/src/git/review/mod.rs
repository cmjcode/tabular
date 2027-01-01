//! Merge Review: daftar pull request GitHub / merge request GitLab, diff per
//! file, aksi merge/tutup/komentar, dan prompt review AI. Diadaptasi dari
//! ekstensi VS Code "GitMerge Review"; AI memakai backend Tabular
//! (`ai_assistant::start_chat_in`), bukan provider sendiri.
//!
//! Semua fungsi jaringan blocking dan dipanggil dari thread latar. Token tidak
//! pernah masuk log, pesan error, atau prompt.

pub mod api_impact;
pub mod bulk;
pub mod chain;
pub mod github;
pub mod gitlab;
pub mod http;
pub mod insights;
pub mod local;
pub mod prompt;
pub mod repair;
pub mod repair_remote;
pub mod repo_match;
pub mod search;
pub mod sql_in_diff;
pub mod types;

pub use types::*;

use super::GitError;

/// Nama secret di keychain.
pub const GITHUB_TOKEN_SECRET: &str = "git.github_token";
pub const GITLAB_TOKEN_SECRET: &str = "git.gitlab_token";
/// URL default GitLab.com.
pub const DEFAULT_GITLAB_URL: &str = "https://gitlab.com";

/// Konfigurasi akses provider; dibaca UI dari keychain & preferences lalu
/// dipindahkan ke thread.
#[derive(Clone, Default)]
pub struct ProviderAccess {
    pub github_token: Option<String>,
    pub gitlab_token: Option<String>,
    pub gitlab_url: String,
}

impl std::fmt::Debug for ProviderAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderAccess")
            .field("github_token", &self.github_token.as_ref().map(|_| "***"))
            .field("gitlab_token", &self.gitlab_token.as_ref().map(|_| "***"))
            .field("gitlab_url", &self.gitlab_url)
            .finish()
    }
}

impl ProviderAccess {
    /// Baca token dari keychain.
    pub fn load(gitlab_url: &str) -> Self {
        let clean = |s: Option<String>| s.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        Self {
            github_token: clean(crate::secrets::get_secret(GITHUB_TOKEN_SECRET)),
            gitlab_token: clean(crate::secrets::get_secret(GITLAB_TOKEN_SECRET)),
            gitlab_url: normalized_gitlab_url(gitlab_url),
        }
    }

    pub fn token(&self, provider: Provider) -> Result<&str, GitError> {
        match provider {
            Provider::GitHub => self
                .github_token
                .as_deref()
                .ok_or(GitError::TokenMissing("GitHub")),
            Provider::GitLab => self
                .gitlab_token
                .as_deref()
                .ok_or(GitError::TokenMissing("GitLab")),
        }
    }

    /// Host GitLab (tanpa skema) untuk mencocokkan kunci repository.
    pub fn gitlab_host(&self) -> String {
        host_of(&self.gitlab_url)
    }
}

pub fn normalized_gitlab_url(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() {
        DEFAULT_GITLAB_URL.to_string()
    } else if u.contains("://") {
        u.to_string()
    } else {
        format!("https://{u}")
    }
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split('/').next().unwrap_or(rest);
    // Tanpa port, sama dengan `repo_scan::repo_key`.
    host.split(':').next().unwrap_or(host).to_ascii_lowercase()
}

/// Repository tujuan dari kunci repository (`host/owner/name`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRepo {
    pub provider: Provider,
    /// `owner/name` (GitLab boleh bersarang: `group/sub/name`).
    pub full_name: String,
}

/// Tentukan provider untuk kunci repository. GitLab self-hosted dikenali dari
/// host `gitlab_url` di preferences.
pub fn remote_from_key(key: &str, gitlab_host: &str) -> Option<RemoteRepo> {
    let (host, path) = key.split_once('/')?;
    if path.is_empty() {
        return None;
    }
    let provider = if host == "github.com" {
        Provider::GitHub
    } else if host == "gitlab.com" || host == gitlab_host {
        Provider::GitLab
    } else {
        return None;
    };
    Some(RemoteRepo {
        provider,
        full_name: path.to_string(),
    })
}

/// Daftar MR/PR yang relevan untuk user (review-requested, assigned, author)
/// dari semua provider yang punya token. Error per provider dikembalikan
/// terpisah supaya satu provider yang gagal tidak menyembunyikan yang lain.
pub fn list_mine(access: &ProviderAccess) -> Vec<(Provider, Result<Vec<MergeRequest>, GitError>)> {
    let mut out = Vec::new();
    if let Some(t) = &access.github_token {
        out.push((Provider::GitHub, github::assigned_prs(t)));
    }
    if let Some(t) = &access.gitlab_token {
        out.push((
            Provider::GitLab,
            gitlab::assigned_mrs(t, &access.gitlab_url),
        ));
    }
    out
}

/// Semua MR/PR terbuka milik satu repository.
pub fn list_repo(
    access: &ProviderAccess,
    repo: &RemoteRepo,
    include_closed: bool,
) -> Result<Vec<MergeRequest>, GitError> {
    let token = access.token(repo.provider)?;
    match repo.provider {
        Provider::GitHub => github::repo_prs(token, &repo.full_name, include_closed),
        Provider::GitLab => {
            gitlab::project_mrs(token, &access.gitlab_url, &repo.full_name, include_closed)
        }
    }
}

/// Lengkapi detail (branch, statistik) dan ambil daftar file berubah.
pub fn load_details(
    access: &ProviderAccess,
    mr: &MergeRequest,
) -> Result<(MergeRequest, Vec<ChangedFile>), GitError> {
    let token = access.token(mr.provider)?;
    match mr.provider {
        Provider::GitHub => {
            let detailed = github::pr_details(token, mr)?;
            let files = github::pr_files(token, &mr.repo_full_name, mr.number)?;
            Ok((detailed, files))
        }
        Provider::GitLab => {
            let files = gitlab::mr_changes(token, &access.gitlab_url, mr)?;
            let mut detailed = mr.clone();
            detailed.additions = files.iter().map(|f| f.additions).sum();
            detailed.deletions = files.iter().map(|f| f.deletions).sum();
            detailed.changed_files_count = files.len() as u64;
            Ok((detailed, files))
        }
    }
}

pub fn merge(
    access: &ProviderAccess,
    mr: &MergeRequest,
    method: MergeMethod,
    message: &str,
) -> Result<(), GitError> {
    let token = access.token(mr.provider)?;
    match mr.provider {
        Provider::GitHub => github::merge_pr(token, mr, method, message),
        Provider::GitLab => gitlab::merge_mr(token, &access.gitlab_url, mr, method, message),
    }
}

pub fn close(access: &ProviderAccess, mr: &MergeRequest) -> Result<(), GitError> {
    let token = access.token(mr.provider)?;
    match mr.provider {
        Provider::GitHub => github::close_pr(token, mr),
        Provider::GitLab => gitlab::close_mr(token, &access.gitlab_url, mr),
    }
}

pub fn comment(access: &ProviderAccess, mr: &MergeRequest, body: &str) -> Result<(), GitError> {
    let token = access.token(mr.provider)?;
    match mr.provider {
        Provider::GitHub => github::post_comment(token, mr, body),
        Provider::GitLab => gitlab::post_note(token, &access.gitlab_url, mr, body),
    }
}

/// Kirim keputusan review (approve / request changes) ke provider MR.
pub fn submit_verdict(
    access: &ProviderAccess,
    mr: &MergeRequest,
    verdict: Verdict,
    body: &str,
) -> Result<(), GitError> {
    let token = access.token(mr.provider)?;
    match mr.provider {
        Provider::GitHub => github::submit_review(token, mr, verdict, body),
        Provider::GitLab => gitlab::submit_review(token, &access.gitlab_url, mr, verdict, body),
    }
}

/// Buat PR (GitHub) atau MR (GitLab) di repository tujuan.
pub fn create_request(
    access: &ProviderAccess,
    repo: &RemoteRepo,
    n: &NewRequest,
) -> Result<MergeRequest, GitError> {
    let token = access.token(repo.provider)?;
    match repo.provider {
        Provider::GitHub => github::create_pr(token, &repo.full_name, n),
        Provider::GitLab => gitlab::create_mr(token, &access.gitlab_url, &repo.full_name, n),
    }
}

pub fn default_branch(access: &ProviderAccess, repo: &RemoteRepo) -> Result<String, GitError> {
    let token = access.token(repo.provider)?;
    match repo.provider {
        Provider::GitHub => github::default_branch(token, &repo.full_name),
        Provider::GitLab => gitlab::default_branch(token, &access.gitlab_url, &repo.full_name),
    }
}

/// Komentar + CI + diff_refs/head. Error CI tidak menggagalkan komentar (CI jadi None dan dicatat).
pub fn load_extras(access: &ProviderAccess, mr: &MergeRequest) -> Result<MrExtras, GitError> {
    let token = access.token(mr.provider)?;
    match mr.provider {
        Provider::GitHub => {
            // Head terbaru dari detail PR: komentar baris wajib memakai SHA ini.
            let head_sha = match github::pr_details(token, mr) {
                Ok(d) => d.head_sha.or_else(|| mr.head_sha.clone()),
                Err(e) => {
                    log::warn!("[GIT] GitHub PR head lookup failed: {e}");
                    mr.head_sha.clone()
                }
            };
            let comments = github::review_comments(token, mr)?;
            let ci = match head_sha.as_deref() {
                Some(sha) => match github::ci_status(token, &mr.repo_full_name, sha) {
                    Ok(ci) => Some(ci),
                    Err(e) => {
                        log::warn!("[GIT] GitHub checks failed: {e}");
                        None
                    }
                },
                None => None,
            };
            Ok(MrExtras {
                comments,
                ci,
                diff_refs: None,
                head_sha,
            })
        }
        Provider::GitLab => {
            let base = &access.gitlab_url;
            let meta = gitlab::mr_meta(token, base, mr)?;
            let mut current = mr.clone();
            if meta.head_sha.is_some() {
                current.head_sha = meta.head_sha.clone();
            }
            let comments = gitlab::discussions(token, base, &current)?;
            let mut ci = meta.ci.clone();
            if let (Some(pid), Some(status)) = (meta.pipeline_id, ci.as_mut()) {
                match gitlab::pipeline_jobs(token, base, &gitlab::project_ref_of(mr), pid) {
                    Ok(jobs) if !jobs.is_empty() => status.checks = jobs,
                    Ok(_) => {}
                    Err(e) => log::warn!("[GIT] GitLab pipeline jobs failed: {e}"),
                }
            }
            Ok(MrExtras {
                comments,
                ci,
                diff_refs: meta.diff_refs,
                head_sha: meta.head_sha,
            })
        }
    }
}

/// Pesan saat MR GitLab belum punya diff_refs (diff belum dihitung server).
pub const NO_DIFF_REFS: &str = "This merge request has no diff references yet; reload it";

pub fn add_line_comment(
    access: &ProviderAccess,
    mr: &MergeRequest,
    extras: &MrExtras,
    a: &LineAnchor,
    body: &str,
) -> Result<(), GitError> {
    // Guard dijalankan sebelum request apa pun.
    match mr.provider {
        Provider::GitLab => {
            let refs = extras
                .diff_refs
                .as_ref()
                .ok_or_else(|| GitError::Parse(NO_DIFF_REFS.to_string()))?;
            let token = access.token(mr.provider)?;
            gitlab::post_line_comment(token, &access.gitlab_url, mr, refs, a, body)
        }
        Provider::GitHub => {
            let head = extras
                .head_sha
                .as_deref()
                .or(mr.head_sha.as_deref())
                .ok_or_else(|| {
                    GitError::Parse("The pull request head is unknown; reload it".to_string())
                })?;
            let token = access.token(mr.provider)?;
            github::post_line_comment(token, mr, head, a, body)
        }
    }
}

pub fn reply_comment(
    access: &ProviderAccess,
    mr: &MergeRequest,
    c: &ReviewComment,
    body: &str,
) -> Result<(), GitError> {
    let token = access.token(mr.provider)?;
    match mr.provider {
        Provider::GitHub => {
            // Balasan GitHub selalu ke komentar akar utas.
            let root = c.reply_to.as_deref().unwrap_or(&c.id);
            github::reply(token, mr, root, body)
        }
        Provider::GitLab => {
            let thread = c
                .thread_id
                .as_deref()
                .ok_or_else(|| GitError::Parse("This comment has no discussion".to_string()))?;
            gitlab::reply(token, &access.gitlab_url, mr, thread, body)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_mr(provider: Provider) -> MergeRequest {
        MergeRequest {
            id: 1,
            number: 2,
            title: "T".into(),
            description: String::new(),
            author: String::new(),
            source_branch: "feat".into(),
            target_branch: "main".into(),
            state: MrState::Open,
            url: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            provider,
            repo_full_name: "grp/app".into(),
            labels: Vec::new(),
            reviewers: Vec::new(),
            comment_count: 0,
            additions: 0,
            deletions: 0,
            changed_files_count: 0,
            is_draft: false,
            gitlab_project_id: Some(5),
            head_sha: None,
        }
    }

    /// Tanpa diff_refs komentar GitLab ditolak sebelum ada request jaringan
    /// (URL GitLab sengaja tidak bisa di-resolve).
    #[test]
    fn gitlab_line_comment_needs_refs() {
        let access = ProviderAccess {
            github_token: None,
            gitlab_token: Some("x".into()),
            gitlab_url: "https://gitlab.invalid".into(),
        };
        let anchor = LineAnchor {
            path: "a.rs".into(),
            old_path: None,
            old_line: None,
            new_line: Some(1),
            side: DiffSide::Right,
        };
        let res = add_line_comment(
            &access,
            &sample_mr(Provider::GitLab),
            &MrExtras::default(),
            &anchor,
            "hi",
        );
        match res {
            Err(GitError::Parse(m)) => assert_eq!(m, NO_DIFF_REFS),
            other => panic!("unexpected {other:?}"),
        }
        // GitHub tanpa head SHA juga ditolak lebih dulu.
        let access = ProviderAccess {
            github_token: Some("x".into()),
            ..Default::default()
        };
        assert!(matches!(
            add_line_comment(
                &access,
                &sample_mr(Provider::GitHub),
                &MrExtras::default(),
                &anchor,
                "hi"
            ),
            Err(GitError::Parse(_))
        ));
    }

    #[test]
    fn verdict_labels() {
        assert_eq!(Verdict::Approve.label(), "Approve");
        assert_eq!(Verdict::RequestChanges.label(), "Request changes");
    }

    #[test]
    fn provider_from_repo_key() {
        let gh = remote_from_key("github.com/org/app", "gitlab.example.com").expect("gh");
        assert_eq!(gh.provider, Provider::GitHub);
        assert_eq!(gh.full_name, "org/app");
        let gl =
            remote_from_key("gitlab.example.com/grp/sub/app", "gitlab.example.com").expect("gl");
        assert_eq!(gl.provider, Provider::GitLab);
        assert_eq!(gl.full_name, "grp/sub/app");
        assert!(remote_from_key("bitbucket.org/a/b", "gitlab.com").is_none());
        assert!(remote_from_key("path:/tmp/x", "gitlab.com").is_none());
    }

    #[test]
    fn gitlab_url_normalized_and_token_hidden() {
        assert_eq!(normalized_gitlab_url(""), DEFAULT_GITLAB_URL);
        assert_eq!(normalized_gitlab_url("git.acme.io/"), "https://git.acme.io");
        let a = ProviderAccess {
            github_token: Some("ghp_secret".into()),
            gitlab_token: None,
            gitlab_url: "https://git.acme.io".into(),
        };
        assert_eq!(a.gitlab_host(), "git.acme.io");
        assert_eq!(host_of("http://git.acme.io:8443/gitlab"), "git.acme.io");
        assert!(!format!("{a:?}").contains("ghp_secret"));
        assert!(matches!(
            a.token(Provider::GitLab),
            Err(GitError::TokenMissing("GitLab"))
        ));
    }
}
