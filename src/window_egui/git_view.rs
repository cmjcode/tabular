//! Tab Git di area tengah: diff file lokal, detail commit, dan (lewat
//! `git_review_view`) merge request.

use eframe::egui;
use egui_icons::icons as i;

use super::git_diff_view::{self, DiffViewEvent};
use super::git_jobs::{self, DiffSource, GitTabState, GitView, MAX_DIFF_ROWS};
use crate::git::ops::PartialOp;
use crate::git::patch::Pick;
use crate::git::status::ChangeKind;
use crate::window_egui::{Tabular, style};

/// Waktu relatif singkat dari unix timestamp ("5m ago", "3d ago").
pub fn relative_time(unix: i64) -> String {
    let now = chrono::Utc::now().timestamp();
    let d = (now - unix).max(0);
    match d {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", d / 60),
        3600..=86_399 => format!("{}h ago", d / 3600),
        86_400..=2_591_999 => format!("{}d ago", d / 86_400),
        2_592_000..=31_535_999 => format!("{}mo ago", d / 2_592_000),
        _ => format!("{}y ago", d / 31_536_000),
    }
}

/// Waktu relatif dari string RFC 3339 (API GitHub/GitLab).
pub fn relative_iso(s: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| relative_time(d.timestamp()))
        .unwrap_or_default()
}

/// Tanggal lengkap waktu lokal dari teks RFC 3339; kosong bila tidak terbaca.
pub fn full_iso(s: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| format_unix(d.timestamp()))
        .unwrap_or_default()
}

pub fn format_unix(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn kind_color(ctx: &egui::Context, kind: ChangeKind) -> egui::Color32 {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => style::theme_success(ctx),
        ChangeKind::Deleted => style::theme_danger(ctx),
        ChangeKind::Conflicted => style::theme_warning(ctx),
        ChangeKind::Renamed | ChangeKind::Copied => style::theme_info(ctx),
        _ => style::theme_warning(ctx).gamma_multiply(0.9),
    }
}

/// Render tab Git aktif. State diambil sementara dari tab supaya fungsi
/// render boleh memakai `&mut Tabular` (toast, job, AI).
pub fn render_active_git_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    render_git_tab(t, ui, t.active_tab_index);
}

/// Render tab Git pada index `idx` (panel utama atau panel kanan split view).
pub fn render_git_tab(t: &mut Tabular, ui: &mut egui::Ui, idx: usize) {
    let Some(tab) = t.query_tabs.get_mut(idx) else {
        return;
    };
    let tab_id = tab.id;
    let Some(mut st) = tab.git_state.take() else {
        return;
    };
    st.look = git_diff_view::DiffLook::from_settings(&t.git.store.settings);
    // Tombol keyboard (Esc) hanya untuk panel yang sedang fokus.
    let focused = idx == super::split_view::focused_tab_index(t);
    if let GitView::Graph { key, repo } = st.view.clone() {
        // Data Git Graph ada di `t.git.graphs`; state tab dikembalikan dulu.
        if let Some(tab) = t.query_tabs.get_mut(idx) {
            tab.git_state = Some(st);
        }
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                super::git_graph_view::render(t, ui, tab_id, &key, &repo)
            });
        return;
    }
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| match &st.view {
            GitView::FileDiff { .. } => render_file_diff(t, ui, &mut st, focused),
            GitView::Commit { .. } => render_commit(t, ui, tab_id, &mut st),
            GitView::MergeRequest { .. } => {
                super::git_review_view::render_mr(t, ui, tab_id, &mut st)
            }
            GitView::RangeDiff { .. } => render_range_diff(ui, &mut st),
            GitView::FileHistory { .. } => render_file_history(t, ui, tab_id, &mut st),
            GitView::Conflict { .. } => super::git_conflict_view::render(t, ui, tab_id, &mut st),
            GitView::Rebase { .. } => super::git_rebase_view::render(t, ui, tab_id, &mut st),
            GitView::Graph { .. } => {}
        });
    // Tab bisa saja berganti selama render (mis. job membuka tab lain).
    if let Some(tab) = t.query_tabs.iter_mut().find(|q| q.id == tab_id)
        && tab.git_state.is_none()
    {
        tab.git_state = Some(st);
    }
}

/// Toggle side-by-side / unified.
pub fn layout_toggle(ui: &mut egui::Ui, st: &mut GitTabState) {
    ui.selectable_value(&mut st.side_by_side, true, "Side by side");
    ui.selectable_value(&mut st.side_by_side, false, "Unified");
}

/// Bahasa untuk warna sintaks diff dari path file.
pub(crate) fn diff_lang(path: &str) -> Option<crate::file_viewer::CodeLang> {
    crate::file_viewer::CodeLang::from_path(std::path::Path::new(path))
}

/// Path file yang diff-nya sedang tampil di tab ini.
pub(crate) fn view_path(st: &GitTabState) -> Option<String> {
    match &st.view {
        GitView::FileDiff { path, .. } | GitView::Conflict { path, .. } => Some(path.clone()),
        GitView::RangeDiff { change, .. } => Some(change.path.clone()),
        GitView::Commit { .. } => st
            .selected_file
            .and_then(|i| st.commit_files.get(i))
            .map(|f| f.path.clone()),
        GitView::MergeRequest { .. } => st
            .selected_file
            .and_then(|i| st.mr_files.get(i))
            .map(|f| f.filename.clone()),
        GitView::FileHistory { .. } => st
            .selected_rev
            .and_then(|i| st.revisions.get(i))
            .map(|r| r.path.clone()),
        GitView::Graph { .. } | GitView::Rebase { .. } => None,
    }
}

/// Isi diff dengan status loading/error/biner.
pub fn diff_body(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    st: &mut GitTabState,
) {
    if let Some(e) = &st.error {
        ui.colored_label(style::theme_danger(ui.ctx()), e);
        return;
    }
    if st.loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Loading diff…");
        });
        return;
    }
    if st.binary {
        let path = view_path(st).unwrap_or_default();
        // Merge Review dan diff konflik belum punya diff gambar (teks biasa).
        let image_job = match &st.view {
            GitView::FileDiff { source, .. } => {
                super::git_image_diff::refs_for_source(*source).is_some()
            }
            GitView::RangeDiff { .. } | GitView::Commit { .. } | GitView::FileHistory { .. } => {
                true
            }
            _ => false,
        };
        if image_job && super::git_image_diff::wants_image(&path, true) {
            match st.image.as_mut() {
                Some(img) => super::git_image_diff::render_image_diff(ui, img),
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Loading images…");
                    });
                }
            }
            return;
        }
        ui.label(
            egui::RichText::new("Binary file or diff not available.")
                .color(style::theme_muted_text(ui.ctx())),
        );
        return;
    }
    if st.rows.is_empty() {
        ui.label(
            egui::RichText::new("No changes to show.").color(style::theme_muted_text(ui.ctx())),
        );
        return;
    }
    let limit = (!st.show_all_rows).then_some(MAX_DIFF_ROWS);
    let lang = view_path(st).as_deref().and_then(diff_lang);
    let mut events = Vec::new();
    let opts = git_diff_view::DiffViewOpts {
        side_by_side: st.side_by_side,
        limit,
        hunk_buttons: &[],
        selection: None,
        lang,
        syntax: st.look.syntax,
        words: st.look.words,
        decor: Some(&mut st.decor),
        marks: &[],
        commentable: false,
        search: None,
        split: None,
    };
    git_diff_view::render_diff_with(ui, id, &st.rows, opts, &mut events);
    if events.contains(&DiffViewEvent::ShowAll) {
        st.show_all_rows = true;
    }
}

fn render_file_diff(t: &mut Tabular, ui: &mut egui::Ui, st: &mut GitTabState, focused: bool) {
    let GitView::FileDiff {
        key,
        repo,
        path,
        orig,
        source,
    } = st.view.clone()
    else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(i::ICON_DIFFERENCE.codepoint).size(16.0));
        ui.label(egui::RichText::new(&path).strong().size(14.0));
        if let Some(o) = &orig {
            ui.label(
                egui::RichText::new(format!("(from {o})")).color(style::theme_muted_text(ui.ctx())),
            );
        }
        let tag = match source {
            DiffSource::Worktree => "Working tree",
            DiffSource::Staged => "Staged",
            DiffSource::Untracked => "Untracked",
            DiffSource::Conflict => "Conflict",
        };
        style::render_badge(
            ui,
            tag,
            style::nav_track(ui.ctx()),
            style::nav_text_strong(ui.ctx()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let busy = t.git.is_busy(&key);
            match source {
                DiffSource::Staged => {
                    if ui
                        .add_enabled(!busy, egui::Button::new("Unstage"))
                        .clicked()
                    {
                        git_jobs::unstage(t, &key, vec![path.clone()]);
                    }
                }
                _ => {
                    if ui.add_enabled(!busy, egui::Button::new("Stage")).clicked() {
                        git_jobs::stage(t, &key, vec![path.clone()]);
                    }
                }
            }
            if ui
                .button(i::ICON_FOLDER_OPEN.codepoint)
                .on_hover_text("Reveal in file manager")
                .clicked()
            {
                let full = repo.join(&path);
                let dir = full
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or(repo.clone());
                if let Err(e) = crate::url_opener::open_folder(&dir) {
                    t.toasts.error(e);
                }
            }
            ui.separator();
            layout_toggle(ui, st);
        });
    });
    if source == DiffSource::Conflict {
        ui.colored_label(
            style::theme_warning(ui.ctx()),
            "This file has merge conflicts. Resolve the markers in your editor, then stage it.",
        );
    }
    // Wave 4g: diff submodule hanya "Subproject commit a → b".
    super::git_extras_ui::submodule_banner(t, ui, &repo, &path, &st.raw_patch);
    ui.separator();
    file_diff_body(t, ui, st, &key, &path, source, focused);
}

/// Aksi dari toolbar/tombol hunk, dijalankan setelah render selesai.
enum PartialAct {
    Run(PartialOp, Pick),
    ClearSelection,
}

/// Diff file lokal dengan tombol per hunk dan pemilihan baris
/// (klik, shift-klik, Cmd/Ctrl-klik).
fn file_diff_body(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    st: &mut GitTabState,
    key: &str,
    path: &str,
    source: DiffSource,
    focused: bool,
) {
    let muted = style::theme_muted_text(ui.ctx());
    if st.error.is_some() || st.loading || st.rows.is_empty() || st.binary {
        if let (Some(block), false) = (st.partial_block, st.loading || st.error.is_some()) {
            ui.label(egui::RichText::new(block.reason()).color(muted));
        }
        diff_body(ui, ("git_file_diff", path), st);
        return;
    }
    let partial_ok = st.partial_block.is_none()
        && st.file_patch.is_some()
        && matches!(source, DiffSource::Worktree | DiffSource::Staged);
    let busy = t.git.is_busy(key);
    let mut acts: Vec<PartialAct> = Vec::new();
    if let Some(block) = st.partial_block {
        ui.label(egui::RichText::new(block.reason()).color(muted));
    } else if partial_ok && !st.selection.is_empty() {
        let n = st.selection.len();
        let pick = Pick::Lines(st.selection.clone());
        ui.horizontal(|ui| {
            if source == DiffSource::Staged {
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(format!("Unstage selected lines ({n})")),
                    )
                    .clicked()
                {
                    acts.push(PartialAct::Run(PartialOp::Unstage, pick.clone()));
                }
            } else {
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(format!("Stage selected lines ({n})")),
                    )
                    .clicked()
                {
                    acts.push(PartialAct::Run(PartialOp::Stage, pick.clone()));
                }
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(format!("Discard selected lines ({n})…")),
                    )
                    .clicked()
                {
                    acts.push(PartialAct::Run(PartialOp::Discard, pick.clone()));
                }
            }
            if ui.link("Clear selection").clicked() {
                acts.push(PartialAct::ClearSelection);
            }
        });
        if focused && t.git.confirm.is_none() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            acts.push(PartialAct::ClearSelection);
        }
    }
    let buttons = if partial_ok {
        git_jobs::hunk_buttons(source)
    } else {
        &[]
    };
    let mut events = Vec::new();
    {
        let opts = git_diff_view::DiffViewOpts {
            side_by_side: st.side_by_side,
            limit: (!st.show_all_rows).then_some(MAX_DIFF_ROWS),
            hunk_buttons: buttons,
            selection: partial_ok.then_some(&st.selection),
            lang: diff_lang(path),
            syntax: st.look.syntax,
            words: st.look.words,
            decor: Some(&mut st.decor),
            marks: &[],
            commentable: false,
            search: None,
            split: None,
        };
        git_diff_view::render_diff_with(ui, ("git_file_diff", path), &st.rows, opts, &mut events);
    }
    for ev in events {
        match ev {
            DiffViewEvent::ShowAll => st.show_all_rows = true,
            DiffViewEvent::LineClick { sel, shift, toggle } => {
                let order = git_diff_view::selectable_order(&st.rows, st.side_by_side);
                git_diff_view::apply_click(
                    &mut st.selection,
                    &mut st.sel_anchor,
                    &order,
                    sel,
                    shift,
                    toggle,
                );
            }
            DiffViewEvent::HunkButton { hunk, button } => {
                let op = match buttons.get(button).copied() {
                    Some("Stage hunk") => PartialOp::Stage,
                    Some("Unstage hunk") => PartialOp::Unstage,
                    Some("Discard hunk") => PartialOp::Discard,
                    _ => continue,
                };
                acts.push(PartialAct::Run(op, Pick::Hunk(hunk)));
            }
            // Diff lokal tidak bisa dikomentari.
            DiffViewEvent::Gutter { .. } | DiffViewEvent::Split(_) => {}
        }
    }
    for act in acts {
        match act {
            PartialAct::ClearSelection => {
                st.selection.clear();
                st.sel_anchor = None;
            }
            PartialAct::Run(op, pick) => {
                git_jobs::start_partial(t, key, path, st, op, pick);
            }
        }
    }
}

/// Diff satu file pada rentang revisi (dibuka dari Git Graph).
fn render_range_diff(ui: &mut egui::Ui, st: &mut GitTabState) {
    let GitView::RangeDiff { range, change, .. } = st.view.clone() else {
        return;
    };
    let short = |h: &str| h.chars().take(8).collect::<String>();
    let what = match &range {
        crate::git::history::DiffRange::Commit { hash, .. } => format!("Commit {}", short(hash)),
        crate::git::history::DiffRange::Between { from, to } => {
            format!("{} → {}", short(from), short(to))
        }
        crate::git::history::DiffRange::WorkingTree { from } => {
            format!("{} → working tree", short(from))
        }
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(i::ICON_DIFFERENCE.codepoint).size(16.0));
        ui.label(egui::RichText::new(&change.path).strong().size(14.0));
        if let Some(o) = &change.orig_path {
            ui.label(
                egui::RichText::new(format!("(from {o})")).color(style::theme_muted_text(ui.ctx())),
            );
        }
        style::render_badge(
            ui,
            &what,
            style::nav_track(ui.ctx()),
            style::nav_text_strong(ui.ctx()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            layout_toggle(ui, st);
        });
    });
    ui.separator();
    diff_body(ui, ("git_range_diff", &change.path), st);
}

/// Tab riwayat file: daftar revisi di kiri, diff revisi terpilih di kanan.
fn render_file_history(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    let GitView::FileHistory { repo, path } = st.view.clone() else {
        return;
    };
    if st.selected_rev.is_none() && !st.revisions.is_empty() {
        git_jobs::load_file_revision(&mut t.git, tab_id, st, 0);
    }
    let muted = style::theme_muted_text(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(i::ICON_HISTORY.codepoint).size(16.0));
        ui.label(egui::RichText::new(&path).strong().size(14.0));
        ui.label(egui::RichText::new("History").color(muted));
    });
    ui.separator();

    let mut clicked = None;
    let mut more = false;
    let mut open_commit = None;
    let avail = ui.available_size();
    let list_w = 280.0;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(list_w, avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(egui::vec2(list_w, avail.y));
                egui::ScrollArea::vertical()
                    .id_salt(("git_file_history", tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(e) = &st.revisions_error {
                            ui.colored_label(style::theme_danger(ui.ctx()), e);
                        }
                        for (idx, r) in st.revisions.iter().enumerate() {
                            let selected = st.selected_rev == Some(idx);
                            let mut text = format!(
                                "{}\n{} · {} · {}",
                                r.commit.subject,
                                r.commit.author,
                                relative_time(r.commit.time),
                                r.commit.short
                            );
                            if let Some(o) = &r.orig_path {
                                text.push_str(&format!("\nrenamed from {o}"));
                            }
                            let resp = ui
                                .add(egui::Button::selectable(
                                    selected,
                                    egui::RichText::new(text).size(12.0),
                                ))
                                .on_hover_text(r.commit.hash.as_str());
                            if resp.clicked() {
                                clicked = Some(idx);
                            }
                        }
                        if st.revisions_loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Loading history…");
                            });
                        } else if st.revisions.is_empty() && st.revisions_error.is_none() {
                            ui.label(
                                egui::RichText::new("No commits touch this file yet.").color(muted),
                            );
                        } else if !st.revisions_done && ui.button("Load more").clicked() {
                            more = true;
                        }
                    });
            },
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let selected = st
                    .selected_rev
                    .and_then(|i| st.revisions.get(i))
                    .map(|r| r.commit.clone());
                if let Some(commit) = selected {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(&commit.short).family(egui::FontFamily::Monospace),
                        );
                        ui.label(egui::RichText::new(&commit.subject).strong());
                        if ui.small_button("Open commit").clicked() {
                            open_commit = Some(commit.clone());
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            layout_toggle(ui, st);
                        });
                    });
                    diff_body(ui, ("git_file_history_diff", tab_id), st);
                }
            },
        );
    });
    if let Some(idx) = clicked {
        git_jobs::load_file_revision(&mut t.git, tab_id, st, idx);
    }
    if more {
        git_jobs::load_more_history(&mut t.git, tab_id, st);
    }
    if let Some(c) = open_commit {
        git_jobs::open_commit_by_hash(t, repo, c.hash);
    }
}

fn render_commit(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    let GitView::Commit { commit, .. } = st.view.clone() else {
        return;
    };
    let muted = style::theme_muted_text(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(i::ICON_COMMIT.codepoint).size(16.0));
        ui.label(egui::RichText::new(&commit.subject).strong().size(14.0));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(format!("{} <{}>", commit.author, commit.email)).color(muted));
        ui.label(egui::RichText::new("·").color(muted));
        ui.label(egui::RichText::new(format_unix(commit.time)).color(muted));
        ui.label(egui::RichText::new("·").color(muted));
        if ui
            .link(egui::RichText::new(&commit.short).family(egui::FontFamily::Monospace))
            .on_hover_text("Copy full hash")
            .clicked()
        {
            ui.ctx().copy_text(commit.hash.clone());
            t.toasts.info("Commit hash copied");
        }
        if commit.parents.len() > 1 {
            style::render_badge(
                ui,
                "merge",
                style::nav_track(ui.ctx()),
                style::nav_text_strong(ui.ctx()),
            );
        }
        if !commit.refs.is_empty() {
            ui.label(
                egui::RichText::new(&commit.refs)
                    .color(style::theme_info(ui.ctx()))
                    .size(11.5),
            );
        }
    });
    let body = st
        .commit_message
        .split_once('\n')
        .map(|(_, b)| b.trim())
        .unwrap_or("");
    if !body.is_empty() {
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt(("git_commit_body", tab_id))
            .max_height(90.0)
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(body)
                        .family(egui::FontFamily::Monospace)
                        .size(12.0),
                );
            });
    }
    ui.separator();

    let mut clicked = None;
    let avail = ui.available_size();
    let list_w = (avail.x * 0.28).clamp(200.0, 360.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(list_w, avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(egui::vec2(list_w, avail.y));
                ui.label(
                    egui::RichText::new(format!("{} files changed", st.commit_files.len()))
                        .color(muted)
                        .size(11.5),
                );
                egui::ScrollArea::vertical()
                    .id_salt(("git_commit_files", tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (idx, f) in st.commit_files.iter().enumerate() {
                            let selected = st.selected_file == Some(idx);
                            let resp = file_row(
                                ui,
                                &f.path,
                                f.kind.letter(),
                                kind_color(ui.ctx(), f.kind),
                                selected,
                            );
                            if resp.clicked() {
                                clicked = Some(idx);
                            }
                        }
                    });
            },
        );
        ui.separator();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.horizontal(|ui| {
                    if let Some(f) = st.selected_file.and_then(|i| st.commit_files.get(i)) {
                        ui.label(egui::RichText::new(&f.path).strong());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        layout_toggle(ui, st);
                    });
                });
                diff_body(ui, ("git_commit_diff", tab_id), st);
            },
        );
    });
    if let Some(idx) = clicked {
        git_jobs::load_commit_file_for(&mut t.git, tab_id, st, idx);
    }
}

/// Baris file dengan huruf status berwarna di kanan. Nama file tebal, folder redup.
pub fn file_row(
    ui: &mut egui::Ui,
    path: &str,
    letter: &str,
    color: egui::Color32,
    selected: bool,
) -> egui::Response {
    file_row_with(ui, path, letter, color, selected, FileRowExtra::default())
}

/// Tambahan baris file di Merge Review.
#[derive(Default)]
pub struct FileRowExtra<'a> {
    /// Kueri pencarian (huruf kecil) yang disorot di nama; kosong = tidak ada.
    pub search: &'a str,
    /// Jumlah baris (ditambah, dihapus).
    pub stat: Option<(u64, u64)>,
}

/// Teks satu baris dengan kemunculan `search` diberi latar.
fn hit_job(
    text: &str,
    search: &str,
    font: egui::FontId,
    color: egui::Color32,
    hit_bg: egui::Color32,
) -> egui::text::LayoutJob {
    let plain = egui::TextFormat::simple(font, color);
    let hit = egui::TextFormat {
        background: hit_bg,
        ..plain.clone()
    };
    let mut job = egui::text::LayoutJob::default();
    let mut at = 0;
    for r in crate::git::review::search::find_ci(text, search) {
        job.append(&text[at..r.start], 0.0, plain.clone());
        job.append(&text[r.clone()], 0.0, hit.clone());
        at = r.end;
    }
    job.append(&text[at..], 0.0, plain);
    job
}

/// [`file_row`] dengan sorotan pencarian dan ringkasan `+a −d`.
pub fn file_row_with(
    ui: &mut egui::Ui,
    path: &str,
    letter: &str,
    color: egui::Color32,
    selected: bool,
    extra: FileRowExtra<'_>,
) -> egui::Response {
    let (dir, name) = match path.rsplit_once('/') {
        Some((d, n)) => (d, n),
        None => ("", path),
    };
    let h = 22.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx().clone();
        if selected {
            ui.painter().rect_filled(rect, 3.0, style::nav_raised(&ctx));
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 3.0, style::nav_track(&ctx));
        }
        let font = egui::FontId::proportional(12.5);
        let hit_bg = style::search_hit_bg(&ctx);
        let mut letter_w = 16.0;
        if let Some((a, d)) = extra.stat {
            let small = egui::FontId::proportional(style::tokens::TEXT_CAPTION);
            let mut x = rect.right() - letter_w - 6.0;
            for (text, tone) in [
                (format!("−{d}"), style::Tone::Danger),
                (format!("+{a}"), style::Tone::Success),
            ] {
                let drawn = ui.painter().text(
                    egui::pos2(x, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    text,
                    small.clone(),
                    style::tone_color(&ctx, tone),
                );
                x = drawn.left() - style::tokens::SPACE_XS;
            }
            letter_w = rect.right() - x;
        }
        let clip = egui::Rect::from_min_max(
            rect.min,
            egui::pos2(rect.right() - letter_w - 4.0, rect.max.y),
        );
        let painter = ui.painter().with_clip_rect(clip);
        let strong = style::nav_text_strong(&ctx);
        let name_g = painter.layout_job(hit_job(name, extra.search, font, strong, hit_bg));
        let name_w = name_g.size().x;
        painter.galley(
            egui::pos2(rect.left() + 6.0, rect.center().y - name_g.size().y / 2.0),
            name_g,
            strong,
        );
        if !dir.is_empty() {
            let muted = style::nav_text_muted(&ctx);
            let dir_g = painter.layout_job(hit_job(
                dir,
                extra.search,
                egui::FontId::proportional(11.0),
                muted,
                hit_bg,
            ));
            painter.galley(
                egui::pos2(
                    rect.left() + 12.0 + name_w,
                    rect.center().y - dir_g.size().y / 2.0,
                ),
                dir_g,
                muted,
            );
        }
        ui.painter().text(
            egui::pos2(rect.right() - 6.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            letter,
            egui::FontId::proportional(12.0),
            color,
        );
    }
    resp.on_hover_text(path)
}

/// Kolom filter yang langsung berlaku saat mengetik.
pub fn filter_field(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    let muted = style::nav_text_muted(ui.ctx());
    style::render_text_field(
        ui,
        egui::TextEdit::singleline(text).hint_text(egui::RichText::new(hint).color(muted)),
        f32::INFINITY,
        Some(i::ICON_SEARCH.codepoint),
    )
}
