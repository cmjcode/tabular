//! Reflog: riwayat ke mana HEAD (atau sebuah branch) pernah menunjuk.
//! Dipakai untuk memulihkan commit yang "hilang" setelah reset, rebase atau
//! branch yang terhapus.

use std::path::Path;

use super::{GitError, cli};

/// Satu entri reflog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    pub hash: String,
    /// Selector, mis. `HEAD@{3}`.
    pub selector: String,
    /// Keterangan git, mis. `checkout: moving from a to b`.
    pub action: String,
    /// Unix timestamp committer.
    pub time: i64,
}

impl ReflogEntry {
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

/// Jumlah entri per halaman.
pub const PAGE: usize = 200;

const FORMAT: &str = "--format=%H%x1f%gd%x1f%gs%x1f%ct%x1e";

/// `limit` entri terbaru reflog `refname`. Repository tanpa commit (belum ada
/// reflog) menghasilkan daftar kosong, bukan galat.
pub fn list(repo: &Path, refname: &str, limit: usize) -> Result<Vec<ReflogEntry>, GitError> {
    if refname.trim().is_empty() || refname.starts_with('-') {
        return Err(GitError::Parse(format!("invalid ref name \"{refname}\"")));
    }
    let n = format!("-n{}", limit.max(1));
    match cli::run_text(repo, &["reflog", "show", FORMAT, &n, refname, "--"]) {
        Ok(raw) => Ok(parse(&raw)),
        Err(GitError::Command { detail, .. })
            if detail.contains("does not have any commits")
                || detail.contains("unknown revision")
                || detail.contains("bad revision") =>
        {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

pub fn parse(raw: &str) -> Vec<ReflogEntry> {
    raw.split('\u{1e}')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            let f: Vec<&str> = rec.split('\u{1f}').collect();
            if f.len() < 4 || f[0].len() < 7 {
                return None;
            }
            Some(ReflogEntry {
                hash: f[0].to_string(),
                selector: f[1].to_string(),
                action: f[2].to_string(),
                time: f[3].trim().parse().unwrap_or(0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::{commit_file, git, temp_repo};

    #[test]
    fn parse_reflog_fixture() {
        let raw = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\u{1f}HEAD@{0}\u{1f}reset: moving to HEAD~1\u{1f}1700000100\u{1e}\n\
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\u{1f}HEAD@{1}\u{1f}commit: second\u{1f}1700000000\u{1e}\n";
        let e = parse(raw);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].selector, "HEAD@{0}");
        assert_eq!(e[0].action, "reset: moving to HEAD~1");
        assert_eq!(e[0].time, 1_700_000_100);
        assert_eq!(e[1].short(), "bbbbbbb");
        assert!(parse("").is_empty());
    }

    #[test]
    fn reflog_real_repo() {
        let Some(repo) = temp_repo("reflog") else {
            return;
        };
        let r = &repo.0;
        assert!(list(r, "HEAD", PAGE).unwrap().is_empty(), "no commits yet");
        commit_file(r, "a.txt", "a\n", "first");
        git(r, &["checkout", "-q", "-b", "x"]);
        let lost = commit_file(r, "b.txt", "b\n", "second");
        git(r, &["reset", "-q", "--hard", "HEAD~1"]);
        let e = list(r, "HEAD", PAGE).unwrap();
        assert!(e[0].action.starts_with("reset: moving to"), "{:?}", e[0]);
        assert!(
            e.iter().any(|x| x.hash == lost),
            "lost commit is in the reflog"
        );
        assert!(list(r, "-x", 1).is_err());
    }
}
