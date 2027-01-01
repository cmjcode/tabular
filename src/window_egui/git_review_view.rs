//! Tab Merge Review: detail PR/MR, daftar file, diff side-by-side, panel
//! review AI (backend AI Tabular), komentar, serta merge/close.
//! Diadaptasi dari panel webview ekstensi "GitMerge Review".

use eframe::egui;
use egui_icons::icons as i;

use super::git_comment_editor::{CommentEditor, fitted_height, submit_shortcut};
use super::git_diff_view::{DiffViewEvent, DiffViewOpts, RowMark};
use super::git_jobs::{self, GitTabState, GitView, MrConfirm};
use super::git_view;
use crate::git::diff::DiffRow;
use crate::git::repos::AiDock;
use crate::git::review::{
    CiState, CiStatus, DiffSide, MergeMethod, MergeRequest, MrState, Provider, Recommendation,
    ReviewComment,
};
use crate::window_egui::{PrefTab, Tabular, style};

fn provider_icon(p: Provider) -> &'static str {
    match p {
        Provider::GitHub => i::ICON_GITHUB.codepoint,
        Provider::GitLab => i::ICON_GITLAB.codepoint,
    }
}

/// Ikon dan warna status CI.
fn ci_icon(ctx: &egui::Context, state: CiState) -> (&'static str, egui::Color32) {
    use style::Tone;
    match state {
        CiState::Success => (
            i::ICON_CHECK_CIRCLE.codepoint,
            style::tone_color(ctx, Tone::Success),
        ),
        CiState::Failure | CiState::Cancelled => (
            i::ICON_CANCEL.codepoint,
            style::tone_color(ctx, Tone::Danger),
        ),
        CiState::Running => (
            i::ICON_PENDING.codepoint,
            style::tone_color(ctx, Tone::Warning),
        ),
        CiState::Pending => (
            i::ICON_SCHEDULE.codepoint,
            style::tone_color(ctx, Tone::Warning),
        ),
        CiState::Skipped | CiState::Unknown => (
            i::ICON_SCHEDULE.codepoint,
            style::tone_color(ctx, Tone::Muted),
        ),
    }
}

/// Badge CI di header MR; klik membuka daftar check. `true` = minta refresh.
fn ci_badge(t: &mut Tabular, ui: &mut egui::Ui, ci: &CiStatus, loading: bool) -> bool {
    let ctx = ui.ctx().clone();
    let (icon, color) = ci_icon(&ctx, ci.summary());
    let mut refresh = false;
    let text = egui::RichText::new(format!("{icon} {}", ci.label())).color(color);
    ui.menu_button(text, |ui| {
        ui.set_min_width(crate::window_egui::style::fit_width(ui.ctx(), 320.0));
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Checks").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !loading,
                        egui::Button::new(format!("{} Refresh", i::ICON_REFRESH.codepoint)),
                    )
                    .clicked()
                {
                    refresh = true;
                }
                if loading {
                    ui.spinner();
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("git_mr_ci_checks")
            .max_height(320.0)
            .show(ui, |ui| {
                for c in &ci.checks {
                    ui.horizontal(|ui| {
                        let (icon, color) = ci_icon(&ctx, c.state);
                        ui.label(egui::RichText::new(icon).color(color));
                        ui.label(&c.name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(url) = &c.url
                                && ui.link("Details").clicked()
                                && let Err(e) = crate::url_opener::open_url(url)
                            {
                                t.toasts.error(e);
                            }
                        });
                    });
                }
            });
        if let Some(url) = &ci.url {
            ui.separator();
            if ui.link("Open all checks").clicked()
                && let Err(e) = crate::url_opener::open_url(url)
            {
                t.toasts.error(e);
            }
        }
    });
    refresh
}

fn state_badge(ui: &mut egui::Ui, mr: &MergeRequest) {
    let ctx = ui.ctx().clone();
    let (text, color) = match (mr.state, mr.is_draft) {
        (MrState::Open, true) => ("Draft", style::theme_muted_text(&ctx)),
        (MrState::Open, false) => ("Open", style::theme_success(&ctx)),
        (MrState::Merged, _) => ("Merged", egui::Color32::from_rgb(137, 87, 229)),
        (MrState::Closed, _) => ("Closed", style::theme_danger(&ctx)),
    };
    style::render_badge(ui, text, color, egui::Color32::WHITE);
}

fn recommendation_badge(ui: &mut egui::Ui, rec: Recommendation) {
    let ctx = ui.ctx().clone();
    let (icon, color) = match rec {
        Recommendation::Approve => ("✅", style::theme_success(&ctx)),
        Recommendation::ApproveWithSuggestions => ("⚠", style::theme_warning(&ctx)),
        Recommendation::RequestChanges => ("❌", style::theme_danger(&ctx)),
    };
    style::render_badge(
        ui,
        &format!("{icon} {}", rec.label()),
        color,
        egui::Color32::WHITE,
    );
}

/// Pemisah, toolbar komentar dan baris tombol aksi.
const ACTION_CHROME_H: f32 = 84.0;

fn comment_id(tab_id: usize) -> egui::Id {
    egui::Id::new(("git_mr_comment", tab_id))
}

pub fn render_mr(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    let GitView::MergeRequest { mr } = st.view.clone() else {
        return;
    };
    render_header(t, ui, tab_id, st, &mr);
    ui.separator();

    if let Some(e) = st.error.clone() {
        ui.colored_label(style::theme_danger(ui.ctx()), e);
        if ui.button("Retry").clicked() {
            reload(t, tab_id, st);
        }
        if st.mr_files.is_empty() {
            return;
        }
    }
    if st.loading && st.mr_files.is_empty() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Loading changed files…");
        });
        return;
    }
    super::git_review_insights::render_insights(t, ui, tab_id, st);
    ui.separator();

    let avail = ui.available_size();
    let (floor, cap) = t.git.review_layout.comment_range(avail.y);
    let comment_h = fitted_height(ui.ctx(), comment_id(tab_id), floor, cap);
    let repair_line = st.repair.as_ref().and_then(|r| r.result_line());
    let line_h = repair_line.as_ref().map_or(0.0, |_| 22.0);
    let body_h = (avail.y - comment_h - ACTION_CHROME_H - line_h).max(160.0);
    let dock = st.show_ai.then_some(t.git.store.settings.review_ai_dock);
    let mut layout = t.git.review_layout.fit(egui::vec2(avail.x, body_h), dock);
    let fitted = layout;
    let gap = ui.spacing().item_spacing;
    let main_h = match dock {
        Some(AiDock::Bottom) => body_h - layout.ai_h - style::SPLITTER_SIZE - 2.0 * gap.y,
        _ => body_h,
    };
    // Ukuran kolom tetap dan dipotong: isi yang kelebihan tidak boleh mendorong
    // baris aksi (Merge, Approve) keluar layar.
    let column = |ui: &mut egui::Ui, w: f32, h: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(rect.expand(2.0).intersect(ui.clip_rect()));
        add(&mut child);
    };
    ui.horizontal_top(|ui| {
        column(ui, layout.files_w, main_h, &mut |ui| {
            render_file_list(ui, tab_id, st)
        });
        layout.files_w += style::splitter_x(ui, main_h);
        let ai_right = dock == Some(AiDock::Right);
        let reserved = if ai_right {
            fitted.ai_w + style::SPLITTER_SIZE + 2.0 * gap.x
        } else {
            0.0
        };
        let diff_w = (ui.available_width() - reserved).max(120.0);
        column(ui, diff_w, main_h, &mut |ui| {
            render_diff_column(t, ui, tab_id, st, &mut layout.split)
        });
        if ai_right {
            layout.ai_w -= style::splitter_x(ui, main_h);
            column(ui, fitted.ai_w, main_h, &mut |ui| {
                render_ai_panel(t, ui, tab_id, st)
            });
        }
    });
    if dock == Some(AiDock::Bottom) {
        layout.ai_h -= style::splitter_y(ui, avail.x);
        column(ui, avail.x, fitted.ai_h, &mut |ui| {
            render_ai_panel(t, ui, tab_id, st)
        });
    }
    let dy = style::splitter_y(ui, avail.x);
    if dy != 0.0 {
        layout.comment_h = Some((comment_h - dy).min(cap));
    }
    // Hanya nilai yang digeser ditulis balik, supaya ukuran pilihan pengguna
    // kembali saat jendela membesar lagi.
    let saved = &mut t.git.review_layout;
    for (new, old, slot) in [
        (layout.files_w, fitted.files_w, &mut saved.files_w),
        (layout.ai_w, fitted.ai_w, &mut saved.ai_w),
        (layout.ai_h, fitted.ai_h, &mut saved.ai_h),
        (layout.split, fitted.split, &mut saved.split),
    ] {
        if new != old {
            *slot = new;
        }
    }
    saved.comment_h = layout.comment_h;
    if let Some((tone, line)) = repair_line {
        ui.add(
            egui::Label::new(egui::RichText::new(&line).color(style::tone_color(ui.ctx(), tone)))
                .truncate(),
        )
        .on_hover_text(line);
    }
    render_actions(t, ui, tab_id, st, &mr, comment_h);
    render_confirm(t, ui.ctx(), tab_id, st, &mr);
    super::git_review_repair::render_confirm(t, ui.ctx(), tab_id, st, &mr);
}

/// Kolom tengah: nama file, pilihan tampilan, dan diff.
fn render_diff_column(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut GitTabState,
    split: &mut f32,
) {
    ui.horizontal(|ui| {
        if let Some(f) = st.selected_file.and_then(|i| st.mr_files.get(i)) {
            ui.label(egui::RichText::new(&f.filename).strong());
            if let Some(o) = &f.old_filename {
                ui.label(
                    egui::RichText::new(format!("(from {o})"))
                        .color(style::theme_muted_text(ui.ctx())),
                );
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            git_view::layout_toggle(ui, st);
        });
    });
    render_mr_diff(t, ui, tab_id, st, split);
}

/// Kelompokkan komentar file ke baris tampilan (side-by-side row index).
/// Komentar outdated tidak diberi penanda (barisnya sudah bergeser).
pub(crate) fn marks_for(rows: &[DiffRow], comments: &[ReviewComment], path: &str) -> Vec<RowMark> {
    let mut marks: Vec<RowMark> = Vec::new();
    for c in comments.iter().filter(|c| c.path == path && !c.outdated) {
        let hit = match (c.new_line, c.old_line) {
            (Some(n), _) => rows
                .iter()
                .position(|r| {
                    r.kind != crate::git::diff::RowKind::Hunk
                        && r.right_num == Some(n)
                        && r.right.is_some()
                })
                .map(|i| (i, DiffSide::Right)),
            (None, Some(o)) => rows
                .iter()
                .position(|r| {
                    r.kind != crate::git::diff::RowKind::Hunk
                        && r.left_num == Some(o)
                        && r.left.is_some()
                })
                .map(|i| (i, DiffSide::Left)),
            (None, None) => None,
        };
        let Some((row, side)) = hit else {
            continue;
        };
        match marks.iter_mut().find(|m| m.row == row && m.side == side) {
            Some(m) => m.count += 1,
            None => marks.push(RowMark {
                row,
                side,
                count: 1,
            }),
        }
    }
    marks
}

/// Komentar utas di anchor: semua komentar file pada baris yang sama.
fn thread_at<'a>(
    comments: &'a [ReviewComment],
    path: &str,
    anchor: &crate::git::review::LineAnchor,
) -> Vec<&'a ReviewComment> {
    comments
        .iter()
        .filter(|c| c.path == path && !c.outdated)
        .filter(|c| match anchor.side {
            DiffSide::Right => c.new_line.is_some() && c.new_line == anchor.new_line,
            DiffSide::Left => c.new_line.is_none() && c.old_line == anchor.old_line,
        })
        .collect()
}

/// Diff file MR dengan penanda komentar dan gutter "tambah komentar".
fn render_mr_diff(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut GitTabState,
    split: &mut f32,
) {
    let Some(file) = st.selected_file.and_then(|i| st.mr_files.get(i)).cloned() else {
        git_view::diff_body(ui, ("git_mr_diff", tab_id), st);
        return;
    };
    if st.binary || st.rows.is_empty() || st.loading {
        git_view::diff_body(ui, ("git_mr_diff", tab_id), st);
        return;
    }
    let comments: Vec<ReviewComment> = st
        .extras
        .as_ref()
        .map(|x| x.comments.clone())
        .unwrap_or_default();
    let marks = marks_for(&st.rows, &comments, &file.filename);
    // Ruang bawah untuk panel komentar dan daftar komentar file.
    let file_comments: Vec<&ReviewComment> = comments
        .iter()
        .filter(|c| c.path == file.filename)
        .collect();
    let panel_h = if st.comment_anchor.is_some() {
        200.0
    } else if file_comments.is_empty() {
        0.0
    } else {
        28.0
    };
    let diff_h = (ui.available_height() - panel_h).max(60.0);
    let mut events = Vec::new();
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), diff_h),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_max_height(diff_h);
            let opts = DiffViewOpts {
                side_by_side: st.side_by_side,
                limit: (!st.show_all_rows).then_some(git_jobs::MAX_DIFF_ROWS),
                hunk_buttons: &[],
                selection: None,
                lang: git_view::diff_lang(&file.filename),
                syntax: st.look.syntax,
                words: st.look.words,
                decor: Some(&mut st.decor),
                marks: &marks,
                // GitHub dan GitLab menerima komentar baris juga pada MR tertutup.
                commentable: true,
                search: st.search_key.as_deref().filter(|q| !q.is_empty()),
                split: Some(*split),
            };
            super::git_diff_view::render_diff_with(
                ui,
                ("git_mr_diff", tab_id),
                &st.rows,
                opts,
                &mut events,
            );
        },
    );
    for ev in events {
        match ev {
            DiffViewEvent::ShowAll => st.show_all_rows = true,
            DiffViewEvent::Split(share) => *split = share,
            DiffViewEvent::Gutter { row, side } => {
                if let Some(r) = st.rows.get(row) {
                    let a = crate::git::review::comment_anchor(
                        r,
                        side,
                        &file.filename,
                        file.old_filename.as_deref(),
                    );
                    if a != st.comment_anchor {
                        st.line_comment.clear();
                        st.line_comment_preview = false;
                    }
                    st.comment_anchor = a;
                }
            }
            DiffViewEvent::LineClick { .. } | DiffViewEvent::HunkButton { .. } => {}
        }
    }
    // Anchor milik file lain (pengguna ganti file) tidak ditampilkan.
    if st
        .comment_anchor
        .as_ref()
        .is_some_and(|a| a.path != file.filename)
    {
        st.comment_anchor = None;
    }
    if st.comment_anchor.is_some() {
        render_line_comment_panel(t, ui, tab_id, st, &comments, &file.filename);
    } else if !file_comments.is_empty() {
        let outdated: Vec<&ReviewComment> = file_comments
            .iter()
            .copied()
            .filter(|c| c.outdated)
            .collect();
        let current = file_comments.len() - outdated.len();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{} {current} comment(s) on this file. Click a marked line to read the thread.",
                    i::ICON_COMMENT.codepoint
                ))
                .size(style::tokens::TEXT_CAPTION)
                .color(style::theme_muted_text(ui.ctx())),
            );
            if !outdated.is_empty() {
                ui.menu_button(format!("Outdated comments ({})", outdated.len()), |ui| {
                    ui.set_max_width(420.0);
                    egui::ScrollArea::vertical()
                        .id_salt(("git_mr_outdated", tab_id))
                        .max_height(300.0)
                        .show(ui, |ui| {
                            for c in outdated {
                                render_comment(t, ui, c);
                                ui.separator();
                            }
                        });
                });
            }
        });
    }
}

/// Satu komentar: penulis, waktu relatif, isi Markdown.
fn render_comment(t: &mut Tabular, ui: &mut egui::Ui, c: &ReviewComment) {
    let muted = style::theme_muted_text(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(&c.author).strong());
        let when = git_view::relative_iso(&c.created_at);
        if !when.is_empty() {
            ui.label(egui::RichText::new(when).color(muted));
        }
        if let Some(line) = c.new_line.or(c.old_line) {
            ui.label(egui::RichText::new(format!("line {line}")).color(muted));
        }
    });
    egui_commonmark::CommonMarkViewer::new().show(ui, &mut t.git.md_cache, &c.body);
}

/// Panel komentar untuk anchor aktif: utas yang ada + kotak balas/baru.
fn render_line_comment_panel(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut GitTabState,
    comments: &[ReviewComment],
    path: &str,
) {
    let Some(anchor) = st.comment_anchor.clone() else {
        return;
    };
    let thread = thread_at(comments, path, &anchor);
    let line = match anchor.side {
        DiffSide::Left => anchor.old_line,
        DiffSide::Right => anchor.new_line,
    };
    let muted = style::theme_muted_text(ui.ctx());
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} {path}:{}",
                i::ICON_COMMENT.codepoint,
                line.map(|l| l.to_string()).unwrap_or_default()
            ))
            .family(egui::FontFamily::Monospace)
            .size(style::tokens::TEXT_SMALL),
        );
        if anchor.side == DiffSide::Left {
            ui.label(egui::RichText::new("(old line)").color(muted));
        }
    });
    if !thread.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt(("git_mr_thread", tab_id))
            .max_height(90.0)
            .show(ui, |ui| {
                for c in &thread {
                    render_comment(t, ui, c);
                }
            });
    }
    let hint = format!(
        "{} ({} to post)",
        if thread.is_empty() {
            "Comment on this line, Markdown supported"
        } else {
            "Reply to this thread, Markdown supported"
        },
        submit_shortcut()
    );
    let submit = CommentEditor {
        id: egui::Id::new(("git_mr_line_comment", tab_id)),
        text: &mut st.line_comment,
        preview: &mut st.line_comment_preview,
        md_cache: &mut t.git.md_cache,
        hint: &hint,
        height: 44.0,
        busy: st.busy.as_deref(),
    }
    .show(ui);
    // Balasan ke komentar pertama utas (akar).
    let reply_to = thread.first().map(|c| (*c).clone());
    ui.horizontal(|ui| {
        let can_send = st.busy.is_none() && !st.line_comment.trim().is_empty();
        let label = if reply_to.is_some() {
            "Reply"
        } else {
            "Comment"
        };
        if ui
            .add_enabled(
                can_send,
                style::btn_primary_ctx(
                    ui.ctx(),
                    format!("{} {label}", i::ICON_ADD_COMMENT.codepoint),
                ),
            )
            .clicked()
            || submit
        {
            let body = st.line_comment.trim().to_string();
            git_jobs::post_line_comment(t, tab_id, st, body, reply_to.clone());
        }
        if ui.add(style::btn_secondary("Cancel")).clicked() {
            st.comment_anchor = None;
            st.line_comment.clear();
            st.line_comment_preview = false;
        }
    });
}

/// Pilihan backend review MR; menulis `settings.review_target` dan menyimpan
/// store. `with_default` menambah item pertama "Same as AI Assistant" (`None`).
pub(crate) fn review_target_combo(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    with_default: bool,
) {
    let targets = t.enabled_chat_targets();
    let saved = t.git.store.settings.review_target;
    let current = if with_default {
        saved
    } else {
        Some(git_jobs::review_target(t))
    };
    let label_of = |t: &Tabular, target: Option<crate::config::ChatTarget>| match target {
        Some(target) => crate::gui_glue::ai::backend_label_for(t, target),
        None => "Same as AI Assistant".to_string(),
    };
    let selected = label_of(t, current);
    let mut choice = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            if with_default
                && ui
                    .selectable_label(current.is_none(), label_of(t, None))
                    .clicked()
            {
                choice = Some(None);
            }
            for target in targets {
                let text = label_of(t, Some(target));
                if ui.selectable_label(current == Some(target), text).clicked() {
                    choice = Some(Some(target));
                }
            }
        });
    if let Some(choice) = choice
        && choice != saved
    {
        t.git.store.settings.review_target = choice;
        if let Err(e) = t.git.save_store() {
            t.toasts.error(e);
        }
    }
}

fn reload(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    git_jobs::reload_merge_request(t, tab_id, st);
}

fn render_header(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut GitTabState,
    mr: &MergeRequest,
) {
    let muted = style::theme_muted_text(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(provider_icon(mr.provider)).size(18.0));
        ui.label(egui::RichText::new(&mr.title).strong().size(15.0));
        ui.label(
            egui::RichText::new(mr.display_number())
                .color(muted)
                .size(14.0),
        );
        let (track, strong) = (style::nav_track(ui.ctx()), style::nav_text_strong(ui.ctx()));
        style::render_badge(ui, &mr.repo_full_name, track, strong);
        style::render_badge(ui, mr.provider.label(), track, strong);
        state_badge(ui, mr);
        if let Some(ci) = st.extras.as_ref().and_then(|x| x.ci.clone())
            && ci_badge(t, ui, &ci, st.extras_loading)
        {
            git_jobs::load_mr_extras(t, tab_id, st);
        } else if st.extras_loading && st.extras.is_none() {
            ui.spinner();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ai_label = if st.show_ai { "Hide AI" } else { "AI Review" };
            if ui
                .button(format!("{} {ai_label}", i::ICON_AUTO_AWESOME.codepoint))
                .clicked()
            {
                st.show_ai = !st.show_ai;
            }
            if ui
                .button(i::ICON_OPEN_IN_NEW.codepoint)
                .on_hover_text(format!("Open in {}", mr.provider.label()))
                .clicked()
                && let Err(e) = crate::url_opener::open_url(&mr.url)
            {
                t.toasts.error(e);
            }
            if ui
                .add_enabled(!st.loading, egui::Button::new(i::ICON_REFRESH.codepoint))
                .on_hover_text("Reload")
                .clicked()
            {
                reload(t, tab_id, st);
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        if !mr.source_branch.is_empty() {
            ui.label(
                egui::RichText::new(format!("{} → {}", mr.source_branch, mr.target_branch))
                    .family(egui::FontFamily::Monospace)
                    .size(12.0),
            );
            ui.label(egui::RichText::new("·").color(muted));
        }
        ui.label(egui::RichText::new(format!("by {}", mr.author)).color(muted));
        for (what, iso) in [("opened", &mr.created_at), ("updated", &mr.updated_at)] {
            let when = git_view::relative_iso(iso);
            if !when.is_empty() {
                ui.label(egui::RichText::new(format!("· {what} {when}")).color(muted))
                    .on_hover_text(git_view::full_iso(iso));
            }
        }
        ui.label(egui::RichText::new("·").color(muted));
        super::git_diff_view::stat_label(ui, mr.additions, mr.deletions);
        ui.label(
            egui::RichText::new(format!(
                "{} files",
                st.mr_files.len().max(mr.changed_files_count as usize)
            ))
            .color(muted),
        );
        for l in &mr.labels {
            style::render_badge(
                ui,
                l,
                style::nav_track(ui.ctx()),
                style::nav_text_strong(ui.ctx()),
            );
        }
        if !mr.reviewers.is_empty() {
            ui.label(
                egui::RichText::new(format!("· reviewers: {}", mr.reviewers.join(", ")))
                    .color(muted),
            );
        }
    });
    if !mr.description.trim().is_empty() {
        egui::CollapsingHeader::new("Description")
            .id_salt(("git_mr_desc", tab_id))
            .default_open(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("git_mr_desc_scroll", tab_id))
                    .max_height(180.0)
                    .show(ui, |ui| {
                        egui_commonmark::CommonMarkViewer::new().show(
                            ui,
                            &mut t.git.md_cache,
                            &mr.description,
                        );
                    });
            });
    }
}

fn render_file_list(ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    git_view::filter_field(ui, &mut st.file_filter, "Search files & content…");
    git_jobs::update_mr_search(st);
    let q = st.search_key.clone().unwrap_or_default();
    if !q.is_empty() {
        let found = st.search_hits.iter().filter(|h| **h).count();
        let text = if found == 0 {
            "No matching files".to_string()
        } else {
            format!("{found} / {} files", st.mr_files.len())
        };
        ui.label(
            egui::RichText::new(text)
                .size(style::tokens::TEXT_CAPTION)
                .color(style::theme_muted_text(ui.ctx())),
        );
    }
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt(("git_mr_files", tab_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (idx, f) in st.mr_files.iter().enumerate() {
                if st.search_hits.get(idx) == Some(&false) {
                    continue;
                }
                let color = match f.status {
                    crate::git::review::FileStatus::Added => style::theme_success(ui.ctx()),
                    crate::git::review::FileStatus::Deleted => style::theme_danger(ui.ctx()),
                    crate::git::review::FileStatus::Renamed
                    | crate::git::review::FileStatus::Copied => style::theme_info(ui.ctx()),
                    crate::git::review::FileStatus::Modified => style::theme_warning(ui.ctx()),
                };
                let resp = git_view::file_row_with(
                    ui,
                    &f.filename,
                    f.status.letter(),
                    color,
                    st.selected_file == Some(idx),
                    git_view::FileRowExtra {
                        search: &q,
                        stat: Some((f.additions, f.deletions)),
                    },
                );
                if resp.clicked() {
                    clicked = Some(idx);
                }
            }
        });
    if let Some(idx) = clicked {
        git_jobs::select_mr_file(st, idx);
    }
}

/// Pindahkan panel AI ke kanan atau bawah; disimpan di pengaturan Git.
fn dock_toggle(t: &mut Tabular, ui: &mut egui::Ui) {
    let (icon, tip, next) = match t.git.store.settings.review_ai_dock {
        AiDock::Right => (
            i::ICON_DOCK_TO_BOTTOM.codepoint,
            "Move this panel to the bottom",
            AiDock::Bottom,
        ),
        AiDock::Bottom => (
            i::ICON_DOCK_TO_RIGHT.codepoint,
            "Move this panel to the right",
            AiDock::Right,
        ),
    };
    if ui.button(icon).on_hover_text(tip).clicked() {
        t.git.store.settings.review_ai_dock = next;
        if let Err(e) = t.git.save_store() {
            t.toasts.error(e);
        }
    }
}

fn render_ai_panel(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    let ctx = ui.ctx().clone();
    let running = t.git.reviews.get(&tab_id).is_some_and(|r| r.is_running());
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("{} AI Review", i::ICON_AUTO_AWESOME.codepoint)).strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            dock_toggle(t, ui);
        });
    });
    // Baris sendiri: panel bisa sesempit 200 px.
    ui.horizontal_wrapped(|ui| {
        if running {
            if ui
                .button(format!("{} Cancel", i::ICON_STOP.codepoint))
                .clicked()
            {
                git_jobs::cancel_review(t, tab_id);
            }
            return;
        }
        let label = if t.git.reviews.contains_key(&tab_id) {
            "Analyze again"
        } else {
            "Analyze with AI"
        };
        let blocked = git_jobs::review_blocked(st);
        if ui
            .add_enabled(blocked.is_none(), style::btn_primary_ctx(&ctx, label))
            .on_disabled_hover_text(blocked.unwrap_or_default())
            .clicked()
        {
            git_jobs::start_review(t, tab_id, st);
        }
        review_target_combo(t, ui, ("git_review_target", tab_id), false);
    });
    let target = git_jobs::review_target(t);
    let label = crate::gui_glue::ai::backend_label_for(t, target);
    let ready = crate::gui_glue::ai::backend_ready_for(t, target);
    ui.label(
        egui::RichText::new(format!(
            "Backend: {label} · language: {}",
            t.git.store.settings.review_language
        ))
        .size(11.0)
        .color(style::theme_muted_text(&ctx)),
    );
    let hint = match target {
        crate::config::ChatTarget::Api => {
            "The diff is sent to your AI provider. Obvious secrets are redacted first."
        }
        target
            if git_jobs::reads_code_read_only(target)
                && t.git.store.settings.review_worktree
                && st.insights.as_ref().is_some_and(|i| i.local.is_some()) =>
        {
            "The agent can read the request's code in a temporary checkout, with read-only tools; agent instruction files are removed from it."
        }
        crate::config::ChatTarget::Cli(_) => "The agent gets the diff and Tabular's checks.",
    };
    ui.label(
        egui::RichText::new(hint)
            .size(10.5)
            .color(style::theme_muted_text(&ctx)),
    );
    if let Err(e) = ready {
        // Panel di bawah bisa pendek; tombolnya tetap harus terjangkau.
        egui::ScrollArea::vertical()
            .id_salt(("git_mr_ai_setup", tab_id))
            .show(ui, |ui| {
                ui.colored_label(
                    style::theme_warning(&ctx),
                    format!("AI is not configured: {e}"),
                );
                if ui.button("Open AI settings").clicked() {
                    t.settings_active_pref_tab = PrefTab::AiAssistant;
                    t.show_settings_window = true;
                }
            });
        return;
    }
    ui.add_space(4.0);
    let Some(run) = t.git.reviews.get_mut(&tab_id) else {
        ui.label(
            egui::RichText::new("Run an AI review of every changed file: summary, issues, code quality, security and a recommendation.")
                .color(style::theme_muted_text(&ctx)),
        );
        return;
    };
    ui.horizontal(|ui| {
        if run.is_running() {
            ui.spinner();
        }
        if !run.status_line.is_empty() {
            ui.label(
                egui::RichText::new(&run.status_line)
                    .size(11.0)
                    .color(style::theme_muted_text(&ctx)),
            );
        }
    });
    if let Some(note) = &run.fallback_note {
        ui.label(
            egui::RichText::new(note)
                .size(11.0)
                .color(style::theme_warning(&ctx)),
        );
    }
    if let Some(rec) = run.recommendation {
        recommendation_badge(ui, rec);
    }
    if let Some(e) = &run.error {
        ui.colored_label(style::theme_danger(&ctx), e);
    }
    run.refresh_shown();
    let mut copy_to_comment = false;
    egui::ScrollArea::vertical()
        .id_salt(("git_mr_ai", tab_id))
        .auto_shrink([false, false])
        .max_height(ui.available_height() - 30.0)
        .stick_to_bottom(run.is_running())
        .show(ui, |ui| {
            egui_commonmark::CommonMarkViewer::new().show(ui, &mut run.md_cache, &run.shown.1);
        });
    if !run.is_running() && !run.text.trim().is_empty() {
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} Copy", i::ICON_CONTENT_COPY.codepoint))
                .clicked()
            {
                ui.ctx().copy_text(run.text.clone());
            }
            if ui.button("Use as comment").clicked() {
                copy_to_comment = true;
            }
        });
    }
    if copy_to_comment {
        st.comment = format!(
            "### AI review ({})\n\n{}",
            run.backend_label,
            run.text.trim()
        );
        st.comment_preview = false;
    }
}

fn render_actions(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut GitTabState,
    mr: &MergeRequest,
    comment_h: f32,
) {
    let ctx = ui.ctx().clone();
    let busy = st.busy.is_some();
    let hint = format!(
        "Leave a comment on this merge request… (Markdown supported, {} to post)",
        submit_shortcut()
    );
    let submit = CommentEditor {
        id: comment_id(tab_id),
        text: &mut st.comment,
        preview: &mut st.comment_preview,
        md_cache: &mut t.git.md_cache,
        hint: &hint,
        height: comment_h,
        busy: st.busy.as_deref(),
    }
    .show(ui);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !busy && !st.comment.trim().is_empty(),
                style::btn_secondary(format!("{} Comment", i::ICON_CHAT.codepoint)),
            )
            .clicked()
            || submit
        {
            let body = st.comment.trim().to_string();
            git_jobs::post_comment(t, tab_id, st, body);
        }
        let open = mr.state == MrState::Open;
        let approve_hint = if mr.is_draft {
            "Draft requests cannot be approved"
        } else {
            "Approve on the provider; the comment, if any, is sent with it"
        };
        if ui
            .add_enabled(
                open && !busy && !mr.is_draft,
                style::btn_primary_ctx(&ctx, "Approve"),
            )
            .on_hover_text(approve_hint)
            .on_disabled_hover_text(approve_hint)
            .clicked()
        {
            st.confirm = Some(MrConfirm::Approve);
        }
        let has_reason = !st.comment.trim().is_empty();
        if ui
            .add_enabled(
                open && !busy && has_reason,
                style::btn_secondary("Request changes"),
            )
            .on_hover_text("Send the comment as the reasons for the requested changes")
            .on_disabled_hover_text("Write the reasons in the comment box first")
            .clicked()
        {
            st.confirm = Some(MrConfirm::RequestChanges);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let open = mr.state == MrState::Open;
            if ui
                .add_enabled(open && !busy, style::btn_danger_ctx(&ctx, "Close"))
                .on_hover_text("Close / reject this merge request")
                .clicked()
            {
                st.confirm = Some(MrConfirm::Close);
            }
            let merge_hint = if mr.is_draft {
                "Draft merge requests cannot be merged"
            } else {
                "Merge into the target branch"
            };
            if ui
                .add_enabled(
                    open && !busy && !mr.is_draft,
                    style::btn_success_ctx(&ctx, format!("{} Merge", i::ICON_CALL_MERGE.codepoint)),
                )
                .on_hover_text(merge_hint)
                .clicked()
            {
                st.confirm = Some(MrConfirm::Merge);
            }
            super::git_review_repair::button(t, ui, tab_id, st, mr);
            egui::ComboBox::from_id_salt(("git_merge_method", tab_id))
                .selected_text(st.merge_method.label())
                .show_ui(ui, |ui| {
                    for m in MergeMethod::ALL {
                        // GitLab tidak punya "rebase and merge" lewat endpoint merge.
                        if mr.provider == Provider::GitLab && m == MergeMethod::Rebase {
                            continue;
                        }
                        ui.selectable_value(&mut st.merge_method, m, m.label());
                    }
                });
        });
    });
}

fn render_confirm(
    t: &mut Tabular,
    ctx: &egui::Context,
    tab_id: usize,
    st: &mut GitTabState,
    mr: &MergeRequest,
) {
    let Some(action) = st.confirm else {
        return;
    };
    let (title, msg, label, danger) = match action {
        MrConfirm::Merge => (
            "Merge merge request",
            format!(
                "{} \"{}\" will be merged into {} using \"{}\".",
                mr.display_number(),
                mr.title,
                mr.target_branch,
                st.merge_method.label()
            ),
            "Merge",
            false,
        ),
        MrConfirm::Close => (
            "Close merge request",
            format!(
                "Close {} \"{}\" without merging?",
                mr.display_number(),
                mr.title
            ),
            "Close",
            true,
        ),
        MrConfirm::Approve => (
            "Approve merge request",
            format!(
                "Approve {} \"{}\" as you on {}?{}",
                mr.display_number(),
                mr.title,
                mr.provider.label(),
                if st.comment.trim().is_empty() {
                    ""
                } else {
                    " Your comment is sent with the approval."
                }
            ),
            "Approve",
            false,
        ),
        MrConfirm::RequestChanges => (
            "Request changes",
            format!(
                "Request changes on {} \"{}\" with your comment as the reasons?",
                mr.display_number(),
                mr.title
            ),
            "Request changes",
            false,
        ),
    };
    match style::confirm_dialog_with(
        ctx,
        &format!("git_mr_confirm_{tab_id}"),
        &super::git_sidebar::git_confirm_spec(title, &msg, label, danger),
    ) {
        style::ConfirmChoice::Pending => {}
        style::ConfirmChoice::Cancelled => st.confirm = None,
        style::ConfirmChoice::Confirmed => {
            st.confirm = None;
            git_jobs::mr_action(t, tab_id, st, action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(path: &str, old: Option<u32>, new: Option<u32>) -> ReviewComment {
        ReviewComment {
            id: "1".into(),
            thread_id: None,
            path: path.into(),
            old_line: old,
            new_line: new,
            author: "ann".into(),
            body: "x".into(),
            created_at: String::new(),
            reply_to: None,
            outdated: false,
        }
    }

    #[test]
    fn marks_for_maps_new_and_old_lines() {
        let patch = "@@ -8,4 +1,4 @@\n a\n b\n-c\n+C\n d\n";
        let rows = crate::git::diff::parse_patch(patch);
        let comments = vec![
            comment("x.rs", None, Some(3)),
            comment("x.rs", Some(10), None),
            comment("other.rs", None, Some(3)),
        ];
        let marks = marks_for(&rows, &comments, "x.rs");
        assert_eq!(marks.len(), 2);
        let new = marks
            .iter()
            .find(|m| m.side == DiffSide::Right)
            .expect("right");
        assert_eq!(rows[new.row].right_num, Some(3));
        assert_eq!(new.count, 1);
        let old = marks
            .iter()
            .find(|m| m.side == DiffSide::Left)
            .expect("left");
        assert_eq!(rows[old.row].left_num, Some(10));
    }
}
