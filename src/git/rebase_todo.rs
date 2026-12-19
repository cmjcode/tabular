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
    let range = format!("{base}..HEAD");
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
    })
}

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
}
