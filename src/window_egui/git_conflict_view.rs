//! Editor konflik merge 3-way di tab Git: per blok pilih sisi current,
//! incoming, keduanya, atau edit manual; simpan lalu tandai selesai.
//!
//! Semua I/O (muat, simpan, `git add`) berjalan sebagai job di `git_jobs`;
//! fungsi di sini hanya merender state dan mengumpulkan aksi.

use eframe::egui;
use egui_icons::icons as i;

use super::git_jobs::{self, ConflictEditor, GitTabState, GitView, SidebarConfirm, WholeAction};
use crate::git::conflict::{self, ConflictContent, Resolution, Segment, Side};
use crate::git::status::{ChangeKind, ConflictKind, FileChange};
use crate::window_egui::Tabular;
use crate::window_egui::style::{self, tokens};

/// Teks di antara blok lebih panjang dari ini diringkas.
const CONTEXT_KEEP: usize = 3;

/// Aksi yang dijalankan setelah render (butuh `&mut Tabular`).
enum Act {
    Save,
    Whole(WholeAction),
    Confirm(SidebarConfirm),
    Reload,
    OpenDiff,
    Continue,
}

/// Render tab konflik.
pub fn render(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    let GitView::Conflict { key, path, .. } = st.view.clone() else {
        return;
    };
    let (state, done) = t
        .git
        .ui(&key)
        .map(|u| {
            let done = u.status.as_ref().is_some_and(|s| s.conflicted.is_empty());
            (u.repo_state, done)
        })
        .unwrap_or_default();
    let names = conflict::side_labels(state);
    let busy = t.git.is_busy(&key);
    let mut acts: Vec<Act> = Vec::new();

    continue_banner(ui, state, done, busy, &mut acts);
    header(
        ui,
        tab_id,
        &path,
        st.conflict.as_mut(),
        names,
        busy,
        &mut acts,
    );
    ui.separator();

    if let Some(e) = &st.error {
        ui.colored_label(style::theme_danger(ui.ctx()), e);
        ui.horizontal(|ui| {
            if ui.button("Reload").clicked() {
                acts.push(Act::Reload);
            }
            if ui.button("Open in diff view").clicked() {
                acts.push(Act::OpenDiff);
            }
        });
    } else if st.loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Loading conflict…");
        });
    } else if let Some(ed) = st.conflict.as_mut() {
        body(ui, tab_id, &path, ed, names, busy, &mut acts);
    }

    for act in acts {
        match act {
            Act::Save => git_jobs::save_conflict_in(t, tab_id, st),
            Act::Whole(w) => git_jobs::run_whole_action_in(t, tab_id, st, w),
            Act::Confirm(c) => t.git.confirm = Some((key.clone(), c)),
            Act::Reload => {
                git_jobs::refresh_all(t, &key);
                git_jobs::load_conflict_in(t, tab_id, st);
            }
            Act::OpenDiff => {
                let change = FileChange {
                    path: path.clone(),
                    orig_path: None,
                    kind: ChangeKind::Conflicted,
                };
                git_jobs::open_file_diff(t, &key, &change, git_jobs::DiffSource::Conflict);
            }
            Act::Continue => git_jobs::continue_operation(t, &key),
        }
    }
}

/// Spanduk "semua konflik selesai" dengan tombol lanjutkan operasi.
fn continue_banner(
    ui: &mut egui::Ui,
    state: crate::git::history_ops::RepoState,
    no_conflicts: bool,
    busy: bool,
    acts: &mut Vec<Act>,
) {
    let Some(verb) = continue_verb(state) else {
        return;
    };
    if !no_conflicts {
        return;
    }
    style::theme_alert_frame(ui.ctx(), false).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("All conflicts resolved.").strong());
            if ui
                .add_enabled(
                    !busy,
                    style::btn_primary_ctx(ui.ctx(), format!("Continue {verb}")),
                )
                .clicked()
            {
                acts.push(Act::Continue);
            }
        });
    });
}

/// Kata kerja tombol lanjutkan; `None` bila tidak ada operasi berhenti.
pub(crate) fn continue_verb(state: crate::git::history_ops::RepoState) -> Option<&'static str> {
    use crate::git::history_ops::RepoState as S;
    match state {
        S::Clean => None,
        S::Merging => Some("merge"),
        S::Rebasing => Some("rebase"),
        S::CherryPicking => Some("cherry-pick"),
        S::Reverting => Some("revert"),
    }
}

fn header(
    ui: &mut egui::Ui,
    tab_id: usize,
    path: &str,
    ed: Option<&mut ConflictEditor>,
    names: (&str, &str),
    busy: bool,
    acts: &mut Vec<Act>,
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(i::ICON_CALL_MERGE.codepoint).size(tokens::TEXT_HEADING));
        ui.label(egui::RichText::new(path).strong().size(tokens::TEXT_TITLE));
        let Some(ed) = ed else {
            return;
        };
        if let Some(kind) = ed.kind {
            style::render_badge(
                ui,
                &conflict::kind_label(kind, names),
                style::nav_track(ui.ctx()),
                style::nav_text_strong(ui.ctx()),
            );
        }
        let total = ed.block_count();
        if total > 0 {
            ui.label(
                egui::RichText::new(format!("{} of {total} resolved", ed.resolved_count()))
                    .color(style::theme_muted_text(ui.ctx())),
            );
            if ui
                .add_enabled(
                    ed.current > 0,
                    egui::Button::new(i::ICON_ARROW_UPWARD.codepoint),
                )
                .on_hover_text("Previous conflict")
                .clicked()
            {
                ed.current -= 1;
                ed.scroll_to_current = true;
            }
            if ui
                .add_enabled(
                    ed.current + 1 < total,
                    egui::Button::new(i::ICON_ARROW_DOWNWARD.codepoint),
                )
                .on_hover_text("Next conflict")
                .clicked()
            {
                ed.current += 1;
                ed.scroll_to_current = true;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ed.saving {
                ui.spinner();
                ui.label("Saving…");
                return;
            }
            // Operasi git lain di repository ini (atau simpan) masih berjalan.
            if busy {
                ui.spinner();
            }
            if total > 0 {
                let ready = ed.resolved_count() == total;
                if ui
                    .add_enabled(
                        ready && !busy,
                        style::btn_primary_ctx(ui.ctx(), "Save and mark resolved"),
                    )
                    .on_disabled_hover_text(if busy {
                        "Another git operation is still running in this repository"
                    } else {
                        "Resolve every conflict block first"
                    })
                    .clicked()
                {
                    acts.push(Act::Save);
                }
                ui.add_enabled_ui(!busy, |ui| {
                    ui.menu_button("More", |ui| {
                        if ui.button(format!("Replace with {}…", names.0)).clicked() {
                            acts.push(Act::Confirm(SidebarConfirm::ConflictTakeSide {
                                tab_id,
                                path: path.to_string(),
                                side: Side::Ours,
                            }));
                            ui.close();
                        }
                        if ui.button(format!("Replace with {}…", names.1)).clicked() {
                            acts.push(Act::Confirm(SidebarConfirm::ConflictTakeSide {
                                tab_id,
                                path: path.to_string(),
                                side: Side::Theirs,
                            }));
                            ui.close();
                        }
                    });
                });
            }
        });
    });
}

/// Tampilan isi tab konflik.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyMode {
    /// File tidak ada dan jenis konflik tidak diketahui: hanya muat ulang.
    Missing,
    /// File tidak ada di working tree (DD, atau dihapus manual): tawarkan hapus.
    MissingDeletable,
    KeepOrDelete,
    Binary,
    Blocks,
    /// Ada baris mirip penanda yang tidak terbaca: jangan tawarkan "Keep".
    Unreadable,
}

/// Blok yang terbaca selalu menang atas jenis konflik (AU/UA hasil
/// rename/rename juga berisi penanda).
pub(crate) fn body_mode(content: &ConflictContent, kind: Option<ConflictKind>) -> BodyMode {
    match content {
        ConflictContent::Missing if kind.is_some() => BodyMode::MissingDeletable,
        ConflictContent::Missing => BodyMode::Missing,
        ConflictContent::Text { doc, .. } if doc.block_count() > 0 => BodyMode::Blocks,
        ConflictContent::Text { doc, .. } if doc.has_stray_markers() => BodyMode::Unreadable,
        ConflictContent::Text { .. } => BodyMode::KeepOrDelete,
        ConflictContent::Binary { .. } if kind.is_none_or(|k| k.has_markers()) => BodyMode::Binary,
        ConflictContent::Binary { .. } => BodyMode::KeepOrDelete,
    }
}

fn body(
    ui: &mut egui::Ui,
    tab_id: usize,
    path: &str,
    ed: &mut ConflictEditor,
    names: (&str, &str),
    busy: bool,
    acts: &mut Vec<Act>,
) {
    let muted = style::theme_muted_text(ui.ctx());
    let enabled = !ed.saving && !busy;
    match body_mode(&ed.content, ed.kind) {
        BodyMode::Missing => {
            ui.label("The file no longer exists. Reload the repository.");
            if ui.button("Reload").clicked() {
                acts.push(Act::Reload);
            }
        }
        BodyMode::MissingDeletable => card(ui, |ui| {
            ui.label(egui::RichText::new(kind_explanation(ed.kind, names)).strong());
            ui.label(
                egui::RichText::new(
                    "The file is not in the working tree. Delete it to mark the conflict resolved.",
                )
                .color(muted),
            );
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(enabled, egui::Button::new("Delete file…"))
                    .clicked()
                {
                    acts.push(Act::Confirm(SidebarConfirm::ConflictDelete {
                        tab_id,
                        path: path.to_string(),
                    }));
                }
                if ui.button("Reload").clicked() {
                    acts.push(Act::Reload);
                }
            });
        }),
        BodyMode::Unreadable => card(ui, |ui| {
            ui.label(
                egui::RichText::new(
                    "This file still contains conflict markers that Tabular cannot read.",
                )
                .strong(),
            );
            ui.label(
                egui::RichText::new("Resolve it in the diff view or in your editor, then reload.")
                    .color(muted),
            );
            ui.horizontal(|ui| {
                if ui.button("Open in diff view").clicked() {
                    acts.push(Act::OpenDiff);
                }
                if ui.button("Reload").clicked() {
                    acts.push(Act::Reload);
                }
            });
        }),
        BodyMode::KeepOrDelete => keep_or_delete_card(ui, tab_id, path, ed, names, enabled, acts),
        BodyMode::Binary => {
            card(ui, |ui| {
                ui.label(egui::RichText::new("This file is binary.").strong());
                ui.label(egui::RichText::new("Pick the version to keep as a whole.").color(muted));
                ui.horizontal(|ui| {
                    let use_ours = format!("Use {}", conflict::lower_first(names.0));
                    let use_theirs = format!("Use {}", conflict::lower_first(names.1));
                    if ui
                        .add_enabled(enabled, egui::Button::new(use_ours))
                        .clicked()
                    {
                        acts.push(Act::Whole(WholeAction::Take(Side::Ours)));
                    }
                    if ui
                        .add_enabled(enabled, egui::Button::new(use_theirs))
                        .clicked()
                    {
                        acts.push(Act::Whole(WholeAction::Take(Side::Theirs)));
                    }
                });
            });
        }
        BodyMode::Blocks => text_conflicts(ui, tab_id, ed, names, enabled),
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(tokens::SPACE_MD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn kind_explanation(kind: Option<ConflictKind>, (ours, theirs): (&str, &str)) -> String {
    let (ours_l, theirs_l) = (conflict::lower_first(ours), conflict::lower_first(theirs));
    match kind {
        Some(ConflictKind::DeletedByUs) => {
            format!("{ours} deleted this file; {theirs_l} changed it.")
        }
        Some(ConflictKind::DeletedByThem) => {
            format!("{theirs} deleted this file; {ours_l} changed it.")
        }
        Some(ConflictKind::AddedByUs) => format!("Only {ours_l} added this file."),
        Some(ConflictKind::AddedByThem) => format!("Only {theirs_l} added this file."),
        Some(ConflictKind::BothDeleted) => "Both sides deleted this file.".to_string(),
        _ => "This file has no conflict markers left.".to_string(),
    }
}

fn keep_or_delete_card(
    ui: &mut egui::Ui,
    tab_id: usize,
    path: &str,
    ed: &ConflictEditor,
    names: (&str, &str),
    enabled: bool,
    acts: &mut Vec<Act>,
) {
    card(ui, |ui| {
        ui.label(egui::RichText::new(kind_explanation(ed.kind, names)).strong());
        ui.label(
            egui::RichText::new("Keep the file as it is in the working tree, or delete it.")
                .color(style::theme_muted_text(ui.ctx())),
        );
        ui.horizontal(|ui| {
            if ui
                .add_enabled(enabled, egui::Button::new("Keep file"))
                .clicked()
            {
                acts.push(Act::Whole(WholeAction::Keep));
            }
            if ui
                .add_enabled(enabled, egui::Button::new("Delete file…"))
                .clicked()
            {
                acts.push(Act::Confirm(SidebarConfirm::ConflictDelete {
                    tab_id,
                    path: path.to_string(),
                }));
            }
        });
    });
}

/// Ringkas teks di antara blok: 3 baris awal, 3 baris akhir.
pub(crate) fn summarize_text(text: &str) -> (Vec<&str>, usize, Vec<&str>) {
    let lines: Vec<&str> = text
        .split_inclusive('\n')
        .map(|l| l.trim_end_matches(['\r', '\n']))
        .collect();
    if lines.len() <= CONTEXT_KEEP * 2 + 1 {
        return (lines, 0, Vec::new());
    }
    let hidden = lines.len() - CONTEXT_KEEP * 2;
    (
        lines[..CONTEXT_KEEP].to_vec(),
        hidden,
        lines[lines.len() - CONTEXT_KEEP..].to_vec(),
    )
}

fn mono(text: &str) -> egui::RichText {
    egui::RichText::new(text).family(egui::FontFamily::Monospace)
}

/// Tampilkan teks blok tanpa akhir baris ganda.
fn block_text(ui: &mut egui::Ui, text: &str) {
    let shown = text.strip_suffix('\n').unwrap_or(text);
    let shown = shown.strip_suffix('\r').unwrap_or(shown);
    if shown.is_empty() {
        ui.label(
            egui::RichText::new("(empty)")
                .italics()
                .color(style::theme_muted_text(ui.ctx())),
        );
    } else {
        ui.label(mono(&shown.replace('\r', "")));
    }
}

fn text_conflicts(
    ui: &mut egui::Ui,
    tab_id: usize,
    ed: &mut ConflictEditor,
    names: (&str, &str),
    enabled: bool,
) {
    let total = ed.block_count();
    // Pinjam isi sementara (tanpa clone per frame) karena kartu blok butuh `&mut ed`.
    let content = std::mem::replace(&mut ed.content, ConflictContent::Missing);
    if let ConflictContent::Text { doc, .. } = &content {
        text_segments(ui, tab_id, ed, &doc.segments, total, names, enabled);
    }
    ed.content = content;
}

fn text_segments(
    ui: &mut egui::Ui,
    tab_id: usize,
    ed: &mut ConflictEditor,
    segments: &[Segment],
    total: usize,
    names: (&str, &str),
    enabled: bool,
) {
    let muted = style::theme_muted_text(ui.ctx());
    egui::ScrollArea::vertical()
        .id_salt(("git_conflict", tab_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut bi = 0;
            for seg in segments {
                match seg {
                    Segment::Text(text) => {
                        let (head, hidden, tail) = summarize_text(text);
                        for l in head {
                            ui.label(mono(l).color(muted));
                        }
                        if hidden > 0 {
                            ui.label(
                                egui::RichText::new(format!("… {hidden} unchanged lines"))
                                    .italics()
                                    .color(muted),
                            );
                        }
                        for l in tail {
                            ui.label(mono(l).color(muted));
                        }
                    }
                    Segment::Conflict(block) => {
                        let resp = conflict_card(ui, ed, bi, total, block, names, enabled);
                        if ed.scroll_to_current && ed.current == bi {
                            resp.scroll_to_me(Some(egui::Align::TOP));
                            ed.scroll_to_current = false;
                        }
                        bi += 1;
                    }
                }
            }
        });
}

/// Teks awal mode edit: pilihan sekarang, atau current lalu incoming.
pub(crate) fn draft_for(block: &conflict::ConflictBlock, choice: &Resolution) -> String {
    conflict::resolve_block(block, choice)
        .unwrap_or_else(|| format!("{}{}", block.ours, block.theirs))
}

fn conflict_card(
    ui: &mut egui::Ui,
    ed: &mut ConflictEditor,
    bi: usize,
    total: usize,
    block: &conflict::ConflictBlock,
    (ours_name, theirs_name): (&str, &str),
    enabled: bool,
) -> egui::Response {
    let muted = style::theme_muted_text(ui.ctx());
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(tokens::SPACE_MD as i8))
        .stroke(egui::Stroke::new(
            1.0,
            if ed.current == bi {
                style::theme_info(ui.ctx())
            } else {
                ui.visuals().widgets.noninteractive.bg_stroke.color
            },
        ))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("Conflict {} of {total}", bi + 1)).strong());
                ui.label(egui::RichText::new(format!("line {}", block.start_line)).color(muted));
            });
            ui.columns(2, |cols| {
                let label = |name: &str, marker: &str| {
                    if marker.is_empty() {
                        name.to_string()
                    } else {
                        format!("{name} ({marker})")
                    }
                };
                cols[0].label(egui::RichText::new(label(ours_name, &block.ours_label)).strong());
                block_text(&mut cols[0], &block.ours);
                cols[1]
                    .label(egui::RichText::new(label(theirs_name, &block.theirs_label)).strong());
                block_text(&mut cols[1], &block.theirs);
            });
            if let Some(base) = &block.base {
                egui::CollapsingHeader::new("Base")
                    .id_salt(("conflict_base", bi))
                    .show(ui, |ui| block_text(ui, base));
            }
            ui.add_space(tokens::SPACE_XS);
            let choice = ed.choices[bi].clone();
            let mut pick: Option<Resolution> = None;
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (label, r) in conflict::choice_labels((ours_name, theirs_name)) {
                        if ui.selectable_label(choice == r, label).clicked() {
                            pick = Some(r);
                        }
                    }
                    if block.base.is_some()
                        && ui
                            .selectable_label(choice == Resolution::Base, "Accept base")
                            .clicked()
                    {
                        pick = Some(Resolution::Base);
                    }
                    let editing = ed.editing == Some(bi);
                    if ui
                        .selectable_label(
                            editing || matches!(choice, Resolution::Custom(_)),
                            "Edit",
                        )
                        .clicked()
                    {
                        if editing {
                            ed.editing = None;
                        } else {
                            ed.drafts[bi] = draft_for(block, &choice);
                            ed.choices[bi] = Resolution::Custom(ed.drafts[bi].clone());
                            ed.editing = Some(bi);
                        }
                        ed.current = bi;
                    }
                });
            });
            if let Some(r) = pick {
                ed.choices[bi] = r;
                ed.editing = None;
                ed.current = bi;
            }
            ui.add_space(tokens::SPACE_XS);
            ui.label(egui::RichText::new("Result").color(muted));
            if ed.editing == Some(bi) {
                let resp = ui.add_enabled(
                    enabled,
                    egui::TextEdit::multiline(&mut ed.drafts[bi])
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(4),
                );
                if resp.changed() {
                    ed.choices[bi] = Resolution::Custom(ed.drafts[bi].clone());
                }
            } else {
                match conflict::resolve_block(block, &ed.choices[bi]) {
                    Some(text) => block_text(ui, &text),
                    None => {
                        ui.label(
                            egui::RichText::new("Pick a side or edit the result.")
                                .italics()
                                .color(muted),
                        );
                    }
                }
            }
        })
        .response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_mode_prefers_blocks_and_guards_keep() {
        use crate::git::conflict::ConflictDoc;
        let text = |t: &str| ConflictContent::Text {
            doc: ConflictDoc::parse(t).expect("parse"),
            hash: 0,
        };
        let block = text("<<<<<<<< HEAD:h\nY\n========\nX\n>>>>>>>> feat:g\n");
        // AU/UA (rename/rename) dengan penanda 8 karakter: tetap blok.
        assert_eq!(
            body_mode(&block, Some(ConflictKind::AddedByThem)),
            BodyMode::Blocks
        );
        assert_eq!(
            body_mode(&text("a\n<<<<<<<x\n"), Some(ConflictKind::AddedByUs)),
            BodyMode::Unreadable
        );
        assert_eq!(
            body_mode(&text("a\n"), Some(ConflictKind::DeletedByThem)),
            BodyMode::KeepOrDelete
        );
        assert_eq!(
            body_mode(&ConflictContent::Missing, Some(ConflictKind::BothDeleted)),
            BodyMode::MissingDeletable
        );
        assert_eq!(
            body_mode(&ConflictContent::Missing, Some(ConflictKind::DeletedByUs)),
            BodyMode::MissingDeletable
        );
        assert_eq!(
            body_mode(&ConflictContent::Missing, None),
            BodyMode::Missing
        );
        assert_eq!(
            body_mode(
                &ConflictContent::Binary { hash: 0 },
                Some(ConflictKind::BothModified)
            ),
            BodyMode::Binary
        );
    }

    #[test]
    fn summarize_keeps_short_text() {
        let (head, hidden, tail) = summarize_text("a\nb\n");
        assert_eq!(head, vec!["a", "b"]);
        assert_eq!(hidden, 0);
        assert!(tail.is_empty());
        let long: String = (1..=10).map(|n| format!("l{n}\r\n")).collect();
        let (head, hidden, tail) = summarize_text(&long);
        assert_eq!(head, vec!["l1", "l2", "l3"]);
        assert_eq!(hidden, 4);
        assert_eq!(tail, vec!["l8", "l9", "l10"]);
    }

    #[test]
    fn draft_defaults_to_both_sides() {
        let doc =
            conflict::ConflictDoc::parse("<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n").expect("parse");
        let b = doc.blocks().next().expect("blok");
        assert_eq!(draft_for(b, &Resolution::Unresolved), "x\ny\n");
        assert_eq!(draft_for(b, &Resolution::Theirs), "y\n");
    }

    #[test]
    fn continue_verb_per_state() {
        use crate::git::history_ops::RepoState as S;
        assert_eq!(continue_verb(S::Clean), None);
        assert_eq!(continue_verb(S::Rebasing), Some("rebase"));
        assert_eq!(continue_verb(S::CherryPicking), Some("cherry-pick"));
    }
}
