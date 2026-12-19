//! Tab rebase interaktif visual: daftar commit setelah base (tertua di
//! atas), urutkan dengan drag atau tombol panah, pilih aksi per commit,
//! sunting pesan, lalu jalankan lewat `rebase_todo::run` di job latar.

use std::collections::HashSet;

use eframe::egui;
use egui_icons::icons as i;

use super::git_jobs::{self, GitTabState, GitView};
use crate::git::history_ops::RepoState;
use crate::git::rebase_todo::{RebasePlan, TodoAction, TodoItem};
use crate::window_egui::Tabular;
use crate::window_egui::style::{self, tokens};

/// Label operasi `run_op` untuk rebase interaktif.
pub const REBASE_LABEL: &str = "Interactive rebase";

/// Penanda hasil "berhenti" di string hasil `run_op` (bukan teks UI).
const STOPPED_MARK: &str = "\u{0}rebase-stopped\u{0}";

/// State editor rencana rebase satu tab.
#[derive(Debug, Clone)]
pub struct RebaseEditor {
    pub plan: RebasePlan,
    /// Hash commit dalam urutan awal (tertua dulu).
    pub original: Vec<String>,
    /// Per hash di `original`: sudah ada di `@{upstream}`.
    pub pushed: Vec<bool>,
    pub branch: String,
    /// Dialog konfirmasi Start terbuka.
    pub confirm: bool,
    /// Item awal untuk Reset.
    pub initial: Vec<TodoItem>,
}

impl RebaseEditor {
    pub fn new(plan: RebasePlan, pushed_hashes: &HashSet<String>, branch: String) -> Self {
        let original: Vec<String> = plan.items.iter().map(|i| i.hash.clone()).collect();
        let pushed = original.iter().map(|h| pushed_hashes.contains(h)).collect();
        Self {
            initial: plan.items.clone(),
            plan,
            original,
            pushed,
            branch,
            confirm: false,
        }
    }

    pub fn is_pushed(&self, hash: &str) -> bool {
        self.original
            .iter()
            .position(|h| h == hash)
            .and_then(|i| self.pushed.get(i).copied())
            .unwrap_or(false)
    }

    /// Pindahkan baris; pesan gabungan squash ikut item terakhir grupnya.
    fn move_row(&mut self, from: usize, to: usize) {
        let by_hash: Vec<(String, String)> = self
            .plan
            .squash_messages
            .iter()
            .filter_map(|(i, m)| {
                self.plan
                    .items
                    .get(*i)
                    .map(|it| (it.hash.clone(), m.clone()))
            })
            .collect();
        move_item(&mut self.plan.items, from, to);
        self.plan.squash_messages = by_hash
            .into_iter()
            .filter_map(|(h, m)| {
                self.plan
                    .items
                    .iter()
                    .position(|it| it.hash == h)
                    .map(|i| (i, m))
            })
            .collect();
    }

    fn reset(&mut self) {
        self.plan.items = self.initial.clone();
        self.plan.squash_messages.clear();
    }
}

/// Pindahkan `items[from]` sehingga berada di indeks `to`.
pub fn move_item(items: &mut Vec<TodoItem>, from: usize, to: usize) {
    if from >= items.len() || from == to {
        return;
    }
    let it = items.remove(from);
    let to = to.min(items.len());
    items.insert(to, it);
}

fn commits(n: usize) -> String {
    if n == 1 {
        "1 commit".to_string()
    } else {
        format!("{n} commits")
    }
}

/// Teks dialog konfirmasi dan apakah tindakannya berbahaya.
pub fn confirm_text(ed: &RebaseEditor) -> (String, bool) {
    let n = ed.plan.items.len();
    if ed.plan.all_dropped() {
        return (
            format!("All {} will be removed from {}.", commits(n), ed.branch),
            true,
        );
    }
    let dropped = ed
        .plan
        .items
        .iter()
        .filter(|i| i.action == TodoAction::Drop)
        .count();
    let pushed = ed.pushed.iter().filter(|p| **p).count();
    let mut text = format!("Rewrite {} on {}?", commits(n), ed.branch);
    if dropped > 0 {
        text.push_str(&format!(" {} will be dropped.", commits(dropped)));
    }
    if pushed > 0 {
        text.push_str(&format!(
            " {pushed} of them are already pushed; you will need to force push."
        ));
    }
    (text, dropped > 0 || pushed > 0)
}

/// Bungkus alasan berhenti (dan file konflik pertama) ke string hasil op.
pub fn encode_stopped(reason: &str, conflict: Option<&str>) -> String {
    format!(
        "{STOPPED_MARK}{}{STOPPED_MARK}{reason}",
        conflict.unwrap_or("")
    )
}

/// Kebalikan [`encode_stopped`]: `(alasan, file konflik pertama)`.
pub fn decode_stopped(note: &str) -> Option<(String, Option<String>)> {
    let rest = note.strip_prefix(STOPPED_MARK)?;
    let (file, reason) = rest.split_once(STOPPED_MARK)?;
    Some((
        reason.to_string(),
        (!file.is_empty()).then(|| file.to_string()),
    ))
}

enum RowAct {
    Move(usize, usize),
}

#[allow(clippy::needless_range_loop)]
pub fn render(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    let GitView::Rebase { key, .. } = st.view.clone() else {
        return;
    };
    if st.loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Loading commits…");
        });
        return;
    }
    if let Some(e) = &st.error {
        ui.colored_label(style::theme_danger(ui.ctx()), e);
        return;
    }
    let Some(ed) = st.rebase.as_mut() else {
        return;
    };
    let (repo_state, busy) = t
        .git
        .ui(&key)
        .map(|u| (u.repo_state, u.is_busy()))
        .unwrap_or_default();

    let short_base = ed.plan.base.get(..7).unwrap_or(&ed.plan.base).to_string();
    ui.label(
        egui::RichText::new(format!("Rebase {} onto {short_base}", ed.branch))
            .size(tokens::TEXT_HEADING)
            .strong(),
    );
    ui.label(
        egui::RichText::new("Oldest commit at the top. Drag to reorder.")
            .size(tokens::TEXT_SMALL)
            .weak(),
    );
    ui.add_space(tokens::SPACE_MD);

    let mut acts: Vec<RowAct> = Vec::new();
    let ends = ed.plan.group_ends();
    let count = ed.plan.items.len();
    let warn = style::theme_warning(ui.ctx());
    let pushed: Vec<bool> = ed
        .plan
        .items
        .iter()
        .map(|it| ed.is_pushed(&it.hash))
        .collect();
    let max_h = (ui.available_height() - 80.0).max(120.0);
    egui::ScrollArea::vertical()
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for idx in 0..count {
                let frame = egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .corner_radius(tokens::RADIUS_SM);
                let (_, dropped) = ui.dnd_drop_zone::<usize, ()>(frame, |ui| {
                    let it = &mut ed.plan.items[idx];
                    ui.horizontal(|ui| {
                        ui.dnd_drag_source(
                            egui::Id::new(("git_rebase_drag", tab_id, it.hash.as_str())),
                            idx,
                            |ui| {
                                ui.label(
                                    egui::RichText::new(i::ICON_DRAG_INDICATOR.codepoint)
                                        .size(tokens::ICON_INLINE),
                                );
                            },
                        )
                        .response
                        .on_hover_text("Drag to reorder");
                        if ui
                            .add_enabled(
                                idx > 0,
                                egui::Button::new(i::ICON_ARROW_UPWARD.codepoint).frame(false),
                            )
                            .on_hover_text("Move up")
                            .clicked()
                        {
                            acts.push(RowAct::Move(idx, idx - 1));
                        }
                        if ui
                            .add_enabled(
                                idx + 1 < count,
                                egui::Button::new(i::ICON_ARROW_DOWNWARD.codepoint).frame(false),
                            )
                            .on_hover_text("Move down")
                            .clicked()
                        {
                            acts.push(RowAct::Move(idx, idx + 1));
                        }
                        egui::ComboBox::from_id_salt(("git_rebase_action", tab_id, idx))
                            .selected_text(it.action.label())
                            .width(90.0)
                            .show_ui(ui, |ui| {
                                for a in TodoAction::ALL {
                                    ui.selectable_value(&mut it.action, a, a.label());
                                }
                            });
                        if it.action != TodoAction::Reword
                            && it.new_message.as_deref() == Some(it.message.as_str())
                        {
                            it.new_message = None;
                        }
                        ui.label(egui::RichText::new(&it.short).monospace().weak());
                        let mut subject = egui::RichText::new(&it.subject);
                        if it.action == TodoAction::Drop {
                            subject = subject.strikethrough().weak();
                        }
                        ui.label(subject);
                        if pushed[idx] {
                            ui.label(
                                egui::RichText::new("pushed")
                                    .size(tokens::TEXT_CAPTION)
                                    .color(warn),
                            )
                            .on_hover_text(
                                "Already on the upstream branch; rewriting it needs a force push",
                            );
                        }
                    });
                    if it.action == TodoAction::Reword {
                        let TodoItem {
                            new_message,
                            message,
                            ..
                        } = it;
                        let msg = new_message.get_or_insert_with(|| message.clone());
                        ui.add(
                            egui::TextEdit::multiline(msg)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("Commit message"),
                        );
                    }
                });
                if ends.contains(&idx) {
                    ui.indent(("git_rebase_sq", tab_id, idx), |ui| {
                        ui.label(
                            egui::RichText::new(
                                "Combined message (optional; empty keeps git's combination)",
                            )
                            .size(tokens::TEXT_SMALL)
                            .weak(),
                        );
                        let msg = ed.plan.squash_messages.entry(idx).or_default();
                        ui.add(
                            egui::TextEdit::multiline(msg)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                    });
                }
                if let Some(from) = dropped {
                    acts.push(RowAct::Move(*from, idx));
                }
            }
        });
    for a in acts {
        match a {
            RowAct::Move(from, to) => ed.move_row(from, to),
        }
    }

    ui.add_space(tokens::SPACE_MD);
    let valid = ed.plan.validate();
    let unchanged = ed.plan.is_unchanged(&ed.original);
    if let Err(e) = &valid {
        ui.colored_label(style::theme_danger(ui.ctx()), e.to_string());
    }
    if repo_state != RepoState::Clean {
        ui.colored_label(
            warn,
            format!("{}. Continue or abort it first.", repo_state.label()),
        );
    }
    let mut cancel = false;
    ui.horizontal(|ui| {
        let can_start = valid.is_ok() && !unchanged && repo_state == RepoState::Clean && !busy;
        if ui
            .add_enabled(can_start, egui::Button::new("Start rebase"))
            .clicked()
        {
            ed.confirm = true;
        }
        if ui.button("Reset").clicked() {
            ed.reset();
        }
        if ui.button("Cancel").clicked() {
            cancel = true;
        }
        if busy {
            ui.spinner();
        }
    });

    if ed.confirm {
        let (body, danger) = confirm_text(ed);
        match style::confirm_dialog_with(
            ui.ctx(),
            &format!("git_rebase_confirm_{tab_id}"),
            &super::git_sidebar::git_confirm_spec(
                "Interactive rebase",
                &body,
                "Start rebase",
                danger,
            ),
        ) {
            style::ConfirmChoice::Pending => {}
            style::ConfirmChoice::Cancelled => ed.confirm = false,
            style::ConfirmChoice::Confirmed => {
                ed.confirm = false;
                let plan = ed.plan.clone();
                git_jobs::start_rebase(t, &key, plan);
            }
        }
    }
    if cancel {
        t.git.close_tabs.push(tab_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn item(h: &str, action: TodoAction) -> TodoItem {
        TodoItem {
            hash: h.to_string(),
            short: h.to_string(),
            subject: h.to_lowercase(),
            message: h.to_lowercase(),
            action,
            new_message: None,
        }
    }

    fn editor(items: Vec<TodoItem>, pushed: &[&str]) -> RebaseEditor {
        let plan = RebasePlan {
            base: "base".into(),
            items,
            squash_messages: BTreeMap::new(),
            head: String::new(),
            branch: String::new(),
        };
        let set = pushed.iter().map(|s| s.to_string()).collect();
        RebaseEditor::new(plan, &set, "main".into())
    }

    fn hashes(items: &[TodoItem]) -> Vec<&str> {
        items.iter().map(|i| i.hash.as_str()).collect()
    }

    #[test]
    fn move_item_cases() {
        use TodoAction::Pick;
        let base = vec![item("A", Pick), item("B", Pick), item("C", Pick)];
        let mut v = base.clone();
        move_item(&mut v, 0, 2);
        assert_eq!(hashes(&v), ["B", "C", "A"]);
        let mut v = base.clone();
        move_item(&mut v, 2, 0);
        assert_eq!(hashes(&v), ["C", "A", "B"]);
        let mut v = base.clone();
        move_item(&mut v, 1, 1);
        assert_eq!(hashes(&v), ["A", "B", "C"]);
        let mut v = base;
        move_item(&mut v, 5, 0);
        assert_eq!(hashes(&v), ["A", "B", "C"]);
    }

    #[test]
    fn squash_message_follows_its_commit() {
        use TodoAction::*;
        let mut ed = editor(
            vec![item("A", Pick), item("B", Squash), item("C", Pick)],
            &[],
        );
        ed.plan.squash_messages.insert(1, "A+B".into());
        ed.move_row(2, 0);
        assert_eq!(hashes(&ed.plan.items), ["C", "A", "B"]);
        assert_eq!(
            ed.plan.squash_messages.get(&2).map(String::as_str),
            Some("A+B")
        );
    }

    #[test]
    fn pushed_commit_detection() {
        use TodoAction::Pick;
        let ed = editor(vec![item("A", Pick), item("B", Pick)], &["A"]);
        assert!(ed.is_pushed("A"));
        assert!(!ed.is_pushed("B"));
        let (text, danger) = confirm_text(&ed);
        assert!(danger);
        assert!(text.contains("force push"), "{text}");
        assert!(text.starts_with("Rewrite 2 commits on main?"), "{text}");

        let (text, danger) = confirm_text(&editor(vec![item("A", Pick)], &[]));
        assert!(!danger);
        assert_eq!(text, "Rewrite 1 commit on main?");
    }

    #[test]
    fn all_dropped_text() {
        use TodoAction::*;
        let ed = editor(vec![item("A", Drop), item("B", Drop)], &[]);
        let (text, danger) = confirm_text(&ed);
        assert!(danger);
        assert_eq!(text, "All 2 commits will be removed from main.");

        let ed = editor(vec![item("A", Pick), item("B", Drop)], &[]);
        let (text, danger) = confirm_text(&ed);
        assert!(danger);
        assert_eq!(text, "Rewrite 2 commits on main? 1 commit will be dropped.");
    }

    #[test]
    fn stopped_round_trip() {
        let s = encode_stopped("CONFLICT in a.txt", Some("a.txt"));
        assert_eq!(
            decode_stopped(&s),
            Some(("CONFLICT in a.txt".to_string(), Some("a.txt".to_string())))
        );
        assert_eq!(
            decode_stopped(&encode_stopped("exec failed", None)),
            Some(("exec failed".to_string(), None))
        );
        assert_eq!(decode_stopped("plain note"), None);
    }
}
