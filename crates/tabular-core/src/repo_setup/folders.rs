//! Memetakan folder pilihan user (boleh banyak) ke daftar folder repository.
//! Folder yang berada di dalam repository dipakai apa adanya; folder lain
//! diperluas ke anak langsungnya yang merupakan repository git.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Hasil pemetaan pilihan user ke folder repository.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExpandedFolders {
    /// Folder repository (atau folder di dalamnya), urutan pilihan user, tanpa duplikat.
    pub repos: Vec<PathBuf>,
    /// Folder pilihan yang bukan repository dan tidak berisi repository anak.
    pub skipped: Vec<PathBuf>,
}

/// Petakan folder pilihan user ke folder repository.
///
/// Urutan aturan per folder: punya entri `.git` sendiri → dipakai; punya anak
/// langsung yang repository → anak-anak itu (urut nama, folder tersembunyi
/// dilewati, submodule repository luar tidak dihitung); berada di dalam repository → dipakai; selain itu dilewati.
/// Anak diperiksa sebelum induk agar repository dotfiles di home tidak
/// menelan folder seperti `~/Projects`.
pub fn expand_repo_folders(selected: &[PathBuf]) -> ExpandedFolders {
    let mut out = ExpandedFolders::default();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut push = |out: &mut ExpandedFolders, p: PathBuf| {
        let key = p.canonicalize().unwrap_or_else(|_| p.clone());
        if seen.insert(key) {
            out.repos.push(p);
        }
    };
    for dir in selected {
        if has_git_entry(dir) {
            push(&mut out, dir.clone());
            continue;
        }
        // Di dalam repository, anak dengan `.git` berupa file adalah submodule
        // (atau worktree) milik repository luar, bukan repository sendiri.
        let nested = dir.ancestors().skip(1).any(has_git_entry);
        let children = child_repos(dir, !nested);
        if !children.is_empty() {
            for c in children {
                push(&mut out, c);
            }
        } else if is_inside_repo(dir) {
            push(&mut out, dir.clone());
        } else {
            out.skipped.push(dir.clone());
        }
    }
    out
}

/// `true` bila `dir` atau salah satu induknya memuat entri `.git` (file atau direktori).
pub fn is_inside_repo(dir: &Path) -> bool {
    dir.ancestors().any(has_git_entry)
}

fn has_git_entry(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Anak langsung `dir` yang repository git, urut nama; folder tersembunyi
/// dilewati. `allow_git_file = false` hanya menerima `.git` berupa direktori.
fn child_repos(dir: &Path, allow_git_file: bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| {
            let git = p.join(".git");
            p.is_dir() && (git.is_dir() || (allow_git_file && git.exists()))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tabular-folders-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn repo(dir: &Path) {
        fs::create_dir_all(dir.join(".git")).unwrap();
    }

    #[test]
    fn folder_inside_repo_is_the_repo() {
        let root = scratch("inside");
        repo(&root.join("repo"));
        fs::create_dir_all(root.join("repo/backend/sub")).unwrap();
        repo(&root.join("repo/backend/sub/nested"));
        let out = expand_repo_folders(&[root.join("repo/backend")]);
        assert_eq!(out.repos, vec![root.join("repo/backend")]);
        assert!(out.skipped.is_empty());
    }

    #[test]
    fn parent_expands_to_child_repos() {
        let root = scratch("parent");
        repo(&root.join("b"));
        repo(&root.join("a"));
        fs::create_dir_all(root.join("c")).unwrap();
        repo(&root.join(".hidden"));
        fs::write(root.join("file.txt"), "x").unwrap();
        let out = expand_repo_folders(std::slice::from_ref(&root));
        assert_eq!(out.repos, vec![root.join("a"), root.join("b")]);
        assert!(out.skipped.is_empty());
    }

    #[test]
    fn skips_folder_without_repos() {
        let root = scratch("empty");
        fs::create_dir_all(root.join("x")).unwrap();
        fs::create_dir_all(root.join("y")).unwrap();
        let out = expand_repo_folders(std::slice::from_ref(&root));
        assert!(out.repos.is_empty());
        assert_eq!(out.skipped, vec![root]);
    }

    #[test]
    fn dedupes_same_repo() {
        let root = scratch("dedupe");
        repo(&root.join("a"));
        let out = expand_repo_folders(&[root.clone(), root.join("a")]);
        assert_eq!(out.repos, vec![root.join("a")]);
    }

    #[test]
    fn submodules_under_repo_subfolder_stay_with_outer_repo() {
        let root = scratch("submodules");
        repo(&root.join("myapp"));
        for m in ["foo", "bar"] {
            fs::create_dir_all(root.join("myapp/libs").join(m)).unwrap();
            fs::write(
                root.join("myapp/libs").join(m).join(".git"),
                "gitdir: ../../.git/modules/x",
            )
            .unwrap();
        }
        let out = expand_repo_folders(&[root.join("myapp/libs")]);
        assert_eq!(out.repos, vec![root.join("myapp/libs")]);
    }

    #[test]
    fn git_file_counts_as_repo() {
        let root = scratch("gitfile");
        fs::create_dir_all(root.join("wt")).unwrap();
        fs::write(root.join("wt/.git"), "gitdir: /elsewhere").unwrap();
        let out = expand_repo_folders(std::slice::from_ref(&root));
        assert_eq!(out.repos, vec![root.join("wt")]);
        assert!(is_inside_repo(&root.join("wt")));
    }
}
