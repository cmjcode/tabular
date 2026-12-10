//! Fakta merge lokal untuk Merge Review: fetch head MR ke clone lokal,
//! merge-base, jumlah commit behind/ahead, file konflik, isi file pada
//! revisi tertentu, dan worktree sementara (read-only bagi agen AI).
//!
//! Headless: menerima path repository dan data MR, memanggil `git` lewat
//! [`crate::git::cli`]. Dipanggil dari thread latar.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::types::{MergeRequest, Provider};
use crate::git::refs::RemoteInfo;
use crate::git::{GitError, cli};

/// Batas waktu fetch head MR.
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);

/// Fakta merge lokal untuk satu MR (dihitung dari clone lokal).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MergeFacts {
    pub head_sha: String,
    pub target_sha: String,
    pub merge_base: String,
    /// Commit di target yang belum ada di head.
    pub behind: u64,
    /// Commit di head yang belum ada di target.
    pub ahead: u64,
    /// File konflik bila merge dilakukan sekarang; `None` = git terlalu tua
    /// untuk `merge-tree --write-tree` (tidak diketahui).
    pub conflicts: Option<Vec<String>>,
}

fn provider_slug(p: Provider) -> &'static str {
    match p {
        Provider::GitHub => "github",
        Provider::GitLab => "gitlab",
    }
}

/// `refs/tabular/review/github/12` — ref lokal tempat head MR disimpan.
pub fn local_ref(mr: &MergeRequest) -> String {
    format!(
        "refs/tabular/review/{}/{}",
        provider_slug(mr.provider),
        mr.number
    )
}

/// Refspec fetch head MR: GitHub `+refs/pull/{n}/head:{local}`, GitLab
/// `+refs/merge-requests/{n}/head:{local}`.
pub fn head_refspec(provider: Provider, number: u64, local: &str) -> String {
    match provider {
        Provider::GitHub => format!("+refs/pull/{number}/head:{local}"),
        Provider::GitLab => format!("+refs/merge-requests/{number}/head:{local}"),
    }
}

/// Nama remote yang URL-nya (`repo_scan::repo_key`) sama dengan `repo_key`.
pub fn remote_for(remotes: &[RemoteInfo], repo_key: &str) -> Option<String> {
    let want = repo_key.to_ascii_lowercase();
    remotes
        .iter()
        .find(|r| {
            [&r.fetch_url, &r.push_url]
                .iter()
                .any(|u| crate::repo_scan::repo_key(u).as_deref() == Some(want.as_str()))
        })
        .map(|r| r.name.clone())
}

/// Parse keluaran `git merge-tree --write-tree`: baris pertama OID tree, lalu
/// nama file konflik sampai baris kosong. `Ok(vec![])` saat exit 0,
/// `Ok(files)` saat exit 1, `Err(())` saat exit lain (git tua / error).
#[allow(clippy::result_unit_err)]
pub fn parse_merge_tree(stdout: &str, code: i32) -> Result<Vec<String>, ()> {
    match code {
        0 => Ok(Vec::new()),
        1 => {
            let mut files: Vec<String> = Vec::new();
            for line in stdout.lines().skip(1) {
                let line = line.trim();
                if line.is_empty() {
                    break;
                }
                if !files.iter().any(|f| f == line) {
                    files.push(line.to_string());
                }
            }
            Ok(files)
        }
        _ => Err(()),
    }
}

/// `Some(files)` dari `parse_merge_tree` yang `Ok`, `None` bila `Err` (git
/// tua) — nilai `MergeFacts::conflicts`.
pub fn conflicts_from(parsed: Result<Vec<String>, ()>) -> Option<Vec<String>> {
    parsed.ok()
}

fn rev_parse(repo: &Path, rev: &str) -> Result<String, GitError> {
    Ok(cli::run_text(repo, &["rev-parse", "--verify", rev])?
        .trim()
        .to_string())
}

/// Fetch head MR dan branch target dari `remote`; kembalikan
/// (head_sha, target_sha).
pub fn fetch_mr(
    repo: &Path,
    mr: &MergeRequest,
    remote: &str,
    cancel: &AtomicBool,
) -> Result<(String, String), GitError> {
    let head_local = local_ref(mr);
    let target_local = format!("{head_local}-target");
    let head_spec = head_refspec(mr.provider, mr.number, &head_local);
    let target_spec = format!("+refs/heads/{}:{target_local}", mr.target_branch);
    cli::run(
        Some(repo),
        &[
            "fetch",
            "--no-tags",
            "--quiet",
            remote,
            &head_spec,
            &target_spec,
        ],
        cancel,
        FETCH_TIMEOUT,
    )?;
    Ok((
        rev_parse(repo, &head_local)?,
        rev_parse(repo, &target_local)?,
    ))
}

fn count(repo: &Path, range: &str) -> Result<u64, GitError> {
    let out = cli::run_text(repo, &["rev-list", "--count", range])?;
    out.trim()
        .parse()
        .map_err(|_| GitError::Parse(format!("rev-list --count: {}", out.trim())))
}

/// `merge-base`, `rev-list --count` dua arah, `merge-tree --write-tree`.
pub fn merge_facts(repo: &Path, head_sha: &str, target_sha: &str) -> Result<MergeFacts, GitError> {
    let merge_base = cli::run_text(repo, &["merge-base", head_sha, target_sha])?
        .trim()
        .to_string();
    let behind = count(repo, &format!("{head_sha}..{target_sha}"))?;
    let ahead = count(repo, &format!("{target_sha}..{head_sha}"))?;
    let (out, code) = cli::run_with_codes(
        Some(repo),
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            target_sha,
            head_sha,
        ],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
        &[0, 1, 128, 129],
    )?;
    let conflicts = conflicts_from(parse_merge_tree(&String::from_utf8_lossy(&out), code));
    Ok(MergeFacts {
        head_sha: head_sha.to_string(),
        target_sha: target_sha.to_string(),
        merge_base,
        behind,
        ahead,
        conflicts,
    })
}

/// Isi file pada `sha` (`git show sha:path`); `Ok(None)` bila file tidak ada
/// di revisi itu.
pub fn file_at(repo: &Path, sha: &str, path: &str) -> Result<Option<String>, GitError> {
    let spec = format!("{sha}:{path}");
    let (_, code) = cli::run_with_codes(
        Some(repo),
        &["cat-file", "-e", &spec],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
        &[0, 1, 128],
    )?;
    if code != 0 {
        return Ok(None);
    }
    let out = cli::run(
        Some(repo),
        &["cat-file", "-p", &spec],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
    )?;
    Ok(Some(String::from_utf8_lossy(&out).into_owned()))
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Folder worktree review:
/// `<data_dir>/review_worktrees/<provider>-<owner>-<name>-<number>`
/// (karakter selain `[A-Za-z0-9._-]` jadi `_`).
pub fn worktree_dir(data_dir: &Path, mr: &MergeRequest) -> PathBuf {
    let repo = mr
        .repo_full_name
        .split('/')
        .map(sanitize)
        .collect::<Vec<_>>()
        .join("-");
    data_dir.join("review_worktrees").join(format!(
        "{}-{repo}-{}",
        provider_slug(mr.provider),
        mr.number
    ))
}

/// Folder induk worktree review: di folder temp sistem, bukan di folder data
/// Tabular (yang berisi `connections.db` dan cadangan secret).
pub fn review_worktree_base() -> PathBuf {
    std::env::temp_dir().join("tabular-review-worktrees")
}

/// Worktree satu proses review: [`worktree_dir`] + nomor run, supaya review
/// baru tidak memakai folder yang masih dihapus oleh review sebelumnya.
pub fn run_worktree_dir(base: &Path, mr: &MergeRequest, run: u64) -> PathBuf {
    let dir = worktree_dir(base, mr);
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    base.join(format!("{name}-{run}"))
}

/// File/folder instruksi dan konfigurasi agen yang tidak boleh ikut terbaca
/// dari kode MR (hook, izin, MCP, instruksi yang bisa disusupkan penulis MR).
const AGENT_FILES: &[&str] = &[
    ".claude",
    ".gemini",
    ".cursor",
    ".agent",
    ".agents",
    ".mcp.json",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    "GEMINI.md",
];

/// Hapus file instruksi/konfigurasi agen di root worktree review.
pub fn strip_agent_files(dest: &Path) {
    for name in AGENT_FILES {
        let p = dest.join(name);
        let res = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else if p.exists() {
            std::fs::remove_file(&p)
        } else {
            continue;
        };
        if let Err(e) = res {
            log::warn!(
                "[GIT] cannot remove {} from review checkout: {e}",
                p.display()
            );
        }
    }
}

/// Hapus sisa worktree review (mis. aplikasi ditutup di tengah review).
/// Catatan `.git/worktrees` di repository dibersihkan `git worktree prune`
/// berikutnya.
pub fn sweep_review_worktrees(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir()
            && let Err(err) = std::fs::remove_dir_all(&p)
        {
            log::warn!(
                "[GIT] cannot remove leftover review checkout {}: {err}",
                p.display()
            );
        }
    }
}

/// `git worktree add --detach <dest> <sha>`; `dest` dihapus dulu bila sudah
/// ada.
pub fn add_worktree(repo: &Path, sha: &str, dest: &Path) -> Result<(), GitError> {
    if dest.exists() {
        remove_worktree(repo, dest);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let dest_s = dest.to_string_lossy();
    cli::run_text(
        repo,
        &["worktree", "add", "--detach", "--quiet", &dest_s, sha],
    )?;
    Ok(())
}

/// `git worktree remove --force <dest>`, lalu `remove_dir_all` bila masih ada;
/// tidak gagal bila sudah hilang.
pub fn remove_worktree(repo: &Path, dest: &Path) {
    let dest_s = dest.to_string_lossy();
    if dest.exists()
        && let Err(e) = cli::run_text(repo, &["worktree", "remove", "--force", &dest_s])
    {
        log::warn!("[GIT] worktree remove {dest_s}: {e}");
    }
    if dest.exists()
        && let Err(e) = std::fs::remove_dir_all(dest)
    {
        log::warn!("[GIT] remove {dest_s}: {e}");
    }
    let _ = cli::run_text(repo, &["worktree", "prune"]);
}

/// Buat/pindahkan branch lokal `review/<number>` ke head MR dan checkout
/// (gagal bila working tree kotor: pesan git diteruskan).
pub fn checkout_head(repo: &Path, mr: &MergeRequest, head_sha: &str) -> Result<String, GitError> {
    let branch = format!("review/{}", mr.number);
    cli::run_text(repo, &["checkout", "-B", &branch, head_sha])?;
    Ok(branch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_agent_files_removes_instruction_files() {
        let d = unique("strip");
        for f in [
            "CLAUDE.md",
            "AGENTS.md",
            "GEMINI.md",
            ".mcp.json",
            "src/a.rs",
        ] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(&p, "x").expect("write");
        }
        for dir in [".claude", ".gemini", ".cursor"] {
            std::fs::create_dir_all(d.join(dir)).expect("mkdir");
            std::fs::write(d.join(dir).join("settings.json"), "{}").expect("write");
        }
        strip_agent_files(&d);
        let mut left: Vec<String> = std::fs::read_dir(&d)
            .expect("read")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(left, vec!["src".to_string()]);
        assert!(d.join("src/a.rs").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn run_worktree_dir_is_unique_per_run() {
        let m = mr(Provider::GitHub, "org/app", 5);
        let a = run_worktree_dir(Path::new("/b"), &m, 1);
        let b = run_worktree_dir(Path::new("/b"), &m, 2);
        assert_ne!(a, b);
        assert!(a.starts_with("/b"), "{a:?}");
        assert!(a.to_string_lossy().contains("github-org-app-5"), "{a:?}");
    }

    #[test]
    fn sweep_removes_leftover_review_worktrees() {
        let base = unique("sweep");
        std::fs::create_dir_all(base.join("github-org-app-5-1/src")).expect("mkdir");
        std::fs::write(base.join("github-org-app-5-1/src/a.rs"), "x").expect("write");
        sweep_review_worktrees(&base);
        assert!(!base.join("github-org-app-5-1").exists());
        // folder yang tidak ada: tidak panik
        sweep_review_worktrees(&base.join("missing"));
        let _ = std::fs::remove_dir_all(&base);
    }
    use crate::agent::harness;
    use crate::git::refs::RemoteInfo;
    use crate::git::review::types::{MergeRequest, MrState, Provider};
    use std::path::PathBuf;

    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn unique(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tabular-review-local-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        cli::run_text(dir, args).expect("git").trim().to_string()
    }

    fn temp_repo(tag: &str) -> Option<TempRepo> {
        harness::resolve_binary("git")?;
        let dir = unique(tag);
        std::fs::create_dir_all(&dir).expect("mkdir");
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.email", "t@example.com"]);
        git(&dir, &["config", "user.name", "Tester"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        Some(TempRepo(dir))
    }

    fn commit_file(dir: &Path, content: &str, msg: &str) -> String {
        std::fs::write(dir.join("file.txt"), content).expect("write");
        git(dir, &["add", "file.txt"]);
        git(dir, &["commit", "-q", "-m", msg]);
        git(dir, &["rev-parse", "HEAD"])
    }

    pub(crate) fn mr(provider: Provider, repo: &str, number: u64) -> MergeRequest {
        MergeRequest {
            id: 1,
            number,
            title: "t".into(),
            description: String::new(),
            author: "a".into(),
            source_branch: "feat".into(),
            target_branch: "main".into(),
            state: MrState::Open,
            url: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            provider,
            repo_full_name: repo.into(),
            labels: vec![],
            reviewers: vec![],
            comment_count: 0,
            additions: 0,
            deletions: 0,
            changed_files_count: 0,
            is_draft: false,
            gitlab_project_id: None,
            head_sha: None,
        }
    }

    fn remote(name: &str, url: &str) -> RemoteInfo {
        RemoteInfo {
            name: name.into(),
            fetch_url: url.into(),
            push_url: url.into(),
        }
    }

    #[test]
    fn refspecs_per_provider() {
        assert_eq!(
            head_refspec(Provider::GitHub, 12, "refs/tabular/review/github/12"),
            "+refs/pull/12/head:refs/tabular/review/github/12"
        );
        assert_eq!(
            head_refspec(Provider::GitLab, 7, "r"),
            "+refs/merge-requests/7/head:r"
        );
        assert_eq!(
            local_ref(&mr(Provider::GitHub, "org/app", 12)),
            "refs/tabular/review/github/12"
        );
    }

    #[test]
    fn remote_matched_by_repo_key() {
        let remotes = vec![
            remote("origin", "git@github.com:org/app.git"),
            remote("upstream", "https://github.com/other/app"),
        ];
        assert_eq!(
            remote_for(&remotes, "github.com/org/app"),
            Some("origin".to_string())
        );
        assert_eq!(remote_for(&remotes, "gitlab.com/x/y"), None);
    }

    #[test]
    fn parse_merge_tree_output() {
        assert_eq!(parse_merge_tree("abc\n", 0), Ok(vec![]));
        assert_eq!(
            parse_merge_tree("abc\nsrc/a.rs\nsrc/b.rs\n\nAuto-merging...", 1),
            Ok(vec!["src/a.rs".to_string(), "src/b.rs".to_string()])
        );
        assert_eq!(parse_merge_tree("fatal: unknown option", 129), Err(()));
    }

    #[test]
    fn merge_facts_unknown_conflicts_when_merge_tree_unsupported() {
        assert_eq!(
            parse_merge_tree("error: unknown option `write-tree'", 129),
            Err(())
        );
        assert_eq!(conflicts_from(Err(())), None);
        assert_eq!(
            conflicts_from(Ok(vec!["a".into()])),
            Some(vec!["a".to_string()])
        );
        assert_eq!(conflicts_from(Ok(vec![])), Some(vec![]));
    }

    #[test]
    fn facts_behind_ahead_and_conflict_in_temp_repo() {
        let Some(repo) = temp_repo("facts") else {
            return;
        };
        let dir = &repo.0;
        let a = commit_file(dir, "base\n", "A");
        git(dir, &["checkout", "-q", "-b", "feat"]);
        let b = commit_file(dir, "feature\n", "B");
        git(dir, &["checkout", "-q", "main"]);
        let c = commit_file(dir, "main change\n", "C");
        let facts = merge_facts(dir, &b, &c).expect("facts");
        assert_eq!(facts.behind, 1);
        assert_eq!(facts.ahead, 1);
        assert_eq!(facts.merge_base, a);
        assert_eq!(facts.head_sha, b);
        assert_eq!(facts.target_sha, c);
        if let Some(files) = facts.conflicts {
            assert_eq!(files, vec!["file.txt".to_string()]);
        }
    }

    #[test]
    fn file_at_returns_none_for_missing_path() {
        let Some(repo) = temp_repo("fileat") else {
            return;
        };
        let sha = commit_file(&repo.0, "hello\n", "A");
        assert_eq!(file_at(&repo.0, &sha, "nope.txt").expect("ok"), None);
        assert_eq!(
            file_at(&repo.0, &sha, "file.txt").expect("ok"),
            Some("hello\n".to_string())
        );
    }

    #[test]
    fn worktree_add_and_remove() {
        let Some(repo) = temp_repo("wt") else {
            return;
        };
        let sha = commit_file(&repo.0, "hello\n", "A");
        let dest = unique("wt-dest");
        add_worktree(&repo.0, &sha, &dest).expect("add");
        assert!(dest.join("file.txt").exists());
        remove_worktree(&repo.0, &dest);
        assert!(!dest.exists());
        remove_worktree(&repo.0, &dest);
    }

    #[test]
    fn worktree_cleanup_on_cancel() {
        let Some(repo) = temp_repo("wt-cancel") else {
            return;
        };
        let sha = commit_file(&repo.0, "hello\n", "A");
        // Dibatalkan sebelum worktree sempat dibuat: hapus tidak boleh panik.
        let never = unique("wt-never");
        remove_worktree(&repo.0, &never);
        assert!(!never.exists());
        let dest = unique("wt-cancel-dest");
        add_worktree(&repo.0, &sha, &dest).expect("add");
        remove_worktree(&repo.0, &dest);
        remove_worktree(&repo.0, &dest);
        assert!(!dest.exists());
        let list = git(&repo.0, &["worktree", "list", "--porcelain"]);
        assert!(!list.contains("wt-cancel-dest"), "{list}");
    }

    #[test]
    fn worktree_dir_is_sanitized() {
        let d = worktree_dir(Path::new("/d"), &mr(Provider::GitHub, "org/app", 5));
        assert!(d.ends_with("review_worktrees/github-org-app-5"), "{d:?}");
        let d = worktree_dir(
            Path::new("/d"),
            &mr(Provider::GitLab, "grp/sub team/app", 5),
        );
        assert!(
            d.ends_with("review_worktrees/gitlab-grp-sub_team-app-5"),
            "{d:?}"
        );
    }
}
