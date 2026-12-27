//! Worktree: beberapa working tree untuk satu repository
//! (`git worktree list/add/remove/prune`).

use std::path::{Path, PathBuf};

use super::{GitError, cli};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub head: Option<String>,
    /// Nama branch tanpa `refs/heads/`.
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    /// Alasan dikunci (`""` bila dikunci tanpa alasan).
    pub locked: Option<String>,
    /// Alasan bisa di-prune (folder sudah tidak ada, dsb.).
    pub prunable: Option<String>,
    /// Entri pertama = worktree utama.
    pub is_main: bool,
}

impl WorktreeInfo {
    fn new(path: &str, is_main: bool) -> Self {
        Self {
            path: PathBuf::from(path),
            head: None,
            branch: None,
            detached: false,
            bare: false,
            locked: None,
            prunable: None,
            is_main,
        }
    }

    /// Label untuk UI: branch, atau `detached @ abc1234`.
    pub fn label(&self) -> String {
        match (&self.branch, &self.head) {
            (Some(b), _) => b.clone(),
            (None, Some(h)) => format!("detached @ {}", &h[..h.len().min(7)]),
            (None, None) if self.bare => "(bare)".to_string(),
            (None, None) => "(unknown)".to_string(),
        }
    }
}

/// Parse `git worktree list --porcelain`. Entri dipisah baris kosong.
pub fn parse_porcelain(raw: &str) -> Vec<WorktreeInfo> {
    let mut out: Vec<WorktreeInfo> = Vec::new();
    let mut cur: Option<WorktreeInfo> = None;
    for line in raw.lines() {
        if line.trim().is_empty() {
            if let Some(w) = cur.take() {
                out.push(w);
            }
            continue;
        }
        let (word, rest) = match line.split_once(' ') {
            Some((w, r)) => (w, Some(r)),
            None => (line, None),
        };
        if word == "worktree" {
            if let Some(w) = cur.take() {
                out.push(w);
            }
            let is_main = out.is_empty();
            cur = Some(WorktreeInfo::new(rest.unwrap_or_default(), is_main));
            continue;
        }
        let Some(w) = cur.as_mut() else {
            continue;
        };
        match word {
            "HEAD" => w.head = rest.map(str::to_string),
            "branch" => {
                w.branch = rest.map(|b| b.strip_prefix("refs/heads/").unwrap_or(b).to_string())
            }
            "detached" => w.detached = true,
            "bare" => w.bare = true,
            "locked" => w.locked = Some(rest.unwrap_or_default().to_string()),
            "prunable" => w.prunable = Some(rest.unwrap_or_default().to_string()),
            _ => {}
        }
    }
    if let Some(w) = cur {
        out.push(w);
    }
    out
}

pub fn list(repo: &Path) -> Result<Vec<WorktreeInfo>, GitError> {
    Ok(parse_porcelain(&cli::run_text(
        repo,
        &["worktree", "list", "--porcelain"],
    )?))
}

/// Isi worktree baru.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeTarget {
    /// Branch baru `name` dari `start`.
    NewBranch { name: String, start: String },
    /// Branch yang sudah ada (belum di-checkout di worktree lain).
    Existing { branch: String },
    /// HEAD detached di `commit`.
    Detached { commit: String },
}

fn check_arg(what: &str, v: &str) -> Result<(), GitError> {
    if v.trim().is_empty() || v.starts_with('-') || v.contains(char::is_whitespace) {
        return Err(GitError::Parse(format!("invalid {what} \"{v}\"")));
    }
    Ok(())
}

fn path_arg(p: &Path) -> Result<String, GitError> {
    let s = p
        .to_str()
        .ok_or_else(|| GitError::Parse(format!("unsupported path {}", p.display())))?;
    if s.is_empty() || s.starts_with('-') {
        return Err(GitError::Parse(format!("invalid worktree path \"{s}\"")));
    }
    Ok(s.to_string())
}

/// Tambah worktree di `path`. Path yang sudah ada dan tidak kosong ditolak
/// sebelum git dipanggil; bila git gagal, folder hanya dihapus kalau dibuat
/// oleh panggilan ini.
pub fn add(repo: &Path, path: &Path, target: &WorktreeTarget) -> Result<(), GitError> {
    let path_s = path_arg(path)?;
    let existed = path.exists();
    if existed {
        let empty = std::fs::read_dir(path)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(GitError::Parse(format!(
                "{} already exists and is not empty",
                path.display()
            )));
        }
    }
    let mut args: Vec<&str> = vec!["worktree", "add"];
    match target {
        WorktreeTarget::NewBranch { name, start } => {
            check_arg("branch name", name)?;
            check_arg("start point", start)?;
            args.extend(["-b", name.as_str(), path_s.as_str(), start.as_str()]);
        }
        WorktreeTarget::Existing { branch } => {
            check_arg("branch name", branch)?;
            args.extend([path_s.as_str(), branch.as_str()]);
        }
        WorktreeTarget::Detached { commit } => {
            check_arg("commit", commit)?;
            args.extend(["--detach", path_s.as_str(), commit.as_str()]);
        }
    }
    let res = cli::run_text(repo, &args).map(|_| ());
    if res.is_err() && !existed && path.exists() {
        let _ = std::fs::remove_dir_all(path);
    }
    res
}

/// Hapus worktree; `force` juga bila ada perubahan belum di-commit.
pub fn remove(repo: &Path, path: &Path, force: bool) -> Result<(), GitError> {
    let path_s = path_arg(path)?;
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&path_s);
    cli::run_text(repo, &args).map(|_| ())
}

/// Buang catatan worktree yang foldernya sudah tidak ada.
pub fn prune(repo: &Path) -> Result<(), GitError> {
    cli::run_text(repo, &["worktree", "prune"]).map(|_| ())
}

/// `true` bila galat `remove` disebabkan perubahan di worktree (bisa
/// dipaksa dengan `--force`).
pub fn needs_force(e: &GitError) -> bool {
    let s = e.to_string();
    s.contains("contains modified or untracked files") || s.contains("use --force")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::{commit_file, git, temp_repo};

    #[test]
    fn parse_main_and_linked() {
        let raw = "worktree /src/app\nHEAD 1111111111111111111111111111111111111111\nbranch refs/heads/main\n\n\
worktree /src/app-feat\nHEAD 2222222222222222222222222222222222222222\nbranch refs/heads/feat/x\nlocked on usb\n\n\
worktree /src/app-tmp\nHEAD 3333333333333333333333333333333333333333\ndetached\n\n";
        let w = parse_porcelain(raw);
        assert_eq!(w.len(), 3);
        assert!(w[0].is_main && !w[1].is_main);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert_eq!(w[1].branch.as_deref(), Some("feat/x"));
        assert_eq!(w[1].locked.as_deref(), Some("on usb"));
        assert!(w[2].detached);
        assert_eq!(w[2].label(), "detached @ 3333333");
    }

    #[test]
    fn prunable_worktree_parsed() {
        let raw = "worktree /src/app\nHEAD 1111111111111111111111111111111111111111\nbranch refs/heads/main\n\n\
worktree /gone\nHEAD 2222222222222222222222222222222222222222\nbranch refs/heads/old\nprunable gitdir file points to non-existent location\n";
        let w = parse_porcelain(raw);
        assert_eq!(w.len(), 2);
        assert_eq!(
            w[1].prunable.as_deref(),
            Some("gitdir file points to non-existent location")
        );
        assert_eq!(w[1].path, PathBuf::from("/gone"));
    }

    fn sibling(r: &Path, name: &str) -> PathBuf {
        let base = r.file_name().map(|n| n.to_string_lossy().into_owned());
        r.with_file_name(format!("{}-{name}", base.unwrap_or_default()))
    }

    #[test]
    fn add_list_remove_roundtrip() {
        let Some(repo) = temp_repo("worktree") else {
            return;
        };
        let r = &repo.0;
        commit_file(r, "a.txt", "a\n", "first");
        let dest = sibling(r, "wt-feat");
        let target = WorktreeTarget::NewBranch {
            name: "feat".into(),
            start: "HEAD".into(),
        };
        add(r, &dest, &target).unwrap();
        let w = list(r).unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[1].branch.as_deref(), Some("feat"));
        remove(r, &dest, false).unwrap();
        assert_eq!(list(r).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[test]
    fn add_worktree_for_checked_out_branch_fails() {
        let Some(repo) = temp_repo("worktree-busy") else {
            return;
        };
        let r = &repo.0;
        commit_file(r, "a.txt", "a\n", "first");
        let current = git(r, &["branch", "--show-current"]).trim().to_string();
        let dest = sibling(r, "wt-busy");
        let err = add(
            r,
            &dest,
            &WorktreeTarget::Existing {
                branch: current.clone(),
            },
        )
        .expect_err("branch is checked out in the main worktree");
        assert!(err.to_string().contains("already"), "{err}");
        assert!(!dest.exists(), "no half-created folder is left");
    }

    #[test]
    fn refuses_non_empty_folder_and_dash_names() {
        let Some(repo) = temp_repo("worktree-guard") else {
            return;
        };
        let r = &repo.0;
        commit_file(r, "a.txt", "a\n", "first");
        let target = WorktreeTarget::Detached {
            commit: "HEAD".into(),
        };
        assert!(add(r, r, &target).is_err(), "the repo folder is not empty");
        let bad = WorktreeTarget::NewBranch {
            name: "-f".into(),
            start: "HEAD".into(),
        };
        assert!(add(r, &sibling(r, "x"), &bad).is_err());
    }
}
