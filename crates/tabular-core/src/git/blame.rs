//! Blame satu file: siapa terakhir mengubah tiap baris, kapan, di commit
//! mana. Mem-parse `git blame --porcelain`.

use std::collections::HashMap;
use std::path::Path;

use super::{GitError, cli};

/// Hash yang dipakai git untuk baris yang belum di-commit.
pub const UNCOMMITTED: &str = "0000000000000000000000000000000000000000";

/// Pesan untuk file yang belum ada di commit mana pun.
pub const NOT_TRACKED: &str = "File is not tracked yet";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameCommit {
    pub hash: String,
    pub author: String,
    pub author_mail: String,
    pub author_time: i64,
    pub summary: String,
    /// Commit sebelumnya dan path file di sana (hash, path).
    pub previous: Option<(String, String)>,
    pub filename: String,
}

impl BlameCommit {
    fn new(hash: &str) -> Self {
        Self {
            hash: hash.to_string(),
            author: String::new(),
            author_mail: String::new(),
            author_time: 0,
            summary: String::new(),
            previous: None,
            filename: String::new(),
        }
    }

    /// Baris ini belum di-commit (perubahan di working tree).
    pub fn is_uncommitted(&self) -> bool {
        self.hash == UNCOMMITTED
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// Indeks ke [`Blame::commits`].
    pub commit: usize,
    pub orig_line: u32,
    pub final_line: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blame {
    pub commits: Vec<BlameCommit>,
    pub lines: Vec<BlameLine>,
}

/// Baris header grup: `<hash 40> <orig> <final> [<jumlah>]`.
fn header(line: &str) -> Option<(&str, u32, u32)> {
    let mut it = line.split(' ');
    let hash = it.next()?;
    if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let orig = it.next()?.parse().ok()?;
    let fin = it.next()?.parse().ok()?;
    Some((hash, orig, fin))
}

/// Parse output `git blame --porcelain`. Header commit (author, summary,
/// ...) hanya dicetak saat hash muncul pertama kali; berikutnya hanya
/// baris `<hash> <orig> <final>`.
pub fn parse_porcelain(raw: &str) -> Blame {
    let mut out = Blame::default();
    let mut index: HashMap<String, usize> = HashMap::new();
    // (indeks commit, orig, final) untuk baris isi berikutnya.
    let mut cur: Option<(usize, u32, u32)> = None;
    for line in raw.lines() {
        if line.starts_with('\t') {
            if let Some((c, orig, fin)) = cur.take() {
                out.lines.push(BlameLine {
                    commit: c,
                    orig_line: orig,
                    final_line: fin,
                });
            }
            continue;
        }
        if let Some((hash, orig, fin)) = header(line) {
            let c = *index.entry(hash.to_string()).or_insert_with(|| {
                out.commits.push(BlameCommit::new(hash));
                out.commits.len() - 1
            });
            cur = Some((c, orig, fin));
            continue;
        }
        let Some((c, _, _)) = cur else {
            continue;
        };
        let commit = &mut out.commits[c];
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "author" => commit.author = value.to_string(),
            "author-mail" => {
                commit.author_mail = value
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_string()
            }
            "author-time" => commit.author_time = value.parse().unwrap_or(0),
            "summary" => commit.summary = value.to_string(),
            "previous" => {
                commit.previous = value
                    .split_once(' ')
                    .map(|(h, p)| (h.to_string(), p.to_string()))
            }
            "filename" => commit.filename = value.to_string(),
            _ => {}
        }
    }
    out
}

/// Pesan git untuk path yang belum pernah di-commit (atau repo kosong).
fn is_not_tracked(detail: &str) -> bool {
    let d = detail.to_lowercase();
    [
        "no such path",
        "no such ref",
        "does not have any commits",
        "bad revision",
    ]
    .iter()
    .any(|m| d.contains(m))
}

/// Blame `path` (relatif terhadap root repo, pemisah `/`). `rev` None =
/// working tree (baris yang belum di-commit ikut).
pub fn blame(repo: &Path, path: &str, rev: Option<&str>) -> Result<Blame, GitError> {
    let mut args = vec!["blame", "--porcelain", "-w"];
    if repo.join(".git-blame-ignore-revs").is_file() {
        args.extend(["--ignore-revs-file", ".git-blame-ignore-revs"]);
    }
    if let Some(r) = rev {
        args.push(r);
    }
    args.extend(["--", path]);
    match cli::run_text(repo, &args) {
        Ok(out) => Ok(parse_porcelain(&out)),
        Err(GitError::Command { detail, .. }) if is_not_tracked(&detail) => {
            Err(GitError::Command {
                action: "blame".to_string(),
                detail: NOT_TRACKED.to_string(),
            })
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::{commit_file, temp_repo};

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn parses_porcelain_fixture() {
        let raw = format!(
            "{A} 1 1 2\nauthor Ann\nauthor-mail <ann@x>\nauthor-time 1700000000\nauthor-tz +0000\nsummary first\nfilename f.txt\n\tone\n\
{A} 2 2\n\ttwo\n\
{B} 1 3 1\nauthor Bob\nauthor-mail <bob@x>\nauthor-time 1700000100\nsummary second\nprevious {A} f.txt\nfilename f.txt\n\tthree\n"
        );
        let b = parse_porcelain(&raw);
        assert_eq!(b.commits.len(), 2);
        assert_eq!(b.lines.len(), 3);
        assert_eq!(b.lines[1].commit, b.lines[0].commit);
        assert_eq!(b.lines[2].final_line, 3);
        assert_eq!(b.commits[0].author_mail, "ann@x");
        assert_eq!(b.commits[1].summary, "second");
        assert_eq!(
            b.commits[1].previous,
            Some((A.to_string(), "f.txt".to_string()))
        );
    }

    fn summary_of(b: &Blame, line: usize) -> &str {
        &b.commits[b.lines[line].commit].summary
    }

    #[test]
    fn blame_real_repo() {
        let Some(r) = temp_repo("blame") else {
            return;
        };
        commit_file(&r.0, "f.txt", "a\nb\n", "first");
        commit_file(&r.0, "f.txt", "a\nb\nc\n", "second");
        let b = blame(&r.0, "f.txt", None).expect("blame");
        assert_eq!(b.lines.len(), 3);
        assert_eq!(summary_of(&b, 0), "first");
        assert_eq!(summary_of(&b, 1), "first");
        assert_eq!(summary_of(&b, 2), "second");
    }

    #[test]
    fn blame_marks_uncommitted_lines() {
        let Some(r) = temp_repo("blame-wt") else {
            return;
        };
        commit_file(&r.0, "f.txt", "a\nb\n", "first");
        commit_file(&r.0, "f.txt", "a\nb\nc\n", "second");
        std::fs::write(r.0.join("f.txt"), "a\nb\nc\nd\n").expect("write");
        let b = blame(&r.0, "f.txt", None).expect("blame");
        assert_eq!(b.lines.len(), 4);
        assert!(b.commits[b.lines[3].commit].is_uncommitted());
        assert!(!b.commits[b.lines[0].commit].is_uncommitted());
    }

    #[test]
    fn blame_untracked_reports_not_tracked() {
        let Some(r) = temp_repo("blame-new") else {
            return;
        };
        commit_file(&r.0, "f.txt", "a\n", "first");
        std::fs::write(r.0.join("new.txt"), "x\n").expect("write");
        let e = blame(&r.0, "new.txt", None).expect_err("untracked");
        assert!(e.to_string().contains(NOT_TRACKED), "{e}");
    }
}
