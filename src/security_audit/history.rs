//! CODE-SEC-003: rahasia yang masih hidup di riwayat git. `git log -p` dibaca
//! per baris (tanpa menampung seluruh riwayat); hanya baris tambahan (`+`)
//! yang dipindai dengan aturan CODE-SEC-001 dan aturan entropi. Rahasia yang
//! masih ada di HEAD sudah dilaporkan CODE-SEC-001/004, jadi dibuang di sini.
//! Nilai rahasia tidak pernah disimpan: hanya kutipan yang sudah diredaksi.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::code::{CodeHit, entropy_secret, is_test_path, redact_line, secret_key, skip_entropy};
use super::model::Skipped;

pub const MAX_HISTORY_COMMITS: usize = 5_000;
pub const MAX_HISTORY_BYTES: u64 = 256 * 1024 * 1024;
/// Batas waktu satu `git log -p`.
const HISTORY_TIMEOUT: Duration = Duration::from_secs(600);
/// Alasan Skipped bila riwayat terpotong.
pub const TRUNCATED_REASON: &str = "only the last 5,000 commits / 256 MB of history were read";

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryHit {
    /// Hash pendek (12 hex).
    pub commit: String,
    pub file: String,
    pub key: String,
    /// Sudah diredaksi.
    pub excerpt: String,
    pub in_tests: bool,
}

/// File di diff yang tidak dipindai: lockfile, direktori vendor/build, dll.
fn skip_file(rel: &str) -> bool {
    if super::deps::is_lockfile(rel) {
        return true;
    }
    let mut parts: Vec<&str> = rel.split('/').collect();
    parts.pop();
    parts
        .iter()
        .any(|d| crate::repo_scan::SKIP_DIRS.contains(d))
}

/// Pemindai keluaran `git log -p` baris per baris. Murni (tanpa I/O).
#[derive(Default)]
struct DiffScanner {
    commit: String,
    file: Option<String>,
    commits: usize,
    /// (file, kunci) yang sudah dicatat; commit pertama = terbaru.
    seen: HashSet<(String, String)>,
    /// (file, kunci) yang masih ada di HEAD.
    at_head: HashSet<(String, String)>,
    hits: Vec<HistoryHit>,
}

impl DiffScanner {
    fn line(&mut self, line: &str) {
        if let Some(hash) = line.strip_prefix('\0') {
            self.commit = hash.trim().to_string();
            self.commits += 1;
            self.file = None;
            return;
        }
        if line.starts_with("diff --git ") {
            self.file = None;
            return;
        }
        if line.starts_with("Binary files ") {
            self.file = None;
            return;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            self.file = rest
                .strip_prefix("b/")
                .map(|f| f.trim_matches('"').to_string())
                .filter(|f| !skip_file(f));
            return;
        }
        let Some(file) = &self.file else { return };
        let Some(added) = line.strip_prefix('+') else {
            return;
        };
        if added.len() > crate::repo_scan::MAX_LINE_BYTES {
            return;
        }
        let key = match secret_key(added) {
            Some(k) => k,
            None if !skip_entropy(file) => match entropy_secret(added) {
                Some(k) => k,
                None => return,
            },
            None => return,
        };
        let id = (file.clone(), key.clone());
        if self.at_head.contains(&id) || !self.seen.insert(id) {
            return;
        }
        self.hits.push(HistoryHit {
            commit: self.commit.clone(),
            file: file.clone(),
            key,
            excerpt: redact_line(added),
            in_tests: is_test_path(file),
        });
    }
}

/// `git log --all --no-color -p -U0 --no-ext-diff --no-textconv --diff-filter=AM
/// --max-count=5000 --format=%x00%h`. Hanya baris `+` dipindai dengan
/// `secret_key` dan aturan entropi. Hit yang (file, key)-nya masih ada di
/// `head_hits` dibuang; per (file, key) disimpan commit terbaru.
pub fn scan_history(
    root: &Path,
    head_hits: &[CodeHit],
    cancel: &AtomicBool,
) -> (Vec<HistoryHit>, Vec<Skipped>) {
    let label = root.display().to_string();
    let mut skipped = Vec::new();
    let mut scanner = DiffScanner {
        at_head: head_hits
            .iter()
            .filter(|h| matches!(h.check, "CODE-SEC-001" | "CODE-SEC-004"))
            .map(|h| (h.file.clone(), h.key.clone()))
            .collect(),
        ..Default::default()
    };
    let max = format!("--max-count={MAX_HISTORY_COMMITS}");
    let args = [
        "-c",
        "core.quotepath=off",
        "log",
        "--all",
        "--no-color",
        "-p",
        "-U0",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--diff-filter=AM",
        "--abbrev=12",
        max.as_str(),
        "--format=%x00%h",
    ];
    let result = crate::git::cli::run_lines(
        root,
        &args,
        cancel,
        HISTORY_TIMEOUT,
        MAX_HISTORY_BYTES,
        &mut |line| {
            scanner.line(line);
            true
        },
    );
    match result {
        Ok(stopped) => {
            if stopped || scanner.commits >= MAX_HISTORY_COMMITS {
                skipped.push(Skipped {
                    check: "CODE-SEC-003".into(),
                    target: label,
                    reason: TRUNCATED_REASON.into(),
                });
            }
        }
        Err(crate::git::GitError::Cancelled) => {
            skipped.push(Skipped {
                check: "CODE-SEC-003".into(),
                target: label,
                reason: super::model::CANCELLED_REASON.into(),
            });
        }
        Err(e) => {
            log::warn!("[AUDIT] git history scan failed: {e}");
            skipped.push(Skipped {
                check: "CODE-SEC-003".into(),
                target: label,
                reason: format!("the git history could not be read: {e}"),
            });
        }
    }
    (scanner.hits, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn diff_scanner_skips_lockfiles_and_binaries() {
        let mut s = DiffScanner::default();
        for l in [
            "\0abc123abc123",
            "diff --git a/package-lock.json b/package-lock.json",
            "+++ b/package-lock.json",
            "+  \"token\": \"AKIA1234567890ABCDEF\"",
            "diff --git a/img.png b/img.png",
            "Binary files /dev/null and b/img.png differ",
            "+AKIA1234567890ABCDEF",
            "diff --git a/node_modules/x/a.js b/node_modules/x/a.js",
            "+++ b/node_modules/x/a.js",
            "+const k = \"AKIA1234567890ABCDEF\";",
        ] {
            s.line(l);
        }
        assert!(s.hits.is_empty(), "{:?}", s.hits);
        assert_eq!(s.commits, 1);
    }

    #[test]
    fn history_reports_removed_secret_once_without_value() {
        if crate::agent::harness::resolve_binary("git").is_none() {
            eprintln!("git not installed; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("tabular-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        let key = "AKIA1234567890ABCDEF";
        std::fs::write(
            dir.join("config.js"),
            format!("const apiKey = \"{key}\";\n"),
        )
        .unwrap();
        git(&dir, &["add", "config.js"]);
        git(&dir, &["commit", "-q", "--no-verify", "-m", "add config"]);
        std::fs::remove_file(dir.join("config.js")).unwrap();
        git(&dir, &["rm", "-q", "--cached", "config.js"]);
        git(
            &dir,
            &["commit", "-q", "--no-verify", "-m", "remove config"],
        );
        let db = "password = \"Sup3rSecretValue!\"\n";
        std::fs::write(dir.join("db.js"), db).unwrap();
        git(&dir, &["add", "db.js"]);
        git(&dir, &["commit", "-q", "--no-verify", "-m", "add db"]);

        let head_hits = super::super::code::scan_text("db.js", db);
        assert!(head_hits.iter().any(|h| h.check == "CODE-SEC-001"));
        let (hits, skipped) = scan_history(&dir, &head_hits, &AtomicBool::new(false));
        assert!(skipped.is_empty(), "{skipped:?}");
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].file, "config.js");
        // Baris yang sama cocok dengan aturan assignment (`apikey`) dan bentuk token
        // AWS; yang penting dilaporkan sekali.
        assert!(
            ["aws_access_key", "apikey"].contains(&hits[0].key.as_str()),
            "{}",
            hits[0].key
        );
        assert_eq!(hits[0].commit.len(), 12);
        assert!(!hits[0].excerpt.contains(key), "{}", hits[0].excerpt);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
