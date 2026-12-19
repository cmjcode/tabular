//! Rebase interaktif visual: model rencana (urutan dan aksi per commit),
//! validasi, render file todo git, dan menjalankannya tanpa editor.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{GitError, cli, log};

/// Aksi satu commit dalam rencana rebase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoAction {
    Pick,
    Reword,
    Squash,
    Fixup,
    Drop,
}

impl TodoAction {
    pub const ALL: [TodoAction; 5] = [
        TodoAction::Pick,
        TodoAction::Reword,
        TodoAction::Squash,
        TodoAction::Fixup,
        TodoAction::Drop,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pick => "Pick",
            Self::Reword => "Reword",
            Self::Squash => "Squash",
            Self::Fixup => "Fixup",
            Self::Drop => "Drop",
        }
    }

    /// Kata kunci di file todo. Reword memakai `pick` lalu baris `exec`
    /// yang meng-amend pesannya (git tidak perlu membuka editor).
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Pick | Self::Reword => "pick",
            Self::Squash => "squash",
            Self::Fixup => "fixup",
            Self::Drop => "drop",
        }
    }

    fn joins_previous(self) -> bool {
        matches!(self, Self::Squash | Self::Fixup)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub hash: String,
    pub short: String,
    pub subject: String,
    /// Pesan commit asli lengkap.
    pub message: String,
    pub action: TodoAction,
    /// Pesan baru untuk Reword; None = pesan asli.
    pub new_message: Option<String>,
}

impl TodoItem {
    /// Pesan yang dipakai untuk Reword.
    pub fn reword_message(&self) -> &str {
        self.new_message.as_deref().unwrap_or(&self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebasePlan {
    pub base: String,
    /// Tertua dulu.
    pub items: Vec<TodoItem>,
    /// Indeks item terakhir grup squash → pesan gabungan.
    pub squash_messages: BTreeMap<usize, String>,
    /// Hash HEAD saat rencana dimuat; [`run`] menolak bila HEAD sudah bergeser
    /// (commit baru di antaranya akan hilang diam-diam).
    pub head: String,
    /// Branch (`--abbrev-ref HEAD`) saat rencana dimuat.
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    #[error("The first commit cannot be squashed or fixed up; there is nothing before it to join.")]
    LeadingSquash,
    #[error("Reworded commit {0} needs a message.")]
    EmptyMessage(String),
    #[error("The range contains merge commits; interactive rebase of merges is not supported.")]
    HasMerges,
    #[error("There are no commits after the selected base.")]
    Empty,
}

impl RebasePlan {
    pub fn validate(&self) -> Result<(), PlanError> {
        if self.items.is_empty() {
            return Err(PlanError::Empty);
        }
        // Commit pertama yang tidak di-drop tidak boleh squash/fixup.
        if self
            .items
            .iter()
            .find(|i| i.action != TodoAction::Drop)
            .is_some_and(|i| i.action.joins_previous())
        {
            return Err(PlanError::LeadingSquash);
        }
        if let Some(i) = self
            .items
            .iter()
            .find(|i| i.action == TodoAction::Reword && i.reword_message().trim().is_empty())
        {
            return Err(PlanError::EmptyMessage(i.short.clone()));
        }
        Ok(())
    }

    pub fn all_dropped(&self) -> bool {
        !self.items.is_empty() && self.items.iter().all(|i| i.action == TodoAction::Drop)
    }

    /// Urutan sama, semua Pick, tanpa pesan baru: rebase tidak mengubah apa pun.
    pub fn is_unchanged(&self, original: &[String]) -> bool {
        self.items.len() == original.len()
            && self.items.iter().zip(original).all(|(i, h)| &i.hash == h)
            && self
                .items
                .iter()
                .all(|i| i.action == TodoAction::Pick && i.new_message.is_none())
            && self.squash_messages.values().all(|m| m.trim().is_empty())
    }

    /// Indeks item terakhir tiap grup squash (deret Squash/Fixup, drop di
    /// antaranya dilewati).
    pub fn group_ends(&self) -> Vec<usize> {
        let live: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.items[i].action != TodoAction::Drop)
            .collect();
        live.iter()
            .enumerate()
            .filter(|(k, i)| {
                self.items[**i].action.joins_previous()
                    && live
                        .get(k + 1)
                        .is_none_or(|n| !self.items[*n].action.joins_previous())
            })
            .map(|(_, i)| *i)
            .collect()
    }
}

/// Kutip `s` untuk `sh`: `'…'`, dengan `'` menjadi `'\''`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Baris `exec` yang meng-amend pesan HEAD dari file. Pesan tidak pernah
/// lewat shell; hanya path file yang dikutip.
fn amend_exec(path: &Path) -> String {
    format!(
        "exec git commit --amend --allow-empty --no-verify -F {}",
        sh_quote(&path.to_string_lossy())
    )
}

/// Commit setelah `base` sampai HEAD, tertua dulu. HasMerges bila ada merge.
pub fn load_plan(repo: &Path, base: &str) -> Result<RebasePlan, GitError> {
    // HEAD dibaca sekali lalu dipakai sebagai ujung range, supaya rencana dan
    // hash yang dicek di `run` sama persis.
    let (head, branch) = head_and_branch(repo)?;
    let range = format!("{base}..{head}");
    let merges = cli::run_text(repo, &["rev-list", "--merges", "--count", &range, "--"])?;
    if merges.trim().parse::<u64>().unwrap_or(0) > 0 {
        return Err(GitError::Parse(PlanError::HasMerges.to_string()));
    }
    let out = cli::run_text(repo, &["log", "--reverse", log::FORMAT, &range, "--"])?;
    let commits = log::parse(&out);
    if commits.is_empty() {
        return Err(GitError::Parse(PlanError::Empty.to_string()));
    }
    let mut items = Vec::with_capacity(commits.len());
    for c in commits {
        let message = log::message(repo, &c.hash)?;
        items.push(TodoItem {
            hash: c.hash,
            short: c.short,
            subject: c.subject,
            message,
            action: TodoAction::Pick,
            new_message: None,
        });
    }
    Ok(RebasePlan {
        base: base.to_string(),
        items,
        squash_messages: BTreeMap::new(),
        head,
        branch,
    })
}

/// Hash HEAD dan nama branch (`HEAD` bila detached).
fn head_and_branch(repo: &Path) -> Result<(String, String), GitError> {
    let head = cli::run_text(repo, &["rev-parse", "HEAD"])?
        .trim()
        .to_string();
    let branch = cli::run_text(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();
    Ok((head, branch))
}

/// Pesan penolakan bila HEAD/branch berubah sejak rencana dimuat.
pub const STALE_PLAN: &str = "The branch changed since the rebase editor was opened (new commit or branch switch). Reload the editor and try again.";

/// `base` adalah leluhur HEAD (`merge-base --is-ancestor`).
pub fn is_ancestor_of_head(repo: &Path, base: &str) -> Result<bool, GitError> {
    let (_, code) = cli::run_with_codes(
        Some(repo),
        &["merge-base", "--is-ancestor", base, "HEAD"],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
        &[0, 1],
    )?;
    Ok(code == 0)
}

/// Isi todo dan file pesan yang harus ditulis (path relatif terhadap
/// `msg_dir`). Baris `exec` memakai path lengkap di `msg_dir`.
pub fn render_todo(plan: &RebasePlan, msg_dir: &Path) -> (String, Vec<(PathBuf, String)>) {
    let ends = plan.group_ends();
    let mut lines = Vec::new();
    let mut files = Vec::new();
    for (i, it) in plan.items.iter().enumerate() {
        // Subjek hanya keterangan; git membaca hash-nya saja.
        let subject = it.subject.replace(['\n', '\r'], " ");
        lines.push(format!("{} {} {subject}", it.action.keyword(), it.hash));
        if it.action == TodoAction::Reword {
            let rel = PathBuf::from(format!("msg-{i}.txt"));
            lines.push(amend_exec(&msg_dir.join(&rel)));
            files.push((rel, it.reword_message().to_string()));
        }
        if ends.contains(&i)
            && let Some(msg) = plan.squash_messages.get(&i)
            && !msg.trim().is_empty()
        {
            let rel = PathBuf::from(format!("msg-sq-{i}.txt"));
            lines.push(amend_exec(&msg_dir.join(&rel)));
            files.push((rel, msg.clone()));
        }
    }
    let mut todo = lines.join("\n");
    todo.push('\n');
    (todo, files)
}

/// Hasil [`run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// Selesai. `note` berisi peringatan autostash (kosong bila bersih).
    Done { note: String },
    /// Berhenti karena konflik atau baris `exec` gagal; repo dalam
    /// `RepoState::Rebasing`.
    Stopped { reason: String },
}

/// Folder file pesan dan todo di dalam git dir (absolut).
fn msg_dir(repo: &Path) -> Result<PathBuf, GitError> {
    let out = cli::run_text(repo, &["rev-parse", "--git-path", "tabular-rebase"])?;
    let p = PathBuf::from(out.trim());
    Ok(if p.is_absolute() { p } else { repo.join(p) })
}

/// Hapus file pesan sisa rebase sebelumnya. Kegagalan diabaikan: folder
/// hanya berisi pesan commit milik pengguna sendiri di dalam `.git`.
pub fn cleanup(repo: &Path) {
    if let Ok(dir) = msg_dir(repo)
        && dir.exists()
        && let Err(e) = std::fs::remove_dir_all(&dir)
    {
        ::log::warn!("[GIT] rebase message folder not removed: {e}");
    }
}

/// Peringatan bila perubahan lokal yang di-autostash bentrok saat
/// dikembalikan (git tetap exit 0).
fn autostash_note(repo: &Path) -> String {
    let files =
        cli::run_text(repo, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
    let files: Vec<&str> = files.lines().filter(|l| !l.is_empty()).collect();
    if files.is_empty() {
        return String::new();
    }
    format!(
        "Rebase completed, but your local changes conflict with it in: {}. Resolve the conflicts; the original changes are still in the stash (\"autostash\").",
        files.join(", ")
    )
}

/// Jalankan rencana dengan `git rebase -i` tanpa editor: todo disalin oleh
/// `GIT_SEQUENCE_EDITOR`, pesan baru dipasang lewat baris `exec`.
pub fn run(repo: &Path, plan: &RebasePlan) -> Result<RebaseOutcome, GitError> {
    plan.validate()
        .map_err(|e| GitError::Parse(e.to_string()))?;
    // Rencana dibuat dari HEAD lama: commit baru atau pindah branch membuat
    // commit yang tidak ada di todo ikut terbuang.
    let (head, branch) = head_and_branch(repo)?;
    if plan.head.is_empty() || head != plan.head || branch != plan.branch {
        return Err(GitError::Command {
            action: "rebase".to_string(),
            detail: STALE_PLAN.to_string(),
        });
    }
    let dir = msg_dir(repo)?;
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    let (todo, files) = render_todo(plan, &dir);
    for (rel, body) in &files {
        std::fs::write(dir.join(rel), body)?;
    }
    let todo_path = dir.join("todo");
    std::fs::write(&todo_path, todo)?;

    let seq = format!("cp {}", sh_quote(&todo_path.to_string_lossy()));
    let env = [
        ("GIT_SEQUENCE_EDITOR", seq.as_str()),
        ("GIT_EDITOR", "true"),
    ];
    let mut opts = cli::RunOpts {
        env: &env,
        ..Default::default()
    };
    let res = cli::run_opts(
        Some(repo),
        &[
            "-c",
            "core.editor=true",
            // Jaring kedua: git sendiri menolak todo yang kehilangan commit.
            "-c",
            "rebase.missingCommitsCheck=error",
            "rebase",
            "-i",
            "--autostash",
            &plan.base,
        ],
        &cli::NEVER,
        cli::DEFAULT_TIMEOUT,
        &mut opts,
    );
    match res {
        Ok(_) => {
            cleanup(repo);
            Ok(RebaseOutcome::Done {
                note: autostash_note(repo),
            })
        }
        Err(GitError::Command { detail, .. })
            if super::history_ops::state(repo).ok()
                == Some(super::history_ops::RepoState::Rebasing) =>
        {
            // File pesan tetap ada: baris exec berikutnya masih membutuhkannya
            // setelah Continue.
            Ok(RebaseOutcome::Stopped { reason: detail })
        }
        Err(e) => {
            cleanup(repo);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn item(h: &str, action: TodoAction) -> TodoItem {
        TodoItem {
            hash: h.to_string(),
            short: h.to_string(),
            subject: h.to_lowercase(),
            message: format!("{} message", h.to_lowercase()),
            action,
            new_message: None,
        }
    }

    pub(super) fn plan(items: Vec<TodoItem>) -> RebasePlan {
        RebasePlan {
            base: "base".into(),
            items,
            squash_messages: BTreeMap::new(),
            head: String::new(),
            branch: String::new(),
        }
    }

    #[test]
    fn validate_rules() {
        use TodoAction::*;
        assert_eq!(
            plan(vec![item("A", Squash), item("B", Pick)]).validate(),
            Err(PlanError::LeadingSquash)
        );
        assert_eq!(
            plan(vec![item("A", Drop), item("B", Fixup)]).validate(),
            Err(PlanError::LeadingSquash)
        );
        let mut rw = item("B", Reword);
        rw.new_message = Some("  ".into());
        assert_eq!(
            plan(vec![item("A", Pick), rw]).validate(),
            Err(PlanError::EmptyMessage("B".into()))
        );
        let dropped = plan(vec![item("A", Drop), item("B", Drop)]);
        assert_eq!(dropped.validate(), Ok(()));
        assert!(dropped.all_dropped());
        assert_eq!(plan(Vec::new()).validate(), Err(PlanError::Empty));

        let p = plan(vec![item("A", Pick), item("B", Pick)]);
        assert!(p.is_unchanged(&["A".into(), "B".into()]));
        assert!(!p.is_unchanged(&["B".into(), "A".into()]));
        assert!(
            !plan(vec![item("A", Pick), item("B", Drop)]).is_unchanged(&["A".into(), "B".into()])
        );
    }

    #[test]
    fn sh_quote_cases() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn todo_for_reword_and_squash() {
        use TodoAction::*;
        let mut b = item("B", Reword);
        b.new_message = Some("New B".into());
        let mut p = plan(vec![item("A", Pick), b, item("C", Pick), item("D", Squash)]);
        p.squash_messages.insert(3, "C+D".into());
        let dir = Path::new("/tmp/x");
        let (todo, files) = render_todo(&p, dir);
        let lines: Vec<&str> = todo.lines().collect();
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0], "pick A a");
        assert_eq!(lines[1], "pick B b");
        assert!(lines[2].starts_with("exec git commit --amend --allow-empty --no-verify -F '"));
        assert!(lines[2].ends_with("msg-1.txt'"));
        assert_eq!(lines[3], "pick C c");
        assert_eq!(lines[4], "squash D d");
        assert!(lines[5].ends_with("msg-sq-3.txt'"));
        assert_eq!(
            files,
            vec![
                (PathBuf::from("msg-1.txt"), "New B".to_string()),
                (PathBuf::from("msg-sq-3.txt"), "C+D".to_string()),
            ]
        );
        let (todo, _) = render_todo(&plan(vec![item("A", Drop)]), dir);
        assert_eq!(todo, "drop A a\n");
    }

    #[test]
    fn load_plan_refuses_merges() {
        use crate::git::test_support::{commit_file, git, temp_repo};
        let Some(r) = temp_repo("rb-merge") else {
            return;
        };
        let base = commit_file(&r.0, "a.txt", "a\n", "base");
        git(&r.0, &["checkout", "-q", "-b", "side"]);
        commit_file(&r.0, "s.txt", "s\n", "side");
        git(&r.0, &["checkout", "-q", "-"]);
        commit_file(&r.0, "m.txt", "m\n", "main");
        git(&r.0, &["merge", "-q", "--no-ff", "side", "-m", "merge"]);
        let e = load_plan(&r.0, &base).expect_err("merges");
        assert!(
            e.to_string().contains(&PlanError::HasMerges.to_string()),
            "{e}"
        );
    }

    #[test]
    fn load_plan_oldest_first() {
        use crate::git::test_support::{commit_file, temp_repo};
        let Some(r) = temp_repo("rb-order") else {
            return;
        };
        let base = commit_file(&r.0, "a.txt", "a\n", "base");
        for n in ["one", "two", "three"] {
            commit_file(&r.0, &format!("{n}.txt"), n, n);
        }
        let p = load_plan(&r.0, &base).expect("plan");
        let subjects: Vec<&str> = p.items.iter().map(|i| i.subject.as_str()).collect();
        assert_eq!(subjects, ["one", "two", "three"]);
        assert!(is_ancestor_of_head(&r.0, &base).expect("ancestor"));
        assert_eq!(p.items[0].message, "one");
    }

    #[test]
    fn group_ends_skip_drops() {
        use TodoAction::*;
        let p = plan(vec![
            item("A", Pick),
            item("B", Squash),
            item("C", Drop),
            item("D", Fixup),
            item("E", Pick),
            item("F", Squash),
        ]);
        assert_eq!(p.group_ends(), vec![3, 5]);
    }

    /// Base + c1..c5, satu file per commit. Mengembalikan hash base.
    fn five(r: &Path) -> String {
        use crate::git::test_support::commit_file;
        let base = commit_file(r, "base.txt", "base\n", "base");
        for n in 1..=5 {
            commit_file(
                r,
                &format!("c{n}.txt"),
                &format!("c{n}\n"),
                &format!("c{n}"),
            );
        }
        base
    }

    fn subjects(r: &Path, base: &str) -> Vec<String> {
        crate::git::test_support::git(r, &["log", "--format=%s", &format!("{base}..HEAD")])
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn by_subject(p: &RebasePlan, s: &str) -> TodoItem {
        p.items
            .iter()
            .find(|i| i.subject == s)
            .cloned()
            .expect("item")
    }

    #[test]
    fn reorder_and_drop() {
        use crate::git::test_support::temp_repo;
        let Some(r) = temp_repo("rb-reorder") else {
            return;
        };
        let base = five(&r.0);
        let full = load_plan(&r.0, &base).expect("plan");
        let mut p = full.clone();
        let mut c4 = by_subject(&full, "c4");
        c4.action = TodoAction::Drop;
        let mut c5 = by_subject(&full, "c5");
        c5.action = TodoAction::Drop;
        p.items = vec![
            by_subject(&full, "c2"),
            by_subject(&full, "c1"),
            by_subject(&full, "c3"),
            c4,
            c5,
        ];
        assert!(matches!(
            run(&r.0, &p).expect("run"),
            RebaseOutcome::Done { .. }
        ));
        assert_eq!(subjects(&r.0, &base), ["c3", "c1", "c2"]);
        assert!(!msg_dir(&r.0).expect("dir").exists());
    }

    #[test]
    fn stale_plan_is_refused() {
        use crate::git::test_support::{commit_file, git, temp_repo};
        let Some(r) = temp_repo("rb-stale") else {
            return;
        };
        let base = commit_file_base(&r.0);
        let p = load_plan(&r.0, &base).expect("plan");
        // Commit baru setelah editor dibuka: rencana lama tidak memuatnya.
        commit_file(&r.0, "late.txt", "late\n", "late");
        let before = git(&r.0, &["rev-parse", "HEAD"]);
        match run(&r.0, &p) {
            Err(GitError::Command { detail, .. }) => assert_eq!(detail, STALE_PLAN),
            o => panic!("{o:?}"),
        }
        assert_eq!(git(&r.0, &["rev-parse", "HEAD"]), before);
        assert_eq!(subjects(&r.0, &base), ["late", "c3", "c2", "c1"]);

        // Pindah branch juga ditolak walau HEAD-nya sama.
        let p = load_plan(&r.0, &base).expect("plan");
        git(&r.0, &["checkout", "-q", "-b", "other"]);
        assert!(matches!(run(&r.0, &p), Err(GitError::Command { .. })));
    }

    #[test]
    fn squash_and_fixup() {
        use crate::git::test_support::temp_repo;
        let Some(r) = temp_repo("rb-squash") else {
            return;
        };
        let base = commit_file_base(&r.0);
        let mut p = load_plan(&r.0, &base).expect("plan");
        p.items[1].action = TodoAction::Squash;
        p.items[2].action = TodoAction::Fixup;
        p.squash_messages.insert(2, "one+two".into());
        // Grup berakhir di indeks 2; pesan gabungan disimpan di sana.
        assert_eq!(p.group_ends(), vec![2]);
        assert!(matches!(
            run(&r.0, &p).expect("run"),
            RebaseOutcome::Done { .. }
        ));
        assert_eq!(subjects(&r.0, &base), ["one+two"]);
        let head = crate::git::test_support::git(&r.0, &["rev-parse", "HEAD"]);
        assert_eq!(log::message(&r.0, head.trim()).expect("msg"), "one+two");
        for f in ["c1.txt", "c2.txt", "c3.txt"] {
            assert!(r.0.join(f).is_file(), "{f}");
        }
    }

    /// Base + c1..c3.
    fn commit_file_base(r: &Path) -> String {
        use crate::git::test_support::commit_file;
        let base = commit_file(r, "base.txt", "base\n", "base");
        for n in 1..=3 {
            commit_file(
                r,
                &format!("c{n}.txt"),
                &format!("c{n}\n"),
                &format!("c{n}"),
            );
        }
        base
    }

    const TRICKY: &str = "Fix $HOME `id` \"q\" it's\nbody \u{fc}n\u{ef}code";

    fn reword_first(tag: &str) {
        use crate::git::test_support::temp_repo;
        let Some(r) = temp_repo(tag) else {
            return;
        };
        let base = commit_file_base(&r.0);
        let mut p = load_plan(&r.0, &base).expect("plan");
        p.items[0].action = TodoAction::Reword;
        p.items[0].new_message = Some(TRICKY.into());
        assert!(matches!(
            run(&r.0, &p).expect("run"),
            RebaseOutcome::Done { .. }
        ));
        let first = crate::git::test_support::git(
            &r.0,
            &["rev-list", "--reverse", &format!("{base}..HEAD")],
        );
        let first = first.lines().next().expect("first commit");
        assert_eq!(log::message(&r.0, first).expect("msg"), TRICKY.trim_end());
        assert_eq!(subjects(&r.0, &base).len(), 3);
    }

    #[test]
    fn reword_message_with_shell_characters() {
        reword_first("rb-reword");
    }

    #[test]
    fn rebase_in_path_with_quote_and_space() {
        reword_first("it's a dir");
    }

    #[test]
    fn conflict_stops() {
        use crate::git::history_ops::{RepoState, abort_op, state};
        use crate::git::test_support::{commit_file, git, temp_repo};
        let Some(r) = temp_repo("rb-conflict") else {
            return;
        };
        let base = commit_file(&r.0, "base.txt", "base\n", "base");
        commit_file(&r.0, "c1.txt", "c1\n", "c1");
        commit_file(&r.0, "same.txt", "two\n", "c2");
        commit_file(&r.0, "c3.txt", "c3\n", "c3");
        commit_file(&r.0, "same.txt", "four\n", "c4");
        let old = git(&r.0, &["rev-parse", "HEAD"]);
        let full = load_plan(&r.0, &base).expect("plan");
        let mut p = full.clone();
        let mut c3 = by_subject(&full, "c3");
        c3.action = TodoAction::Drop;
        p.items = vec![
            by_subject(&full, "c1"),
            by_subject(&full, "c4"),
            by_subject(&full, "c2"),
            c3,
        ];
        let out = run(&r.0, &p).expect("run");
        assert!(matches!(out, RebaseOutcome::Stopped { .. }), "{out:?}");
        assert_eq!(state(&r.0).expect("state"), RepoState::Rebasing);
        abort_op(&r.0, RepoState::Rebasing).expect("abort");
        assert_eq!(git(&r.0, &["rev-parse", "HEAD"]), old);
        cleanup(&r.0);
        assert!(!msg_dir(&r.0).expect("dir").exists());
    }

    #[test]
    fn dirty_tree_is_autostashed() {
        use crate::git::test_support::temp_repo;
        let Some(r) = temp_repo("rb-dirty") else {
            return;
        };
        let base = commit_file_base(&r.0);
        std::fs::write(r.0.join("base.txt"), "local edit\n").expect("edit");
        let mut p = load_plan(&r.0, &base).expect("plan");
        p.items.swap(0, 2);
        match run(&r.0, &p).expect("run") {
            RebaseOutcome::Done { note } => assert!(note.is_empty(), "{note}"),
            o => panic!("{o:?}"),
        }
        assert_eq!(subjects(&r.0, &base), ["c1", "c2", "c3"]);
        assert_eq!(
            std::fs::read_to_string(r.0.join("base.txt")).expect("read"),
            "local edit\n"
        );
    }
}
