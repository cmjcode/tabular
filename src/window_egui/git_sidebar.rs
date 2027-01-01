//! Sidebar tab "Git" bergaya Source Control VS Code: semua repository milik
//! project Tabular yang dipilih tampil sebagai section yang bisa dilipat.
//! Setiap section punya header (branch, ahead/behind, jumlah perubahan, aksi
//! cepat) dan sub-tab sendiri: Changes / Branches / History / Review.
//!
//! Repository dikumpulkan dari folder Diagram, HTTP API, Project, dan folder
//! yang ditambahkan di Git (lihat [`git_jobs::collect_sources`]); repository di
//! luar project aktif ada di section "Other repositories".

use crate::window_egui::style::WindowFit as _;
use eframe::egui;
use egui_icons::icons as i;

use super::git_graph_paint::{self as paint, Geometry, NodeKind};
use super::git_jobs::{self, CloneDialog, DiffSource, GitSubMenu, SidebarConfirm};
use super::git_review_bulk as bulk_ui;
use super::git_view;
use crate::git::history_ops::RepoState;
use crate::git::repos::{LinkKind, RepoEntry};
use crate::git::review::bulk::BulkKind;
use crate::git::review::repo_match::{is_mr_in_repos, is_remote_key};
use crate::git::review::{MergeRequest, MrState, Provider};
use crate::git::status::FileChange;
use crate::window_egui::{PrefTab, Tabular, style};

/// Tinggi maksimum daftar di dalam satu section (sisanya di-scroll).
const LIST_MAX_H: f32 = 340.0;

fn muted(ui: &egui::Ui) -> egui::Color32 {
    style::theme_muted_text(ui.ctx())
}

fn icon_button(ui: &mut egui::Ui, icon: &str, tooltip: &str, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(egui::RichText::new(icon).size(15.0)).frame(false),
    )
    .on_hover_text(tooltip)
    .clicked()
}

/// Render isi sidebar Git.
pub fn render_git_sidebar(t: &mut Tabular, ui: &mut egui::Ui) {
    if !t.git.repos_loaded {
        git_jobs::reload_repos(t);
    }
    render_header(t, ui);
    ui.add_space(4.0);
    let (mine, others) = git_jobs::visible_repos(t);
    let project = git_jobs::active_project(t);
    egui::ScrollArea::vertical()
        .id_salt("git_sidebar_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if t.git.clone_busy
                && super::git_askpass_dialog::progress_row(
                    ui,
                    "Cloning",
                    t.git.clone_progress.as_ref(),
                )
            {
                t.git
                    .clone_cancel
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if mine.is_empty() {
                ui.add_space(6.0);
                let msg = match &project {
                    Some((_, name)) => format!(
                        "No repositories in project \"{name}\" yet. Add a local folder or clone one with the + button, or set a repository URL on the project, a diagram group, or an HTTP API folder."
                    ),
                    None => "Add a local folder, clone a repository, or set a repository on a diagram group or an HTTP API folder. They all show up here.".to_string(),
                };
                ui.label(egui::RichText::new(msg).color(muted(ui)));
            }
            for r in &mine {
                repo_section(t, ui, r, project.is_some());
            }
            if !others.is_empty() {
                ui.add_space(6.0);
                let open = t.git.show_other_repos;
                let chevron = if open {
                    i::ICON_EXPAND_MORE.codepoint
                } else {
                    i::ICON_CHEVRON_RIGHT.codepoint
                };
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(format!(
                                "{chevron} Other repositories  {}",
                                others.len()
                            ))
                            .size(12.0)
                            .color(muted(ui)),
                        )
                        .frame(false),
                    )
                    .on_hover_text("Repositories that are not linked to the selected project")
                    .clicked()
                {
                    t.git.show_other_repos = !open;
                }
                if open {
                    for r in &others {
                        repo_section(t, ui, r, project.is_some());
                    }
                }
            }
        });
}

fn render_header(t: &mut Tabular, ui: &mut egui::Ui) {
    let title = git_jobs::active_project(t)
        .map(|(_, n)| n)
        .unwrap_or_else(|| "All repositories".to_string());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(i::ICON_WORK.codepoint).size(15.0));
        // Tombol kanan dulu; judul mengisi sisa lebar (rata kiri, terpotong).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(
                ui,
                i::ICON_REFRESH.codepoint,
                "Reload repositories and status",
                true,
            ) {
                git_jobs::reload_repos(t);
            }
            if icon_button(
                ui,
                i::ICON_SYNC.codepoint,
                "Fetch all repositories of this project",
                true,
            ) {
                git_jobs::fetch_all(t);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(&title).strong().size(13.0)).truncate(),
                )
                .on_hover_text("Repositories of the project selected in the project switcher");
            });
        });
    });
}

fn link_summary(entry: &RepoEntry) -> String {
    let mut parts: Vec<String> = Vec::new();
    for kind in [LinkKind::Diagram, LinkKind::HttpFolder, LinkKind::Project] {
        let labels: Vec<&str> = entry
            .links
            .iter()
            .filter(|l| l.kind == kind)
            .map(|l| l.label.as_str())
            .collect();
        if !labels.is_empty() {
            parts.push(format!("{}: {}", kind.label(), labels.join(", ")));
        }
    }
    parts.join(" · ")
}

/// Dialog pilih banyak folder; `None` bila dibatalkan.
fn pick_repo_folders(title: &str) -> Option<Vec<std::path::PathBuf>> {
    crate::rfd::FileDialog::new()
        .set_title(title)
        .pick_folders()
        .filter(|dirs| !dirs.is_empty())
}

/// Menu tambah repository (dipakai juga oleh tombol ➕ di bawah sidebar).
pub fn repo_menu(t: &mut Tabular, ui: &mut egui::Ui) {
    ui.set_min_width(220.0);
    if let Some((_, name)) = git_jobs::active_project(t) {
        ui.label(
            egui::RichText::new(format!("Adds to project \"{name}\""))
                .size(11.0)
                .color(muted(ui)),
        );
    }
    if ui
        .button(format!(
            "{} Add local folders…",
            i::ICON_FOLDER_OPEN.codepoint
        ))
        .on_hover_text(
            "Select several repositories at once, or one parent folder that contains your repositories.",
        )
        .clicked()
    {
        ui.close();
        if let Some(dirs) = pick_repo_folders("Select git repositories (or a folder that contains them)") {
            let expanded = crate::repo_setup::folders::expand_repo_folders(&dirs);
            super::repo_setup_jobs::report_skipped(t, &expanded.skipped);
            git_jobs::add_folders(t, &expanded.repos);
        }
    }
    if ui
        .button(format!(
            "{} Add folders & set up everything…",
            i::ICON_AUTO_AWESOME.codepoint
        ))
        .on_hover_text(
            "Add repositories and create their database connections (from .env, docker-compose and config files), API folders and diagrams. Tabular keeps them in sync with git. Select several folders at once, or one parent folder that contains your repositories.",
        )
        .clicked()
    {
        ui.close();
        if let Some(dirs) = pick_repo_folders("Select git repositories to set up (or a folder that contains them)") {
            let expanded = crate::repo_setup::folders::expand_repo_folders(&dirs);
            super::repo_setup_jobs::report_skipped(t, &expanded.skipped);
            super::repo_setup_jobs::start_many(t, &expanded.repos);
        }
    }
    if ui
        .button(format!("{} Clone repository…", i::ICON_DOWNLOAD.codepoint))
        .clicked()
    {
        ui.close();
        t.git.clone_dialog = Some(CloneDialog::default());
    }
    if ui
        .button(format!("{} Init repository…", i::ICON_ADD.codepoint))
        .clicked()
    {
        ui.close();
        if let Some(dir) = crate::rfd::FileDialog::new()
            .set_title("Folder for the new repository")
            .pick_folder()
        {
            git_jobs::init_repo(t, dir);
        }
    }
    ui.separator();
    if ui.button("Git settings…").clicked() {
        ui.close();
        t.settings_active_pref_tab = PrefTab::Git;
        t.show_settings_window = true;
    }
}

// ─── Section repository ─────────────────────────────────────────────────────

fn repo_section(t: &mut Tabular, ui: &mut egui::Ui, entry: &RepoEntry, has_project: bool) {
    let key = entry.key.clone();
    render_repo_header(t, ui, entry, has_project);
    if !t.git.ui_mut(&key).expanded {
        return;
    }
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 12,
            right: 2,
            top: 2,
            bottom: 8,
        })
        .show(ui, |ui| {
            if entry.path.is_none() {
                render_missing_folder(t, ui, entry);
                return;
            }
            let summary = link_summary(entry);
            if !summary.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("Linked to {summary}"))
                            .size(10.5)
                            .color(muted(ui)),
                    )
                    .truncate(),
                )
                .on_hover_text(summary);
            }
            let missing = entry.links_without_folder().count();
            if missing > 0 {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{missing} linked item(s) have no local folder."
                        ))
                        .size(10.5)
                        .color(style::theme_warning(ui.ctx())),
                    );
                    if ui.small_button("Use this folder").clicked() {
                        git_jobs::link_folder_to_items(t, &key);
                    }
                });
            }
            render_sub_nav(t, ui, &key);
            render_status_lines(t, ui, &key);
            match t.git.ui_mut(&key).sub {
                GitSubMenu::Changes => render_changes(t, ui, &key),
                GitSubMenu::Branches => render_branches(t, ui, &key),
                GitSubMenu::History => render_history(t, ui, &key),
                GitSubMenu::Review => render_review(t, ui, &key),
                GitSubMenu::Files => render_files(t, ui, &key),
            }
        });
}

fn render_repo_header(t: &mut Tabular, ui: &mut egui::Ui, entry: &RepoEntry, has_project: bool) {
    let key = entry.key.clone();
    let (expanded, status, busy) = {
        let u = t.git.ui_mut(&key);
        (u.expanded, u.status.clone(), u.busy.clone())
    };
    let ctx = ui.ctx().clone();
    let h = 26.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, style::nav_track(&ctx));
    }
    let painter = ui.painter();
    let strong = style::nav_text_strong(&ctx);
    let weak = style::nav_text_muted(&ctx);
    let chevron = if expanded {
        i::ICON_EXPAND_MORE.codepoint
    } else {
        i::ICON_CHEVRON_RIGHT.codepoint
    };
    let mut x = rect.left() + 2.0;
    painter.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        chevron,
        egui::FontId::proportional(15.0),
        weak,
    );
    x += 18.0;
    painter.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        i::ICON_SOURCE_REPOSITORY.codepoint,
        egui::FontId::proportional(14.0),
        if entry.path.is_some() { strong } else { weak },
    );
    x += 20.0;

    // Tombol kanan (dari kanan ke kiri).
    let mut bx = rect.right() - 2.0;
    let mut button = |ui: &mut egui::Ui, icon: &str, tip: &str, enabled: bool| -> bool {
        let r = egui::Rect::from_min_size(
            egui::pos2(bx - 22.0, rect.top() + 2.0),
            egui::vec2(22.0, h - 4.0),
        );
        bx -= 22.0;
        ui.put(
            r,
            egui::Button::new(egui::RichText::new(icon).size(14.0)).frame(false),
        )
        .on_hover_text(tip)
        .clicked()
            && enabled
    };
    let has_path = entry.path.is_some();
    let idle = busy.is_none();
    if has_path {
        if button(ui, i::ICON_ACCOUNT_TREE.codepoint, "Open Git Graph", true) {
            super::git_graph_jobs::open_graph(t, &key);
        }
        if button(ui, i::ICON_SYNC.codepoint, "Fetch", idle) {
            git_jobs::fetch(t, &key);
        }
    }
    let right_edge = bx - 4.0;

    // Badge: jumlah perubahan, ahead/behind.
    let painter = ui.painter();
    let mut rx = right_edge;
    if let Some(label) = &busy {
        let g = painter.layout_no_wrap(format!("{label}…"), egui::FontId::proportional(10.5), weak);
        rx -= g.size().x;
        painter.galley(egui::pos2(rx, rect.center().y - g.size().y / 2.0), g, weak);
        rx -= 6.0;
    } else if let Some(s) = &status {
        let n = s.change_count();
        if n > 0 {
            let g = painter.layout_no_wrap(
                n.to_string(),
                egui::FontId::proportional(10.5),
                egui::Color32::WHITE,
            );
            let w = g.size().x + 10.0;
            let br = egui::Rect::from_center_size(
                egui::pos2(rx - w / 2.0, rect.center().y),
                egui::vec2(w, 16.0),
            );
            painter.rect_filled(br, 8.0, style::theme_info(&ctx));
            painter.galley(
                egui::pos2(
                    br.center().x - g.size().x / 2.0,
                    br.center().y - g.size().y / 2.0,
                ),
                g,
                egui::Color32::WHITE,
            );
            rx = br.left() - 6.0;
        }
        let mut sync = String::new();
        if s.behind > 0 {
            sync.push_str(&format!(
                "{}{} ",
                i::ICON_ARROW_DOWNWARD.codepoint,
                s.behind
            ));
        }
        if s.ahead > 0 {
            sync.push_str(&format!("{}{}", i::ICON_ARROW_UPWARD.codepoint, s.ahead));
        }
        if !sync.is_empty() {
            let g = painter.layout_no_wrap(
                sync.trim().to_string(),
                egui::FontId::proportional(11.0),
                weak,
            );
            rx -= g.size().x;
            painter.galley(egui::pos2(rx, rect.center().y - g.size().y / 2.0), g, weak);
            rx -= 6.0;
        }
    }

    // Nama + branch, dipotong sebelum badge.
    let clip = egui::Rect::from_x_y_ranges(x..=rx.max(x), rect.y_range());
    let p = ui.painter().with_clip_rect(clip);
    let name_g = p.layout_no_wrap(
        entry.name.clone(),
        egui::FontId::proportional(13.0),
        if has_path { strong } else { weak },
    );
    let nw = name_g.size().x;
    p.galley(
        egui::pos2(x, rect.center().y - name_g.size().y / 2.0),
        name_g,
        strong,
    );
    let branch = match (&status, has_path) {
        (Some(s), _) => s.head_label(),
        (None, false) => "not on this computer".to_string(),
        (None, true) => String::new(),
    };
    if !branch.is_empty() {
        p.text(
            egui::pos2(x + nw + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{} {branch}", i::MDI_SOURCE_BRANCH.codepoint),
            egui::FontId::proportional(11.0),
            weak,
        );
    }

    let hover = match (&entry.path, &entry.url) {
        (Some(p), Some(u)) => format!("{}\n{u}", p.display()),
        (Some(p), None) => p.display().to_string(),
        (None, Some(u)) => u.clone(),
        (None, None) => entry.key.clone(),
    };
    let resp = resp.on_hover_text(hover);
    if resp.clicked() {
        git_jobs::set_expanded(t, &key, !expanded);
    }
    resp.context_menu(|ui| repo_context_menu(t, ui, entry, has_project, status.as_ref()));
}

fn repo_context_menu(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    entry: &RepoEntry,
    has_project: bool,
    status: Option<&crate::git::status::RepoStatus>,
) {
    ui.set_min_width(220.0);
    let key = entry.key.clone();
    let idle = !t.git.is_busy(&key);
    if let Some(path) = entry.path.clone() {
        if ui.button("Open Git Graph").clicked() {
            super::git_graph_jobs::open_graph(t, &key);
            ui.close();
        }
        ui.separator();
        if ui.add_enabled(idle, egui::Button::new("Fetch")).clicked() {
            git_jobs::fetch(t, &key);
            ui.close();
        }
        let can_pull = status.is_some_and(|s| s.upstream.is_some());
        if ui
            .add_enabled(idle && can_pull, egui::Button::new("Pull"))
            .clicked()
        {
            git_jobs::pull(t, &key);
            ui.close();
        }
        let can_push = status.is_some_and(|s| s.branch.is_some());
        if ui
            .add_enabled(idle && can_push, egui::Button::new("Push"))
            .clicked()
        {
            git_jobs::push(t, &key);
            ui.close();
        }
        let branch = status.and_then(|s| s.branch.clone());
        if ui
            .add_enabled(
                branch.is_some(),
                egui::Button::new(format!(
                    "{} Create Pull Request…",
                    i::ICON_SOURCE_PULL.codepoint
                )),
            )
            .on_disabled_hover_text("Check out a branch first")
            .clicked()
            && let Some(b) = branch
        {
            super::git_review_create::open_create_pr(t, &key, &b);
            ui.close();
        }
        ui.separator();
        let set_up = t.repo_setup.is_set_up(&key);
        let syncing = t.repo_setup.is_running(&key);
        if set_up {
            if ui
                .add_enabled(
                    !syncing,
                    egui::Button::new(format!("{} Sync connections, APIs & diagrams", i::ICON_AUTORENEW.codepoint)),
                )
                .clicked()
            {
                super::repo_setup_jobs::sync_now(t, &key);
                ui.close();
            }
            if ui.button("Repository setup…").clicked() {
                super::repo_setup_jobs::open_details(t, &key);
                ui.close();
            }
        } else if ui
            .add_enabled(
                !syncing,
                egui::Button::new(format!("{} Set up connections, APIs & diagrams", i::ICON_AUTO_AWESOME.codepoint)),
            )
            .on_hover_text("Read .env, docker-compose and config files, scan the routes, and build everything for this repository")
            .clicked()
        {
            super::repo_setup_jobs::start(t, &path, true);
            ui.close();
        }
        ui.separator();
        if has_project
            && let Some((pid, pname)) = git_jobs::active_project(t)
            && !entry.in_project(&pid)
            && ui.button(format!("Add to project \"{pname}\"")).clicked()
        {
            git_jobs::add_to_active_project(t, &key);
            ui.close();
        }
        if entry.links_without_folder().count() > 0
            && ui.button("Use this folder for linked items").clicked()
        {
            git_jobs::link_folder_to_items(t, &key);
            ui.close();
        }
        if ui.button("Reveal in file manager").clicked() {
            if let Err(e) = crate::url_opener::open_folder(&path) {
                t.toasts.error(e);
            }
            ui.close();
        }
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(path.display().to_string());
            ui.close();
        }
    } else if let Some(url) = entry.url.clone()
        && ui.button("Clone…").clicked()
    {
        t.git.clone_dialog = Some(CloneDialog {
            dest: crate::git::repos::default_clone_dir(&url)
                .to_string_lossy()
                .to_string(),
            url,
            entry_key: Some(key.clone()),
        });
        ui.close();
    }
    if entry.links.iter().any(|l| l.kind == LinkKind::Manual) {
        ui.separator();
        if ui.button("Remove from list…").clicked() {
            t.git.confirm = Some((key.clone(), SidebarConfirm::RemoveRepo));
            ui.close();
        }
    }
}

fn render_missing_folder(t: &mut Tabular, ui: &mut egui::Ui, entry: &RepoEntry) {
    style::theme_alert_frame(ui.ctx(), false).show(ui, |ui| {
        ui.label("This repository is not on this computer yet.");
        ui.horizontal(|ui| {
            if let Some(url) = entry.url.clone()
                && ui.button("Clone…").clicked()
            {
                t.git.clone_dialog = Some(CloneDialog {
                    dest: crate::git::repos::default_clone_dir(&url)
                        .to_string_lossy()
                        .to_string(),
                    url,
                    entry_key: Some(entry.key.clone()),
                });
            }
            if ui.button("Choose folder…").clicked()
                && let Some(dir) = crate::rfd::FileDialog::new()
                    .set_title("Select the local clone")
                    .pick_folder()
            {
                git_jobs::add_folder(t, &dir);
                git_jobs::link_folder_to_items(t, &entry.key);
            }
        });
    });
}

fn render_sub_nav(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let segments = [
        style::NavSegment {
            key: "Changes",
            icon: i::ICON_SOURCE_COMMIT.codepoint,
            label: "Changes",
        },
        style::NavSegment {
            key: "Branches",
            icon: i::ICON_SOURCE_BRANCH.codepoint,
            label: "Branches",
        },
        style::NavSegment {
            key: "History",
            icon: i::ICON_HISTORY.codepoint,
            label: "History",
        },
        style::NavSegment {
            key: "Review",
            icon: i::ICON_SOURCE_PULL.codepoint,
            label: "Review",
        },
        style::NavSegment {
            key: "Files",
            icon: i::ICON_FOLDER.codepoint,
            label: "Files",
        },
    ];
    let current = t.git.ui_mut(key).sub;
    let id = format!("git_sub_nav_{key}");
    if let Some(k) = style::render_segmented_nav(ui, &id, &segments, current.key(), 30.0) {
        git_jobs::set_sub(t, key, GitSubMenu::from_key(k));
    }
    ui.add_space(4.0);
}

/// Operasi berjalan, state merge/rebase, dan error repository.
fn render_status_lines(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let (busy, state, err, net_op, progress) = {
        let u = t.git.ui_mut(key);
        (
            u.busy.clone(),
            u.repo_state,
            u.status_error.clone(),
            u.net_op,
            u.progress.clone(),
        )
    };
    if let (Some(label), true) = (&busy, net_op) {
        if super::git_askpass_dialog::progress_row(ui, label, progress.as_ref()) {
            git_jobs::cancel_op(t, key);
        }
    } else if let Some(label) = busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(egui::RichText::new(format!("{label}…")).size(11.5));
            if matches!(label.as_str(), "Fetch" | "Pull" | "Push")
                && ui.small_button("Cancel").clicked()
            {
                git_jobs::cancel_op(t, key);
            }
        });
    }
    let no_conflicts = t
        .git
        .ui(key)
        .and_then(|u| u.status.as_ref())
        .is_some_and(|s| s.conflicted.is_empty());
    if state != RepoState::Clean {
        style::theme_alert_frame(ui.ctx(), false).show(ui, |ui| {
            ui.label(egui::RichText::new(state.label()).strong());
            let verb = super::git_conflict_view::continue_verb(state).unwrap_or("operation");
            if no_conflicts {
                ui.label(egui::RichText::new("All conflicts resolved.").size(11.5));
            } else {
                ui.label(
                    egui::RichText::new("Open each conflicted file to resolve it, then continue.")
                        .size(11.5),
                );
            }
            ui.horizontal(|ui| {
                let continue_btn = if no_conflicts {
                    style::btn_primary_ctx(ui.ctx(), format!("Continue {verb}"))
                } else {
                    egui::Button::new("Continue")
                };
                if ui.add(continue_btn).clicked() {
                    git_jobs::continue_operation(t, key);
                }
                if ui.button("Abort…").clicked() {
                    t.git.confirm = Some((key.to_string(), SidebarConfirm::AbortOperation(state)));
                }
            });
        });
    }
    if let Some(e) = err {
        ui.colored_label(style::theme_danger(ui.ctx()), e);
    }
}

// ─── Changes ────────────────────────────────────────────────────────────────

enum RowAction {
    Open(FileChange, DiffSource),
    History(String),
    /// Diff biasa untuk file konflik (bukan editor konflik).
    OpenDiff(FileChange),
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Confirm(SidebarConfirm),
    /// Dialog stash (Wave 4g).
    Stash(super::git_extras_ui::StashPreset),
}

#[allow(clippy::too_many_arguments)]
fn change_section(
    ui: &mut egui::Ui,
    key: &str,
    id: &str,
    title: &str,
    files: &[FileChange],
    source: DiffSource,
    actions: &mut Vec<RowAction>,
    busy: bool,
    submodules: &std::collections::BTreeSet<String>,
) {
    if files.is_empty() {
        return;
    }
    let paths = || files.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
    let header = egui::CollapsingHeader::new(
        egui::RichText::new(format!("{title}  {}", files.len()))
            .strong()
            .size(12.0),
    )
    .id_salt((id, key))
    .default_open(true);
    let resp = header.show(ui, |ui| {
        for f in files {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let (icon, tip) = match source {
                    DiffSource::Staged => (i::ICON_REMOVE.codepoint, "Unstage"),
                    _ => (i::ICON_ADD.codepoint, "Stage"),
                };
                if icon_button(ui, icon, tip, !busy) {
                    actions.push(match source {
                        DiffSource::Staged => RowAction::Unstage(vec![f.path.clone()]),
                        _ => RowAction::Stage(vec![f.path.clone()]),
                    });
                }
                let color = git_view::kind_color(ui.ctx(), f.kind);
                if submodules.contains(&f.path) {
                    style::render_badge(
                        ui,
                        "submodule",
                        style::nav_track(ui.ctx()),
                        style::nav_text_strong(ui.ctx()),
                    );
                }
                let resp = git_view::file_row(ui, &f.path, f.kind.letter(), color, false);
                if resp.clicked() {
                    actions.push(RowAction::Open(f.clone(), source));
                }
                resp.context_menu(|ui| {
                    if ui.button("Open changes").clicked() {
                        actions.push(RowAction::Open(f.clone(), source));
                        ui.close();
                    }
                    match source {
                        DiffSource::Staged => {
                            if ui.button("Unstage").clicked() {
                                actions.push(RowAction::Unstage(vec![f.path.clone()]));
                                ui.close();
                            }
                        }
                        DiffSource::Untracked => {
                            if ui.button("Stage").clicked() {
                                actions.push(RowAction::Stage(vec![f.path.clone()]));
                                ui.close();
                            }
                            if ui.button("Discard file…").clicked() {
                                actions.push(RowAction::Confirm(SidebarConfirm::DiscardUntracked(
                                    vec![f.path.clone()],
                                )));
                                ui.close();
                            }
                        }
                        DiffSource::Worktree | DiffSource::Conflict => {
                            let label = if source == DiffSource::Conflict {
                                "Mark as resolved (stage)"
                            } else {
                                "Stage"
                            };
                            if source == DiffSource::Conflict
                                && ui.button("Open in diff view").clicked()
                            {
                                actions.push(RowAction::OpenDiff(f.clone()));
                                ui.close();
                            }
                            if ui.button(label).clicked() {
                                actions.push(RowAction::Stage(vec![f.path.clone()]));
                                ui.close();
                            }
                            if source == DiffSource::Worktree
                                && ui.button("Discard changes…").clicked()
                            {
                                actions.push(RowAction::Confirm(SidebarConfirm::DiscardTracked(
                                    vec![f.path.clone()],
                                )));
                                ui.close();
                            }
                        }
                    }
                    if source != DiffSource::Untracked && ui.button("File History").clicked() {
                        actions.push(RowAction::History(f.path.clone()));
                        ui.close();
                    }
                    if source != DiffSource::Conflict && ui.button("Stash this file…").clicked() {
                        actions.push(RowAction::Stash(super::git_extras_ui::StashPreset::Files(
                            vec![f.path.clone()],
                        )));
                        ui.close();
                    }
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(f.path.clone());
                        ui.close();
                    }
                });
            });
        }
    });
    resp.header_response.context_menu(|ui| match source {
        DiffSource::Staged => {
            if ui.button("Unstage all").clicked() {
                actions.push(RowAction::Unstage(paths()));
                ui.close();
            }
            if ui.button("Stash staged changes…").clicked() {
                actions.push(RowAction::Stash(super::git_extras_ui::StashPreset::Staged));
                ui.close();
            }
        }
        DiffSource::Untracked => {
            if ui.button("Stage all").clicked() {
                actions.push(RowAction::Stage(paths()));
                ui.close();
            }
            if ui.button("Discard all untracked…").clicked() {
                actions.push(RowAction::Confirm(
                    SidebarConfirm::DiscardUntracked(paths()),
                ));
                ui.close();
            }
        }
        DiffSource::Worktree => {
            if ui.button("Stage all").clicked() {
                actions.push(RowAction::Stage(paths()));
                ui.close();
            }
            if ui.button("Discard all changes…").clicked() {
                actions.push(RowAction::Confirm(SidebarConfirm::DiscardTracked(paths())));
                ui.close();
            }
            if ui.button("Stash all changes…").clicked() {
                actions.push(RowAction::Stash(super::git_extras_ui::StashPreset::All));
                ui.close();
            }
        }
        DiffSource::Conflict => {}
    });
}

fn render_changes(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let busy = t.git.is_busy(key);
    let (st, has_status, ai_busy) = {
        let u = t.git.ui_mut(key);
        (
            u.status.clone().unwrap_or_default(),
            u.status.is_some(),
            u.commit_ai_busy,
        )
    };

    // Kotak pesan commit.
    let hint_color = style::nav_text_muted(ui.ctx());
    let (submit, amend) = {
        let u = t.git.ui_mut(key);
        let resp = ui.add_sized(
            [ui.available_width(), 58.0],
            egui::TextEdit::multiline(&mut u.commit_message)
                .id(egui::Id::new(("git_commit_message", key)))
                .hint_text(egui::RichText::new("Message (Ctrl+Enter to commit)").color(hint_color)),
        );
        let submit = resp.has_focus()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
        (submit, u.amend)
    };
    ui.horizontal(|ui| {
        let label = if amend {
            "Amend commit"
        } else if st.staged.is_empty() {
            "Commit all"
        } else {
            "Commit"
        };
        let has_changes = !st.is_clean() || amend;
        let tip = if st.staged.is_empty() {
            "Nothing staged: all changes will be committed"
        } else {
            "Commit staged changes"
        };
        if ui
            .add_enabled(
                !busy && has_changes,
                style::btn_primary_ctx(ui.ctx(), format!("{} {label}", i::ICON_CHECK.codepoint)),
            )
            .on_hover_text(tip)
            .clicked()
            || (submit && !busy && has_changes)
        {
            git_jobs::commit(t, key);
        }
        ui.checkbox(&mut t.git.ui_mut(key).amend, "Amend");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ai_busy {
                ui.spinner();
            } else if icon_button(
                ui,
                i::ICON_AUTO_AWESOME.codepoint,
                "Generate commit message with AI",
                !st.is_clean(),
            ) {
                git_jobs::generate_commit_message(t, key);
            }
        });
    });
    ui.add_space(4.0);

    if st.is_clean() && has_status {
        ui.label(egui::RichText::new("No changes. Working tree clean.").color(muted(ui)));
        super::git_extras_ui::render_stashes(t, ui, key);
        return;
    }
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt(("git_changes_scroll", key))
        .max_height(LIST_MAX_H)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (id, title, files, source) in [
                (
                    "git_sec_conflicts",
                    "Merge Conflicts",
                    &st.conflicted,
                    DiffSource::Conflict,
                ),
                (
                    "git_sec_staged",
                    "Staged Changes",
                    &st.staged,
                    DiffSource::Staged,
                ),
                (
                    "git_sec_changes",
                    "Changes",
                    &st.unstaged,
                    DiffSource::Worktree,
                ),
                (
                    "git_sec_untracked",
                    "Untracked",
                    &st.untracked,
                    DiffSource::Untracked,
                ),
            ] {
                change_section(
                    ui,
                    key,
                    id,
                    title,
                    files,
                    source,
                    &mut actions,
                    busy,
                    &st.submodules,
                );
            }
        });
    for a in actions {
        match a {
            RowAction::Open(f, DiffSource::Conflict) => git_jobs::open_conflict(t, key, &f.path),
            RowAction::Open(f, src) => git_jobs::open_file_diff(t, key, &f, src),
            RowAction::OpenDiff(f) => git_jobs::open_file_diff(t, key, &f, DiffSource::Conflict),
            RowAction::History(p) => {
                if let Some(repo) = t.git.path_of(key) {
                    git_jobs::open_file_history(t, repo, p);
                }
            }
            RowAction::Stage(p) => git_jobs::stage(t, key, p),
            RowAction::Unstage(p) => git_jobs::unstage(t, key, p),
            RowAction::Confirm(c) => t.git.confirm = Some((key.to_string(), c)),
            RowAction::Stash(preset) => super::git_extras_ui::stash_push_dialog(t, key, preset),
        }
    }
    super::git_extras_ui::render_stashes(t, ui, key);
}

// ─── Branches ───────────────────────────────────────────────────────────────

fn render_branches(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let busy = t.git.is_busy(key);
    let can_create = !t.git.ui_mut(key).new_branch.trim().is_empty();
    let mut create = false;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(!busy && can_create, egui::Button::new("Create"))
                .on_hover_text("Create the branch from HEAD and switch to it")
                .clicked()
            {
                create = true;
            }
            let w = (ui.available_width() - 4.0).max(60.0);
            style::render_text_field(
                ui,
                egui::TextEdit::singleline(&mut t.git.ui_mut(key).new_branch).hint_text(
                    egui::RichText::new("new-branch-name").color(style::nav_text_muted(ui.ctx())),
                ),
                w,
                Some(i::ICON_SOURCE_BRANCH_PLUS.codepoint),
            );
        });
    });
    if create {
        git_jobs::create_branch(t, key);
    }
    git_view::filter_field(ui, &mut t.git.ui_mut(key).branch_filter, "Filter branches");
    let (q, dirty, branches) = {
        let u = t.git.ui_mut(key);
        (
            u.branch_filter.trim().to_lowercase(),
            u.status
                .as_ref()
                .is_some_and(|s| !s.staged.is_empty() || !s.unstaged.is_empty()),
            u.branches.clone(),
        )
    };
    let mut action: Option<SidebarConfirm> = None;
    egui::ScrollArea::vertical()
        .id_salt(("git_branches_scroll", key))
        .max_height(LIST_MAX_H)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for remote in [false, true] {
                let list: Vec<_> = branches
                    .iter()
                    .filter(|b| {
                        b.is_remote == remote
                            && (q.is_empty() || b.name.to_lowercase().contains(&q))
                    })
                    .collect();
                if list.is_empty() {
                    continue;
                }
                egui::CollapsingHeader::new(
                    egui::RichText::new(format!(
                        "{}  {}",
                        if remote { "Remote" } else { "Local" },
                        list.len()
                    ))
                    .strong()
                    .size(12.0),
                )
                .id_salt(("git_branch_sec", remote, key))
                .default_open(!remote)
                .show(ui, |ui| {
                    for b in list {
                        let strong = style::nav_text_strong(ui.ctx());
                        let weak = style::nav_text_muted(ui.ctx());
                        let mut text = egui::text::LayoutJob::default();
                        let prefix = if b.is_head {
                            format!("{} ", i::ICON_CHECK.codepoint)
                        } else {
                            "    ".to_string()
                        };
                        text.append(
                            &prefix,
                            0.0,
                            egui::TextFormat {
                                color: style::theme_success(ui.ctx()),
                                ..Default::default()
                            },
                        );
                        text.append(
                            &b.name,
                            0.0,
                            egui::TextFormat {
                                color: strong,
                                ..Default::default()
                            },
                        );
                        let mut meta = git_view::relative_time(b.time);
                        if !b.track.is_empty() {
                            meta = format!("{} · {meta}", b.track);
                        }
                        text.append(
                            &format!("  {meta}"),
                            0.0,
                            egui::TextFormat {
                                color: weak,
                                font_id: egui::FontId::proportional(10.5),
                                ..Default::default()
                            },
                        );
                        let resp = ui
                            .add(
                                egui::Button::selectable(false, text)
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                            )
                            .on_hover_text(format!(
                                "{} {}\n{}",
                                b.oid,
                                b.subject,
                                b.upstream.as_deref().unwrap_or("")
                            ));
                        if resp.double_clicked() && !b.is_head && !busy {
                            action = Some(SidebarConfirm::Checkout {
                                name: b.name.clone(),
                                remote,
                            });
                        }
                        resp.context_menu(|ui| {
                            if !b.is_head
                                && ui
                                    .add_enabled(!busy, egui::Button::new("Checkout"))
                                    .clicked()
                            {
                                action = Some(SidebarConfirm::Checkout {
                                    name: b.name.clone(),
                                    remote,
                                });
                                ui.close();
                            }
                            if !remote && !b.is_head {
                                if ui
                                    .add_enabled(!busy, egui::Button::new("Remove branch…"))
                                    .clicked()
                                {
                                    action = Some(SidebarConfirm::RemoveBranch {
                                        name: b.name.clone(),
                                        force: false,
                                    });
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        !busy,
                                        egui::Button::new("Force remove (unmerged)…"),
                                    )
                                    .clicked()
                                {
                                    action = Some(SidebarConfirm::RemoveBranch {
                                        name: b.name.clone(),
                                        force: true,
                                    });
                                    ui.close();
                                }
                            }
                            if ui.button("Copy name").clicked() {
                                ui.ctx().copy_text(b.name.clone());
                                ui.close();
                            }
                        });
                    }
                });
            }
            ui.label(
                egui::RichText::new("Double-click a branch to check it out.")
                    .size(10.5)
                    .color(muted(ui)),
            );
        });
    match action {
        // Checkout langsung bila working tree bersih; konfirmasi bila tidak.
        Some(SidebarConfirm::Checkout { name, remote }) if !dirty => {
            git_jobs::checkout(t, key, name, remote)
        }
        Some(c) => t.git.confirm = Some((key.to_string(), c)),
        None => {}
    }
    super::git_extras_ui::render_branch_extras(t, ui, key);
}

// ─── History ────────────────────────────────────────────────────────────────

fn render_history(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    // Wave 4g: "Commits | Reflog"; mode Reflog merender daftarnya sendiri.
    if super::git_extras_ui::history_mode_bar(t, ui, key) {
        return;
    }
    ui.horizontal(|ui| {
        if ui
            .button(format!("{} Open Git Graph", i::ICON_ACCOUNT_TREE.codepoint))
            .on_hover_text("All branches with graph, details, compare and actions")
            .clicked()
        {
            super::git_graph_jobs::open_graph(t, key);
        }
    });
    git_view::filter_field(
        ui,
        &mut t.git.ui_mut(key).history_filter,
        "Filter loaded commits",
    );
    let style_kind = t.git.store.settings.graph_style;
    let (q, commits, rows, done, loading) = {
        let u = t.git.ui_mut(key);
        (
            u.history_filter.trim().to_lowercase(),
            u.commits.clone(),
            u.commit_rows.clone(),
            u.commits_done,
            u.commits_loading,
        )
    };
    let max_lanes = rows.iter().map(|r| r.width).max().unwrap_or(1).min(6);
    let lane_w = 10.0;
    let graph_w = Geometry::width(max_lanes, lane_w);
    let mut open = None;
    let mut more = false;
    let mut rebase_from: Option<String> = None;
    egui::ScrollArea::vertical()
        .id_salt(("git_history_scroll", key))
        .max_height(LIST_MAX_H + 60.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if commits.is_empty() {
                if loading {
                    ui.spinner();
                } else {
                    ui.label(egui::RichText::new("No commits yet.").color(muted(ui)));
                }
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let ctx = ui.ctx().clone();
            let bg = ui.visuals().panel_fill;
            for (idx, c) in commits.iter().enumerate() {
                if !q.is_empty()
                    && !c.subject.to_lowercase().contains(&q)
                    && !c.author.to_lowercase().contains(&q)
                    && !c.hash.starts_with(&q)
                {
                    continue;
                }
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 36.0),
                    egui::Sense::click(),
                );
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 3.0, style::nav_track(&ctx));
                }
                // Graf mini hanya berarti tanpa filter.
                let text_x = if q.is_empty() {
                    if let Some(row) = rows.get(idx) {
                        let geo = Geometry {
                            left: rect.left(),
                            lane_w,
                            style: style_kind,
                        };
                        let clip =
                            egui::Rect::from_min_size(rect.min, egui::vec2(graph_w, rect.height()));
                        paint::paint_row(
                            &ui.painter().with_clip_rect(clip),
                            rect,
                            &geo,
                            row,
                            if idx == 0 {
                                NodeKind::Head
                            } else {
                                NodeKind::Commit
                            },
                            bg,
                        );
                    }
                    rect.left() + graph_w + 2.0
                } else {
                    rect.left() + 4.0
                };
                let clip = egui::Rect::from_x_y_ranges(text_x..=rect.right() - 2.0, rect.y_range());
                let p = ui.painter().with_clip_rect(clip);
                p.text(
                    egui::pos2(text_x, rect.top() + 10.0),
                    egui::Align2::LEFT_CENTER,
                    super::git_graph_text::plain_line(&c.subject),
                    egui::FontId::proportional(12.5),
                    style::nav_text_strong(&ctx),
                );
                let mut meta = format!(
                    "{}  {} · {}",
                    c.short,
                    c.author,
                    git_view::relative_time(c.time)
                );
                if !c.refs.is_empty() {
                    meta.push_str(&format!("  ({})", c.refs));
                }
                p.text(
                    egui::pos2(text_x, rect.top() + 26.0),
                    egui::Align2::LEFT_CENTER,
                    meta,
                    egui::FontId::proportional(10.5),
                    style::nav_text_muted(&ctx),
                );
                let resp = resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("{}\n{} <{}>", c.subject, c.author, c.email));
                if resp.clicked() {
                    open = Some(c.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button("Open in Git Graph").clicked() {
                        super::git_graph_jobs::open_graph(t, key);
                        ui.close();
                    }
                    // Commit teratas adalah HEAD: tidak ada yang bisa di-rebase.
                    if ui
                        .add_enabled(idx > 0, egui::Button::new("Interactive Rebase from Here…"))
                        .clicked()
                    {
                        rebase_from = Some(c.hash.clone());
                        ui.close();
                    }
                    if ui.button("Copy hash").clicked() {
                        ui.ctx().copy_text(c.hash.clone());
                        ui.close();
                    }
                    if ui.button("Copy message").clicked() {
                        ui.ctx().copy_text(c.subject.clone());
                        ui.close();
                    }
                });
            }
            if !done && !commits.is_empty() {
                ui.add_space(4.0);
                if loading {
                    ui.spinner();
                } else if ui.button("Load more").clicked() {
                    more = true;
                }
            }
        });
    if let Some(c) = open {
        git_jobs::open_commit(t, key, &c);
    }
    if more {
        git_jobs::refresh_log(t, key, false);
    }
    if let Some(hash) = rebase_from {
        git_jobs::open_rebase(t, key, hash);
    }
}

// ─── Review ─────────────────────────────────────────────────────────────────

fn render_review(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let access = t.git.provider_access();
    if access.github_token.is_none() && access.gitlab_token.is_none() {
        style::theme_alert_frame(ui.ctx(), false).show(ui, |ui| {
            ui.label(egui::RichText::new("Merge Review").strong());
            ui.label(
                "Add a GitHub or GitLab access token to list pull requests and merge requests.",
            );
            if ui.button("Set tokens…").clicked() {
                t.settings_active_pref_tab = PrefTab::Git;
                t.show_settings_window = true;
            }
        });
        return;
    }
    let mine = t.git.ui_mut(key).mrs_mine;
    let mut reload = false;
    ui.horizontal(|ui| {
        if ui.selectable_label(!mine, "This repository").clicked() && mine {
            t.git.ui_mut(key).mrs_mine = false;
            reload = t.git.ui_mut(key).mrs_loaded_at.is_none();
        }
        if ui.selectable_label(mine, "Assigned to me").clicked() && !mine {
            t.git.ui_mut(key).mrs_mine = true;
            reload = t.git.mrs_loaded_at.is_none();
        }
        let loading = if t.git.ui_mut(key).mrs_mine {
            t.git.mrs_loading
        } else {
            t.git.ui_mut(key).mrs_loading
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if loading {
                ui.spinner();
            } else if icon_button(ui, i::ICON_REFRESH.codepoint, "Refresh", true) {
                reload = true;
            }
        });
    });
    let mine = t.git.ui_mut(key).mrs_mine;
    if reload {
        git_jobs::load_mrs(t, if mine { None } else { Some(key.to_string()) });
    }
    let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        row,
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            selected_menu(t, ui, if mine { bulk_ui::MINE } else { key });
            if mine {
                known_only_toggle(t, ui);
            }
            git_view::filter_field(ui, &mut t.git.mr_filter, "Filter by title, repo, author");
        },
    );
    let (list_src, errors, loaded, loading) = if mine {
        (
            t.git.mrs.clone(),
            t.git.mr_errors.clone(),
            t.git.mrs_loaded_at.is_some(),
            t.git.mrs_loading,
        )
    } else {
        let u = t.git.ui_mut(key);
        (
            u.mrs.clone(),
            u.mr_errors.clone(),
            u.mrs_loaded_at.is_some(),
            u.mrs_loading,
        )
    };
    for e in &errors {
        ui.colored_label(style::theme_danger(ui.ctx()), e);
    }
    let q = t.git.mr_filter.trim().to_lowercase();
    let known_only = mine && t.git.store.settings.review_only_known_repos;
    let known: Vec<&str> = if known_only {
        t.git
            .repos
            .iter()
            .map(|r| r.key.as_str())
            .filter(|k| is_remote_key(k))
            .collect()
    } else {
        Vec::new()
    };
    let list: Vec<MergeRequest> = list_src
        .into_iter()
        .filter(|m| !known_only || is_mr_in_repos(&m.url, &m.repo_full_name, known.iter().copied()))
        .filter(|m| {
            q.is_empty()
                || m.title.to_lowercase().contains(&q)
                || m.repo_full_name.to_lowercase().contains(&q)
                || m.author.to_lowercase().contains(&q)
        })
        .collect();
    if list.is_empty() && !loading && loaded {
        let text = if known_only && known.is_empty() {
            "No repository with a remote is listed in Tabular."
        } else if known_only {
            "No open merge requests for repositories in Tabular."
        } else {
            "No open merge requests."
        };
        ui.label(egui::RichText::new(text).color(muted(ui)));
    }
    let scope = if mine { bulk_ui::MINE } else { key };
    t.git.bulk.prune(scope, &list);
    bulk_ui::progress_row(t, ui);
    let idle = t.git.bulk.run.is_none();
    // MR yang benar-benar tampil, berurutan: dasar rentang shift-klik.
    let mut shown: Vec<MergeRequest> = Vec::new();
    let mut clicked: Option<MergeRequest> = None;
    let mut open = None;
    let mut ask: Option<(BulkKind, Vec<MergeRequest>)> = None;
    egui::ScrollArea::vertical()
        .id_salt(("git_review_scroll", key))
        .max_height(LIST_MAX_H)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for provider in [Provider::GitHub, Provider::GitLab] {
                let of: Vec<&MergeRequest> =
                    list.iter().filter(|m| m.provider == provider).collect();
                if of.is_empty() {
                    continue;
                }
                let icon = match provider {
                    Provider::GitHub => i::ICON_GITHUB.codepoint,
                    Provider::GitLab => i::ICON_GITLAB.codepoint,
                };
                egui::CollapsingHeader::new(
                    egui::RichText::new(format!("{icon} {}  {}", provider.label(), of.len()))
                        .strong()
                        .size(12.0),
                )
                .id_salt(("git_mr_provider", provider.label(), key))
                .default_open(true)
                .show(ui, |ui| {
                    let mut repos: Vec<&str> =
                        of.iter().map(|m| m.repo_full_name.as_str()).collect();
                    repos.sort_unstable();
                    repos.dedup();
                    for repo in repos {
                        let in_repo: Vec<MergeRequest> = of
                            .iter()
                            .filter(|m| m.repo_full_name == repo)
                            .map(|m| (*m).clone())
                            .collect();
                        let open_count =
                            in_repo.iter().filter(|m| m.state == MrState::Open).count();
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "{} {repo}  {open_count} open",
                                    i::ICON_SOURCE_REPOSITORY.codepoint
                                ))
                                .size(11.5)
                                .color(muted(ui)),
                            )
                            .truncate()
                            .sense(egui::Sense::click()),
                        )
                        .on_hover_text("Right-click to merge or close every open request here")
                        .context_menu(|ui| {
                            if let Some(kind) =
                                bulk_ui::menu_items(ui, open_count, idle, "All Open")
                            {
                                ask = Some((kind, in_repo.clone()));
                            }
                        });
                        for m in &in_repo {
                            let selected = t.git.bulk.is_selected(scope, &m.key());
                            let resp = mr_row(ui, m, selected);
                            if resp.clicked() {
                                clicked = Some(m.clone());
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Open").clicked() {
                                    open = Some(m.clone());
                                    ui.close();
                                }
                                ui.separator();
                                let targets = t.git.bulk.targets(scope, m);
                                let n = targets.iter().filter(|m| m.state == MrState::Open).count();
                                if let Some(kind) = bulk_ui::menu_items(ui, n, idle, "") {
                                    ask = Some((kind, targets));
                                }
                            });
                            shown.push(m.clone());
                        }
                    }
                });
            }
        });
    if let Some(m) = clicked {
        let modifiers = ui.input(|i| i.modifiers);
        t.git.bulk.click(scope, &shown, &m.key(), modifiers);
        if !modifiers.command && !modifiers.shift {
            open = Some(m);
        }
    }
    if let Some((kind, mrs)) = ask {
        bulk_ui::ask(t, kind, mrs);
    }
    if let Some(m) = open {
        git_jobs::open_merge_request(t, &m);
    }
}

/// Menu aksi untuk MR yang dipilih di daftar `scope`.
fn selected_menu(t: &mut Tabular, ui: &mut egui::Ui, scope: &str) {
    let bulk = &t.git.bulk;
    let picked = if bulk.scope == scope {
        bulk.selected.len()
    } else {
        0
    };
    let idle = bulk.run.is_none();
    let icon = egui::RichText::new(i::ICON_MORE_HORIZ.codepoint)
        .size(15.0)
        .color(muted(ui));
    let mut kind = None;
    egui::containers::menu::MenuButton::from_button(egui::Button::new(icon).frame(false))
        .ui(ui, |ui| {
            kind = bulk_ui::menu_items(ui, picked, idle, "Selected");
        })
        .0
        .on_hover_text("Merge or close the selected requests");
    if let Some(kind) = kind {
        bulk_ui::ask_selected(t, kind);
    }
}

/// Tombol saring "Assigned to me" ke repository yang ada di daftar Tabular.
fn known_only_toggle(t: &mut Tabular, ui: &mut egui::Ui) {
    let on = t.git.store.settings.review_only_known_repos;
    let (icon, color) = if on {
        (i::ICON_FILTER_ALT, style::theme_info(ui.ctx()))
    } else {
        (i::ICON_FILTER_ALT_OFF, muted(ui))
    };
    let icon = egui::RichText::new(icon.codepoint).size(15.0).color(color);
    if ui
        .add(egui::Button::new(icon).frame(false))
        .on_hover_text(if on {
            "Only repositories listed in Tabular. Click to show every request"
        } else {
            "Every request. Click to show only repositories listed in Tabular"
        })
        .clicked()
    {
        t.git.store.settings.review_only_known_repos = !on;
        if let Err(e) = t.git.save_store() {
            t.toasts.error(e);
        }
    }
}

fn mr_row(ui: &mut egui::Ui, m: &MergeRequest, selected: bool) -> egui::Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let resp = ui
        .vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let color = if m.is_draft {
                    style::theme_muted_text(ui.ctx())
                } else {
                    style::theme_success(ui.ctx())
                };
                // Label yang bisa dipilih menelan klik baris.
                ui.style_mut().interaction.selectable_labels = false;
                ui.label(egui::RichText::new(i::ICON_SOURCE_PULL.codepoint).color(color));
                ui.add(
                    egui::Label::new(egui::RichText::new(&m.title).strong().size(12.5)).truncate(),
                );
            });
            let age = git_view::relative_iso(&m.created_at);
            let mut meta = format!("{} · {}", m.display_number(), m.author);
            if !age.is_empty() {
                meta.push_str(&format!(" · {age}"));
            }
            if m.is_draft {
                meta.push_str(" · draft");
            }
            ui.add(
                egui::Label::new(egui::RichText::new(meta).size(11.0).color(muted(ui)))
                    .selectable(false)
                    .truncate(),
            );
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if selected {
        ui.painter().set(
            background,
            egui::Shape::rect_filled(
                resp.rect,
                style::tokens::RADIUS_SM,
                style::theme_info(ui.ctx()).gamma_multiply(0.25),
            ),
        );
    }
    let tip = if m.source_branch.is_empty() {
        m.title.clone()
    } else {
        format!("{}\n{} → {}", m.title, m.source_branch, m.target_branch)
    };
    resp.on_hover_text(tip)
}

// ─── Dialog ─────────────────────────────────────────────────────────────────

/// Dialog konfirmasi sidebar dan dialog clone. Dipanggil sekali per frame
/// dari loop utama (`app_impl`), apa pun panel yang sedang tampil: konfirmasi
/// bisa datang dari tab diff, Git Graph, palette atau sidebar.
pub(crate) fn render_dialogs(t: &mut Tabular, ctx: &egui::Context) {
    super::git_askpass_dialog::render(t, ctx);
    super::git_repair_host::render(t, ctx);
    super::git_extras_ui::render_dialogs(t, ctx);
    super::git_review_create::render(t, ctx);
    if let Some((key, c)) = t.git.confirm.clone() {
        let repo = t
            .git
            .entry(&key)
            .map(|e| e.name.clone())
            .unwrap_or_default();
        let question;
        let (title, msg, label) = match &c {
            SidebarConfirm::BulkMr { kind, mrs } => {
                let (q, lines) = bulk_ui::confirm_text(*kind, mrs);
                question = q;
                (question.as_str(), lines, kind.confirm_verb())
            }
            SidebarConfirm::DiscardTracked(p) => (
                "Discard changes",
                format!(
                    "Discard changes in {} ({repo})? This cannot be undone.",
                    describe_paths(p)
                ),
                "Discard",
            ),
            SidebarConfirm::DiscardUntracked(p) => (
                "Discard untracked files",
                format!(
                    "Remove {} from disk ({repo})? This cannot be undone.",
                    describe_paths(p)
                ),
                "Remove files",
            ),
            SidebarConfirm::RemoveBranch { name, force } => (
                "Remove branch",
                if *force {
                    format!(
                        "Force-remove local branch \"{name}\" in {repo}? Unmerged commits on it will be lost."
                    )
                } else {
                    format!("Remove local branch \"{name}\" in {repo}?")
                },
                "Remove",
            ),
            SidebarConfirm::Checkout { name, .. } => (
                "Checkout with local changes",
                format!(
                    "{repo} has uncommitted changes. Git carries them over to \"{name}\" when possible, or refuses the checkout if they conflict."
                ),
                "Checkout",
            ),
            SidebarConfirm::RemoveRepo => (
                "Remove repository",
                format!("Remove {repo} from the Git list? Files on disk are not touched."),
                "Remove",
            ),
            SidebarConfirm::AbortOperation(st) => (
                "Abort operation",
                format!(
                    "{} in {repo}. Abort it and return to the state before it started?",
                    st.label()
                ),
                "Abort",
            ),
            SidebarConfirm::ConflictTakeSide { path, side, .. } => {
                let state = t.git.ui(&key).map(|u| u.repo_state).unwrap_or_default();
                let name = crate::git::conflict::side_name(
                    *side,
                    crate::git::conflict::side_labels(state),
                );
                (
                    "Replace whole file",
                    format!(
                        "Replace \"{path}\" ({repo}) with the version from {} as a whole and mark it resolved? Your choices for single blocks are dropped.",
                        crate::git::conflict::lower_first(name)
                    ),
                    "Replace",
                )
            }
            SidebarConfirm::ConflictDelete { path, .. } => (
                "Delete file",
                format!("Delete \"{path}\" ({repo}) and mark the conflict resolved?"),
                "Delete",
            ),
            SidebarConfirm::CloseConflict { path, .. } => (
                "Discard conflict choices",
                format!("Discard your conflict choices for {path}?"),
                "Discard",
            ),
            SidebarConfirm::DiscardLines { path, count, .. } => (
                "Discard selected lines",
                format!(
                    "Discard {count} changed lines in \"{path}\" ({repo})? This cannot be undone."
                ),
                "Discard",
            ),
        };
        let danger = !matches!(
            c,
            SidebarConfirm::Checkout { .. }
                | SidebarConfirm::ConflictTakeSide { .. }
                | SidebarConfirm::BulkMr {
                    kind: BulkKind::Merge,
                    ..
                }
        );
        match style::confirm_dialog_with(
            ctx,
            "git_sidebar_confirm",
            &git_confirm_spec(title, &msg, label, danger),
        ) {
            style::ConfirmChoice::Pending => {}
            style::ConfirmChoice::Cancelled => t.git.confirm = None,
            style::ConfirmChoice::Confirmed => {
                t.git.confirm = None;
                git_jobs::confirm_sidebar(t, &key, c);
            }
        }
    }

    if let Some(mut dlg) = t.git.clone_dialog.clone() {
        let mut start = false;
        let mut cancel = false;
        style::render_modal_backdrop(ctx, "git_clone_backdrop", true);
        egui::Window::new("Clone repository")
            .id(egui::Id::new("git_clone_dialog"))
            .title_bar(false)
            .frame(style::modal_window_frame(ctx))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(460.0)
            .show_fit(ctx, |ui| {
                let mut close = false;
                style::render_modal_header(ui, "Clone repository", &mut close);
                if close {
                    cancel = true;
                }
                style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                    ui.set_min_width(crate::window_egui::style::fit_width(ui.ctx(), 420.0));
                    ui.label("Repository URL");
                    let before = dlg.url.clone();
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut dlg.url)
                            .hint_text("https://github.com/org/app.git or git@host:org/app.git"),
                        f32::INFINITY,
                        None,
                    );
                    // Isi tujuan otomatis selama user belum mengubahnya.
                    let auto_before = crate::git::repos::default_clone_dir(&before)
                        .to_string_lossy()
                        .to_string();
                    if dlg.url != before && (dlg.dest.is_empty() || dlg.dest == auto_before) {
                        dlg.dest = crate::git::repos::default_clone_dir(&dlg.url)
                            .to_string_lossy()
                            .to_string();
                    }
                    ui.add_space(6.0);
                    ui.label("Destination folder");
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 80.0).max(120.0);
                        style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut dlg.dest),
                            w,
                            None,
                        );
                        if ui.button("Browse…").clicked()
                            && let Some(dir) = crate::rfd::FileDialog::new()
                                .set_title("Parent folder")
                                .pick_folder()
                        {
                            let name = crate::git::repos::default_clone_dir(&dlg.url)
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| "repository".to_string());
                            dlg.dest = dir.join(name).to_string_lossy().to_string();
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Authentication uses your git credential helper or SSH key. The clone is added to the selected project, and diagram groups and HTTP API folders that use this URL get the new folder automatically.",
                        )
                        .size(11.0)
                        .color(style::theme_muted_text(ui.ctx())),
                    );
                });
                ui.add_space(8.0);
                crate::window_egui::style::trailing_row(ui, |ui| {
                    if ui.add(style::btn_primary_ctx(ui.ctx(), "Clone")).clicked() {
                        start = true;
                    }
                    if ui.add(style::btn_secondary("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if start {
            t.git.clone_dialog = None;
            git_jobs::start_clone(t, dlg);
        } else if cancel {
            t.git.clone_dialog = None;
        } else {
            t.git.clone_dialog = Some(dlg);
        }
    }
}

// ─── Files ───────────────────────────────────────────────────────────────────

/// Pohon file working tree repository; klik file membuka File Viewer.
fn render_files(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let Some(root) = t.git.path_of(key) else {
        return;
    };
    let mut refresh = false;
    ui.horizontal(|ui| {
        let loading = t.git.ui_mut(key).files_loading;
        if icon_button(ui, i::ICON_REFRESH.codepoint, "Reload file list", !loading) {
            refresh = true;
        }
        git_view::filter_field(ui, &mut t.git.ui_mut(key).files_filter, "Find file");
    });
    if refresh {
        git_jobs::refresh_files(t, key);
    }
    let (files, tree, loading, error, query, open) = {
        let u = t.git.ui_mut(key);
        (
            u.files.clone(),
            u.file_tree.clone(),
            u.files_loading,
            u.files_error.clone(),
            u.files_filter.clone(),
            u.files_open.clone(),
        )
    };
    if let Some(err) = error {
        ui.label(
            egui::RichText::new(err)
                .size(11.5)
                .color(style::theme_warning(ui.ctx())),
        );
    }
    let Some(files) = files else {
        if loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new("Listing files…").size(11.5));
            });
        } else if t.git.ui_mut(key).files_error.is_none() {
            git_jobs::refresh_files(t, key);
        }
        return;
    };
    let mut clicked: Option<FileAct> = None;
    let mut toggles: Vec<String> = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt(("git_files_scroll", key))
        .max_height(LIST_MAX_H * 1.5)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if !query.trim().is_empty() {
                let hits = crate::git::files::filter(&files, &query);
                if hits.is_empty() {
                    ui.label(
                        egui::RichText::new("No files match")
                            .size(11.5)
                            .color(muted(ui)),
                    );
                }
                for p in &hits {
                    let resp = git_view::file_row(ui, p, "", muted(ui), false);
                    if resp.clicked() {
                        clicked = Some(FileAct::Open(p.clone()));
                    }
                    file_context_menu(&resp, p, &mut clicked);
                }
            } else if let Some(tree) = &tree {
                file_tree_rows(ui, tree, "", 0, &open, &mut toggles, &mut clicked);
            }
        });
    ui.label(
        egui::RichText::new(format!("{} files", files.len()))
            .size(10.5)
            .color(muted(ui)),
    );
    if !toggles.is_empty() {
        let u = t.git.ui_mut(key);
        for d in toggles {
            if !u.files_open.remove(&d) {
                u.files_open.insert(d);
            }
        }
    }
    match clicked {
        Some(FileAct::Open(rel)) => super::file_viewer_ui::open_path(t, &root.join(rel)),
        Some(FileAct::Blame(rel)) => {
            super::file_viewer_ui::open_path_with_blame(t, &root.join(rel));
        }
        Some(FileAct::History(rel)) => git_jobs::open_file_history(t, root, rel),
        None => {}
    }
}

/// Aksi pada file di daftar Files.
enum FileAct {
    Open(String),
    Blame(String),
    History(String),
}

fn file_context_menu(resp: &egui::Response, path: &str, clicked: &mut Option<FileAct>) {
    resp.context_menu(|ui| {
        if ui.button("Open").clicked() {
            *clicked = Some(FileAct::Open(path.to_string()));
            ui.close();
        }
        if ui.button("Open with Blame").clicked() {
            *clicked = Some(FileAct::Blame(path.to_string()));
            ui.close();
        }
        if ui.button("File History").clicked() {
            *clicked = Some(FileAct::History(path.to_string()));
            ui.close();
        }
        if ui.button("Copy path").clicked() {
            ui.ctx().copy_text(path.to_string());
            ui.close();
        }
    });
}

fn file_tree_rows(
    ui: &mut egui::Ui,
    node: &crate::git::files::FileTree,
    prefix: &str,
    depth: usize,
    open: &std::collections::HashSet<String>,
    toggles: &mut Vec<String>,
    clicked: &mut Option<FileAct>,
) {
    let indent = depth as f32 * 12.0;
    for (name, child) in &node.dirs {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let is_open = open.contains(&path);
        let chevron = if is_open {
            i::ICON_EXPAND_MORE.codepoint
        } else {
            i::ICON_CHEVRON_RIGHT.codepoint
        };
        if tree_row(ui, indent, chevron, i::ICON_FOLDER.codepoint, name).clicked() {
            toggles.push(path.clone());
        }
        if is_open {
            file_tree_rows(ui, child, &path, depth + 1, open, toggles, clicked);
        }
    }
    for f in &node.files {
        let name = crate::git::files::file_name(f);
        let kind = crate::file_viewer::classify(std::path::Path::new(name), b"");
        let resp = tree_row(ui, indent, "", super::file_viewer_ui::kind_icon(kind), name);
        if resp.clicked() {
            *clicked = Some(FileAct::Open(f.clone()));
        }
        file_context_menu(&resp, f, clicked);
    }
}

/// Satu baris pohon: chevron (folder), ikon, lalu nama.
fn tree_row(
    ui: &mut egui::Ui,
    indent: f32,
    chevron: &str,
    icon: &str,
    label: &str,
) -> egui::Response {
    let h = 22.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx().clone();
        if resp.hovered() {
            ui.painter().rect_filled(rect, 3.0, style::nav_track(&ctx));
        }
        let painter = ui.painter().with_clip_rect(rect);
        let muted = style::nav_text_muted(&ctx);
        let x = rect.left() + 4.0 + indent;
        let y = rect.center().y;
        if !chevron.is_empty() {
            painter.text(
                egui::pos2(x, y),
                egui::Align2::LEFT_CENTER,
                chevron,
                egui::FontId::proportional(13.0),
                muted,
            );
        }
        painter.text(
            egui::pos2(x + 15.0, y),
            egui::Align2::LEFT_CENTER,
            icon,
            egui::FontId::proportional(13.0),
            muted,
        );
        painter.text(
            egui::pos2(x + 34.0, y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(12.5),
            style::nav_text_strong(&ctx),
        );
    }
    resp
}

fn describe_paths(p: &[String]) -> String {
    match p {
        [one] => format!("\"{one}\""),
        many => format!("{} files", many.len()),
    }
}

/// Konfirmasi Git: `danger` → destruktif (isi pesan Git sudah menyebut bila
/// tidak bisa dibatalkan), selain itu netral.
pub(crate) fn git_confirm_spec<'a>(
    title: &'a str,
    body: &'a str,
    action_label: &'a str,
    danger: bool,
) -> style::ConfirmSpec<'a> {
    style::ConfirmSpec {
        title,
        body,
        action_label,
        tone: if danger {
            style::ConfirmTone::Destructive
        } else {
            style::ConfirmTone::Neutral
        },
        irreversible: false,
    }
}

#[cfg(test)]
mod dialog_tests {
    /// Dialog konfirmasi Git dirender sekali per frame dari loop utama,
    /// bukan dari sidebar/Git Graph (yang bisa tersembunyi atau tampil dua
    /// kali di split view).
    #[test]
    fn git_dialogs_render_once_from_the_frame_loop() {
        let call = "git_sidebar::render_dialogs(";
        let sidebar = include_str!("git_sidebar.rs");
        let graph = include_str!("git_graph_view.rs");
        let app = include_str!("app_impl.rs");
        // Dirakit saat runtime supaya literal tes ini tidak ikut terhitung.
        let local = ["    render_dialogs", "(t, ui.ctx());"].concat();
        assert_eq!(sidebar.matches(local.as_str()).count(), 0);
        assert_eq!(graph.matches(call).count(), 0);
        assert_eq!(app.matches(call).count(), 1);
    }
}
