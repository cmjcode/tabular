//! Daftar dan operasi stash.

use std::path::Path;

use super::{GitError, cli};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashInfo {
    pub hash: String,
    /// Commit dasar (parent pertama stash).
    pub base: String,
    /// Selector, mis. `stash@{0}`.
    pub selector: String,
    pub time: i64,
    pub author: String,
    pub email: String,
    pub message: String,
}

const FORMAT: &str = "--format=%H%x1f%P%x1f%gd%x1f%at%x1f%an%x1f%ae%x1f%s%x1e";

pub fn list(repo: &Path) -> Result<Vec<StashInfo>, GitError> {
    Ok(parse(&cli::run_text(repo, &["stash", "list", FORMAT])?))
}

pub fn parse(raw: &str) -> Vec<StashInfo> {
    raw.split('\u{1e}')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            let f: Vec<&str> = rec.split('\u{1f}').collect();
            if f.len() < 7 {
                return None;
            }
            Some(StashInfo {
                hash: f[0].to_string(),
                base: f[1]
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                selector: f[2].to_string(),
                time: f[3].trim().parse().unwrap_or(0),
                author: f[4].to_string(),
                email: f[5].to_string(),
                message: f[6].trim_end().to_string(),
            })
        })
        .collect()
}

fn check_selector(selector: &str) -> Result<(), GitError> {
    if selector.starts_with("stash@{") && selector.ends_with('}') {
        Ok(())
    } else {
        Err(GitError::Parse(format!(
            "invalid stash selector {selector}"
        )))
    }
}

/// Simpan perubahan ke stash baru.
pub fn push(repo: &Path, message: &str, include_untracked: bool) -> Result<(), GitError> {
    let mut args = vec!["stash", "push"];
    if include_untracked {
        args.push("--include-untracked");
    }
    if !message.trim().is_empty() {
        args.push("-m");
        args.push(message);
    }
    cli::run_text(repo, &args).map(|_| ())
}

/// Pesan bila git terlalu lama untuk `stash push --staged`.
pub const STAGED_NEEDS: &str = "Stashing only staged changes needs git 2.35 or newer";

/// Ganti pesan "unknown option `staged'" dari git lama dengan pesan yang
/// bisa dibaca user.
pub fn map_stash_error(e: GitError) -> GitError {
    match e {
        GitError::Command { detail, .. }
            if detail.contains("unknown option") && detail.contains("staged") =>
        {
            GitError::Command {
                action: "stash".to_string(),
                detail: STAGED_NEEDS.to_string(),
            }
        }
        other => other,
    }
}

/// Stash hanya file `paths` (`stash push [-u] [-m msg] -- paths`).
pub fn push_paths(
    repo: &Path,
    message: &str,
    paths: &[String],
    include_untracked: bool,
) -> Result<(), GitError> {
    if paths.is_empty() {
        return Err(GitError::Parse(
            "Choose at least one file to stash".to_string(),
        ));
    }
    let mut args = vec!["stash", "push"];
    if include_untracked {
        args.push("--include-untracked");
    }
    if !message.trim().is_empty() {
        args.push("-m");
        args.push(message);
    }
    // Path selalu sesudah `--`, jadi nama yang diawali `-` tidak dibaca
    // sebagai opsi.
    args.push("--");
    args.extend(paths.iter().map(String::as_str));
    cli::run_text(repo, &args).map(|_| ())
}

/// Stash hanya perubahan yang sudah di-stage (`stash push --staged`, git ≥ 2.35).
pub fn push_staged(repo: &Path, message: &str) -> Result<(), GitError> {
    let mut args = vec!["stash", "push", "--staged"];
    if !message.trim().is_empty() {
        args.push("-m");
        args.push(message);
    }
    cli::run_text(repo, &args)
        .map(|_| ())
        .map_err(map_stash_error)
}

/// File tracked yang berubah di stash, dibanding commit dasarnya.
pub fn files(repo: &Path, s: &StashInfo) -> Result<Vec<crate::git::history::FileStat>, GitError> {
    crate::git::history::range_files(
        repo,
        &crate::git::history::DiffRange::Commit {
            hash: s.hash.clone(),
            parent: Some(s.base.clone()),
        },
    )
}

/// Buang semua stash (`stash clear`, tidak bisa dibatalkan dari UI).
pub fn clear(repo: &Path) -> Result<(), GitError> {
    cli::run_text(repo, &["stash", "clear"]).map(|_| ())
}

/// Pesan bila posisi `stash@{n}` sudah menunjuk stash lain (atau hilang)
/// sejak daftar dimuat.
pub const STASH_CHANGED: &str = "The stash list changed. Reload and try again.";

/// Pastikan `selector` masih menunjuk stash dengan hash `expected_hash`.
/// Posisi `stash@{n}` bergeser setiap ada stash baru, jadi tanpa cek ini
/// Drop/Pop bisa mengenai stash yang salah.
fn check_stash(repo: &Path, selector: &str, expected_hash: &str) -> Result<(), GitError> {
    check_selector(selector)?;
    // `--verify --quiet` keluar 1 (atau 128 di git lama) bila stash tidak ada.
    let (out, code) = cli::run_with_codes(
        Some(repo),
        &["rev-parse", "--verify", "--quiet", selector],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
        &[0, 1, 128],
    )?;
    let got = String::from_utf8_lossy(&out);
    if code == 0 && !expected_hash.is_empty() && got.trim() == expected_hash {
        Ok(())
    } else {
        Err(GitError::Command {
            action: "stash".to_string(),
            detail: STASH_CHANGED.to_string(),
        })
    }
}

/// `expected_hash` = [`StashInfo::hash`] dari daftar yang dilihat user.
pub fn apply(
    repo: &Path,
    selector: &str,
    expected_hash: &str,
    reinstate_index: bool,
) -> Result<(), GitError> {
    check_stash(repo, selector, expected_hash)?;
    let mut args = vec!["stash", "apply"];
    if reinstate_index {
        args.push("--index");
    }
    args.push(selector);
    cli::run_text(repo, &args).map(|_| ())
}

pub fn pop(
    repo: &Path,
    selector: &str,
    expected_hash: &str,
    reinstate_index: bool,
) -> Result<(), GitError> {
    check_stash(repo, selector, expected_hash)?;
    let mut args = vec!["stash", "pop"];
    if reinstate_index {
        args.push("--index");
    }
    args.push(selector);
    cli::run_text(repo, &args).map(|_| ())
}

/// Buang stash (tidak bisa dibatalkan dari UI).
pub fn drop(repo: &Path, selector: &str, expected_hash: &str) -> Result<(), GitError> {
    check_stash(repo, selector, expected_hash)?;
    cli::run_text(repo, &["stash", "drop", selector]).map(|_| ())
}

/// Buat branch baru dari stash lalu hapus stash-nya.
pub fn branch(
    repo: &Path,
    name: &str,
    selector: &str,
    expected_hash: &str,
) -> Result<(), GitError> {
    check_stash(repo, selector, expected_hash)?;
    cli::run_text(repo, &["stash", "branch", name, selector]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stash_records() {
        let s = parse(
            "s1\u{1f}base1 idx1\u{1f}stash@{0}\u{1f}100\u{1f}Ann\u{1f}a@x\u{1f}WIP on main: x\u{1e}\n",
        );
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].base, "base1");
        assert_eq!(s[0].selector, "stash@{0}");
        assert!(check_selector("stash@{3}").is_ok());
        assert!(check_selector("--all").is_err());
    }

    use crate::git::test_support::{commit_file, git, temp_repo};

    /// Versi git (mayor, minor) di mesin tes.
    fn git_version(r: &Path) -> (u32, u32) {
        let out = git(r, &["--version"]);
        let v = out.split_whitespace().nth(2).unwrap_or("0.0");
        let mut it = v.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (it.next().unwrap_or(0), it.next().unwrap_or(0))
    }

    fn modified(r: &Path) -> String {
        git(r, &["status", "--porcelain"])
    }

    #[test]
    fn stash_selected_file_only() {
        let Some(repo) = temp_repo("stash-paths") else {
            return;
        };
        let r = &repo.0;
        commit_file(r, "a.txt", "a\n", "a");
        commit_file(r, "b.txt", "b\n", "b");
        std::fs::write(r.join("a.txt"), "a2\n").unwrap();
        std::fs::write(r.join("b.txt"), "b2\n").unwrap();
        push_paths(r, "only a", &["a.txt".to_string()], false).unwrap();
        let st = modified(r);
        assert!(!st.contains("a.txt"), "{st}");
        assert!(st.contains("b.txt"), "{st}");
        let list = list(r).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].message.contains("only a"));
        assert!(push_paths(r, "", &[], false).is_err());
    }

    #[test]
    fn stash_staged_only() {
        let Some(repo) = temp_repo("stash-staged") else {
            return;
        };
        let r = &repo.0;
        if git_version(r) < (2, 35) {
            return;
        }
        commit_file(r, "a.txt", "a\n", "a");
        commit_file(r, "b.txt", "b\n", "b");
        std::fs::write(r.join("a.txt"), "a2\n").unwrap();
        std::fs::write(r.join("b.txt"), "b2\n").unwrap();
        git(r, &["add", "a.txt"]);
        push_staged(r, "staged").unwrap();
        let st = modified(r);
        assert!(st.contains("b.txt"), "{st}");
        assert!(!st.contains("a.txt"), "{st}");
        let s = &list(r).unwrap()[0];
        let changed = files(r, s).unwrap();
        assert!(changed.iter().any(|f| f.change.path == "a.txt"));
    }

    #[test]
    fn staged_stash_error_is_mapped() {
        let e = map_stash_error(GitError::Command {
            action: "stash".into(),
            detail: "error: unknown option `staged'\nusage: git stash ...".into(),
        });
        assert!(e.to_string().contains(STAGED_NEEDS), "{e}");
        let other = map_stash_error(GitError::Command {
            action: "stash".into(),
            detail: "No local changes to save".into(),
        });
        assert!(other.to_string().contains("No local changes"));
    }

    #[test]
    fn stale_selector_is_refused() {
        let Some(repo) = temp_repo("stash-stale") else {
            return;
        };
        let r = &repo.0;
        commit_file(r, "a.txt", "a\n", "a");
        std::fs::write(r.join("a.txt"), "first\n").unwrap();
        push(r, "first", false).unwrap();
        let seen = list(r).unwrap();
        assert_eq!(seen.len(), 1);
        // Stash baru menggeser "first" ke stash@{1}.
        std::fs::write(r.join("a.txt"), "second\n").unwrap();
        push(r, "second", false).unwrap();
        for res in [
            drop(r, &seen[0].selector, &seen[0].hash),
            pop(r, &seen[0].selector, &seen[0].hash, false),
            apply(r, &seen[0].selector, &seen[0].hash, false),
        ] {
            match res {
                Err(GitError::Command { detail, .. }) => assert_eq!(detail, STASH_CHANGED),
                o => panic!("{o:?}"),
            }
        }
        let now = list(r).unwrap();
        assert_eq!(now.len(), 2);
        assert!(now[0].message.contains("second"));
        // Stash yang hilang juga ditolak.
        assert!(drop(r, "stash@{9}", &seen[0].hash).is_err());
        assert!(drop(r, &now[0].selector, "").is_err());
        // Hash yang cocok tetap jalan.
        drop(r, &now[1].selector, &now[1].hash).unwrap();
        let left = list(r).unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].message.contains("second"));
    }

    #[test]
    fn stash_files_lists_tracked_changes() {
        let Some(repo) = temp_repo("stash-files") else {
            return;
        };
        let r = &repo.0;
        commit_file(r, "a.txt", "a\n", "a");
        std::fs::write(r.join("a.txt"), "a2\n").unwrap();
        push(r, "wip", false).unwrap();
        let s = &list(r).unwrap()[0];
        let changed = files(r, s).unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].change.path, "a.txt");
        clear(r).unwrap();
        assert!(list(r).unwrap().is_empty());
    }
}
