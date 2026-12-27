//! Operasi yang mengubah repository: stage, commit, branch, sinkron remote.
//! Semua path dikirim setelah `--` supaya nama file tidak dibaca sebagai opsi.

use std::path::Path;

use super::patch::{Direction, FilePatch, PartialBlock, Pick};
use super::{GitError, cli, diff};

fn run(repo: &Path, args: &[&str]) -> Result<String, GitError> {
    cli::run_text(repo, args)
}

fn with_paths<'a>(mut base: Vec<&'a str>, paths: &'a [String]) -> Vec<&'a str> {
    base.push("--");
    base.extend(paths.iter().map(String::as_str));
    base
}

/// Root working tree dari `dir` (bisa subfolder repository).
pub fn discover_root(dir: &Path) -> Result<std::path::PathBuf, GitError> {
    let out = run(dir, &["rev-parse", "--show-toplevel"])?;
    let root = out.trim();
    if root.is_empty() {
        return Err(GitError::NotARepo(dir.display().to_string()));
    }
    Ok(std::path::PathBuf::from(root))
}

pub fn init(dir: &Path) -> Result<(), GitError> {
    std::fs::create_dir_all(dir)?;
    run(dir, &["init"]).map(|_| ())
}

pub fn stage(repo: &Path, paths: &[String]) -> Result<(), GitError> {
    run(repo, &with_paths(vec!["add", "-A"], paths)).map(|_| ())
}

pub fn stage_all(repo: &Path) -> Result<(), GitError> {
    run(repo, &["add", "-A"]).map(|_| ())
}

/// Keluarkan dari index. Repository tanpa commit tidak punya HEAD, jadi
/// memakai `rm --cached`.
pub fn unstage(repo: &Path, paths: &[String], has_head: bool) -> Result<(), GitError> {
    if has_head {
        run(repo, &with_paths(vec!["restore", "--staged"], paths)).map(|_| ())
    } else {
        run(repo, &with_paths(vec!["rm", "--cached", "-r", "-q"], paths)).map(|_| ())
    }
}

pub fn unstage_all(repo: &Path, has_head: bool) -> Result<(), GitError> {
    if has_head {
        run(repo, &["reset", "-q"]).map(|_| ())
    } else {
        run(repo, &["rm", "--cached", "-r", "-q", "."]).map(|_| ())
    }
}

/// Buang perubahan working tree file terlacak (kembali ke isi index).
pub fn discard_tracked(repo: &Path, paths: &[String]) -> Result<(), GitError> {
    run(repo, &with_paths(vec!["restore", "--worktree"], paths)).map(|_| ())
}

/// Hapus file untracked dari disk.
pub fn discard_untracked(repo: &Path, paths: &[String]) -> Result<(), GitError> {
    run(repo, &with_paths(vec!["clean", "-f", "-q"], paths)).map(|_| ())
}

/// Jenis penerapan patch parsial dari tab diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialOp {
    Stage,
    Unstage,
    Discard,
}

/// Pesan saat diff di disk tidak sama lagi dengan yang dilihat pengguna.
pub const STALE_DIFF: &str = "The file changed since the diff was shown. Reload and try again.";

/// Stage/unstage/buang sebagian perubahan `path` (hunk atau baris terpilih).
///
/// `shown` = teks diff mentah yang dilihat pengguna. Diff dibaca ulang
/// (Stage/Discard: working tree; Unstage: index) dan ditolak bila berbeda,
/// karena indeks baris di `pick` lalu menunjuk baris yang lain. Patch dibangun
/// dengan [`FilePatch::build`] lalu dikirim ke `git apply` lewat stdin.
pub fn apply_partial(
    repo: &Path,
    path: &str,
    op: PartialOp,
    shown: &str,
    pick: &Pick,
) -> Result<(), GitError> {
    let raw = match op {
        PartialOp::Stage | PartialOp::Discard => diff::worktree_bytes(repo, path)?,
        PartialOp::Unstage => diff::staged_bytes(repo, path)?,
    };
    let Ok(current) = String::from_utf8(raw) else {
        return Err(GitError::Command {
            action: "apply".into(),
            detail: PartialBlock::NotUtf8.reason().into(),
        });
    };
    if current != shown {
        return Err(GitError::Command {
            action: "apply".into(),
            detail: STALE_DIFF.into(),
        });
    }
    let dir = match op {
        PartialOp::Stage => Direction::Forward,
        PartialOp::Unstage | PartialOp::Discard => Direction::Reverse,
    };
    let files = FilePatch::parse(&current);
    let [file] = files.as_slice() else {
        return Err(GitError::Parse(format!(
            "expected one file in the diff, found {}",
            files.len()
        )));
    };
    let Some(patch) = file.build(pick, dir) else {
        return Err(GitError::Parse("Nothing selected".into()));
    };
    let args: &[&str] = match op {
        PartialOp::Stage => &["apply", "--cached", "--whitespace=nowarn", "-"],
        PartialOp::Unstage => &["apply", "--cached", "-R", "--whitespace=nowarn", "-"],
        PartialOp::Discard => &["apply", "-R", "--whitespace=nowarn", "-"],
    };
    let mut opts = cli::RunOpts {
        stdin: Some(patch.as_bytes()),
        ..Default::default()
    };
    cli::run_opts(
        Some(repo),
        args,
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
        &mut opts,
    )
    .map(|_| ())
}

pub fn commit(repo: &Path, message: &str, amend: bool) -> Result<String, GitError> {
    let mut args = vec!["commit", "-m", message];
    if amend {
        args.push("--amend");
    }
    run(repo, &args)
}

pub fn checkout(repo: &Path, branch: &str) -> Result<(), GitError> {
    run(repo, &["switch", branch]).map(|_| ())
}

/// Checkout branch remote `origin/x` sebagai branch lokal `x` yang tracking.
pub fn checkout_remote(repo: &Path, remote_branch: &str) -> Result<(), GitError> {
    let local = remote_branch
        .split_once('/')
        .map_or(remote_branch, |(_, b)| b);
    run(repo, &["switch", "-c", local, "--track", remote_branch]).map(|_| ())
}

pub fn create_branch(repo: &Path, name: &str, checkout: bool) -> Result<(), GitError> {
    if checkout {
        run(repo, &["switch", "-c", name]).map(|_| ())
    } else {
        run(repo, &["branch", "--", name]).map(|_| ())
    }
}

/// Hapus branch lokal; `force` mengizinkan branch yang belum di-merge.
pub fn remove_branch(repo: &Path, name: &str, force: bool) -> Result<(), GitError> {
    let flag = if force { "-D" } else { "-d" };
    run(repo, &["branch", flag, "--", name]).map(|_| ())
}

pub fn fetch(repo: &Path, ctx: &cli::NetCtx) -> Result<(), GitError> {
    cli::run_network(Some(repo), &["fetch", "--all", "--prune"], ctx).map(|_| ())
}

/// Pull tanpa membuat merge commit diam-diam; `rebase` memakai `--rebase`.
/// Perubahan lokal disimpan dulu lewat `--autostash` supaya tidak memblokir
/// pull. Mengembalikan catatan peringatan (lihat [`autostash_note`]).
pub fn pull(repo: &Path, rebase: bool, ctx: &cli::NetCtx) -> Result<String, GitError> {
    let mode = if rebase { "--rebase" } else { "--ff-only" };
    cli::run_network(Some(repo), &["pull", mode, "--autostash"], ctx)?;
    Ok(autostash_note(repo))
}

/// Setelah pull `--autostash` yang sukses: bila perubahan lokal bentrok saat
/// dikembalikan, git tetap exit 0 dan menyisakan file unmerged. Kembalikan
/// pesan peringatan untuk pengguna, atau string kosong bila bersih.
pub fn autostash_note(repo: &Path) -> String {
    let files = run(repo, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
    let files: Vec<&str> = files.lines().filter(|l| !l.is_empty()).collect();
    if files.is_empty() {
        return String::new();
    }
    format!(
        "Pull completed, but your local changes conflict with it in: {}. Resolve the conflicts; the original changes are still in the stash (\"autostash\").",
        files.join(", ")
    )
}

/// Push branch aktif. Branch tanpa upstream di-push ke `origin` dengan `-u`.
pub fn push(
    repo: &Path,
    branch: &str,
    has_upstream: bool,
    ctx: &cli::NetCtx,
) -> Result<(), GitError> {
    if has_upstream {
        cli::run_network(Some(repo), &["push"], ctx).map(|_| ())
    } else {
        cli::run_network(Some(repo), &["push", "-u", "origin", branch], ctx).map(|_| ())
    }
}

/// Clone `url` ke `dest` (folder belum ada atau kosong).
/// Clone `url` ke `dest` (validasi URL dan tujuan dari `repo_scan`, `--`
/// sebelum URL), dengan prompt dan progres dari `ctx`.
pub fn clone(url: &str, dest: &Path, ctx: &cli::NetCtx) -> Result<(), GitError> {
    // Dicatat sebelum `clone_args` (yang membuat folder induk): batal/timeout
    // mematikan git dengan SIGKILL dan meninggalkan folder setengah jadi
    // yang membuat percobaan ulang gagal.
    let probe = CloneDest::probe(dest);
    let res = crate::repo_scan::clone_args(url, dest)
        .map_err(clone_error)
        .and_then(|args| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            cli::run_network(None, &args, ctx).map(|_| ())
        });
    if res.is_err() {
        probe.cleanup();
    }
    res
}

/// Keadaan tujuan clone sebelum dimulai: hanya yang dibuat Tabular/git
/// sendiri yang boleh dihapus bila clone gagal (pola `worktree::add`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum CloneDest {
    /// Tujuan belum ada; `root` = leluhur teratas yang belum ada (folder
    /// induk yang ikut dibuat juga dibuang).
    Created { root: std::path::PathBuf },
    /// Folder kosong milik pengguna: foldernya dipertahankan, isinya dibuang.
    EmptyDir(std::path::PathBuf),
    /// Sudah berisi (clone ditolak) atau tidak bisa dibaca: jangan disentuh.
    Untouched,
}

impl CloneDest {
    fn probe(dest: &Path) -> Self {
        if dest.exists() {
            let empty = dest.is_dir()
                && std::fs::read_dir(dest)
                    .map(|mut d| d.next().is_none())
                    .unwrap_or(false);
            return if empty {
                Self::EmptyDir(dest.to_path_buf())
            } else {
                Self::Untouched
            };
        }
        let mut root = None;
        for a in dest.ancestors() {
            if a.as_os_str().is_empty() || a.exists() {
                break;
            }
            root = Some(a.to_path_buf());
        }
        match root {
            Some(root) => Self::Created { root },
            None => Self::Untouched,
        }
    }

    fn cleanup(&self) {
        match self {
            Self::Created { root } => {
                if root.exists()
                    && let Err(e) = std::fs::remove_dir_all(root)
                {
                    ::log::warn!("[GIT] cannot remove the failed clone folder: {e}");
                }
            }
            Self::EmptyDir(dir) => {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    return;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                    let res = if is_dir {
                        std::fs::remove_dir_all(&path)
                    } else {
                        std::fs::remove_file(&path)
                    };
                    if let Err(e) = res {
                        ::log::warn!("[GIT] cannot clean the failed clone folder: {e}");
                    }
                }
            }
            Self::Untouched => {}
        }
    }
}

fn clone_error(e: crate::repo_scan::RepoScanError) -> GitError {
    match e {
        crate::repo_scan::RepoScanError::GitMissing => GitError::GitMissing,
        crate::repo_scan::RepoScanError::Cancelled => GitError::Cancelled,
        other => {
            let detail = other.to_string();
            if cli::is_auth_failure(&detail) {
                GitError::Auth {
                    action: "clone".to_string(),
                    detail,
                }
            } else {
                GitError::Command {
                    action: "clone".to_string(),
                    detail,
                }
            }
        }
    }
}

/// Validasi nama branch memakai aturan git sendiri.
pub fn is_valid_branch_name(repo: &Path, name: &str) -> bool {
    !name.trim().is_empty()
        && !name.starts_with('-')
        && run(repo, &["check-ref-format", "--branch", name]).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::harness;
    use crate::git::{branch, log, status};
    use std::path::PathBuf;

    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_repo(tag: &str) -> Option<TempRepo> {
        harness::resolve_binary("git")?;
        let dir = std::env::temp_dir().join(format!(
            "tabular-git-ops-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        init(&dir).expect("init");
        run(&dir, &["config", "user.email", "t@example.com"]).expect("cfg");
        run(&dir, &["config", "user.name", "Tester"]).expect("cfg");
        run(&dir, &["config", "commit.gpgsign", "false"]).expect("cfg");
        Some(TempRepo(dir))
    }

    fn scratch(tag: &str) -> TempRepo {
        let dir = std::env::temp_dir().join(format!(
            "tabular-clone-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        TempRepo(dir)
    }

    #[test]
    fn clone_dest_cleanup_removes_only_what_tabular_created() {
        let s = scratch("probe");
        // Tujuan baru beserta induknya: semuanya dibuang.
        let dest = s.0.join("new").join("sub").join("repo");
        let probe = CloneDest::probe(&dest);
        assert_eq!(
            probe,
            CloneDest::Created {
                root: s.0.join("new")
            }
        );
        std::fs::create_dir_all(dest.join(".git").join("objects")).expect("half");
        std::fs::write(dest.join(".git").join("HEAD"), "x").expect("half");
        probe.cleanup();
        assert!(!s.0.join("new").exists());
        assert!(s.0.exists());

        // Folder kosong milik pengguna: tetap ada, isinya dibuang.
        let empty = s.0.join("empty");
        std::fs::create_dir_all(&empty).expect("mkdir");
        let probe = CloneDest::probe(&empty);
        assert_eq!(probe, CloneDest::EmptyDir(empty.clone()));
        std::fs::create_dir_all(empty.join(".git")).expect("half");
        std::fs::write(empty.join("README"), "x").expect("half");
        probe.cleanup();
        assert!(empty.is_dir());
        assert!(std::fs::read_dir(&empty).expect("read").next().is_none());

        // Folder berisi: tidak disentuh.
        let full = s.0.join("full");
        std::fs::create_dir_all(&full).expect("mkdir");
        std::fs::write(full.join("mine.txt"), "keep").expect("write");
        let probe = CloneDest::probe(&full);
        assert_eq!(probe, CloneDest::Untouched);
        probe.cleanup();
        assert!(full.join("mine.txt").is_file());
    }

    #[test]
    fn failed_clone_leaves_no_folder_behind() {
        if harness::resolve_binary("git").is_none() {
            return;
        }
        let s = scratch("fail");
        let url = format!("file://{}", s.0.join("no-such-repo.git").display());
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ctx = cli::NetCtx::silent(&cancel);

        let dest = s.0.join("parent").join("repo");
        assert!(clone(&url, &dest, &ctx).is_err());
        assert!(!s.0.join("parent").exists(), "half-written folder left");

        let empty = s.0.join("empty");
        std::fs::create_dir_all(&empty).expect("mkdir");
        assert!(clone(&url, &empty, &ctx).is_err());
        assert!(empty.is_dir());
        assert!(std::fs::read_dir(&empty).expect("read").next().is_none());

        // Percobaan ulang ke tujuan yang sama tidak terhalang folder sisa.
        assert!(!dest.exists());
    }

    #[test]
    fn stage_commit_branch_roundtrip() {
        let Some(repo) = temp_repo("flow") else {
            eprintln!("git not installed; skipping");
            return;
        };
        let r = &repo.0;
        std::fs::write(r.join("a.txt"), "one\n").expect("write");
        std::fs::write(r.join("b c.txt"), "x\n").expect("write");

        let st = status::read(r).expect("status");
        assert_eq!(st.untracked.len(), 2);
        assert!(st.head_oid.is_none());
        assert!(log::page(r, None, 0, 10).expect("log").is_empty());

        stage(r, &["a.txt".to_string()]).expect("stage");
        unstage(r, &["a.txt".to_string()], false).expect("unstage no head");
        stage_all(r).expect("stage all");
        assert_eq!(status::read(r).expect("status").staged.len(), 2);
        commit(r, "first", false).expect("commit");

        let st = status::read(r).expect("status");
        assert!(st.is_clean());
        let main = st.branch.clone().expect("branch");

        std::fs::write(r.join("a.txt"), "two\n").expect("write");
        let st = status::read(r).expect("status");
        assert_eq!(st.unstaged[0].path, "a.txt");
        let patch = crate::git::diff::worktree(r, "a.txt").expect("diff");
        assert_eq!(crate::git::diff::count_lines(&patch), (1, 1));
        discard_tracked(r, &["a.txt".to_string()]).expect("discard");
        assert!(status::read(r).expect("status").is_clean());

        std::fs::write(r.join("junk.txt"), "j\n").expect("write");
        discard_untracked(r, &["junk.txt".to_string()]).expect("clean");
        assert!(!r.join("junk.txt").exists());

        assert!(is_valid_branch_name(r, "feat/x"));
        assert!(!is_valid_branch_name(r, "bad..name"));
        create_branch(r, "feat/x", true).expect("branch");
        assert_eq!(
            status::read(r).expect("status").branch.as_deref(),
            Some("feat/x")
        );
        checkout(r, &main).expect("checkout");
        let names: Vec<String> = branch::list(r)
            .expect("branches")
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert!(names.contains(&"feat/x".to_string()), "{names:?}");
        remove_branch(r, "feat/x", false).expect("remove");

        std::fs::write(r.join("a.txt"), "three\n").expect("write");
        stage_all(r).expect("stage");
        commit(r, "second", false).expect("commit");
        let commits = log::page(r, None, 0, 10).expect("log");
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "second");
        let files = log::commit_files(
            r,
            &commits[0].hash,
            commits[0].parents.first().map(String::as_str),
        )
        .expect("files");
        assert_eq!(files.len(), 1);
        let root_files = log::commit_files(r, &commits[1].hash, None).expect("root files");
        assert_eq!(root_files.len(), 2);
        let p = crate::git::diff::commit_file(
            r,
            &commits[0].hash,
            Some(&commits[1].hash),
            "a.txt",
            None,
        )
        .expect("commit diff");
        assert!(p.contains("+three"));
        assert_eq!(
            discover_root(&r.join(".")).expect("root").file_name(),
            r.file_name()
        );
    }

    #[test]
    fn pull_keeps_local_changes() {
        let Some(up) = temp_repo("pull-up") else {
            eprintln!("git not installed; skipping");
            return;
        };
        let u = &up.0;
        std::fs::write(u.join("a.txt"), "one\n").expect("write");
        std::fs::write(u.join("b.txt"), "one\n").expect("write");
        stage_all(u).expect("stage");
        commit(u, "first", false).expect("commit");

        let clone = TempRepo(u.with_extension("clone"));
        let c = &clone.0;
        let (src, dst) = (u.to_string_lossy(), c.to_string_lossy());
        run(u, &["clone", "-q", &src, &dst]).expect("clone");

        std::fs::write(u.join("a.txt"), "two\n").expect("write");
        std::fs::write(u.join("b.txt"), "two\n").expect("write");
        stage_all(u).expect("stage");
        commit(u, "second", false).expect("commit");

        // Perubahan lokal pada file yang juga berubah di remote: pull tetap
        // jalan, konfliknya dilaporkan lewat catatan dan stash dipertahankan.
        std::fs::write(c.join("a.txt"), "local\n").expect("write");
        let note = pull(c, false, &cli::NetCtx::silent(&cli::NEVER)).expect("pull");
        assert!(note.contains("a.txt"), "{note}");
        assert_eq!(
            std::fs::read_to_string(c.join("b.txt")).expect("read"),
            "two\n"
        );
        assert_eq!(
            run(c, &["stash", "list"]).expect("stash").lines().count(),
            1
        );
    }

    #[test]
    fn log_for_paths_only_lists_commits_touching_them() {
        let Some(repo) = temp_repo("log-paths") else {
            eprintln!("git not installed; skipping");
            return;
        };
        let r = &repo.0;
        assert!(
            log::page_for_paths(r, &["a.txt".to_string()], 10)
                .expect("empty repo")
                .is_empty()
        );
        std::fs::write(r.join("a.txt"), "one\n").expect("write");
        std::fs::write(r.join("b.txt"), "one\n").expect("write");
        stage_all(r).expect("stage");
        commit(r, "first", false).expect("commit");
        std::fs::write(r.join("b.txt"), "two\n").expect("write");
        stage_all(r).expect("stage");
        commit(r, "only b", false).expect("commit");

        let a = log::page_for_paths(r, &["a.txt".to_string()], 10).expect("log a");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].subject, "first");
        let b = log::page_for_paths(r, &["b.txt".to_string()], 1).expect("log b");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].subject, "only b");
        assert!(
            log::page_for_paths(r, &[], 10)
                .expect("no paths")
                .is_empty()
        );
    }

    mod partial {
        use super::super::*;
        use crate::git::diff;
        use crate::git::patch::{LineKind, LineSel, Pick};
        use crate::git::test_support::{commit_file, git, temp_repo};
        use std::collections::BTreeSet;

        /// Pilih baris pertama di hunk 0 dengan jenis dan teks tertentu.
        fn pick_line(raw: &str, kind: LineKind, text: &str) -> Pick {
            let fp = &crate::git::patch::FilePatch::parse(raw)[0];
            let mut set = BTreeSet::new();
            for (h, hunk) in fp.hunks.iter().enumerate() {
                for (i, l) in hunk.lines.iter().enumerate() {
                    if l.kind == kind && l.text == text {
                        set.insert(LineSel { hunk: h, line: i });
                    }
                }
            }
            assert!(!set.is_empty(), "line {text:?} not found in {raw}");
            Pick::Lines(set)
        }

        fn twenty() -> String {
            (1..=20).map(|i| format!("l{i}\n")).collect()
        }

        #[test]
        fn stage_one_of_two_hunks() {
            let Some(repo) = temp_repo("p-hunks") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", &twenty(), "base");
            let body = twenty().replace("l2\n", "L2\n").replace("l18\n", "L18\n");
            std::fs::write(r.join("f.txt"), body).expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            apply_partial(r, "f.txt", PartialOp::Stage, &shown, &Pick::Hunk(0)).expect("stage");
            let cached = git(r, &["diff", "--cached"]);
            assert!(
                cached.contains("+L2") && !cached.contains("+L18"),
                "{cached}"
            );
            let work = git(r, &["diff"]);
            assert!(work.contains("+L18") && !work.contains("+L2\n"), "{work}");
        }

        #[test]
        fn stage_single_line() {
            let Some(repo) = temp_repo("p-line") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\nd\n", "base");
            std::fs::write(r.join("f.txt"), "a\nB\nC\nd\n").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let pick = pick_line(&shown, LineKind::Added, "C");
            apply_partial(r, "f.txt", PartialOp::Stage, &shown, &pick).expect("stage");
            let cached = git(r, &["diff", "--cached"]);
            assert!(cached.contains("+C") && !cached.contains("+B"), "{cached}");
            assert_eq!(git(r, &["show", ":f.txt"]), "a\nC\nd\n");
        }

        #[test]
        fn unstage_hunk() {
            let Some(repo) = temp_repo("p-unstage") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", &twenty(), "base");
            let body = twenty().replace("l2\n", "L2\n").replace("l18\n", "L18\n");
            std::fs::write(r.join("f.txt"), body).expect("write");
            git(r, &["add", "f.txt"]);
            let shown = diff::staged(r, "f.txt", None).expect("diff");
            apply_partial(r, "f.txt", PartialOp::Unstage, &shown, &Pick::Hunk(0)).expect("unstage");
            let work = git(r, &["diff"]);
            assert!(work.contains("+L2") && !work.contains("+L18"), "{work}");
            let cached = git(r, &["diff", "--cached"]);
            assert!(
                cached.contains("+L18") && !cached.contains("+L2\n"),
                "{cached}"
            );
        }

        #[test]
        fn discard_selected_line_keeps_the_rest() {
            let Some(repo) = temp_repo("p-discard") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\nb\nc\n", "base");
            std::fs::write(r.join("f.txt"), "a\nB\nc\n").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let pick = pick_line(&shown, LineKind::Added, "B");
            apply_partial(r, "f.txt", PartialOp::Discard, &shown, &pick).expect("discard");
            assert_eq!(
                std::fs::read_to_string(r.join("f.txt")).expect("read"),
                "a\nc\n"
            );
            let work = git(r, &["diff"]);
            assert!(work.contains("-b") && !work.contains("+B"), "{work}");
            // Index tidak tersentuh.
            assert_eq!(git(r, &["diff", "--cached"]), "");
        }

        #[test]
        fn crlf_file_stages_one_line() {
            let Some(repo) = temp_repo("p-crlf") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\r\nb\r\n", "base");
            std::fs::write(r.join("f.txt"), "a\r\nB\r\nc\r\n").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let pick = pick_line(&shown, LineKind::Added, "c\r");
            apply_partial(r, "f.txt", PartialOp::Stage, &shown, &pick).expect("stage");
            assert_eq!(git(r, &["show", ":f.txt"]), "a\r\nb\r\nc\r\n");
        }

        #[test]
        fn no_newline_at_eof_line_stages() {
            let Some(repo) = temp_repo("p-eof") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\nb", "base");
            std::fs::write(r.join("f.txt"), "a\nc").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            apply_partial(r, "f.txt", PartialOp::Stage, &shown, &Pick::Hunk(0)).expect("stage");
            assert_eq!(git(r, &["show", ":f.txt"]), "a\nc");
        }

        #[test]
        fn stale_diff_is_refused() {
            let Some(repo) = temp_repo("p-stale") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\nb\n", "base");
            std::fs::write(r.join("f.txt"), "a\nB\n").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            std::fs::write(r.join("f.txt"), "a\nX\n").expect("write");
            let err = apply_partial(r, "f.txt", PartialOp::Stage, &shown, &Pick::Hunk(0))
                .expect_err("stale");
            assert!(err.to_string().contains(STALE_DIFF), "{err}");
            assert_eq!(git(r, &["diff", "--cached"]), "");
        }

        #[test]
        fn path_with_space() {
            let Some(repo) = temp_repo("p-space") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "my file.txt", "a\n", "base");
            std::fs::write(r.join("my file.txt"), "b\n").expect("write");
            let shown = diff::worktree(r, "my file.txt").expect("diff");
            apply_partial(r, "my file.txt", PartialOp::Stage, &shown, &Pick::Hunk(0))
                .expect("stage");
            assert_eq!(git(r, &["show", ":my file.txt"]), "b\n");
        }

        #[test]
        fn pick_after_no_newline_line_stages_clean() {
            let Some(repo) = temp_repo("p-eof-add") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\nb", "base");
            std::fs::write(r.join("f.txt"), "a\nb\nc\n").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let pick = pick_line(&shown, LineKind::Added, "c");
            apply_partial(r, "f.txt", PartialOp::Stage, &shown, &pick).expect("stage");
            // Baris `b` ikut mendapat newline; tidak pernah menjadi "bc".
            assert_eq!(git(r, &["show", ":f.txt"]), "a\nb\nc\n");
        }

        #[test]
        fn discard_last_line_without_newline_restores_clean() {
            let Some(repo) = temp_repo("p-eof-discard") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\nb\nc", "base");
            std::fs::write(r.join("f.txt"), "a\nb").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let pick = pick_line(&shown, LineKind::Removed, "c");
            apply_partial(r, "f.txt", PartialOp::Discard, &shown, &pick).expect("discard");
            assert_eq!(
                std::fs::read_to_string(r.join("f.txt")).expect("read"),
                "a\nb\nc"
            );
        }

        #[test]
        fn unstage_some_lines_of_new_file() {
            let Some(repo) = temp_repo("p-newfile") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "base.txt", "x\n", "base");
            std::fs::write(r.join("n.txt"), "one\ntwo\n").expect("write");
            git(r, &["add", "n.txt"]);
            let shown = diff::staged(r, "n.txt", None).expect("diff");
            let pick = pick_line(&shown, LineKind::Added, "two");
            apply_partial(r, "n.txt", PartialOp::Unstage, &shown, &pick).expect("unstage");
            assert_eq!(git(r, &["show", ":n.txt"]), "one\n");
            assert!(git(r, &["diff"]).contains("+two"));
        }

        #[test]
        fn stage_some_removed_lines_of_deleted_file() {
            let Some(repo) = temp_repo("p-delfile") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "n.txt", "one\ntwo\n", "base");
            std::fs::remove_file(r.join("n.txt")).expect("rm");
            let shown = diff::worktree(r, "n.txt").expect("diff");
            let pick = pick_line(&shown, LineKind::Removed, "one");
            apply_partial(r, "n.txt", PartialOp::Stage, &shown, &pick).expect("stage");
            assert_eq!(git(r, &["show", ":n.txt"]), "two\n");
        }

        #[cfg(unix)]
        #[test]
        fn line_pick_leaves_mode_change_alone() {
            use std::os::unix::fs::PermissionsExt;
            let Some(repo) = temp_repo("p-mode") else {
                return;
            };
            let r = &repo.0;
            git(r, &["config", "core.filemode", "true"]);
            commit_file(r, "f.txt", "a\nb\n", "base");
            std::fs::write(r.join("f.txt"), "A\nB\n").expect("write");
            std::fs::set_permissions(r.join("f.txt"), std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            assert!(shown.contains("new mode"), "{shown}");
            let pick = pick_line(&shown, LineKind::Added, "A");
            let pick = match pick {
                Pick::Lines(mut set) => {
                    if let Pick::Lines(more) = pick_line(&shown, LineKind::Removed, "a") {
                        set.extend(more);
                    }
                    Pick::Lines(set)
                }
                other => other,
            };
            apply_partial(r, "f.txt", PartialOp::Stage, &shown, &pick).expect("stage");
            let cached = git(r, &["diff", "--cached"]);
            assert!(!cached.contains("mode"), "{cached}");
            assert!(cached.contains("+A"), "{cached}");
            // Buang satu baris: mode eksekusi di working tree tetap.
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let pick = pick_line(&shown, LineKind::Added, "B");
            apply_partial(r, "f.txt", PartialOp::Discard, &shown, &pick).expect("discard");
            let mode = std::fs::metadata(r.join("f.txt"))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "mode {mode:o}");
            assert_eq!(
                std::fs::read_to_string(r.join("f.txt")).expect("read"),
                // `-b` tak terpilih tetap terhapus, hanya `+B` yang dibuang.
                "A\n"
            );
        }

        #[test]
        fn noprefix_config_patches_the_right_file() {
            let Some(repo) = temp_repo("p-noprefix") else {
                return;
            };
            let r = &repo.0;
            std::fs::create_dir_all(r.join("sub")).expect("mkdir");
            std::fs::write(r.join("f.txt"), "a\n").expect("write");
            commit_file(r, "sub/f.txt", "a\n", "base");
            git(r, &["config", "diff.noprefix", "true"]);
            std::fs::write(r.join("sub/f.txt"), "b\n").expect("write");
            let shown = diff::worktree(r, "sub/f.txt").expect("diff");
            apply_partial(r, "sub/f.txt", PartialOp::Stage, &shown, &Pick::Hunk(0)).expect("stage");
            assert_eq!(git(r, &["show", ":sub/f.txt"]), "b\n");
            assert_eq!(git(r, &["show", ":f.txt"]), "a\n");
        }

        #[test]
        fn non_utf8_is_refused() {
            let Some(repo) = temp_repo("p-latin1") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\n", "base");
            std::fs::write(r.join("f.txt"), b"caf\xe9\n").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let err = apply_partial(r, "f.txt", PartialOp::Stage, &shown, &Pick::Hunk(0))
                .expect_err("not utf8");
            assert!(err.to_string().contains("not UTF-8"), "{err}");
        }

        #[test]
        fn empty_pick_is_refused() {
            let Some(repo) = temp_repo("p-empty") else {
                return;
            };
            let r = &repo.0;
            commit_file(r, "f.txt", "a\n", "base");
            std::fs::write(r.join("f.txt"), "b\n").expect("write");
            let shown = diff::worktree(r, "f.txt").expect("diff");
            let err = apply_partial(
                r,
                "f.txt",
                PartialOp::Stage,
                &shown,
                &Pick::Lines(BTreeSet::new()),
            )
            .expect_err("empty");
            assert!(matches!(err, GitError::Parse(_)), "{err}");
        }
    }
}
