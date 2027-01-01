//! Dialog "Create Pull Request": buat PR GitHub / MR GitLab dari sebuah branch
//! tanpa keluar dari Tabular. Nilai awal (target default, judul, daftar commit)
//! diisi job latar; pembuatan dan push juga berjalan di job. Token hanya
//! dibaca lewat `ProviderAccess` (keychain, `crate::secrets`).

use crate::window_egui::style::WindowFit as _;
use eframe::egui;
use egui_icons::icons as i;

use super::git_jobs::{self, JobResult};
use crate::git::GitError;
use crate::git::review::{self, MergeRequest, NewRequest};
use crate::window_egui::style::{self, Tone, tokens};
use crate::window_egui::{PrefTab, Tabular};

/// Batas commit yang dibaca untuk judul dan deskripsi awal.
const MAX_COMMITS: usize = 50;

/// State dialog Create Pull Request (satu per aplikasi).
#[derive(Debug, Clone, Default)]
pub struct CreatePrDialog {
    pub key: String,
    pub branch: String,
    pub title: String,
    pub body: String,
    pub target: String,
    pub targets: Vec<String>,
    pub draft: bool,
    /// Branch belum punya upstream: tombol utama menjadi "Push and create".
    pub needs_push: bool,
    /// Commit lokal yang belum di-push ke upstream.
    pub ahead: u32,
    /// Job push/create sedang berjalan.
    pub busy: bool,
    /// Nilai awal masih dimuat.
    pub loading: bool,
    pub error: Option<String>,
    /// Error karena token provider belum diisi (tampilkan tombol Preferences).
    pub needs_token: bool,
    pub preview: bool,
}

/// Nilai awal dialog dari job latar.
#[derive(Debug, Clone, Default)]
pub struct PrDefaults {
    pub target: String,
    pub title: String,
    pub body: String,
}

/// `(needs_push, warning)` dari upstream dan jumlah commit ahead.
pub(crate) fn push_state(upstream: Option<&str>, ahead: u32) -> (bool, Option<String>) {
    match upstream {
        None => (true, None),
        Some(_) if ahead == 1 => (false, Some("1 local commit is not pushed".to_string())),
        Some(_) if ahead > 0 => (false, Some(format!("{ahead} local commits are not pushed"))),
        Some(_) => (false, None),
    }
}

/// Judul = subject commit terbaru; deskripsi = daftar commit bila lebih dari satu.
pub(crate) fn title_and_body(subjects: &[String]) -> (String, String) {
    let title = subjects.first().cloned().unwrap_or_default();
    let body = if subjects.len() > 1 {
        subjects
            .iter()
            .map(|s| format!("- {s}"))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        String::new()
    };
    (title, body)
}

/// Nama branch remote `origin/x` → `x` (tanpa `origin/HEAD`).
pub(crate) fn origin_targets(branches: &[crate::git::branch::BranchInfo]) -> Vec<String> {
    let mut out: Vec<String> = branches
        .iter()
        .filter(|b| b.is_remote)
        .filter_map(|b| b.name.strip_prefix("origin/"))
        .filter(|n| *n != "HEAD" && !n.is_empty())
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Buka dialog untuk `branch` di repository `key` dan mulai memuat nilai awal.
pub fn open_create_pr(t: &mut Tabular, key: &str, branch: &str) {
    let access = t.git.provider_access();
    let Some(remote) = review::remote_from_key(key, &access.gitlab_host()) else {
        t.toasts.error("This repository is not on GitHub or GitLab");
        return;
    };
    let Some(path) = t.git.path_of(key) else {
        t.toasts
            .error("This repository has no local folder on this computer");
        return;
    };
    let ui = t.git.ui_mut(key);
    let status = ui.status.clone();
    let on_head = status
        .as_ref()
        .and_then(|s| s.branch.as_deref())
        .is_some_and(|b| b == branch);
    // Upstream/ahead dari status bila branch ini yang aktif, selain itu dari daftar branch.
    let (upstream, ahead) = if on_head {
        let s = status.as_ref();
        (s.and_then(|s| s.upstream.clone()), s.map_or(0, |s| s.ahead))
    } else {
        ui.branches
            .iter()
            .find(|b| !b.is_remote && b.name == branch)
            .map(|b| (b.upstream.clone(), parse_ahead(&b.track)))
            .unwrap_or((None, 0))
    };
    let targets = origin_targets(&ui.branches);
    let (needs_push, _) = push_state(upstream.as_deref(), ahead);
    t.git.create_pr = Some(CreatePrDialog {
        key: key.to_string(),
        branch: branch.to_string(),
        targets,
        needs_push,
        ahead,
        loading: true,
        ..Default::default()
    });
    let key = key.to_string();
    let branch = branch.to_string();
    t.git.spawn(move || {
        let res = load_defaults(&access, &remote, &path, &branch);
        JobResult::PrDefaults { key, res }
    });
}

/// `ahead 2, behind 1` → 2.
fn parse_ahead(track: &str) -> u32 {
    track
        .split(',')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("ahead "))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0)
}

fn load_defaults(
    access: &review::ProviderAccess,
    remote: &review::RemoteRepo,
    path: &std::path::Path,
    branch: &str,
) -> Result<PrDefaults, GitError> {
    let target = review::default_branch(access, remote)?;
    let range = format!("origin/{target}..{branch}");
    let commits = crate::git::log::page(path, Some(&range), 0, MAX_COMMITS)
        .or_else(|_| crate::git::log::page(path, Some(branch), 0, 1))
        .unwrap_or_default();
    let subjects: Vec<String> = commits.into_iter().map(|c| c.subject).collect();
    let (title, body) = title_and_body(&subjects);
    Ok(PrDefaults {
        target,
        title,
        body,
    })
}

/// Hasil job nilai awal.
pub(crate) fn apply_defaults(t: &mut Tabular, key: &str, res: Result<PrDefaults, GitError>) {
    let Some(dlg) = t.git.create_pr.as_mut().filter(|d| d.key == key) else {
        return;
    };
    dlg.loading = false;
    match res {
        Ok(d) => {
            if dlg.title.is_empty() {
                dlg.title = d.title;
            }
            if dlg.body.is_empty() {
                dlg.body = d.body;
            }
            if !d.target.is_empty() {
                if !dlg.targets.contains(&d.target) {
                    dlg.targets.insert(0, d.target.clone());
                }
                dlg.target = d.target;
            }
        }
        Err(e) => set_error(dlg, e),
    }
    if dlg.target.is_empty() {
        dlg.target = dlg.targets.first().cloned().unwrap_or_default();
    }
}

fn set_error(dlg: &mut CreatePrDialog, e: GitError) {
    dlg.needs_token = matches!(e, GitError::TokenMissing(_));
    dlg.error = Some(e.to_string());
}

/// Hasil job create (dan push bila diminta).
pub(crate) fn apply_created(t: &mut Tabular, key: &str, res: Result<MergeRequest, GitError>) {
    match res {
        Ok(mr) => {
            if t.git.create_pr.as_ref().is_some_and(|d| d.key == key) {
                t.git.create_pr = None;
            }
            t.toasts.success(format!("Created {}", mr.display_number()));
            git_jobs::open_merge_request(t, &mr);
            git_jobs::load_mrs(t, Some(key.to_string()));
        }
        Err(e) => {
            if let Some(dlg) = t.git.create_pr.as_mut().filter(|d| d.key == key) {
                dlg.busy = false;
                set_error(dlg, e);
            } else {
                t.toasts.error(format!("Create pull request failed: {e}"));
            }
        }
    }
}

/// Mulai job create; bila `push` true, branch di-push dulu (`push -u origin`).
fn start_create(t: &mut Tabular, dlg: &mut CreatePrDialog, push: bool) {
    let access = t.git.provider_access();
    let Some(remote) = review::remote_from_key(&dlg.key, &access.gitlab_host()) else {
        dlg.error = Some("This repository is not on GitHub or GitLab".to_string());
        return;
    };
    let n = NewRequest {
        title: dlg.title.trim().to_string(),
        body: dlg.body.clone(),
        source_branch: dlg.branch.clone(),
        target_branch: dlg.target.clone(),
        draft: dlg.draft,
    };
    dlg.busy = true;
    dlg.error = None;
    dlg.needs_token = false;
    let key = dlg.key.clone();
    log::info!(
        "[GIT] create {} request {} -> {} (push: {push})",
        remote.provider.label(),
        n.source_branch,
        n.target_branch
    );
    if push {
        // Cek di sini supaya run_net_op tidak menolak diam-diam.
        if t.git.path_of(&key).is_none() {
            dlg.busy = false;
            dlg.error = Some("This repository has no local folder on this computer".to_string());
            return;
        }
        if t.git.is_busy(&key) {
            dlg.busy = false;
            dlg.error =
                Some("Another git operation is still running in this repository".to_string());
            return;
        }
        let tx = t.git.tx.clone();
        // Job push mengirim dua hasil: Op (push) dan PrCreated.
        t.git.expect_extra_result();
        let branch = n.source_branch.clone();
        let key2 = key.clone();
        git_jobs::run_net_op(t, &key, "Push", move |p, c| {
            let pushed = crate::git::ops::push(p, &branch, false, c);
            let res = match &pushed {
                Ok(()) => review::create_request(&access, &remote, &n),
                Err(e) => Err(GitError::Command {
                    action: "push".to_string(),
                    detail: e.to_string(),
                }),
            };
            let _ = tx.send(JobResult::PrCreated { key: key2, res });
            pushed.map(|_| String::new())
        });
    } else {
        t.git.spawn(move || JobResult::PrCreated {
            key,
            res: review::create_request(&access, &remote, &n),
        });
    }
}

/// Render dialog bila terbuka. Dipanggil dari `git_sidebar::render_dialogs`.
pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    let Some(mut dlg) = t.git.create_pr.take() else {
        return;
    };
    let mut close = false;
    let mut create = false;
    let mut open_browser = false;
    let mut open_prefs = false;
    let (_, warning) = if dlg.needs_push {
        (true, None)
    } else {
        push_state(Some(""), dlg.ahead)
    };
    style::render_modal_backdrop(ctx, "git_create_pr_backdrop", true);
    egui::Window::new("Create Pull Request")
        .id(egui::Id::new("git_create_pr_dialog"))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(560.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, "Create Pull Request", &mut close);
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(crate::window_egui::style::fit_width(ui.ctx(), 520.0));
                let muted = style::theme_muted_text(ui.ctx());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} {}",
                            i::ICON_SOURCE_PULL.codepoint,
                            dlg.branch
                        ))
                        .strong(),
                    );
                    ui.label(egui::RichText::new("into").color(muted));
                    egui::ComboBox::from_id_salt("git_create_pr_target")
                        .selected_text(if dlg.target.is_empty() {
                            "Choose a branch"
                        } else {
                            dlg.target.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for b in dlg.targets.clone() {
                                if b != dlg.branch {
                                    ui.selectable_value(&mut dlg.target, b.clone(), b);
                                }
                            }
                        });
                    if dlg.loading {
                        ui.spinner();
                    }
                });
                ui.add_space(tokens::SPACE_SM);
                ui.label("Title");
                style::render_text_field(
                    ui,
                    egui::TextEdit::singleline(&mut dlg.title).hint_text("Pull request title"),
                    f32::INFINITY,
                    None,
                );
                ui.add_space(tokens::SPACE_SM);
                ui.horizontal(|ui| {
                    ui.label("Description");
                    ui.selectable_value(&mut dlg.preview, false, "Write");
                    ui.selectable_value(&mut dlg.preview, true, "Preview");
                });
                let h = 140.0;
                if dlg.preview {
                    egui::ScrollArea::vertical()
                        .id_salt("git_create_pr_preview")
                        .max_height(h)
                        .show(ui, |ui| {
                            ui.set_min_height(h);
                            egui_commonmark::CommonMarkViewer::new().show(
                                ui,
                                &mut t.git.md_cache,
                                &dlg.body,
                            );
                        });
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("git_create_pr_body")
                        .max_height(h)
                        .show(ui, |ui| {
                            ui.add_sized(
                                [ui.available_width(), h],
                                egui::TextEdit::multiline(&mut dlg.body)
                                    .hint_text("Describe the change (Markdown)"),
                            );
                        });
                }
                ui.add_space(tokens::SPACE_SM);
                ui.checkbox(&mut dlg.draft, "Create as draft");
                if dlg.needs_push {
                    ui.label(
                        egui::RichText::new(
                            "This branch has no upstream yet. It is pushed to origin first.",
                        )
                        .size(tokens::TEXT_CAPTION)
                        .color(muted),
                    );
                }
                if let Some(w) = &warning {
                    ui.label(
                        egui::RichText::new(w)
                            .size(tokens::TEXT_CAPTION)
                            .color(style::tone_color(ui.ctx(), Tone::Warning)),
                    );
                }
                if let Some(e) = &dlg.error {
                    ui.add_space(tokens::SPACE_XS);
                    ui.label(
                        egui::RichText::new(e).color(style::tone_color(ui.ctx(), Tone::Danger)),
                    );
                    if dlg.needs_token && ui.button("Open Preferences").clicked() {
                        open_prefs = true;
                    }
                }
            });
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = !dlg.busy
                    && !dlg.loading
                    && !dlg.title.trim().is_empty()
                    && !dlg.target.is_empty()
                    && dlg.target != dlg.branch;
                let label = if dlg.needs_push {
                    "Push and create"
                } else {
                    "Create"
                };
                if ui
                    .add_enabled(ready, style::btn_primary_ctx(ui.ctx(), label))
                    .clicked()
                {
                    create = true;
                }
                if dlg.busy {
                    ui.spinner();
                }
                if ui
                    .add(style::btn_secondary("Open in browser instead"))
                    .clicked()
                {
                    open_browser = true;
                }
                if ui.add(style::btn_secondary("Cancel")).clicked() {
                    close = true;
                }
            });
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !dlg.busy {
        close = true;
    }
    if open_prefs {
        t.settings_active_pref_tab = PrefTab::Git;
        t.show_settings_window = true;
    }
    if open_browser {
        match super::git_graph_jobs::pull_request_url(t, &dlg.key, &dlg.branch) {
            Some(u) => {
                if let Err(e) = crate::url_opener::open_url(&u) {
                    t.toasts.error(e);
                }
            }
            None => t
                .toasts
                .info("Pull requests need a GitHub or GitLab remote"),
        }
        close = true;
    }
    if create {
        let push = dlg.needs_push;
        start_create(t, &mut dlg, push);
    }
    if !close {
        // Hasil job bisa sudah menutup/mengganti dialog selama render.
        if t.git.create_pr.is_none() {
            t.git.create_pr = Some(dlg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_dialog_push_state() {
        assert_eq!(push_state(None, 0), (true, None));
        assert_eq!(
            push_state(Some("origin/feat"), 2),
            (false, Some("2 local commits are not pushed".to_string()))
        );
        assert_eq!(push_state(Some("origin/feat"), 0), (false, None));
    }

    #[test]
    fn title_and_body_from_commits() {
        assert_eq!(title_and_body(&[]), (String::new(), String::new()));
        assert_eq!(
            title_and_body(&["Add x".into()]),
            ("Add x".to_string(), String::new())
        );
        assert_eq!(
            title_and_body(&["Add y".into(), "Add x".into()]),
            ("Add y".to_string(), "- Add y\n- Add x".to_string())
        );
        assert_eq!(parse_ahead("ahead 3, behind 1"), 3);
        assert_eq!(parse_ahead("gone"), 0);
    }
}
