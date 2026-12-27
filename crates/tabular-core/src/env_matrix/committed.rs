//! File `.env` yang dilacak git (`git ls-files`), bukan yang di-ignore:
//! file yang pernah di-commit tetap ditandai walaupun `.gitignore` kemudian
//! menyebutnya. Menjalankan proses git: panggil dari thread latar.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Path absolut dari `rels` (relatif terhadap `repo`) yang dilacak git.
/// Repo yang bukan repository git (atau git tidak ada) menghasilkan set
/// kosong dan pesan untuk log.
pub fn tracked_files(repo: &Path, rels: &[String]) -> Result<HashSet<PathBuf>, String> {
    if rels.is_empty() {
        return Ok(HashSet::new());
    }
    let mut args: Vec<&str> = vec!["ls-files", "-z", "--"];
    args.extend(rels.iter().map(String::as_str));
    let out = crate::git::cli::run_text(repo, &args).map_err(|e| e.to_string())?;
    Ok(out
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(|rel| repo.join(rel))
        .collect())
}

/// Gabungan [`tracked_files`] untuk beberapa repository; kegagalan per repo
/// dicatat dan dilewati.
pub fn tracked_in_repos(per_repo: &[(PathBuf, Vec<String>)]) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    for (repo, rels) in per_repo {
        match tracked_files(repo, rels) {
            Ok(set) => out.extend(set),
            Err(e) => log::debug!("[ENV_MATRIX] git ls-files in {}: {e}", repo.display()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) -> bool {
        crate::git::cli::run_text(dir, args).is_ok()
    }

    #[test]
    fn committed_env_is_flagged_even_when_ignored_later() {
        let dir = super::super::TestDir::new();
        if !git(dir.path(), &["init", "-q"]) {
            // git tidak terpasang di mesin tes: tidak ada yang bisa diperiksa.
            return;
        }
        dir.write(".env", "TOKEN=x\n");
        dir.write(".env.local", "TOKEN=y\n");
        assert!(git(dir.path(), &["add", ".env"]));
        // `.gitignore` ditambahkan setelahnya; `.env` tetap dilacak.
        dir.write(".gitignore", ".env\n.env.local\n");
        let rels = vec![".env".to_string(), ".env.local".to_string()];
        let tracked = tracked_files(dir.path(), &rels).expect("ls-files");
        assert_eq!(tracked, HashSet::from([dir.path().join(".env")]));
    }

    #[test]
    fn non_repo_gives_an_error_not_a_panic() {
        let dir = super::super::TestDir::new();
        dir.write(".env", "A=1\n");
        let set = tracked_in_repos(&[(dir.path().to_path_buf(), vec![".env".into()])]);
        assert!(set.is_empty());
    }
}
