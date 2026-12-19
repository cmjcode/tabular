//! Rebase interaktif visual: model rencana (urutan dan aksi per commit),
//! validasi, render file todo git, dan menjalankannya tanpa editor.

use std::collections::BTreeMap;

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
