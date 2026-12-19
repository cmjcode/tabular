//! Riwayat commit dan isi satu commit.

use std::path::Path;

use super::status::{ChangeKind, FileChange};
use super::{GitError, cli};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub email: String,
    /// Unix timestamp author.
    pub time: i64,
    pub parents: Vec<String>,
    /// Dekorasi ref, mis. `HEAD -> main, origin/main`.
    pub refs: String,
    pub subject: String,
}

/// Ukuran satu halaman riwayat.
pub const PAGE_SIZE: usize = 200;

pub(crate) const FORMAT: &str = "--format=%H%x1f%h%x1f%an%x1f%ae%x1f%at%x1f%P%x1f%D%x1f%s%x1e";

/// Satu halaman riwayat `rev` (default HEAD). Repository tanpa commit
/// menghasilkan daftar kosong.
pub fn page(
    repo: &Path,
    rev: Option<&str>,
    skip: usize,
    limit: usize,
) -> Result<Vec<CommitInfo>, GitError> {
    let n = format!("-n{limit}");
    let skip = format!("--skip={skip}");
    // `--date-order` menjamin parent tidak tampil sebelum child-nya (perlu
    // untuk graf), tanpa memisahkan cabang seperti `--topo-order`.
    let mut args = vec!["log", FORMAT, "--date-order", n.as_str(), skip.as_str()];
    if let Some(r) = rev {
        args.push(r);
    }
    args.push("--");
    match cli::run_text(repo, &args) {
        Ok(out) => Ok(parse(&out)),
        Err(GitError::Command { detail, .. })
            if detail.contains("does not have any commits")
                || detail.contains("bad default revision") =>
        {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

/// Commit terakhir yang menyentuh salah satu `paths` (relatif terhadap root
/// repository). Dipakai konteks AI: "perubahan terbaru pada file yang memakai
/// tabel X". Daftar path kosong atau repository tanpa commit menghasilkan
/// daftar kosong.
pub fn page_for_paths(
    repo: &Path,
    paths: &[String],
    limit: usize,
) -> Result<Vec<CommitInfo>, GitError> {
    if paths.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let n = format!("-n{limit}");
    let mut args = vec!["log", FORMAT, "--date-order", n.as_str(), "--"];
    args.extend(paths.iter().map(String::as_str));
    match cli::run_text(repo, &args) {
        Ok(out) => Ok(parse(&out)),
        Err(GitError::Command { detail, .. })
            if detail.contains("does not have any commits")
                || detail.contains("bad default revision") =>
        {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

pub fn parse(raw: &str) -> Vec<CommitInfo> {
    raw.split('\u{1e}')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            if rec.is_empty() {
                return None;
            }
            let f: Vec<&str> = rec.split('\u{1f}').collect();
            if f.len() < 8 {
                return None;
            }
            Some(CommitInfo {
                hash: f[0].to_string(),
                short: f[1].to_string(),
                author: f[2].to_string(),
                email: f[3].to_string(),
                time: f[4].parse().unwrap_or(0),
                parents: f[5].split_whitespace().map(str::to_string).collect(),
                refs: f[6].to_string(),
                subject: f[7].trim_end().to_string(),
            })
        })
        .collect()
}

/// Satu revisi dalam riwayat satu file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRevision {
    pub commit: CommitInfo,
    /// Path file di revisi ini.
    pub path: String,
    /// Path lama bila commit ini me-rename file.
    pub orig_path: Option<String>,
    pub kind: ChangeKind,
}

const HISTORY_FORMAT: &str = "--format=%x1e%H%x1f%h%x1f%an%x1f%ae%x1f%at%x1f%P%x1f%D%x1f%s";

/// Parse output `log --follow --name-status` dengan [`HISTORY_FORMAT`]:
/// tiap record diawali `\x1e`, baris pertama field commit, lalu baris
/// name-status (`M\tpath`, `R100\told\tnew`).
pub fn parse_file_history(raw: &str) -> Vec<FileRevision> {
    raw.split('\u{1e}')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            let (fields, rest) = rec.split_once('\n').unwrap_or((rec, ""));
            let commit = parse(fields).into_iter().next()?;
            // Ubah baris tab-separated ke format -z supaya parser yang sama dipakai.
            let z: String = rest
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| format!("{}\0", l.replace('\t', "\0")))
                .collect();
            let change = parse_name_status(&z).into_iter().next()?;
            Some(FileRevision {
                commit,
                path: change.path,
                orig_path: change.orig_path,
                kind: change.kind,
            })
        })
        .collect()
}

/// Riwayat `path` (relatif terhadap root repo) mengikuti rename, terbaru
/// dulu, dengan path file di tiap revisi. Repo tanpa commit = daftar kosong.
pub fn file_history(
    repo: &Path,
    path: &str,
    skip: usize,
    limit: usize,
) -> Result<Vec<FileRevision>, GitError> {
    // `--skip` tidak andal bersama `--follow` (git menyaring sesudah membatasi),
    // jadi ambil `skip + limit` lalu buang `skip` entri pertama di sini.
    let n = format!("-n{}", skip.saturating_add(limit));
    let args = [
        "-c",
        "core.quotePath=false",
        "log",
        HISTORY_FORMAT,
        "--follow",
        "--name-status",
        "-M",
        n.as_str(),
        "--",
        path,
    ];
    match cli::run_text(repo, &args) {
        Ok(out) => Ok(parse_file_history(&out).into_iter().skip(skip).collect()),
        Err(GitError::Command { detail, .. })
            if detail.contains("does not have any commits")
                || detail.contains("bad default revision") =>
        {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

/// Pesan commit lengkap.
pub fn message(repo: &Path, hash: &str) -> Result<String, GitError> {
    cli::run_text(repo, &["show", "-s", "--format=%B", hash, "--"])
        .map(|s| s.trim_end().to_string())
}

/// File yang berubah di commit `hash` dibanding parent pertama.
pub fn commit_files(
    repo: &Path,
    hash: &str,
    first_parent: Option<&str>,
) -> Result<Vec<FileChange>, GitError> {
    let out = match first_parent {
        Some(p) => cli::run_text(repo, &["diff", "-M", "--name-status", "-z", p, hash, "--"])?,
        None => cli::run_text(
            repo,
            &[
                "diff-tree",
                "--root",
                "-r",
                "-M",
                "--no-commit-id",
                "--name-status",
                "-z",
                hash,
                "--",
            ],
        )?,
    };
    Ok(parse_name_status(&out))
}

/// Parse `--name-status -z`: `M\0path\0`, `R100\0old\0new\0`.
pub fn parse_name_status(raw: &str) -> Vec<FileChange> {
    let mut out = Vec::new();
    let mut it = raw.split('\0').filter(|s| !s.is_empty());
    while let Some(code) = it.next() {
        let letter = code.chars().next().unwrap_or('M');
        let kind = match letter {
            'A' => ChangeKind::Added,
            'D' => ChangeKind::Deleted,
            'R' => ChangeKind::Renamed,
            'C' => ChangeKind::Copied,
            'T' => ChangeKind::TypeChanged,
            'U' => ChangeKind::Conflicted,
            _ => ChangeKind::Modified,
        };
        if matches!(kind, ChangeKind::Renamed | ChangeKind::Copied) {
            let (Some(old), Some(new)) = (it.next(), it.next()) else {
                break;
            };
            out.push(FileChange {
                path: new.to_string(),
                orig_path: Some(old.to_string()),
                kind,
            });
        } else if let Some(path) = it.next() {
            out.push(FileChange {
                path: path.to_string(),
                orig_path: None,
                kind,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_log_records() {
        let raw = "aaaa\u{1f}aa\u{1f}Ann\u{1f}a@x\u{1f}1700000000\u{1f}p1 p2\u{1f}HEAD -> main\u{1f}Merge x\u{1e}\n\
bbbb\u{1f}bb\u{1f}Bob\u{1f}b@x\u{1f}1690000000\u{1f}\u{1f}\u{1f}first\u{1e}\n";
        let c = parse(raw);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].parents, ["p1", "p2"]);
        assert_eq!(c[0].refs, "HEAD -> main");
        assert!(c[1].parents.is_empty());
        assert_eq!(c[1].subject, "first");
    }

    #[test]
    fn parse_history_fixture() {
        let raw = "\u{1e}cccc\u{1f}cc\u{1f}Ann\u{1f}a@x\u{1f}1700000200\u{1f}bbbb\u{1f}\u{1f}edit\n\nM\tnew.txt\n\u{1e}bbbb\u{1f}bb\u{1f}Ann\u{1f}a@x\u{1f}1700000100\u{1f}aaaa\u{1f}\u{1f}rename\n\nR100\told.txt\tnew.txt\n";
        let h = parse_file_history(raw);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].path, "new.txt");
        assert_eq!(h[0].kind, ChangeKind::Modified);
        assert_eq!(h[1].path, "new.txt");
        assert_eq!(h[1].orig_path.as_deref(), Some("old.txt"));
        assert_eq!(h[1].commit.subject, "rename");
    }

    #[test]
    fn history_follows_rename() {
        use crate::git::test_support::{commit_file, git, temp_repo};
        let Some(r) = temp_repo("hist-follow") else {
            return;
        };
        commit_file(&r.0, "old.txt", "one\n", "one");
        commit_file(&r.0, "old.txt", "one\ntwo\n", "two");
        git(&r.0, &["mv", "old.txt", "new.txt"]);
        git(&r.0, &["commit", "-q", "-m", "rename"]);
        let h = file_history(&r.0, "new.txt", 0, 50).expect("history");
        let subjects: Vec<&str> = h.iter().map(|e| e.commit.subject.as_str()).collect();
        assert_eq!(subjects, ["rename", "two", "one"]);
        assert_eq!(h[0].path, "new.txt");
        assert_eq!(h[0].orig_path.as_deref(), Some("old.txt"));
        assert_eq!(h[2].path, "old.txt");

        let mid = file_history(&r.0, "new.txt", 1, 1).expect("page");
        assert_eq!(mid.len(), 1);
        assert_eq!(mid[0].commit.subject, "two");
    }

    #[test]
    fn history_pages() {
        use crate::git::test_support::{commit_file, temp_repo};
        let Some(r) = temp_repo("hist-page") else {
            return;
        };
        for (i, m) in ["a", "b", "c"].iter().enumerate() {
            commit_file(&r.0, "f.txt", &"x\n".repeat(i + 1), m);
        }
        let mid = file_history(&r.0, "f.txt", 1, 1).expect("page");
        assert_eq!(mid.len(), 1);
        assert_eq!(mid[0].commit.subject, "b");
    }

    #[test]
    fn parses_name_status() {
        let f = parse_name_status("M\0a.rs\0R087\0old.rs\0new.rs\0A\0b c.rs\0");
        assert_eq!(f.len(), 3);
        assert_eq!(f[1].kind, ChangeKind::Renamed);
        assert_eq!(f[1].orig_path.as_deref(), Some("old.rs"));
        assert_eq!(f[2].path, "b c.rs");
    }
}
