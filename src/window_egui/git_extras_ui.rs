//! Sidebar Git, tambahan Wave 4g: stash parsial dan daftar stash (Changes),
//! reflog (History), worktree dan submodule (Branches).
//!
//! State tambahan per repository ada di [`RepoExtras`] (`GitUiState::extras`),
//! dimuat lewat satu `JobResult::Extras`. Sidebar hanya memanggil fungsi
//! render di sini, supaya perubahan di `git_sidebar.rs`/`git_jobs.rs` kecil.
//! Operasi yang mengubah repository memakai `git_jobs::run_op` /
//! `run_net_op`; aksi destruktif (drop/clear stash, hapus worktree, deinit
//! submodule, reset `--hard`) dikonfirmasi lewat `style::confirm_dialog`.

use crate::window_egui::style::WindowFit as _;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eframe::egui;
use egui_icons::icons as i;

use super::git_jobs::{self, GitSubMenu, JobResult};
use super::git_view;
use crate::git::history_ops::{self, ResetMode};
use crate::git::log::CommitInfo;
use crate::git::reflog::{self, ReflogEntry};
use crate::git::stash::{self, StashInfo};
use crate::git::status::RepoStatus;
use crate::git::submodule::{self, SubState, SubmoduleInfo};
use crate::git::worktree::{self, WorktreeInfo, WorktreeTarget};
use crate::git::{GitError, ops};
use crate::window_egui::{Tabular, style};

// ─── State ───────────────────────────────────────────────────────────────────

/// Mode submenu History.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryMode {
    #[default]
    Commits,
    Reflog,
}

/// Isi dialog stash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StashMode {
    All,
    Staged,
    Files,
}

/// Dialog "Stash changes".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashDialog {
    pub message: String,
    pub mode: StashMode,
    /// Semua file berubah: (path, dipilih). Dipakai pada mode `Files`.
    pub paths: Vec<(String, bool)>,
    pub include_untracked: bool,
}

/// Asal dialog stash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StashPreset {
    Files(Vec<String>),
    Staged,
    All,
}

/// Mode worktree baru.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeMode {
    NewBranch,
    ExistingBranch,
    Detached,
}

/// Dialog "Add worktree".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeDialog {
    pub path: String,
    pub mode: WorktreeMode,
    pub branch: String,
    pub start: String,
    /// User mengubah path sendiri: berhenti mengisi otomatis dari branch.
    pub path_edited: bool,
}

/// Dialog satu nama branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchFrom {
    /// Branch baru di commit ini (entri reflog).
    Commit(String),
    /// `git stash branch <name> <selector>`; (selector, hash stash).
    Stash(String, String),
}

/// Konfirmasi aksi tambahan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtrasConfirm {
    DropStash {
        selector: String,
        hash: String,
        message: String,
    },
    ClearStashes(usize),
    RemoveWorktree {
        path: PathBuf,
        force: bool,
    },
    DeinitSubmodule {
        path: String,
    },
    ReflogReset {
        hash: String,
        mode: ResetMode,
    },
}

/// State tambahan sidebar per repository.
#[derive(Default)]
pub struct RepoExtras {
    pub stashes: Vec<StashInfo>,
    pub stash_dialog: Option<StashDialog>,
    pub history_mode: HistoryMode,
    pub reflog: Vec<ReflogEntry>,
    pub reflog_limit: usize,
    pub reflog_loading: bool,
    pub reflog_error: Option<String>,
    /// Dialog reset ke entri reflog: (hash, mode).
    pub reset_dialog: Option<(String, ResetMode)>,
    /// Dialog nama branch baru: (asal, nama).
    pub branch_dialog: Option<(BranchFrom, String)>,
    pub worktrees: Vec<WorktreeInfo>,
    pub submodules: Vec<SubmoduleInfo>,
    pub worktree_dialog: Option<WorktreeDialog>,
    pub confirm: Option<ExtrasConfirm>,
    /// Daftar pernah dimuat (untuk menampilkan spinner pertama kali).
    pub loaded: bool,
}

/// Hasil job tambahan.
pub enum ExtrasUpdate {
    Lists {
        stashes: Result<Vec<StashInfo>, GitError>,
        worktrees: Result<Vec<WorktreeInfo>, GitError>,
        submodules: Result<Vec<SubmoduleInfo>, GitError>,
    },
    Reflog(Result<Vec<ReflogEntry>, GitError>),
    /// Commit untuk "Open commit" dari reflog.
    OpenCommit(Result<Option<CommitInfo>, GitError>),
}

fn extras<'a>(t: &'a mut Tabular, key: &str) -> &'a mut RepoExtras {
    t.git.extras.entry(key.to_string()).or_default()
}

fn muted(ui: &egui::Ui) -> egui::Color32 {
    style::nav_text_muted(ui.ctx())
}

// ─── Jobs ────────────────────────────────────────────────────────────────────

/// Muat stash, worktree dan submodule (dipanggil dari `refresh_all`); reflog
/// juga bila mode Reflog sedang dibuka.
pub fn refresh(t: &mut Tabular, key: &str) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let k = key.to_string();
    t.git.spawn(move || JobResult::Extras {
        key: k,
        update: ExtrasUpdate::Lists {
            stashes: stash::list(&path),
            worktrees: worktree::list(&path),
            submodules: submodule::list(&path),
        },
    });
    if extras(t, key).history_mode == HistoryMode::Reflog {
        load_reflog(t, key, false);
    }
}

fn load_reflog(t: &mut Tabular, key: &str, more: bool) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let x = extras(t, key);
    if x.reflog_loading {
        return;
    }
    x.reflog_limit = if more {
        x.reflog_limit + reflog::PAGE
    } else {
        x.reflog_limit.max(reflog::PAGE)
    };
    x.reflog_loading = true;
    let limit = x.reflog_limit;
    let k = key.to_string();
    t.git.spawn(move || JobResult::Extras {
        key: k,
        update: ExtrasUpdate::Reflog(reflog::list(&path, "HEAD", limit)),
    });
}

/// Terapkan hasil job (dipanggil dari `git_jobs::apply`).
pub fn apply(t: &mut Tabular, key: &str, update: ExtrasUpdate) {
    match update {
        ExtrasUpdate::Lists {
            stashes,
            worktrees,
            submodules,
        } => {
            let x = extras(t, key);
            x.loaded = true;
            match stashes {
                Ok(v) => x.stashes = v,
                Err(e) => log::warn!("[GIT] stash list failed: {e}"),
            }
            match worktrees {
                Ok(v) => x.worktrees = v,
                Err(e) => log::warn!("[GIT] worktree list failed: {e}"),
            }
            match submodules {
                Ok(v) => x.submodules = v,
                Err(e) => log::warn!("[GIT] submodule status failed: {e}"),
            }
        }
        ExtrasUpdate::Reflog(res) => {
            let x = extras(t, key);
            x.reflog_loading = false;
            match res {
                Ok(v) => {
                    x.reflog = v;
                    x.reflog_error = None;
                }
                Err(e) => x.reflog_error = Some(git_jobs::describe(&e)),
            }
        }
        ExtrasUpdate::OpenCommit(res) => match res {
            Ok(Some(c)) => git_jobs::open_commit(t, key, &c),
            Ok(None) => t.toasts.error("That commit no longer exists"),
            Err(e) => t.toasts.error(format!(
                "Could not open the commit: {}",
                git_jobs::describe(&e)
            )),
        },
    }
}

fn op(
    t: &mut Tabular,
    key: &str,
    label: &str,
    f: impl FnOnce(&Path) -> Result<(), GitError> + Send + 'static,
) {
    git_jobs::run_op(t, key, label, move |repo, _cancel| {
        f(repo).map(|_| String::new())
    });
}

// ─── Stash ───────────────────────────────────────────────────────────────────

/// Semua path berubah di status, tanpa duplikat, terurut.
fn changed_paths(st: &RepoStatus) -> Vec<String> {
    let set: BTreeSet<String> = st
        .staged
        .iter()
        .chain(&st.unstaged)
        .chain(&st.untracked)
        .map(|f| f.path.clone())
        .collect();
    set.into_iter().collect()
}

/// Dialog stash untuk `preset` dari status repository.
pub(crate) fn new_stash_dialog(st: &RepoStatus, preset: &StashPreset) -> StashDialog {
    let all = changed_paths(st);
    let untracked: BTreeSet<&str> = st.untracked.iter().map(|f| f.path.as_str()).collect();
    match preset {
        StashPreset::Files(sel) => StashDialog {
            message: String::new(),
            mode: StashMode::Files,
            include_untracked: sel.iter().any(|p| untracked.contains(p.as_str())),
            paths: all
                .into_iter()
                .map(|p| {
                    let on = sel.contains(&p);
                    (p, on)
                })
                .collect(),
        },
        StashPreset::Staged => StashDialog {
            message: String::new(),
            mode: StashMode::Staged,
            include_untracked: false,
            paths: all.into_iter().map(|p| (p, false)).collect(),
        },
        StashPreset::All => StashDialog {
            message: String::new(),
            mode: StashMode::All,
            include_untracked: false,
            paths: all.into_iter().map(|p| (p, true)).collect(),
        },
    }
}

/// Buka dialog stash. Butuh status repository yang sudah dimuat.
pub fn stash_push_dialog(t: &mut Tabular, key: &str, preset: StashPreset) {
    let Some(st) = t.git.ui(key).and_then(|u| u.status.clone()) else {
        git_jobs::refresh_status_of(t, key);
        t.toasts
            .info("Repository status is still loading; try again in a moment");
        return;
    };
    if st.staged.is_empty() && st.unstaged.is_empty() && st.untracked.is_empty() {
        t.toasts.info("There are no changes to stash");
        return;
    }
    if preset == StashPreset::Staged && st.staged.is_empty() {
        t.toasts.info("Nothing is staged");
        return;
    }
    extras(t, key).stash_dialog = Some(new_stash_dialog(&st, &preset));
}

/// Jalankan dialog stash yang sudah disetujui.
pub fn run_stash_dialog(t: &mut Tabular, key: &str, d: StashDialog) {
    let msg = d.message.trim().to_string();
    match d.mode {
        StashMode::All => {
            let u = d.include_untracked;
            op(t, key, "Stash", move |r| stash::push(r, &msg, u));
        }
        StashMode::Staged => op(t, key, "Stash", move |r| stash::push_staged(r, &msg)),
        StashMode::Files => {
            let paths: Vec<String> = d
                .paths
                .into_iter()
                .filter(|(_, on)| *on)
                .map(|(p, _)| p)
                .collect();
            if paths.is_empty() {
                t.toasts.error("Choose at least one file to stash");
                return;
            }
            let u = d.include_untracked;
            op(t, key, "Stash", move |r| {
                stash::push_paths(r, &msg, &paths, u)
            });
        }
    }
}

/// Stash ditampilkan seperti commit terhadap commit dasarnya.
pub(crate) fn stash_commit(s: &StashInfo) -> CommitInfo {
    CommitInfo {
        hash: s.hash.clone(),
        short: s.hash[..s.hash.len().min(7)].to_string(),
        author: s.author.clone(),
        email: s.email.clone(),
        time: s.time,
        parents: vec![s.base.clone()],
        refs: s.selector.clone(),
        subject: s.message.clone(),
    }
}

pub fn open_stash(t: &mut Tabular, key: &str, s: &StashInfo) {
    git_jobs::open_commit(t, key, &stash_commit(s));
}

enum StashAct {
    Open(StashInfo),
    /// (selector, hash, restore index).
    Apply(String, String, bool),
    Pop(String, String),
    Branch(String, String),
    Drop(StashInfo),
    Clear(usize),
    New,
}

/// Daftar stash di bawah Changes.
pub fn render_stashes(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let busy = t.git.is_busy(key);
    let stashes = extras(t, key).stashes.clone();
    let mut act: Option<StashAct> = None;
    let header = egui::CollapsingHeader::new(
        egui::RichText::new(format!("Stashes  {}", stashes.len()))
            .strong()
            .size(12.0),
    )
    .id_salt(("git_sec_stashes", key))
    .default_open(false);
    let resp = header.show(ui, |ui| {
        if stashes.is_empty() {
            ui.label(egui::RichText::new("No stashes.").color(muted(ui)));
        }
        for s in &stashes {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(i::ICON_INVENTORY_2.codepoint).color(muted(ui)));
                let text = format!("{}  ·  {}", s.message, git_view::relative_time(s.time));
                let r = ui
                    .add(
                        egui::Label::new(text)
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text(format!("{}\n{}", s.selector, s.message));
                if r.clicked() {
                    act = Some(StashAct::Open(s.clone()));
                }
                r.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        act = Some(StashAct::Open(s.clone()));
                        ui.close();
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        if ui.button("Apply").clicked() {
                            act = Some(StashAct::Apply(s.selector.clone(), s.hash.clone(), false));
                            ui.close();
                        }
                        if ui.button("Apply and restore index").clicked() {
                            act = Some(StashAct::Apply(s.selector.clone(), s.hash.clone(), true));
                            ui.close();
                        }
                        if ui.button("Pop").clicked() {
                            act = Some(StashAct::Pop(s.selector.clone(), s.hash.clone()));
                            ui.close();
                        }
                        if ui.button("Create branch…").clicked() {
                            act = Some(StashAct::Branch(s.selector.clone(), s.hash.clone()));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Drop…").clicked() {
                            act = Some(StashAct::Drop(s.clone()));
                            ui.close();
                        }
                    });
                });
            });
        }
    });
    resp.header_response.context_menu(|ui| {
        if ui.button("Stash changes…").clicked() {
            act = Some(StashAct::New);
            ui.close();
        }
        if !stashes.is_empty() && ui.button("Drop all stashes…").clicked() {
            act = Some(StashAct::Clear(stashes.len()));
            ui.close();
        }
    });
    match act {
        Some(StashAct::Open(s)) => open_stash(t, key, &s),
        Some(StashAct::Apply(sel, hash, index)) => op(t, key, "Apply stash", move |r| {
            stash::apply(r, &sel, &hash, index)
        }),
        Some(StashAct::Pop(sel, hash)) => op(t, key, "Pop stash", move |r| {
            stash::pop(r, &sel, &hash, false)
        }),
        Some(StashAct::Branch(sel, hash)) => {
            extras(t, key).branch_dialog = Some((BranchFrom::Stash(sel, hash), String::new()))
        }
        Some(StashAct::Drop(s)) => {
            extras(t, key).confirm = Some(ExtrasConfirm::DropStash {
                selector: s.selector,
                hash: s.hash,
                message: s.message,
            })
        }
        Some(StashAct::Clear(n)) => extras(t, key).confirm = Some(ExtrasConfirm::ClearStashes(n)),
        Some(StashAct::New) => stash_push_dialog(t, key, StashPreset::All),
        None => {}
    }
}

// ─── Reflog ──────────────────────────────────────────────────────────────────

/// Isi konfirmasi reset ke entri reflog: (isi, berbahaya).
pub(crate) fn reflog_reset_spec(mode: ResetMode, branch: &str, short: &str) -> (String, bool) {
    if mode == ResetMode::Hard {
        (
            format!("Reset {branch} to {short}? Uncommitted changes will be lost."),
            true,
        )
    } else {
        (
            format!("Reset {branch} to {short}? Commits after it stay in the reflog."),
            false,
        )
    }
}

enum ReflogAct {
    Open(String),
    Branch(String),
    Checkout(String),
    Reset(String),
    More,
    Refresh,
}

/// Pilihan "Commits | Reflog" di atas History. Mengembalikan `true` bila
/// mode Reflog aktif (daftar reflog sudah dirender; History biasa dilewati).
pub fn history_mode_bar(t: &mut Tabular, ui: &mut egui::Ui, key: &str) -> bool {
    let mut mode = extras(t, key).history_mode;
    let before = mode;
    ui.horizontal(|ui| {
        ui.selectable_value(&mut mode, HistoryMode::Commits, "Commits");
        ui.selectable_value(
            &mut mode,
            HistoryMode::Reflog,
            format!("{} Reflog", i::ICON_HISTORY.codepoint),
        )
        .on_hover_text(
            "Where HEAD has been: recover commits after a reset, rebase or deleted branch",
        );
    });
    extras(t, key).history_mode = mode;
    if mode == HistoryMode::Commits {
        return false;
    }
    if before != mode || (!extras(t, key).loaded_reflog() && !extras(t, key).reflog_loading) {
        load_reflog(t, key, false);
    }
    render_reflog(t, ui, key);
    true
}

impl RepoExtras {
    fn loaded_reflog(&self) -> bool {
        self.reflog_limit > 0
    }
}

fn render_reflog(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let busy = t.git.is_busy(key);
    let (entries, loading, error, limit) = {
        let x = extras(t, key);
        (
            x.reflog.clone(),
            x.reflog_loading,
            x.reflog_error.clone(),
            x.reflog_limit,
        )
    };
    let mut act: Option<ReflogAct> = None;
    if let Some(e) = &error {
        ui.colored_label(style::tone_color(ui.ctx(), style::Tone::Danger), e);
    }
    egui::ScrollArea::vertical()
        .id_salt(("git_reflog_scroll", key))
        .max_height(400.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if entries.is_empty() {
                if loading {
                    ui.spinner();
                } else {
                    ui.label(egui::RichText::new("The reflog is empty.").color(muted(ui)));
                }
            }
            for e in &entries {
                let r = ui
                    .horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(e.short())
                                .family(egui::FontFamily::Monospace)
                                .size(style::tokens::TEXT_SMALL)
                                .color(muted(ui)),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&e.action).size(style::tokens::TEXT_SMALL),
                            )
                            .truncate()
                            .sense(egui::Sense::click()),
                        )
                    })
                    .inner
                    .on_hover_text(format!(
                        "{}  {}\n{}",
                        e.selector,
                        git_view::relative_time(e.time),
                        e.action
                    ));
                if r.double_clicked() {
                    act = Some(ReflogAct::Open(e.hash.clone()));
                }
                r.context_menu(|ui| {
                    if ui.button("Open commit").clicked() {
                        act = Some(ReflogAct::Open(e.hash.clone()));
                        ui.close();
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        if ui.button("Create branch here…").clicked() {
                            act = Some(ReflogAct::Branch(e.hash.clone()));
                            ui.close();
                        }
                        if ui.button("Checkout (detached)").clicked() {
                            act = Some(ReflogAct::Checkout(e.hash.clone()));
                            ui.close();
                        }
                        if ui.button("Reset current branch here…").clicked() {
                            act = Some(ReflogAct::Reset(e.hash.clone()));
                            ui.close();
                        }
                    });
                    if ui.button("Copy hash").clicked() {
                        ui.ctx().copy_text(e.hash.clone());
                        ui.close();
                    }
                });
            }
            ui.horizontal(|ui| {
                if loading {
                    ui.spinner();
                } else {
                    if entries.len() >= limit && limit > 0 && ui.button("Load more").clicked() {
                        act = Some(ReflogAct::More);
                    }
                    if ui.small_button("Refresh").clicked() {
                        act = Some(ReflogAct::Refresh);
                    }
                }
            });
            ui.label(
                egui::RichText::new("Double-click an entry to open its commit.")
                    .size(10.5)
                    .color(muted(ui)),
            );
        });
    match act {
        Some(ReflogAct::Open(hash)) => {
            let Some(path) = t.git.path_of(key) else {
                return;
            };
            let k = key.to_string();
            t.git.spawn(move || JobResult::Extras {
                key: k,
                update: ExtrasUpdate::OpenCommit(
                    crate::git::log::page(&path, Some(&hash), 0, 1).map(|v| v.into_iter().next()),
                ),
            });
        }
        Some(ReflogAct::Branch(hash)) => {
            extras(t, key).branch_dialog = Some((BranchFrom::Commit(hash), String::new()))
        }
        Some(ReflogAct::Checkout(hash)) => op(t, key, "Checkout", move |r| {
            history_ops::checkout_detached(r, &hash)
        }),
        Some(ReflogAct::Reset(hash)) => {
            extras(t, key).reset_dialog = Some((hash, ResetMode::Mixed))
        }
        Some(ReflogAct::More) => load_reflog(t, key, true),
        Some(ReflogAct::Refresh) => load_reflog(t, key, false),
        None => {}
    }
}

/// Buka submenu History dalam mode Reflog (perintah "Git: Show Reflog").
pub fn show_reflog(t: &mut Tabular, key: &str) {
    t.selected_menu = "Git".to_string();
    t.sidebar_visible = true;
    let u = t.git.ui_mut(key);
    u.expanded = true;
    u.sub = GitSubMenu::History;
    extras(t, key).history_mode = HistoryMode::Reflog;
    load_reflog(t, key, false);
}

// ─── Worktree dan submodule ──────────────────────────────────────────────────

/// Folder saudara `<nama repo>-<branch>` (`/` di branch menjadi `-`).
pub(crate) fn default_worktree_path(repo: &Path, branch: &str) -> PathBuf {
    let name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worktree".to_string());
    let branch: String = branch
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | ' ' => '-',
            c => c,
        })
        .collect();
    let folder = if branch.is_empty() {
        format!("{name}-worktree")
    } else {
        format!("{name}-{branch}")
    };
    repo.with_file_name(folder)
}

/// Buka dialog "Add worktree".
pub fn add_worktree_dialog(t: &mut Tabular, key: &str) {
    let Some(repo) = t.git.path_of(key) else {
        t.toasts
            .error("This repository has no local folder on this computer");
        return;
    };
    extras(t, key).worktree_dialog = Some(WorktreeDialog {
        path: default_worktree_path(&repo, "")
            .to_string_lossy()
            .into_owned(),
        mode: WorktreeMode::NewBranch,
        branch: String::new(),
        start: "HEAD".to_string(),
        path_edited: false,
    });
}

/// Pasangan commit dari diff submodule: `-Subproject commit a` /
/// `+Subproject commit b` → `(a, b)`.
pub(crate) fn submodule_change(patch: &str) -> Option<(String, String)> {
    let mut old = None;
    let mut new = None;
    for line in patch.lines() {
        if let Some(h) = line.strip_prefix("-Subproject commit ") {
            old = Some(h.trim().trim_end_matches("-dirty").to_string());
        } else if let Some(h) = line.strip_prefix("+Subproject commit ") {
            new = Some(h.trim().trim_end_matches("-dirty").to_string());
        }
    }
    match (old, new) {
        (Some(a), Some(b)) => Some((a, b)),
        _ => None,
    }
}

/// Keterangan di atas diff file yang ternyata submodule.
pub fn submodule_banner(t: &mut Tabular, ui: &mut egui::Ui, repo: &Path, path: &str, patch: &str) {
    let Some((old, new)) = submodule_change(patch) else {
        return;
    };
    let short = |h: &str| h[..h.len().min(7)].to_string();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(i::ICON_SOURCE.codepoint).color(muted(ui)));
        ui.label(format!(
            "Submodule {path}: {} → {}",
            short(&old),
            short(&new)
        ));
        let dir = repo.join(path);
        if dir.join(".git").exists() && ui.button("Open as repository").clicked() {
            git_jobs::add_folder(t, &dir);
        }
    });
}

fn state_color(ctx: &egui::Context, s: SubState) -> egui::Color32 {
    match s {
        SubState::UpToDate => style::tone_color(ctx, style::Tone::Success),
        SubState::NotInitialized => style::tone_color(ctx, style::Tone::Muted),
        SubState::Modified => style::tone_color(ctx, style::Tone::Warning),
        SubState::Conflict => style::tone_color(ctx, style::Tone::Danger),
    }
}

enum BranchesAct {
    AddWorktree,
    Reveal(PathBuf),
    RemoveWorktree(PathBuf, bool),
    Prune,
    SubUpdate(bool),
    SubSync,
    SubOpen(PathBuf),
    SubDeinit(String),
}

/// Section Worktrees dan Submodules di bawah daftar branch.
pub fn render_branch_extras(t: &mut Tabular, ui: &mut egui::Ui, key: &str) {
    let busy = t.git.is_busy(key);
    let Some(repo) = t.git.path_of(key) else {
        return;
    };
    let (worktrees, submodules) = {
        let x = extras(t, key);
        (x.worktrees.clone(), x.submodules.clone())
    };
    let mut act: Option<BranchesAct> = None;
    ui.add_space(style::tokens::SPACE_SM);
    egui::CollapsingHeader::new(
        egui::RichText::new(format!("Worktrees  {}", worktrees.len()))
            .strong()
            .size(12.0),
    )
    .id_salt(("git_sec_worktrees", key))
    .default_open(worktrees.len() > 1)
    .show(ui, |ui| {
        for w in &worktrees {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(i::ICON_FOLDER_COPY.codepoint).color(muted(ui)));
                let path_s = w.path.display().to_string();
                let r = ui
                    .add(
                        egui::Label::new(format!("{}  ·  {path_s}", w.label()))
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text(&path_s);
                let badge_bg = style::nav_track(ui.ctx());
                let badge_fg = style::nav_text_strong(ui.ctx());
                if w.is_main {
                    style::render_badge(ui, "main", badge_bg, badge_fg);
                }
                if w.locked.is_some() {
                    style::render_badge(ui, "locked", badge_bg, badge_fg);
                }
                if w.prunable.is_some() {
                    style::render_badge(
                        ui,
                        "prunable",
                        badge_bg,
                        style::tone_color(ui.ctx(), style::Tone::Warning),
                    );
                }
                r.context_menu(|ui| {
                    if ui.button("Reveal in file manager").clicked() {
                        act = Some(BranchesAct::Reveal(w.path.clone()));
                        ui.close();
                    }
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(path_s.clone());
                        ui.close();
                    }
                    if !w.is_main {
                        ui.separator();
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui.button("Remove…").clicked() {
                                act = Some(BranchesAct::RemoveWorktree(w.path.clone(), false));
                                ui.close();
                            }
                            if ui.button("Force remove (discard changes)…").clicked() {
                                act = Some(BranchesAct::RemoveWorktree(w.path.clone(), true));
                                ui.close();
                            }
                        });
                    }
                    if worktrees.iter().any(|x| x.prunable.is_some())
                        && ui
                            .add_enabled(!busy, egui::Button::new("Prune stale worktrees"))
                            .clicked()
                    {
                        act = Some(BranchesAct::Prune);
                        ui.close();
                    }
                });
            });
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(format!("{} Add worktree…", i::ICON_ADD.codepoint)),
                )
                .on_hover_text("Check out another branch in its own folder")
                .clicked()
            {
                act = Some(BranchesAct::AddWorktree);
            }
            if worktrees.iter().any(|x| x.prunable.is_some())
                && ui
                    .add_enabled(!busy, egui::Button::new("Prune"))
                    .on_hover_text("Forget worktrees whose folder was deleted")
                    .clicked()
            {
                act = Some(BranchesAct::Prune);
            }
        });
    });
    if !submodules.is_empty() {
        egui::CollapsingHeader::new(
            egui::RichText::new(format!("Submodules  {}", submodules.len()))
                .strong()
                .size(12.0),
        )
        .id_salt(("git_sec_submodules", key))
        .default_open(true)
        .show(ui, |ui| {
            for s in &submodules {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(i::ICON_SOURCE.codepoint).color(muted(ui)));
                    let r = ui
                        .add(
                            egui::Label::new(format!("{}  ·  {}", s.path, s.short()))
                                .truncate()
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(match &s.describe {
                            Some(d) => format!("{}\n{} ({d})", s.path, s.hash),
                            None => format!("{}\n{}", s.path, s.hash),
                        });
                    let color = state_color(ui.ctx(), s.state);
                    style::render_badge(ui, s.state.label(), color.gamma_multiply(0.18), color);
                    let abs = repo.join(&s.path);
                    r.context_menu(|ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui.button("Initialize and update").clicked() {
                                act = Some(BranchesAct::SubUpdate(true));
                                ui.close();
                            }
                            if ui.button("Update").clicked() {
                                act = Some(BranchesAct::SubUpdate(false));
                                ui.close();
                            }
                            if ui.button("Sync URLs").clicked() {
                                act = Some(BranchesAct::SubSync);
                                ui.close();
                            }
                        });
                        if s.state != SubState::NotInitialized
                            && ui.button("Open as repository").clicked()
                        {
                            act = Some(BranchesAct::SubOpen(abs.clone()));
                            ui.close();
                        }
                        if ui.button("Reveal in file manager").clicked() {
                            act = Some(BranchesAct::Reveal(abs.clone()));
                            ui.close();
                        }
                        if s.state != SubState::NotInitialized {
                            ui.separator();
                            if ui
                                .add_enabled(!busy, egui::Button::new("Deinitialize…"))
                                .clicked()
                            {
                                act = Some(BranchesAct::SubDeinit(s.path.clone()));
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
    }
    match act {
        Some(BranchesAct::AddWorktree) => add_worktree_dialog(t, key),
        Some(BranchesAct::Reveal(p)) => {
            if let Err(e) = crate::url_opener::open_folder(&p) {
                t.toasts.error(e);
            }
        }
        Some(BranchesAct::RemoveWorktree(path, force)) => {
            extras(t, key).confirm = Some(ExtrasConfirm::RemoveWorktree { path, force })
        }
        Some(BranchesAct::Prune) => op(t, key, "Prune worktrees", worktree::prune),
        Some(BranchesAct::SubUpdate(init)) => update_submodules(t, key, init),
        Some(BranchesAct::SubSync) => op(t, key, "Sync submodules", submodule::sync),
        Some(BranchesAct::SubOpen(p)) => git_jobs::add_folder(t, &p),
        Some(BranchesAct::SubDeinit(path)) => {
            extras(t, key).confirm = Some(ExtrasConfirm::DeinitSubmodule { path })
        }
        None => {}
    }
}

/// `git submodule update [--init] --recursive` sebagai operasi jaringan.
pub fn update_submodules(t: &mut Tabular, key: &str, init: bool) {
    git_jobs::run_net_op(t, key, "Update submodules", move |repo, ctx| {
        submodule::update(repo, init, ctx).map(|_| String::new())
    });
}

// ─── Dialog ──────────────────────────────────────────────────────────────────

/// Kerangka dialog modal bersama: `(ok, cancel)`.
fn modal(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    action: &str,
    can_ok: bool,
    body: impl FnOnce(&mut egui::Ui),
) -> (bool, bool) {
    let mut ok = false;
    let mut cancel = false;
    style::render_modal_backdrop(ctx, id, true);
    egui::Window::new(title)
        .id(egui::Id::new(id))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(440.0)
        .show_fit(ctx, |ui| {
            let mut close = false;
            style::render_modal_header(ui, title, &mut close);
            if close {
                cancel = true;
            }
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(crate::window_egui::style::fit_width(ui.ctx(), 400.0));
                body(ui);
            });
            ui.add_space(style::tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(can_ok, style::btn_primary_ctx(ui.ctx(), action))
                    .clicked()
                {
                    ok = true;
                }
                if ui.add(style::btn_secondary("Cancel")).clicked() {
                    cancel = true;
                }
            });
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel = true;
    }
    (ok && !cancel, cancel)
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(style::tokens::TEXT_CAPTION)
            .color(style::theme_muted_text(ui.ctx())),
    );
}

fn render_stash_dialog(t: &mut Tabular, ctx: &egui::Context, key: &str) {
    let Some(mut d) = extras(t, key).stash_dialog.clone() else {
        return;
    };
    let any = d.paths.iter().any(|(_, on)| *on);
    let can_ok = d.mode != StashMode::Files || any;
    let (ok, cancel) = modal(
        ctx,
        "git_stash_dialog",
        "Stash changes",
        "Stash",
        can_ok,
        |ui| {
            ui.label("Message (optional)");
            style::render_text_field(
                ui,
                egui::TextEdit::singleline(&mut d.message).hint_text("WIP"),
                f32::INFINITY,
                None,
            );
            ui.add_space(style::tokens::SPACE_SM);
            ui.radio_value(&mut d.mode, StashMode::All, "All changes");
            ui.radio_value(&mut d.mode, StashMode::Staged, "Only staged changes");
            ui.radio_value(&mut d.mode, StashMode::Files, "Selected files");
            if d.mode == StashMode::Staged {
                hint(
                    ui,
                    "Needs git 2.35 or newer. Unstaged changes stay in the working tree.",
                );
            }
            if d.mode == StashMode::Files {
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for (p, on) in d.paths.iter_mut() {
                            ui.checkbox(on, p.as_str());
                        }
                    });
            }
            if d.mode != StashMode::Staged {
                ui.checkbox(&mut d.include_untracked, "Include untracked files");
            }
        },
    );
    if ok {
        extras(t, key).stash_dialog = None;
        run_stash_dialog(t, key, d);
    } else if cancel {
        extras(t, key).stash_dialog = None;
    } else {
        extras(t, key).stash_dialog = Some(d);
    }
}

fn render_branch_dialog(t: &mut Tabular, ctx: &egui::Context, key: &str) {
    let Some((from, mut name)) = extras(t, key).branch_dialog.clone() else {
        return;
    };
    let title = match &from {
        BranchFrom::Commit(_) => "Create branch here",
        BranchFrom::Stash(..) => "Create branch from stash",
    };
    // Validasi ringan di render; `check-ref-format` dijalankan sekali saat OK.
    let can_ok = !name.trim().is_empty() && !name.starts_with('-');
    let (ok, cancel) = modal(
        ctx,
        "git_extras_branch_dialog",
        title,
        "Create Branch",
        can_ok,
        |ui| {
            ui.label("Branch name");
            let r = style::render_text_field(
                ui,
                egui::TextEdit::singleline(&mut name).hint_text("recovered-work"),
                f32::INFINITY,
                Some(i::ICON_SOURCE_BRANCH_PLUS.codepoint),
            );
            r.request_focus();
            if let BranchFrom::Stash(..) = &from {
                hint(
                    ui,
                    "The stash is applied on the new branch and then dropped.",
                );
            }
        },
    );
    if cancel {
        extras(t, key).branch_dialog = None;
        return;
    }
    if !ok {
        extras(t, key).branch_dialog = Some((from, name));
        return;
    }
    extras(t, key).branch_dialog = None;
    let name = name.trim().to_string();
    match from {
        BranchFrom::Commit(hash) => op(t, key, "Create branch", move |r| {
            if !ops::is_valid_branch_name(r, &name) {
                return Err(GitError::Parse(format!(
                    "\"{name}\" is not a valid branch name"
                )));
            }
            history_ops::create_branch_at(r, &name, &hash, false, false)
        }),
        BranchFrom::Stash(sel, hash) => op(t, key, "Create branch from stash", move |r| {
            if !ops::is_valid_branch_name(r, &name) {
                return Err(GitError::Parse(format!(
                    "\"{name}\" is not a valid branch name"
                )));
            }
            stash::branch(r, &name, &sel, &hash)
        }),
    }
}

fn render_reset_dialog(t: &mut Tabular, ctx: &egui::Context, key: &str) {
    let Some((hash, mut mode)) = extras(t, key).reset_dialog.clone() else {
        return;
    };
    let short = hash[..hash.len().min(7)].to_string();
    let (ok, cancel) = modal(
        ctx,
        "git_reflog_reset_dialog",
        "Reset to reflog entry",
        "Continue",
        true,
        |ui| {
            ui.label(format!("Move the current branch to {short}."));
            ui.add_space(style::tokens::SPACE_SM);
            for m in ResetMode::ALL {
                ui.radio_value(&mut mode, m, m.label());
            }
        },
    );
    if cancel {
        extras(t, key).reset_dialog = None;
    } else if ok {
        let x = extras(t, key);
        x.reset_dialog = None;
        x.confirm = Some(ExtrasConfirm::ReflogReset { hash, mode });
    } else {
        extras(t, key).reset_dialog = Some((hash, mode));
    }
}

fn render_worktree_dialog(t: &mut Tabular, ctx: &egui::Context, key: &str) {
    let Some(mut d) = extras(t, key).worktree_dialog.clone() else {
        return;
    };
    let Some(repo) = t.git.path_of(key) else {
        extras(t, key).worktree_dialog = None;
        return;
    };
    let branches: Vec<String> = t
        .git
        .ui(key)
        .map(|u| {
            u.branches
                .iter()
                .filter(|b| !b.is_remote)
                .map(|b| b.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let needs_branch = d.mode != WorktreeMode::Detached;
    let can_ok = !d.path.trim().is_empty()
        && (!needs_branch || !d.branch.trim().is_empty())
        && (d.mode == WorktreeMode::ExistingBranch || !d.start.trim().is_empty());
    let before_branch = d.branch.clone();
    let (ok, cancel) = modal(
        ctx,
        "git_worktree_dialog",
        "Add worktree",
        "Add Worktree",
        can_ok,
        |ui| {
            ui.radio_value(&mut d.mode, WorktreeMode::NewBranch, "New branch");
            ui.radio_value(&mut d.mode, WorktreeMode::ExistingBranch, "Existing branch");
            ui.radio_value(&mut d.mode, WorktreeMode::Detached, "Detached at a commit");
            ui.add_space(style::tokens::SPACE_SM);
            match d.mode {
                WorktreeMode::NewBranch => {
                    ui.label("Branch name");
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut d.branch).hint_text("feature/x"),
                        f32::INFINITY,
                        None,
                    );
                    ui.label("Start from");
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut d.start).hint_text("HEAD"),
                        f32::INFINITY,
                        None,
                    );
                }
                WorktreeMode::ExistingBranch => {
                    ui.label("Branch");
                    egui::ComboBox::from_id_salt("git_worktree_branch")
                        .selected_text(if d.branch.is_empty() {
                            "Choose a branch"
                        } else {
                            d.branch.as_str()
                        })
                        .width(300.0)
                        .show_ui(ui, |ui| {
                            for b in &branches {
                                ui.selectable_value(&mut d.branch, b.clone(), b);
                            }
                        });
                    hint(
                        ui,
                        "A branch can be checked out in only one worktree at a time.",
                    );
                }
                WorktreeMode::Detached => {
                    ui.label("Commit");
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut d.start).hint_text("HEAD or a commit hash"),
                        f32::INFINITY,
                        None,
                    );
                }
            }
            ui.add_space(style::tokens::SPACE_SM);
            ui.label("Folder");
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 80.0).max(120.0);
                let r =
                    style::render_text_field(ui, egui::TextEdit::singleline(&mut d.path), w, None);
                if r.changed() {
                    d.path_edited = true;
                }
                if ui.button("Browse…").clicked()
                    && let Some(dir) = crate::rfd::FileDialog::new()
                        .set_title("Worktree folder")
                        .pick_folder()
                {
                    d.path = dir.to_string_lossy().into_owned();
                    d.path_edited = true;
                }
            });
            hint(ui, "The folder must not exist yet, or be empty.");
        },
    );
    // Path ikut nama branch selama user belum mengubahnya sendiri.
    if !d.path_edited && d.branch != before_branch {
        d.path = default_worktree_path(&repo, &d.branch)
            .to_string_lossy()
            .into_owned();
    }
    if cancel {
        extras(t, key).worktree_dialog = None;
        return;
    }
    if !ok {
        extras(t, key).worktree_dialog = Some(d);
        return;
    }
    extras(t, key).worktree_dialog = None;
    let target = match d.mode {
        WorktreeMode::NewBranch => WorktreeTarget::NewBranch {
            name: d.branch.trim().to_string(),
            start: d.start.trim().to_string(),
        },
        WorktreeMode::ExistingBranch => WorktreeTarget::Existing {
            branch: d.branch.trim().to_string(),
        },
        WorktreeMode::Detached => WorktreeTarget::Detached {
            commit: d.start.trim().to_string(),
        },
    };
    let path = PathBuf::from(d.path.trim());
    op(t, key, "Add worktree", move |r| {
        worktree::add(r, &path, &target)
    });
}

fn render_confirm(t: &mut Tabular, ctx: &egui::Context, key: &str) {
    let Some(c) = extras(t, key).confirm.clone() else {
        return;
    };
    let repo = t.git.entry(key).map(|e| e.name.clone()).unwrap_or_default();
    let branch = t
        .git
        .ui(key)
        .and_then(|u| u.status.as_ref())
        .map(|s| s.head_label())
        .unwrap_or_else(|| "the current branch".to_string());
    let (title, body, label, destructive) = match &c {
        ExtrasConfirm::DropStash { message, .. } => (
            "Drop stash?",
            format!("Drop the stash \"{message}\" in {repo}?"),
            "Drop",
            true,
        ),
        ExtrasConfirm::ClearStashes(n) => (
            "Drop all stashes?",
            format!("Drop all {n} stashes in {repo}?"),
            "Drop All",
            true,
        ),
        ExtrasConfirm::RemoveWorktree { path, force } => (
            "Remove worktree?",
            if *force {
                format!(
                    "Remove the worktree {} and its folder? Uncommitted changes in it will be lost.",
                    path.display()
                )
            } else {
                format!(
                    "Remove the worktree {} and its folder? Git refuses when it has uncommitted changes.",
                    path.display()
                )
            },
            "Remove",
            true,
        ),
        ExtrasConfirm::DeinitSubmodule { path } => (
            "Deinitialize submodule?",
            format!(
                "Empty the submodule folder {path} in {repo} and forget its local settings? Run Initialize and update to get it back."
            ),
            "Deinitialize",
            true,
        ),
        ExtrasConfirm::ReflogReset { hash, mode } => {
            let short = &hash[..hash.len().min(7)];
            let (body, danger) = reflog_reset_spec(*mode, &branch, short);
            ("Reset branch?", body, "Reset", danger)
        }
    };
    let choice = if destructive {
        style::confirm_dialog(ctx, "git_extras_confirm", title, &body, label)
    } else {
        style::confirm_dialog_with(
            ctx,
            "git_extras_confirm",
            &super::git_sidebar::git_confirm_spec(title, &body, label, false),
        )
    };
    match choice {
        style::ConfirmChoice::Pending => {}
        style::ConfirmChoice::Cancelled => extras(t, key).confirm = None,
        style::ConfirmChoice::Confirmed => {
            extras(t, key).confirm = None;
            run_confirmed(t, key, c);
        }
    }
}

fn run_confirmed(t: &mut Tabular, key: &str, c: ExtrasConfirm) {
    match c {
        ExtrasConfirm::DropStash { selector, hash, .. } => op(t, key, "Drop stash", move |r| {
            stash::drop(r, &selector, &hash)
        }),
        ExtrasConfirm::ClearStashes(_) => op(t, key, "Drop all stashes", stash::clear),
        ExtrasConfirm::RemoveWorktree { path, force } => op(t, key, "Remove worktree", move |r| {
            worktree::remove(r, &path, force)
        }),
        ExtrasConfirm::DeinitSubmodule { path } => op(t, key, "Deinitialize submodule", move |r| {
            submodule::deinit(r, &path, false)
        }),
        ExtrasConfirm::ReflogReset { hash, mode } => {
            op(t, key, "Reset", move |r| history_ops::reset(r, &hash, mode))
        }
    }
}

/// Dialog tambahan semua repository; dipanggil dari `git_sidebar::render_dialogs`.
pub fn render_dialogs(t: &mut Tabular, ctx: &egui::Context) {
    let keys: Vec<String> = t
        .git
        .extras
        .iter()
        .filter(|(_, x)| {
            x.stash_dialog.is_some()
                || x.branch_dialog.is_some()
                || x.reset_dialog.is_some()
                || x.worktree_dialog.is_some()
                || x.confirm.is_some()
        })
        .map(|(k, _)| k.clone())
        .collect();
    // Satu dialog pada satu waktu (repository pertama yang punya dialog).
    if let Some(key) = keys.first() {
        render_stash_dialog(t, ctx, key);
        render_branch_dialog(t, ctx, key);
        render_reset_dialog(t, ctx, key);
        render_worktree_dialog(t, ctx, key);
        render_confirm(t, ctx, key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::status::{ChangeKind, FileChange};

    fn fc(p: &str, kind: ChangeKind) -> FileChange {
        FileChange {
            path: p.into(),
            orig_path: None,
            kind,
        }
    }

    #[test]
    fn stash_dialog_presets() {
        let st = RepoStatus {
            staged: vec![fc("a.txt", ChangeKind::Modified)],
            unstaged: vec![
                fc("a.txt", ChangeKind::Modified),
                fc("b.txt", ChangeKind::Modified),
            ],
            untracked: vec![fc("new.txt", ChangeKind::Untracked)],
            ..Default::default()
        };
        let d = new_stash_dialog(&st, &StashPreset::Files(vec!["b.txt".into()]));
        assert_eq!(d.mode, StashMode::Files);
        assert_eq!(
            d.paths,
            vec![
                ("a.txt".to_string(), false),
                ("b.txt".to_string(), true),
                ("new.txt".to_string(), false)
            ]
        );
        assert!(!d.include_untracked);
        let d = new_stash_dialog(&st, &StashPreset::Files(vec!["new.txt".into()]));
        assert!(d.include_untracked, "an untracked file needs -u");
        let d = new_stash_dialog(&st, &StashPreset::Staged);
        assert_eq!(d.mode, StashMode::Staged);
        let d = new_stash_dialog(&st, &StashPreset::All);
        assert!(d.paths.iter().all(|(_, on)| *on));
    }

    #[test]
    fn stashinfo_to_commitinfo() {
        let s = StashInfo {
            hash: "0123456789abcdef".into(),
            base: "fedcba".into(),
            selector: "stash@{0}".into(),
            time: 5,
            author: "Ann".into(),
            email: "a@x".into(),
            message: "WIP on main: x".into(),
        };
        let c = stash_commit(&s);
        assert_eq!(c.hash, s.hash);
        assert_eq!(c.short, "0123456");
        assert_eq!(c.parents, vec!["fedcba".to_string()]);
        assert_eq!(c.subject, "WIP on main: x");
    }

    #[test]
    fn reflog_reset_confirm_is_dangerous() {
        let (body, danger) = reflog_reset_spec(ResetMode::Hard, "main", "abc1234");
        assert!(danger);
        assert!(body.contains("Uncommitted changes will be lost"));
        let (body, danger) = reflog_reset_spec(ResetMode::Mixed, "main", "abc1234");
        assert!(!danger);
        assert!(body.contains("stay in the reflog"));
        assert!(!reflog_reset_spec(ResetMode::Soft, "main", "abc1234").1);
        assert_eq!(ResetMode::default(), ResetMode::Mixed);
    }

    #[test]
    fn default_worktree_path_cases() {
        let repo = Path::new("/src/app");
        assert_eq!(
            default_worktree_path(repo, "feat/x"),
            PathBuf::from("/src/app-feat-x")
        );
        assert_eq!(
            default_worktree_path(repo, "main"),
            PathBuf::from("/src/app-main")
        );
        assert_eq!(
            default_worktree_path(repo, ""),
            PathBuf::from("/src/app-worktree")
        );
    }

    #[test]
    fn submodule_change_parses() {
        let patch = "diff --git a/lib b/lib\nindex 1111111..2222222 160000\n--- a/lib\n+++ b/lib\n@@ -1 +1 @@\n-Subproject commit 1111111111111111111111111111111111111111\n+Subproject commit 2222222222222222222222222222222222222222-dirty\n";
        let (a, b) = submodule_change(patch).unwrap();
        assert!(a.starts_with("1111111"));
        assert_eq!(b, "2222222222222222222222222222222222222222");
        assert_eq!(submodule_change("-a\n+b\n"), None);
    }
}
